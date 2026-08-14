use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, ensure};
use chrono::{Timelike, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{
    FrozenPathRiskModel, LinearPathHead, PathQuantileModel, PathRiskDataset, PathRiskDatasetRow,
    PathRiskFirstSideModel, PathRiskModelState, PathRiskPhase, PathRiskPhaseModel,
    PathTouchCurveModel, pinball_loss, predict_path_distribution,
};

pub const PATH_RISK_TRAINING_REPORT_SCHEMA_VERSION: &str =
    "ten-minute-path-risk-training-report.v1";

#[derive(Debug, Clone, PartialEq)]
pub struct PathRiskTrainingConfig {
    pub min_windows_per_phase: usize,
    pub embargo_windows: usize,
    pub l2_grid: Vec<f64>,
    pub optimization_iterations: usize,
    pub learning_rate: f64,
}

impl Default for PathRiskTrainingConfig {
    fn default() -> Self {
        Self {
            min_windows_per_phase: 240,
            embargo_windows: 1,
            l2_grid: vec![0.001, 0.01, 0.1, 0.3],
            optimization_iterations: 1_200,
            learning_rate: 0.08,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathRiskWindowSplit {
    pub training_windows: BTreeSet<String>,
    pub selection_windows: BTreeSet<String>,
    pub holdout_windows: BTreeSet<String>,
    pub embargoed_windows: BTreeSet<String>,
    pub training_through_ms: i64,
    pub selection_from_ms: i64,
    pub selection_through_ms: i64,
    pub holdout_from_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathRiskCoverage {
    pub sessions: Vec<String>,
    pub volatility_regimes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathRiskPhaseTrainingReport {
    pub phase: PathRiskPhase,
    pub training_windows: usize,
    pub selection_windows: usize,
    pub holdout_windows: usize,
    pub selected_l2: f64,
    pub material_move_bps: f64,
    pub holdout_pinball_loss: f64,
    pub baseline_pinball_loss: f64,
    pub p50_coverage: f64,
    pub p80_coverage: f64,
    pub p95_coverage: f64,
    pub first_side_brier: f64,
    pub first_side_log_loss: f64,
    pub baseline_first_side_log_loss: f64,
    pub coverage: PathRiskCoverage,
    pub blockers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathRiskTrainingReport {
    pub schema_version: String,
    pub artifact_id: String,
    pub source_identity_sha256: String,
    pub training_cutoff_ms: i64,
    pub phase_reports: Vec<PathRiskPhaseTrainingReport>,
    pub state: PathRiskModelState,
    pub blockers: Vec<String>,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathRiskTrainingOutput {
    pub artifact_id: String,
    pub model: FrozenPathRiskModel,
    pub report: PathRiskTrainingReport,
}

#[derive(Clone)]
struct PhaseFit {
    model: PathRiskPhaseModel,
    first_side_rates: [f64; 3],
}

pub fn chronological_window_split(
    rows: &[PathRiskDatasetRow],
    training_windows: usize,
    selection_windows: usize,
    embargo_windows: usize,
) -> anyhow::Result<PathRiskWindowSplit> {
    let windows = sorted_windows(rows)?;
    let needed = training_windows + selection_windows + embargo_windows * 2 + 1;
    ensure!(
        windows.len() >= needed,
        "PathRisk chronological split requires at least {needed} windows"
    );
    let first_embargo_start = training_windows;
    let selection_start = first_embargo_start + embargo_windows;
    let second_embargo_start = selection_start + selection_windows;
    let holdout_start = second_embargo_start + embargo_windows;
    let training = &windows[..training_windows];
    let first_embargo = &windows[first_embargo_start..selection_start];
    let selection = &windows[selection_start..second_embargo_start];
    let second_embargo = &windows[second_embargo_start..holdout_start];
    let holdout = &windows[holdout_start..];
    let training_through_ms = training
        .iter()
        .map(|(_, target)| *target)
        .max()
        .context("PathRisk training split is empty")?;
    let selection_from_ms = rows_for_window_slice(rows, selection)
        .iter()
        .map(|row| row.observation_time_ms)
        .min()
        .context("PathRisk selection split is empty")?;
    let selection_through_ms = selection
        .iter()
        .map(|(_, target)| *target)
        .max()
        .context("PathRisk selection split is empty")?;
    let holdout_from_ms = rows_for_window_slice(rows, holdout)
        .iter()
        .map(|row| row.observation_time_ms)
        .min()
        .context("PathRisk holdout split is empty")?;
    ensure!(
        training_through_ms < selection_from_ms && selection_through_ms < holdout_from_ms,
        "PathRisk chronological split leaks settled labels"
    );
    Ok(PathRiskWindowSplit {
        training_windows: ids(training),
        selection_windows: ids(selection),
        holdout_windows: ids(holdout),
        embargoed_windows: first_embargo
            .iter()
            .chain(second_embargo)
            .map(|(id, _)| id.clone())
            .collect(),
        training_through_ms,
        selection_from_ms,
        selection_through_ms,
        holdout_from_ms,
    })
}

pub fn train_path_risk_model(
    dataset: &PathRiskDataset,
    config: &PathRiskTrainingConfig,
) -> anyhow::Result<PathRiskTrainingOutput> {
    validate_training_inputs(dataset, config)?;
    let unique_windows = sorted_windows(&dataset.rows)?;
    ensure!(
        unique_windows.len() >= config.min_windows_per_phase + config.embargo_windows * 2 + 3,
        "PathRisk requires at least {} independent windows",
        config.min_windows_per_phase + config.embargo_windows * 2 + 3
    );
    let training_count = (unique_windows.len() * 3 / 5).max(config.min_windows_per_phase);
    let selection_count = (unique_windows.len() / 5).max(1);
    let split = chronological_window_split(
        &dataset.rows,
        training_count,
        selection_count,
        config.embargo_windows,
    )?;
    let source_identity = source_identity(dataset)?;
    let cutoff = dataset
        .manifest
        .dataset_cutoff_ms
        .context("PathRisk dataset cutoff is missing")?;
    let mut phase_models = Vec::new();
    let mut phase_reports = Vec::new();
    let mut all_blockers = Vec::new();

    for phase in PathRiskPhase::ALL {
        let training = phase_rows(&dataset.rows, phase, &split.training_windows);
        let selection = phase_rows(&dataset.rows, phase, &split.selection_windows);
        let holdout = phase_rows(&dataset.rows, phase, &split.holdout_windows);
        ensure!(
            training.len() >= config.min_windows_per_phase,
            "PathRisk {phase:?} requires at least {} training windows",
            config.min_windows_per_phase
        );
        let mut best = None::<(f64, PhaseFit, f64)>;
        for l2 in &config.l2_grid {
            let fit = fit_phase_model(&training, phase, *l2, config)?;
            let selection_loss = phase_pinball_loss(&fit.model, &selection)?;
            if best
                .as_ref()
                .is_none_or(|(_, _, current_loss)| selection_loss < *current_loss)
            {
                best = Some((*l2, fit, selection_loss));
            }
        }
        let (selected_l2, _, _) = best.context("PathRisk model selection produced no fit")?;
        let mut evaluation_training = training.clone();
        evaluation_training.extend(selection.iter().copied());
        evaluation_training.sort_by_key(|row| row.target_settlement_ms);
        let fit = fit_phase_model(&evaluation_training, phase, selected_l2, config)?;
        let metrics = evaluate_phase(
            &fit.model,
            &evaluation_training,
            &holdout,
            fit.first_side_rates,
        )?;
        let coverage = coverage(&holdout);
        let mut blockers = Vec::new();
        if metrics.holdout_pinball_loss >= metrics.baseline_pinball_loss {
            blockers.push("pinball_does_not_beat_phase_baseline".to_string());
        }
        if metrics.first_side_log_loss >= metrics.baseline_first_side_log_loss {
            blockers.push("first_side_does_not_beat_phase_baseline".to_string());
        }
        if coverage.sessions.len() < 3 {
            blockers.push("insufficient_session_coverage".to_string());
        }
        if coverage.volatility_regimes.len() < 2 {
            blockers.push("insufficient_volatility_coverage".to_string());
        }
        all_blockers.extend(
            blockers
                .iter()
                .map(|blocker| format!("{phase:?}:{blocker}")),
        );
        phase_reports.push(PathRiskPhaseTrainingReport {
            phase,
            training_windows: training.len(),
            selection_windows: selection.len(),
            holdout_windows: holdout.len(),
            selected_l2,
            material_move_bps: fit.model.material_move_bps,
            holdout_pinball_loss: metrics.holdout_pinball_loss,
            baseline_pinball_loss: metrics.baseline_pinball_loss,
            p50_coverage: metrics.p50_coverage,
            p80_coverage: metrics.p80_coverage,
            p95_coverage: metrics.p95_coverage,
            first_side_brier: metrics.first_side_brier,
            first_side_log_loss: metrics.first_side_log_loss,
            baseline_first_side_log_loss: metrics.baseline_first_side_log_loss,
            coverage,
            blockers,
        });
        phase_models.push(fit.model);
    }
    let state = if all_blockers.is_empty() {
        PathRiskModelState::CollectingOos
    } else {
        PathRiskModelState::ResearchRejected
    };
    let mut model = FrozenPathRiskModel {
        schema_version: super::PATH_RISK_MODEL_SCHEMA_VERSION.to_string(),
        model_version: String::new(),
        training_cutoff_ms: cutoff,
        source_identity_sha256: source_identity.clone(),
        phase_models,
        state,
        blockers: all_blockers.clone(),
        actionable: false,
    };
    let model_digest = hash_serialized(&model)?;
    model.model_version = format!("path-risk-v1-{}", &model_digest[..24]);
    let artifact_id = format!("sha256:{}", hash_serialized(&model)?);
    let report = PathRiskTrainingReport {
        schema_version: PATH_RISK_TRAINING_REPORT_SCHEMA_VERSION.to_string(),
        artifact_id: artifact_id.clone(),
        source_identity_sha256: source_identity,
        training_cutoff_ms: cutoff,
        phase_reports,
        state,
        blockers: all_blockers,
        actionable: false,
    };
    Ok(PathRiskTrainingOutput {
        artifact_id,
        model,
        report,
    })
}

struct PhaseMetrics {
    holdout_pinball_loss: f64,
    baseline_pinball_loss: f64,
    p50_coverage: f64,
    p80_coverage: f64,
    p95_coverage: f64,
    first_side_brier: f64,
    first_side_log_loss: f64,
    baseline_first_side_log_loss: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct PathRiskPurePathMetrics {
    pub holdout_pinball_loss: f64,
    pub baseline_pinball_loss: f64,
    pub p50_coverage: f64,
    pub p80_coverage: f64,
    pub p95_coverage: f64,
}

pub(super) fn fit_path_risk_phase_for_research(
    rows: &[&PathRiskDatasetRow],
    phase: PathRiskPhase,
    l2: f64,
    config: &PathRiskTrainingConfig,
) -> anyhow::Result<PathRiskPhaseModel> {
    Ok(fit_phase_model(rows, phase, l2, config)?.model)
}

pub(super) fn evaluate_path_risk_phase_for_research(
    model: &PathRiskPhaseModel,
    training: &[&PathRiskDatasetRow],
    holdout: &[&PathRiskDatasetRow],
) -> anyhow::Result<PathRiskPurePathMetrics> {
    let holdout_pinball_loss = phase_pinball_loss(model, holdout)?;
    let baseline_model = baseline_phase_model(training, model)?;
    let baseline_pinball_loss = phase_pinball_loss(&baseline_model, holdout)?;
    let frozen = temporary_model(model.clone());
    let predictions = holdout
        .iter()
        .map(|row| predict_path_distribution(&frozen, model.phase, &row.feature_values))
        .collect::<anyhow::Result<Vec<_>>>()?;
    Ok(PathRiskPurePathMetrics {
        holdout_pinball_loss,
        baseline_pinball_loss,
        p50_coverage: joint_coverage(holdout, &predictions, 0.50),
        p80_coverage: joint_coverage(holdout, &predictions, 0.80),
        p95_coverage: joint_coverage(holdout, &predictions, 0.95),
    })
}

fn fit_phase_model(
    rows: &[&PathRiskDatasetRow],
    phase: PathRiskPhase,
    l2: f64,
    config: &PathRiskTrainingConfig,
) -> anyhow::Result<PhaseFit> {
    ensure!(!rows.is_empty(), "PathRisk phase training rows are empty");
    let feature_names = rows[0].feature_names.clone();
    ensure!(
        rows.iter().all(|row| row.feature_names == feature_names
            && row.feature_values.len() == feature_names.len()),
        "PathRisk phase rows have incompatible features"
    );
    let (means, scales) = normalization(rows, feature_names.len());
    let features = rows
        .iter()
        .map(|row| expand(&row.feature_values, &means, &scales))
        .collect::<anyhow::Result<Vec<_>>>()?;
    let upper = rows.iter().map(|row| row.max_up_bps).collect::<Vec<_>>();
    let lower = rows.iter().map(|row| row.max_down_bps).collect::<Vec<_>>();
    let upper_time = rows
        .iter()
        .map(|row| row.max_up_offset_ms as f64)
        .collect::<Vec<_>>();
    let lower_time = rows
        .iter()
        .map(|row| row.max_down_offset_ms as f64)
        .collect::<Vec<_>>();
    let maximum_excursion = rows
        .iter()
        .map(|row| row.max_up_bps.max(row.max_down_bps))
        .collect::<Vec<_>>();
    let material_move_bps = empirical_quantile(&maximum_excursion, 0.25).max(0.1);
    let first_labels = rows
        .iter()
        .map(|row| first_side_label(row, material_move_bps))
        .collect::<Vec<_>>();
    let first_side_rates = class_rates(&first_labels);
    let upper_barriers = distinct_barriers(&upper);
    let lower_barriers = distinct_barriers(&lower);
    Ok(PhaseFit {
        model: PathRiskPhaseModel {
            phase,
            horizon_ms: 600_000 - phase.elapsed_ms(),
            feature_names,
            feature_means: means,
            feature_scales: scales,
            material_move_bps,
            upper_excursion: fit_quantiles(&features, &upper, l2, config),
            lower_excursion: fit_quantiles(&features, &lower, l2, config),
            upper_time: fit_quantiles(&features, &upper_time, l2, config),
            lower_time: fit_quantiles(&features, &lower_time, l2, config),
            upper_touch: fit_touch_curve(&features, &upper, &upper_barriers, l2, config),
            lower_touch: fit_touch_curve(&features, &lower, &lower_barriers, l2, config),
            first_side: fit_first_side(&features, &first_labels, l2, config),
            actionable: false,
        },
        first_side_rates,
    })
}

fn fit_quantiles(
    features: &[Vec<f64>],
    targets: &[f64],
    l2: f64,
    config: &PathRiskTrainingConfig,
) -> PathQuantileModel {
    PathQuantileModel {
        p50: fit_quantile_head(features, targets, 0.50, l2, config),
        p80: fit_quantile_head(features, targets, 0.80, l2, config),
        p95: fit_quantile_head(features, targets, 0.95, l2, config),
    }
}

fn fit_quantile_head(
    features: &[Vec<f64>],
    targets: &[f64],
    quantile: f64,
    l2: f64,
    config: &PathRiskTrainingConfig,
) -> LinearPathHead {
    let mut head = LinearPathHead {
        intercept: empirical_quantile(targets, quantile),
        coefficients: vec![0.0; features[0].len()],
    };
    for iteration in 0..config.optimization_iterations {
        let mut intercept_gradient = 0.0;
        let mut gradients = vec![0.0; head.coefficients.len()];
        for (row, target) in features.iter().zip(targets) {
            let prediction = linear_value(&head, row);
            let derivative = if *target >= prediction {
                -quantile
            } else {
                1.0 - quantile
            };
            intercept_gradient += derivative;
            for (gradient, feature) in gradients.iter_mut().zip(row) {
                *gradient += derivative * feature;
            }
        }
        let count = features.len() as f64;
        let rate = config.learning_rate / ((iteration + 1) as f64).sqrt();
        head.intercept -= rate * intercept_gradient / count;
        for (coefficient, gradient) in head.coefficients.iter_mut().zip(gradients) {
            *coefficient -= rate * (gradient / count + l2 * *coefficient);
        }
    }
    head
}

fn fit_touch_curve(
    features: &[Vec<f64>],
    targets: &[f64],
    barriers: &[f64],
    l2: f64,
    config: &PathRiskTrainingConfig,
) -> PathTouchCurveModel {
    PathTouchCurveModel {
        barriers_bps: barriers.to_vec(),
        logit_heads: barriers
            .iter()
            .map(|barrier| {
                let labels = targets
                    .iter()
                    .map(|target| if target >= barrier { 1.0 } else { 0.0 })
                    .collect::<Vec<_>>();
                fit_logistic_head(features, &labels, l2, config)
            })
            .collect(),
    }
}

fn fit_logistic_head(
    features: &[Vec<f64>],
    labels: &[f64],
    l2: f64,
    config: &PathRiskTrainingConfig,
) -> LinearPathHead {
    let mean = (labels.iter().sum::<f64>() / labels.len() as f64).clamp(1e-4, 1.0 - 1e-4);
    let mut head = LinearPathHead {
        intercept: (mean / (1.0 - mean)).ln(),
        coefficients: vec![0.0; features[0].len()],
    };
    for iteration in 0..config.optimization_iterations {
        let mut intercept_gradient = 0.0;
        let mut gradients = vec![0.0; head.coefficients.len()];
        for (row, label) in features.iter().zip(labels) {
            let error = sigmoid(linear_value(&head, row)) - label;
            intercept_gradient += error;
            for (gradient, feature) in gradients.iter_mut().zip(row) {
                *gradient += error * feature;
            }
        }
        let count = features.len() as f64;
        let rate = config.learning_rate / ((iteration + 1) as f64).sqrt();
        head.intercept -= rate * intercept_gradient / count;
        for (coefficient, gradient) in head.coefficients.iter_mut().zip(gradients) {
            *coefficient -= rate * (gradient / count + l2 * *coefficient);
        }
    }
    head
}

fn fit_first_side(
    features: &[Vec<f64>],
    labels: &[usize],
    l2: f64,
    config: &PathRiskTrainingConfig,
) -> PathRiskFirstSideModel {
    let rates = class_rates(labels);
    let mut heads = rates.map(|rate| LinearPathHead {
        intercept: rate.max(1e-4).ln(),
        coefficients: vec![0.0; features[0].len()],
    });
    for iteration in 0..config.optimization_iterations {
        let mut intercept_gradients = [0.0; 3];
        let mut gradients = vec![vec![0.0; features[0].len()]; 3];
        for (row, label) in features.iter().zip(labels) {
            let probabilities = softmax(heads.each_ref().map(|head| linear_value(head, row)));
            for class in 0..3 {
                let error = probabilities[class] - if *label == class { 1.0 } else { 0.0 };
                intercept_gradients[class] += error;
                for (gradient, feature) in gradients[class].iter_mut().zip(row) {
                    *gradient += error * feature;
                }
            }
        }
        let count = features.len() as f64;
        let rate = config.learning_rate / ((iteration + 1) as f64).sqrt();
        for class in 0..3 {
            heads[class].intercept -= rate * intercept_gradients[class] / count;
            for (coefficient, gradient) in
                heads[class].coefficients.iter_mut().zip(&gradients[class])
            {
                *coefficient -= rate * (*gradient / count + l2 * *coefficient);
            }
        }
    }
    PathRiskFirstSideModel {
        upper: heads[0].clone(),
        lower: heads[1].clone(),
        neither: heads[2].clone(),
    }
}

fn phase_pinball_loss(
    phase_model: &PathRiskPhaseModel,
    rows: &[&PathRiskDatasetRow],
) -> anyhow::Result<f64> {
    ensure!(!rows.is_empty(), "PathRisk phase evaluation rows are empty");
    let frozen = temporary_model(phase_model.clone());
    let mut losses = Vec::new();
    for quantile in [0.50, 0.80, 0.95] {
        let actual_upper = rows.iter().map(|row| row.max_up_bps).collect::<Vec<_>>();
        let actual_lower = rows.iter().map(|row| row.max_down_bps).collect::<Vec<_>>();
        let predictions = rows
            .iter()
            .map(|row| predict_path_distribution(&frozen, phase_model.phase, &row.feature_values))
            .collect::<anyhow::Result<Vec<_>>>()?;
        let predicted_upper = predictions
            .iter()
            .map(|prediction| quantile_value(&prediction.upper_excursion, quantile))
            .collect::<Vec<_>>();
        let predicted_lower = predictions
            .iter()
            .map(|prediction| quantile_value(&prediction.lower_excursion, quantile))
            .collect::<Vec<_>>();
        losses.push(pinball_loss(&actual_upper, &predicted_upper, quantile)?);
        losses.push(pinball_loss(&actual_lower, &predicted_lower, quantile)?);
    }
    Ok(losses.iter().sum::<f64>() / losses.len() as f64)
}

fn evaluate_phase(
    model: &PathRiskPhaseModel,
    training: &[&PathRiskDatasetRow],
    holdout: &[&PathRiskDatasetRow],
    baseline_rates: [f64; 3],
) -> anyhow::Result<PhaseMetrics> {
    let holdout_pinball_loss = phase_pinball_loss(model, holdout)?;
    let baseline_model = baseline_phase_model(training, model)?;
    let baseline_pinball_loss = phase_pinball_loss(&baseline_model, holdout)?;
    let frozen = temporary_model(model.clone());
    let predictions = holdout
        .iter()
        .map(|row| predict_path_distribution(&frozen, model.phase, &row.feature_values))
        .collect::<anyhow::Result<Vec<_>>>()?;
    let p50_coverage = joint_coverage(holdout, &predictions, 0.50);
    let p80_coverage = joint_coverage(holdout, &predictions, 0.80);
    let p95_coverage = joint_coverage(holdout, &predictions, 0.95);
    let labels = holdout
        .iter()
        .map(|row| first_side_label(row, model.material_move_bps))
        .collect::<Vec<_>>();
    let mut brier = 0.0;
    let mut log_loss = 0.0;
    let mut baseline_log_loss = 0.0;
    for (label, prediction) in labels.iter().zip(&predictions) {
        let probabilities = [
            prediction.first_upper_probability,
            prediction.first_lower_probability,
            prediction.neither_probability,
        ];
        brier += probabilities
            .iter()
            .enumerate()
            .map(|(class, probability)| {
                let actual = if class == *label { 1.0 } else { 0.0 };
                (probability - actual).powi(2)
            })
            .sum::<f64>()
            / 3.0;
        log_loss -= probabilities[*label].clamp(1e-12, 1.0).ln();
        baseline_log_loss -= baseline_rates[*label].clamp(1e-12, 1.0).ln();
    }
    let count = holdout.len() as f64;
    Ok(PhaseMetrics {
        holdout_pinball_loss,
        baseline_pinball_loss,
        p50_coverage,
        p80_coverage,
        p95_coverage,
        first_side_brier: brier / count,
        first_side_log_loss: log_loss / count,
        baseline_first_side_log_loss: baseline_log_loss / count,
    })
}

fn baseline_phase_model(
    rows: &[&PathRiskDatasetRow],
    reference: &PathRiskPhaseModel,
) -> anyhow::Result<PathRiskPhaseModel> {
    let features = vec![vec![0.0; reference.feature_names.len() * 2]; rows.len()];
    let upper = rows.iter().map(|row| row.max_up_bps).collect::<Vec<_>>();
    let lower = rows.iter().map(|row| row.max_down_bps).collect::<Vec<_>>();
    let upper_time = rows
        .iter()
        .map(|row| row.max_up_offset_ms as f64)
        .collect::<Vec<_>>();
    let lower_time = rows
        .iter()
        .map(|row| row.max_down_offset_ms as f64)
        .collect::<Vec<_>>();
    let constant_config = PathRiskTrainingConfig {
        optimization_iterations: 0,
        ..PathRiskTrainingConfig::default()
    };
    Ok(PathRiskPhaseModel {
        phase: reference.phase,
        horizon_ms: reference.horizon_ms,
        feature_names: reference.feature_names.clone(),
        feature_means: reference.feature_means.clone(),
        feature_scales: reference.feature_scales.clone(),
        material_move_bps: reference.material_move_bps,
        upper_excursion: fit_quantiles(&features, &upper, 0.0, &constant_config),
        lower_excursion: fit_quantiles(&features, &lower, 0.0, &constant_config),
        upper_time: fit_quantiles(&features, &upper_time, 0.0, &constant_config),
        lower_time: fit_quantiles(&features, &lower_time, 0.0, &constant_config),
        upper_touch: reference.upper_touch.clone(),
        lower_touch: reference.lower_touch.clone(),
        first_side: reference.first_side.clone(),
        actionable: false,
    })
}

fn joint_coverage(
    rows: &[&PathRiskDatasetRow],
    predictions: &[super::PathDistributionPrediction],
    quantile: f64,
) -> f64 {
    let hits = rows
        .iter()
        .zip(predictions)
        .map(|(row, prediction)| {
            usize::from(row.max_up_bps <= quantile_value(&prediction.upper_excursion, quantile))
                + usize::from(
                    row.max_down_bps <= quantile_value(&prediction.lower_excursion, quantile),
                )
        })
        .sum::<usize>();
    hits as f64 / (rows.len() * 2) as f64
}

fn quantile_value(quantiles: &super::PredictedPathQuantiles, quantile: f64) -> f64 {
    if quantile < 0.65 {
        quantiles.p50
    } else if quantile < 0.90 {
        quantiles.p80
    } else {
        quantiles.p95
    }
}

fn temporary_model(phase_model: PathRiskPhaseModel) -> FrozenPathRiskModel {
    FrozenPathRiskModel {
        schema_version: super::PATH_RISK_MODEL_SCHEMA_VERSION.to_string(),
        model_version: "path-risk-training-evaluation".to_string(),
        training_cutoff_ms: 1,
        source_identity_sha256: "sha256:training-evaluation".to_string(),
        phase_models: vec![phase_model],
        state: PathRiskModelState::ResearchRejected,
        blockers: Vec::new(),
        actionable: false,
    }
}

fn normalization(rows: &[&PathRiskDatasetRow], feature_count: usize) -> (Vec<f64>, Vec<f64>) {
    let mut means = vec![0.0; feature_count];
    let mut counts = vec![0_usize; feature_count];
    for row in rows {
        for (index, value) in row.feature_values.iter().enumerate() {
            if let Some(value) = value {
                means[index] += value;
                counts[index] += 1;
            }
        }
    }
    for (mean, count) in means.iter_mut().zip(&counts) {
        if *count > 0 {
            *mean /= *count as f64;
        }
    }
    let mut variances = vec![0.0; feature_count];
    for row in rows {
        for (index, value) in row.feature_values.iter().enumerate() {
            if let Some(value) = value {
                variances[index] += (value - means[index]).powi(2);
            }
        }
    }
    let scales = variances
        .into_iter()
        .zip(counts)
        .map(|(variance, count)| {
            if count > 1 {
                (variance / count as f64).sqrt().max(1e-9)
            } else {
                1.0
            }
        })
        .collect();
    (means, scales)
}

fn expand(values: &[Option<f64>], means: &[f64], scales: &[f64]) -> anyhow::Result<Vec<f64>> {
    ensure!(
        values.len() == means.len() && values.len() == scales.len(),
        "PathRisk training feature count mismatch"
    );
    let mut expanded = Vec::with_capacity(values.len() * 2);
    for ((value, mean), scale) in values.iter().zip(means).zip(scales) {
        let missing = value.is_none();
        expanded.push((value.unwrap_or(*mean) - mean) / scale);
        expanded.push(if missing { 1.0 } else { 0.0 });
    }
    Ok(expanded)
}

fn first_side_label(row: &PathRiskDatasetRow, material_move_bps: f64) -> usize {
    for point in &row.path_points {
        if point.return_bps >= material_move_bps {
            return 0;
        }
        if point.return_bps <= -material_move_bps {
            return 1;
        }
    }
    2
}

fn class_rates(labels: &[usize]) -> [f64; 3] {
    let mut counts = [0.0; 3];
    for label in labels {
        counts[*label] += 1.0;
    }
    counts.map(|count| (count / labels.len() as f64).max(1e-4))
}

fn distinct_barriers(targets: &[f64]) -> Vec<f64> {
    let mut barriers =
        [0.50, 0.80, 0.95].map(|quantile| empirical_quantile(targets, quantile).max(0.01));
    for index in 1..barriers.len() {
        if barriers[index] <= barriers[index - 1] {
            barriers[index] = barriers[index - 1] + 0.01;
        }
    }
    barriers.to_vec()
}

fn empirical_quantile(values: &[f64], quantile: f64) -> f64 {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    if sorted.len() == 1 {
        return sorted[0];
    }
    let position = (sorted.len() - 1) as f64 * quantile;
    let lower = position.floor() as usize;
    let upper = position.ceil() as usize;
    if lower == upper {
        sorted[lower]
    } else {
        sorted[lower] * (upper as f64 - position) + sorted[upper] * (position - lower as f64)
    }
}

fn coverage(rows: &[&PathRiskDatasetRow]) -> PathRiskCoverage {
    let sessions = rows
        .iter()
        .map(|row| {
            let hour = chrono::DateTime::<Utc>::from_timestamp_millis(row.observation_time_ms)
                .map(|time| time.hour())
                .unwrap_or(0);
            match hour {
                0..=7 => "asia",
                8..=15 => "europe",
                _ => "us",
            }
            .to_string()
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let volatility_regimes = rows
        .iter()
        .map(|row| {
            let value = row
                .feature_values
                .get(2)
                .and_then(|value| *value)
                .unwrap_or(0.0);
            if value.abs() < 2.0 { "low" } else { "high" }.to_string()
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    PathRiskCoverage {
        sessions,
        volatility_regimes,
    }
}

fn sorted_windows(rows: &[PathRiskDatasetRow]) -> anyhow::Result<Vec<(String, i64)>> {
    let mut by_id = BTreeMap::<String, i64>::new();
    for row in rows {
        ensure!(
            !row.actionable,
            "PathRisk dataset row must be non-actionable"
        );
        match by_id.entry(row.window_id.clone()) {
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(row.target_settlement_ms);
            }
            std::collections::btree_map::Entry::Occupied(entry) => {
                ensure!(
                    *entry.get() == row.target_settlement_ms,
                    "PathRisk window has inconsistent settlement times"
                );
            }
        }
    }
    let mut windows = by_id.into_iter().collect::<Vec<_>>();
    windows.sort_by(|left, right| left.1.cmp(&right.1).then_with(|| left.0.cmp(&right.0)));
    Ok(windows)
}

fn rows_for_window_slice<'a>(
    rows: &'a [PathRiskDatasetRow],
    windows: &[(String, i64)],
) -> Vec<&'a PathRiskDatasetRow> {
    let ids = ids(windows);
    rows.iter()
        .filter(|row| ids.contains(&row.window_id))
        .collect()
}

fn phase_rows<'a>(
    rows: &'a [PathRiskDatasetRow],
    phase: PathRiskPhase,
    windows: &BTreeSet<String>,
) -> Vec<&'a PathRiskDatasetRow> {
    rows.iter()
        .filter(|row| row.phase == phase && windows.contains(&row.window_id))
        .collect()
}

fn ids(windows: &[(String, i64)]) -> BTreeSet<String> {
    windows.iter().map(|(id, _)| id.clone()).collect()
}

fn validate_training_inputs(
    dataset: &PathRiskDataset,
    config: &PathRiskTrainingConfig,
) -> anyhow::Result<()> {
    ensure!(
        !dataset.manifest.actionable,
        "PathRisk dataset must be non-actionable"
    );
    ensure!(!dataset.rows.is_empty(), "PathRisk dataset is empty");
    ensure!(
        config.min_windows_per_phase > 0,
        "PathRisk minimum is invalid"
    );
    ensure!(!config.l2_grid.is_empty(), "PathRisk L2 grid is empty");
    ensure!(
        config
            .l2_grid
            .iter()
            .all(|value| value.is_finite() && *value >= 0.0)
            && config.learning_rate.is_finite()
            && config.learning_rate > 0.0,
        "PathRisk optimizer configuration is invalid"
    );
    for phase in PathRiskPhase::ALL {
        let windows = dataset
            .rows
            .iter()
            .filter(|row| row.phase == phase)
            .map(|row| row.window_id.as_str())
            .collect::<BTreeSet<_>>();
        ensure!(
            windows.len() >= config.min_windows_per_phase,
            "PathRisk {phase:?} has insufficient windows"
        );
    }
    Ok(())
}

fn source_identity(dataset: &PathRiskDataset) -> anyhow::Result<String> {
    Ok(format!("sha256:{}", hash_serialized(&dataset.manifest)?))
}

fn hash_serialized<T: Serialize>(value: &T) -> anyhow::Result<String> {
    let bytes = serde_json::to_vec(value)?;
    let digest = Sha256::digest(bytes);
    Ok(digest.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn linear_value(head: &LinearPathHead, features: &[f64]) -> f64 {
    head.coefficients
        .iter()
        .zip(features)
        .fold(head.intercept, |total, (coefficient, feature)| {
            total + coefficient * feature
        })
}

fn sigmoid(value: f64) -> f64 {
    if value >= 0.0 {
        1.0 / (1.0 + (-value).exp())
    } else {
        let exp = value.exp();
        exp / (1.0 + exp)
    }
}

fn softmax(logits: [f64; 3]) -> [f64; 3] {
    let maximum = logits.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let weights = logits.map(|value| (value - maximum).exp());
    let total = weights.iter().sum::<f64>();
    weights.map(|value| value / total)
}
