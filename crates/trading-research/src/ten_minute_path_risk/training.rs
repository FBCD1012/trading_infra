use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, ensure};
use chrono::{Timelike, Utc};
use serde::{Deserialize, Serialize};
use trading_core::probability_math::stable_sigmoid as sigmoid;

use crate::oos_kernel::sha256_hex;

use super::{
    FrozenPathRiskModel, LinearPathHead, PATH_RISK_MODEL_SCHEMA_VERSION,
    PathDistributionPrediction, PathQuantileModel, PathRiskDataset, PathRiskDatasetRow,
    PathRiskFirstSideModel, PathRiskModelState, PathRiskPhase, PathRiskPhaseModel,
    PathTouchCurveModel, PredictedPathQuantiles, pinball_loss, predict_path_distribution,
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
    train_path_risk_model_with_blockers(dataset, config, &[])
}

pub fn train_path_risk_model_with_blockers(
    dataset: &PathRiskDataset,
    config: &PathRiskTrainingConfig,
    mandatory_blockers: &[String],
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
    let mut all_blockers = mandatory_blockers.to_vec();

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

mod fit;

use fit::*;
pub(super) use fit::{
    PathRiskPurePathMetrics, evaluate_path_risk_phase_for_research,
    fit_path_risk_phase_for_research,
};
