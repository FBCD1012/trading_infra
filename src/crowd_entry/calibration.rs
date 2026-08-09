use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};

use crate::crowd_entry::monte_carlo::MONTE_CARLO_VERSION;

pub const CALIBRATION_VERSION: &str = "crowd_entry_probability_calibration.v1";
const MIN_SAMPLES: usize = 50;
const MIN_CLASS_SAMPLES: usize = 15;
const MIN_SPAN_MS: i64 = 24 * 60 * 60 * 1_000;
const MAX_SAMPLES: usize = 500;
const HOLDOUT_FRACTION: f64 = 0.20;
const LOGIT_EPSILON: f64 = 1e-6;
const RIDGE_LAMBDA: f64 = 1.0;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CalibrationSampleV1 {
    pub settlement_id: String,
    pub target_ts_ms: i64,
    pub simulation_version: String,
    pub timely: bool,
    pub event_up: Option<bool>,
    pub raw_p_up: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ProbabilityCalibrationStatusV1 {
    Structural,
    EmpiricallyCalibrated,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProbabilityCalibrationModelV1 {
    pub version: String,
    pub simulation_version: String,
    pub trained_through_ms: i64,
    pub eligible_settlement_count: usize,
    pub intercept: f64,
    pub slope: f64,
    pub validation_raw_brier: f64,
    pub validation_calibrated_brier: f64,
    pub validation_raw_log_loss: f64,
    pub validation_calibrated_log_loss: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FinalProbabilityEstimateV1 {
    pub raw_up: f64,
    pub final_up: f64,
    pub final_down: f64,
    pub status: ProbabilityCalibrationStatusV1,
    pub simulation_version: String,
    pub calibration_version: Option<String>,
    pub eligible_settlement_count: usize,
}

pub fn fit_probability_calibration(
    samples: &[CalibrationSampleV1],
) -> anyhow::Result<Option<ProbabilityCalibrationModelV1>> {
    let mut seen = HashSet::new();
    let mut eligible = samples
        .iter()
        .filter(|sample| {
            sample.timely
                && sample.simulation_version == MONTE_CARLO_VERSION
                && sample.event_up.is_some()
                && valid_probability(sample.raw_p_up)
                && !sample.settlement_id.trim().is_empty()
                && seen.insert(sample.settlement_id.clone())
        })
        .cloned()
        .collect::<Vec<_>>();
    eligible.sort_by_key(|sample| sample.target_ts_ms);
    if eligible.len() > MAX_SAMPLES {
        eligible.drain(..eligible.len() - MAX_SAMPLES);
    }
    if eligible.len() < MIN_SAMPLES {
        return Ok(None);
    }
    let up_count = eligible
        .iter()
        .filter(|sample| sample.event_up == Some(true))
        .count();
    let down_count = eligible.len() - up_count;
    if up_count < MIN_CLASS_SAMPLES || down_count < MIN_CLASS_SAMPLES {
        return Ok(None);
    }
    let span_ms = eligible
        .last()
        .zip(eligible.first())
        .map_or(0, |(last, first)| last.target_ts_ms - first.target_ts_ms);
    if span_ms < MIN_SPAN_MS {
        return Ok(None);
    }

    let holdout_count = ((eligible.len() as f64 * HOLDOUT_FRACTION).ceil() as usize).max(10);
    let split = eligible.len().saturating_sub(holdout_count);
    if split < MIN_CLASS_SAMPLES * 2 {
        return Ok(None);
    }
    let (training, holdout) = eligible.split_at(split);
    let (intercept, slope) = fit_platt(training)?;
    let validation_raw_brier = mean_metric(holdout, |sample| {
        squared_error(sample.raw_p_up, sample.event_up == Some(true))
    });
    let validation_calibrated_brier = mean_metric(holdout, |sample| {
        squared_error(
            calibrated_probability(sample.raw_p_up, intercept, slope),
            sample.event_up == Some(true),
        )
    });
    let validation_raw_log_loss = mean_metric(holdout, |sample| {
        log_loss(sample.raw_p_up, sample.event_up == Some(true))
    });
    let validation_calibrated_log_loss = mean_metric(holdout, |sample| {
        log_loss(
            calibrated_probability(sample.raw_p_up, intercept, slope),
            sample.event_up == Some(true),
        )
    });
    let no_worse = validation_calibrated_brier <= validation_raw_brier + 1e-12
        && validation_calibrated_log_loss <= validation_raw_log_loss + 1e-12;
    let improved = validation_calibrated_brier < validation_raw_brier - 1e-6
        || validation_calibrated_log_loss < validation_raw_log_loss - 1e-6;
    if !no_worse || !improved {
        return Ok(None);
    }

    Ok(Some(ProbabilityCalibrationModelV1 {
        version: CALIBRATION_VERSION.to_owned(),
        simulation_version: MONTE_CARLO_VERSION.to_owned(),
        trained_through_ms: training.last().map_or(0, |sample| sample.target_ts_ms),
        eligible_settlement_count: eligible.len(),
        intercept,
        slope,
        validation_raw_brier,
        validation_calibrated_brier,
        validation_raw_log_loss,
        validation_calibrated_log_loss,
    }))
}

pub fn apply_probability_calibration(
    raw_p_up: f64,
    model: Option<&ProbabilityCalibrationModelV1>,
    eligible_settlement_count: usize,
) -> anyhow::Result<FinalProbabilityEstimateV1> {
    ensure!(valid_probability(raw_p_up), "invalid raw UP probability");
    let (final_up, status, calibration_version) = match model.filter(|model| {
        model.version == CALIBRATION_VERSION && model.simulation_version == MONTE_CARLO_VERSION
    }) {
        Some(model) => (
            calibrated_probability(raw_p_up, model.intercept, model.slope),
            ProbabilityCalibrationStatusV1::EmpiricallyCalibrated,
            Some(model.version.clone()),
        ),
        None => (raw_p_up, ProbabilityCalibrationStatusV1::Structural, None),
    };
    Ok(FinalProbabilityEstimateV1 {
        raw_up: raw_p_up,
        final_up,
        final_down: 1.0 - final_up,
        status,
        simulation_version: MONTE_CARLO_VERSION.to_owned(),
        calibration_version,
        eligible_settlement_count,
    })
}

pub fn load_probability_calibration_model(
    path: impl AsRef<Path>,
) -> anyhow::Result<Option<ProbabilityCalibrationModelV1>> {
    let path = path.as_ref();
    if !path.exists() {
        return Ok(None);
    }
    let model: ProbabilityCalibrationModelV1 = serde_json::from_slice(
        &fs::read(path).with_context(|| format!("read calibration model {}", path.display()))?,
    )
    .with_context(|| format!("parse calibration model {}", path.display()))?;
    ensure!(
        model.version == CALIBRATION_VERSION,
        "unsupported probability calibration version {}",
        model.version
    );
    ensure!(
        model.simulation_version == MONTE_CARLO_VERSION,
        "calibration simulation version does not match current Monte Carlo"
    );
    Ok(Some(model))
}

pub fn persist_probability_calibration_model(
    path: impl AsRef<Path>,
    model: &ProbabilityCalibrationModelV1,
) -> anyhow::Result<()> {
    let path = path.as_ref();
    ensure!(
        model.version == CALIBRATION_VERSION,
        "invalid calibration model version"
    );
    ensure!(
        model.simulation_version == MONTE_CARLO_VERSION,
        "cannot persist calibration for another Monte Carlo version"
    );
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("create calibration directory {}", parent.display()))?;
    }
    let temporary = temporary_path(path);
    fs::write(&temporary, serde_json::to_vec_pretty(model)?)
        .with_context(|| format!("write calibration model {}", temporary.display()))?;
    fs::rename(&temporary, path)
        .with_context(|| format!("publish calibration model {}", path.display()))?;
    Ok(())
}

fn temporary_path(path: &Path) -> PathBuf {
    let mut temporary = path.as_os_str().to_os_string();
    temporary.push(format!(".tmp-{}", std::process::id()));
    PathBuf::from(temporary)
}

fn fit_platt(samples: &[CalibrationSampleV1]) -> anyhow::Result<(f64, f64)> {
    let mut intercept = 0.0;
    let mut slope = 1.0;
    for _ in 0..50 {
        let mut gradient_intercept = 0.0;
        let mut gradient_slope = RIDGE_LAMBDA * slope;
        let mut hessian_intercept = 1e-9;
        let mut hessian_cross = 0.0;
        let mut hessian_slope = RIDGE_LAMBDA;
        for sample in samples {
            let x = logit(sample.raw_p_up);
            let y = if sample.event_up == Some(true) {
                1.0
            } else {
                0.0
            };
            let probability = sigmoid(intercept + slope * x);
            let error = probability - y;
            let weight = (probability * (1.0 - probability)).max(1e-9);
            gradient_intercept += error;
            gradient_slope += error * x;
            hessian_intercept += weight;
            hessian_cross += weight * x;
            hessian_slope += weight * x * x;
        }
        let determinant = hessian_intercept * hessian_slope - hessian_cross * hessian_cross;
        ensure!(
            determinant.is_finite() && determinant > 1e-12,
            "singular Platt fit"
        );
        let delta_intercept =
            (hessian_slope * gradient_intercept - hessian_cross * gradient_slope) / determinant;
        let delta_slope = (-hessian_cross * gradient_intercept
            + hessian_intercept * gradient_slope)
            / determinant;
        intercept = (intercept - delta_intercept).clamp(-10.0, 10.0);
        slope = (slope - delta_slope).clamp(0.0, 5.0);
        if delta_intercept.abs() + delta_slope.abs() < 1e-8 {
            break;
        }
    }
    ensure!(
        intercept.is_finite() && slope.is_finite(),
        "invalid Platt fit"
    );
    Ok((intercept, slope))
}

fn calibrated_probability(raw_p_up: f64, intercept: f64, slope: f64) -> f64 {
    sigmoid(intercept + slope * logit(raw_p_up)).clamp(LOGIT_EPSILON, 1.0 - LOGIT_EPSILON)
}

fn mean_metric(
    samples: &[CalibrationSampleV1],
    metric: impl Fn(&CalibrationSampleV1) -> f64,
) -> f64 {
    samples.iter().map(metric).sum::<f64>() / samples.len().max(1) as f64
}

fn squared_error(probability: f64, event_up: bool) -> f64 {
    (probability - if event_up { 1.0 } else { 0.0 }).powi(2)
}

fn log_loss(probability: f64, event_up: bool) -> f64 {
    let probability = probability.clamp(LOGIT_EPSILON, 1.0 - LOGIT_EPSILON);
    if event_up {
        -probability.ln()
    } else {
        -(1.0 - probability).ln()
    }
}

fn logit(probability: f64) -> f64 {
    let probability = probability.clamp(LOGIT_EPSILON, 1.0 - LOGIT_EPSILON);
    (probability / (1.0 - probability)).ln()
}

fn sigmoid(value: f64) -> f64 {
    if value >= 0.0 {
        1.0 / (1.0 + (-value).exp())
    } else {
        let exponential = value.exp();
        exponential / (1.0 + exponential)
    }
}

fn valid_probability(value: f64) -> bool {
    value.is_finite() && (0.0..=1.0).contains(&value)
}
