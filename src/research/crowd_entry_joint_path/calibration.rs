use anyhow::ensure;
use serde::{Deserialize, Serialize};

const LOGIT_EPSILON: f64 = 1e-6;
const RIDGE_LAMBDA: f64 = 1.0;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FoldPredictionV1 {
    pub fold_index: usize,
    pub signal_ts_ms: i64,
    pub target_ts_ms: i64,
    pub raw_p_up: f64,
    pub event_up: bool,
    pub calibrated_p_up: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JointPathPlattModelV1 {
    pub intercept: f64,
    pub slope: f64,
    pub fitted_sample_count: usize,
    pub trained_through_fold: usize,
    pub trained_through_target_ms: i64,
}

pub fn fit_prior_fold_calibrator(
    predictions: &[FoldPredictionV1],
    current_fold: usize,
    min_samples: usize,
) -> anyhow::Result<Option<JointPathPlattModelV1>> {
    ensure!(
        min_samples > 0,
        "minimum calibration samples must be positive"
    );
    let mut eligible = predictions
        .iter()
        .filter(|prediction| {
            prediction.fold_index < current_fold
                && valid_probability(prediction.raw_p_up)
                && prediction.target_ts_ms >= prediction.signal_ts_ms
        })
        .collect::<Vec<_>>();
    eligible.sort_by(|left, right| {
        left.target_ts_ms
            .cmp(&right.target_ts_ms)
            .then(left.fold_index.cmp(&right.fold_index))
            .then(left.signal_ts_ms.cmp(&right.signal_ts_ms))
    });
    if eligible.len() < min_samples
        || !eligible.iter().any(|prediction| prediction.event_up)
        || !eligible.iter().any(|prediction| !prediction.event_up)
    {
        return Ok(None);
    }
    let (intercept, slope) = fit_platt(&eligible)?;
    Ok(Some(JointPathPlattModelV1 {
        intercept,
        slope,
        fitted_sample_count: eligible.len(),
        trained_through_fold: eligible
            .iter()
            .map(|prediction| prediction.fold_index)
            .max()
            .expect("eligible predictions are not empty"),
        trained_through_target_ms: eligible
            .last()
            .expect("eligible predictions are not empty")
            .target_ts_ms,
    }))
}

pub fn apply_platt(raw_p_up: f64, model: &JointPathPlattModelV1) -> anyhow::Result<f64> {
    ensure!(valid_probability(raw_p_up), "raw probability is invalid");
    ensure!(
        model.intercept.is_finite() && model.slope.is_finite(),
        "calibration parameters are invalid"
    );
    Ok(sigmoid(model.intercept + model.slope * logit(raw_p_up))
        .clamp(LOGIT_EPSILON, 1.0 - LOGIT_EPSILON))
}

pub fn probability_metrics(
    predictions: impl IntoIterator<Item = (f64, bool)>,
) -> Option<(f64, f64, usize)> {
    let predictions = predictions
        .into_iter()
        .filter(|(probability, _)| valid_probability(*probability))
        .collect::<Vec<_>>();
    if predictions.is_empty() {
        return None;
    }
    let brier = predictions
        .iter()
        .map(|(probability, event_up)| (probability - if *event_up { 1.0 } else { 0.0 }).powi(2))
        .sum::<f64>()
        / predictions.len() as f64;
    let log_loss = predictions
        .iter()
        .map(|(probability, event_up)| {
            let probability = probability.clamp(LOGIT_EPSILON, 1.0 - LOGIT_EPSILON);
            if *event_up {
                -probability.ln()
            } else {
                -(1.0 - probability).ln()
            }
        })
        .sum::<f64>()
        / predictions.len() as f64;
    Some((brier, log_loss, predictions.len()))
}

fn fit_platt(samples: &[&FoldPredictionV1]) -> anyhow::Result<(f64, f64)> {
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
            let y = f64::from(sample.event_up);
            let probability = sigmoid(intercept + slope * x);
            let error = probability - y;
            let weight = (probability * (1.0 - probability)).max(1e-9);
            gradient_intercept += error;
            gradient_slope += error * x;
            hessian_intercept += weight;
            hessian_cross += weight * x;
            hessian_slope += weight * x * x;
        }
        let determinant = hessian_intercept * hessian_slope - hessian_cross.powi(2);
        ensure!(
            determinant.is_finite() && determinant > 1e-12,
            "singular joint-path Platt fit"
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
        "invalid joint-path Platt fit"
    );
    Ok((intercept, slope))
}

fn valid_probability(value: f64) -> bool {
    value.is_finite() && (0.0..=1.0).contains(&value)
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
