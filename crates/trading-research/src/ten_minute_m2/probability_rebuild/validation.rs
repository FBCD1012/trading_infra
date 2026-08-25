use std::collections::BTreeMap;

use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};
use trading_core::probability_math::sigmoid_clamped_35 as sigmoid;

use crate::oos_kernel::sha256_hex;
use crate::ten_minute_m2::training::fit_logistic;
use crate::ten_minute_m2::{M2DatasetRow, M2Phase, M2ProbabilityMetrics, m2_probability_metrics};

use super::training::fit_artifact;
use super::{
    ProbabilityRebuildTrainingConfig, RebuiltProbabilityArtifactV1, predict_rebuilt_probability,
    validate_rebuilt_probability_artifact,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProbabilityRebuildCalibrationChoice {
    Identity,
    PositiveTemperature,
}

impl ProbabilityRebuildCalibrationChoice {
    pub fn select(brier_improved: bool, log_loss_improved: bool) -> Self {
        if brier_improved && log_loss_improved {
            Self::PositiveTemperature
        } else {
            Self::Identity
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProbabilityRebuildValidationConfig {
    pub initial_training_events: usize,
    pub fold_events: usize,
    pub embargo_events: usize,
    pub holdout_fraction: f64,
    pub calibration_fit_fraction: f64,
    pub temperature_l2_penalty: f64,
    pub training: ProbabilityRebuildTrainingConfig,
}

impl Default for ProbabilityRebuildValidationConfig {
    fn default() -> Self {
        Self {
            initial_training_events: 2_000,
            fold_events: 500,
            embargo_events: 6,
            holdout_fraction: 0.20,
            calibration_fit_fraction: 0.60,
            temperature_l2_penalty: 0.01,
            training: ProbabilityRebuildTrainingConfig::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProbabilityRebuildValidationFold {
    pub training_events: usize,
    pub validation_events: usize,
    pub training_through_ms: i64,
    pub validation_from_ms: i64,
    pub selected_l2: f64,
    pub metrics: M2ProbabilityMetrics,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProbabilityRebuildValidationReport {
    pub phase: M2Phase,
    pub development_events: usize,
    pub holdout_events: usize,
    pub embargo_events: usize,
    pub development_through_ms: i64,
    pub holdout_from_ms: i64,
    pub folds: Vec<ProbabilityRebuildValidationFold>,
    pub selected_l2: f64,
    pub selected_calibration: ProbabilityRebuildCalibrationChoice,
    pub calibration_intercept: f64,
    pub calibration_slope: f64,
    pub holdout_metrics: M2ProbabilityMetrics,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProbabilityRebuildValidationOutput {
    pub artifact: RebuiltProbabilityArtifactV1,
    pub report: ProbabilityRebuildValidationReport,
}

pub fn validate_rebuilt_phase_probability(
    rows: &[M2DatasetRow],
    phase: M2Phase,
    protocol_hash: &str,
    config: &ProbabilityRebuildValidationConfig,
) -> anyhow::Result<ProbabilityRebuildValidationOutput> {
    validate_config(rows, phase, config)?;
    let mut eligible = rows
        .iter()
        .filter(|row| row.phase == phase)
        .cloned()
        .collect::<Vec<_>>();
    eligible.sort_by(|left, right| {
        left.window_start_ms
            .cmp(&right.window_start_ms)
            .then_with(|| left.event_cluster_id.cmp(&right.event_cluster_id))
    });
    let holdout_events = ((eligible.len() as f64 * config.holdout_fraction).round() as usize)
        .max(config.fold_events)
        .min(eligible.len() / 3);
    let holdout_start = eligible.len() - holdout_events;
    let development_end = holdout_start
        .checked_sub(config.embargo_events)
        .context("probability rebuild holdout embargo exceeds cohort")?;
    let development = &eligible[..development_end];
    let holdout = &eligible[holdout_start..];
    ensure!(
        development.len() > config.initial_training_events,
        "probability rebuild development cohort has no future folds"
    );
    let development_through_ms = development
        .iter()
        .map(|row| row.target_settlement_ms)
        .max()
        .context("probability rebuild development cohort is empty")?;
    let holdout_from_ms = holdout
        .iter()
        .map(|row| row.observation_time_ms)
        .min()
        .context("probability rebuild holdout cohort is empty")?;
    ensure!(
        development_through_ms < holdout_from_ms,
        "probability rebuild holdout leaks development labels"
    );

    let (oof, folds) = expanding_oof(development, phase, protocol_hash, config)?;
    let selected_l2 = modal_l2(&folds)?;
    let (choice, calibration_intercept, calibration_slope) = select_temperature(&oof, config)?;
    let mut artifact = fit_artifact(
        development,
        phase,
        protocol_hash,
        selected_l2,
        &config.training,
    )?;
    artifact.temperature_intercept = calibration_intercept;
    artifact.temperature_slope = calibration_slope;
    refresh_model_version(&mut artifact)?;
    validate_rebuilt_probability_artifact(&artifact)?;
    let holdout_predictions = score_probability_rows(&artifact, holdout)?;
    let holdout_metrics = m2_probability_metrics(
        &holdout_predictions,
        config.training.high_confidence_threshold,
    )?;
    Ok(ProbabilityRebuildValidationOutput {
        artifact,
        report: ProbabilityRebuildValidationReport {
            phase,
            development_events: development.len(),
            holdout_events: holdout.len(),
            embargo_events: config.embargo_events,
            development_through_ms,
            holdout_from_ms,
            folds,
            selected_l2,
            selected_calibration: choice,
            calibration_intercept,
            calibration_slope,
            holdout_metrics,
        },
    })
}

fn expanding_oof(
    rows: &[M2DatasetRow],
    phase: M2Phase,
    protocol_hash: &str,
    config: &ProbabilityRebuildValidationConfig,
) -> anyhow::Result<(Vec<(i64, f64, bool)>, Vec<ProbabilityRebuildValidationFold>)> {
    let mut oof = Vec::new();
    let mut folds = Vec::new();
    let mut validation_start = config.initial_training_events;
    while validation_start < rows.len() {
        let validation_end = (validation_start + config.fold_events).min(rows.len());
        let past_end = validation_start
            .checked_sub(config.embargo_events)
            .context("probability rebuild outer embargo exceeds past cohort")?;
        let past = &rows[..past_end];
        let inner_selection_events = (past.len() / 5).max(20);
        let inner_selection_start = past
            .len()
            .checked_sub(inner_selection_events)
            .context("probability rebuild inner selection exceeds past cohort")?;
        let inner_training_end = inner_selection_start
            .checked_sub(config.embargo_events)
            .context("probability rebuild inner embargo exceeds past cohort")?;
        ensure!(
            inner_training_end >= 20,
            "probability rebuild inner training cohort is too small"
        );
        let fit = super::fit_rebuilt_phase_probability(
            &past[..inner_training_end],
            &past[inner_selection_start..],
            phase,
            protocol_hash,
            &config.training,
        )?;
        let model = fit_artifact(
            past,
            phase,
            protocol_hash,
            fit.selected_l2,
            &config.training,
        )?;
        let validation = &rows[validation_start..validation_end];
        let training_through_ms = past
            .iter()
            .map(|row| row.target_settlement_ms)
            .max()
            .context("probability rebuild fold training is empty")?;
        let validation_from_ms = validation
            .iter()
            .map(|row| row.observation_time_ms)
            .min()
            .context("probability rebuild fold validation is empty")?;
        ensure!(
            training_through_ms < validation_from_ms,
            "probability rebuild fold leaks training labels"
        );
        let predictions = score_probability_rows(&model, validation)?;
        let metrics =
            m2_probability_metrics(&predictions, config.training.high_confidence_threshold)?;
        for row in validation {
            let prediction = predict_rebuilt_probability(&model, row)?;
            oof.push((row.observation_time_ms, prediction.raw_logit, row.actual_up));
        }
        folds.push(ProbabilityRebuildValidationFold {
            training_events: past.len(),
            validation_events: validation.len(),
            training_through_ms,
            validation_from_ms,
            selected_l2: fit.selected_l2,
            metrics,
        });
        validation_start = validation_end;
    }
    ensure!(!oof.is_empty(), "probability rebuild OOF cohort is empty");
    Ok((oof, folds))
}

fn select_temperature(
    oof: &[(i64, f64, bool)],
    config: &ProbabilityRebuildValidationConfig,
) -> anyhow::Result<(ProbabilityRebuildCalibrationChoice, f64, f64)> {
    let fit_end = ((oof.len() as f64 * config.calibration_fit_fraction).round() as usize)
        .clamp(20, oof.len().saturating_sub(1));
    let fitted = fit_temperature(&oof[..fit_end], config)?;
    let identity = score_logits(&oof[fit_end..], 0.0, 1.0)?;
    let calibrated = score_logits(&oof[fit_end..], fitted.0, fitted.1)?;
    let choice = ProbabilityRebuildCalibrationChoice::select(
        calibrated.brier < identity.brier,
        calibrated.log_loss < identity.log_loss,
    );
    if choice == ProbabilityRebuildCalibrationChoice::Identity {
        Ok((choice, 0.0, 1.0))
    } else {
        let final_parameters = fit_temperature(oof, config)?;
        Ok((choice, final_parameters.0, final_parameters.1))
    }
}

fn fit_temperature(
    events: &[(i64, f64, bool)],
    config: &ProbabilityRebuildValidationConfig,
) -> anyhow::Result<(f64, f64)> {
    let design = events
        .iter()
        .map(|(_, logit, _)| vec![1.0, *logit])
        .collect::<Vec<_>>();
    let outcomes = events
        .iter()
        .map(|(_, _, actual)| f64::from(*actual))
        .collect::<Vec<_>>();
    let fit_config = crate::ten_minute_m2::M2TrainingConfig {
        max_iterations: config.training.max_iterations,
        convergence_tolerance: config.training.convergence_tolerance,
        ..crate::ten_minute_m2::M2TrainingConfig::default()
    };
    let coefficients = fit_logistic(
        &design,
        &outcomes,
        config.temperature_l2_penalty,
        &fit_config,
    )?;
    ensure!(
        coefficients.len() == 2 && coefficients[1] > 0.0,
        "probability rebuild temperature slope is not positive"
    );
    Ok((coefficients[0], coefficients[1]))
}

fn score_logits(
    events: &[(i64, f64, bool)],
    intercept: f64,
    slope: f64,
) -> anyhow::Result<M2ProbabilityMetrics> {
    let predictions = events
        .iter()
        .map(|(time, logit, actual)| (*time, sigmoid(intercept + slope * logit), *actual))
        .collect::<Vec<_>>();
    m2_probability_metrics(&predictions, 0.70)
}

pub(super) fn score_probability_rows(
    artifact: &RebuiltProbabilityArtifactV1,
    rows: &[M2DatasetRow],
) -> anyhow::Result<Vec<(i64, f64, bool)>> {
    rows.iter()
        .map(|row| {
            let prediction = predict_rebuilt_probability(artifact, row)?;
            Ok((
                row.observation_time_ms,
                prediction.up_probability,
                row.actual_up,
            ))
        })
        .collect()
}

fn modal_l2(folds: &[ProbabilityRebuildValidationFold]) -> anyhow::Result<f64> {
    let mut counts = BTreeMap::<u64, usize>::new();
    for fold in folds {
        *counts.entry(fold.selected_l2.to_bits()).or_default() += 1;
    }
    counts
        .into_iter()
        .max_by(|(left_bits, left_count), (right_bits, right_count)| {
            left_count
                .cmp(right_count)
                .then_with(|| f64::from_bits(*right_bits).total_cmp(&f64::from_bits(*left_bits)))
        })
        .map(|(bits, _)| f64::from_bits(bits))
        .context("probability rebuild has no validation folds")
}

fn refresh_model_version(artifact: &mut RebuiltProbabilityArtifactV1) -> anyhow::Result<()> {
    artifact.model_version.clear();
    let hash = sha256_hex(&serde_json::to_vec(artifact)?)
        .chars()
        .take(24)
        .collect::<String>();
    artifact.model_version = format!("m2-m3-rebuild-{:?}-{hash}", artifact.phase).to_lowercase();
    Ok(())
}

fn validate_config(
    rows: &[M2DatasetRow],
    phase: M2Phase,
    config: &ProbabilityRebuildValidationConfig,
) -> anyhow::Result<()> {
    let phase_events = rows.iter().filter(|row| row.phase == phase).count();
    ensure!(
        config.initial_training_events >= 40
            && config.fold_events > 0
            && config.embargo_events >= 6
            && (0.10..=0.33).contains(&config.holdout_fraction)
            && (0.50..0.90).contains(&config.calibration_fit_fraction)
            && config.temperature_l2_penalty.is_finite()
            && config.temperature_l2_penalty >= 0.0
            && phase_events
                > config.initial_training_events + config.fold_events + config.embargo_events * 2,
        "probability rebuild validation config or cohort is invalid"
    );
    Ok(())
}
