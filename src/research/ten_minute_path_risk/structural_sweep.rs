use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};
use trading_infra::storage::atomic_json;

use super::{
    FrozenPathRiskModel, PATH_RISK_FEATURE_NAMES, PATH_RISK_MODEL_SCHEMA_VERSION,
    PathDistributionPrediction, PathRiskDataset, PathRiskDatasetRow, PathRiskModelState,
    PathRiskPhase, PathRiskPhaseModel, PathRiskTrainingConfig, predict_path_distribution,
    training::{evaluate_path_risk_phase_for_research, fit_path_risk_phase_for_research},
};
use crate::research::oos_kernel::sha256_prefixed;

const STABLE_FEATURE_NAMES: [&str; 8] = [
    "price_change_10s_bps",
    "price_change_30s_bps",
    "price_change_60s_bps",
    "price_change_180s_bps",
    "cvd_delta_10s",
    "cvd_delta_60s",
    "flow_decay_score",
    "vp_10m_delta",
];

const SHAPE_DERIVED_FEATURE_NAMES: [&str; 11] = [
    "abs_price_change_10s_bps",
    "abs_price_change_30s_bps",
    "abs_price_change_60s_bps",
    "abs_price_change_180s_bps",
    "momentum_acceleration_10s_60s_bps",
    "momentum_acceleration_30s_180s_bps",
    "cvd_acceleration_10s_60s",
    "price_cvd_alignment_10s",
    "price_cvd_alignment_60s",
    "price_vp_alignment_180s",
    "flow_decay_momentum_60s",
];

pub const PATH_RISK_STRUCTURAL_SWEEP_SCHEMA_VERSION: &str =
    "ten-minute-path-risk-structural-sweep.v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PathRiskVariantKind {
    Stable,
    Shape,
    Pooled,
}

impl PathRiskVariantKind {
    pub const ALL: [Self; 3] = [Self::Stable, Self::Shape, Self::Pooled];

    pub fn transformed_feature_names(self) -> Vec<String> {
        let mut names = STABLE_FEATURE_NAMES
            .iter()
            .map(|name| (*name).to_string())
            .collect::<Vec<_>>();
        match self {
            Self::Stable => {}
            Self::Shape => names.extend(
                SHAPE_DERIVED_FEATURE_NAMES
                    .iter()
                    .map(|name| (*name).to_string()),
            ),
            Self::Pooled => {
                names.push("phase_seconds180".to_string());
                names.extend(
                    STABLE_FEATURE_NAMES
                        .iter()
                        .map(|name| format!("phase_seconds180_x_{name}")),
                );
            }
        }
        names
    }

    fn artifact_slug(self) -> &'static str {
        match self {
            Self::Stable => "path_stable",
            Self::Shape => "path_shape",
            Self::Pooled => "path_pooled",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PathRiskFeatureRecipe {
    pub kind: PathRiskVariantKind,
    pub source_feature_names: Vec<String>,
    pub transformed_feature_names: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PathRiskStructuralFold {
    pub fold_index: usize,
    pub training_windows: BTreeSet<String>,
    pub embargoed_windows: BTreeSet<String>,
    pub validation_windows: BTreeSet<String>,
    pub training_through_ms: i64,
    pub validation_from_ms: i64,
    pub validation_through_ms: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PathRiskStructuralTrainingConfig {
    pub min_training_windows: usize,
    pub requested_folds: usize,
    pub embargo_windows: usize,
    pub l2: f64,
    pub optimization_iterations: usize,
    pub learning_rate: f64,
    pub min_aggregate_improvement: f64,
    pub max_coverage_error: f64,
}

impl Default for PathRiskStructuralTrainingConfig {
    fn default() -> Self {
        Self {
            min_training_windows: 220,
            requested_folds: 3,
            embargo_windows: 1,
            l2: 0.1,
            optimization_iterations: 1_200,
            learning_rate: 0.08,
            min_aggregate_improvement: 0.01,
            max_coverage_error: 0.08,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathRiskStructuralPhaseReport {
    pub phase: PathRiskPhase,
    pub training_rows: usize,
    pub holdout_rows: usize,
    pub holdout_pinball_loss: f64,
    pub baseline_pinball_loss: f64,
    pub improvement_ratio: f64,
    pub p50_coverage: f64,
    pub p80_coverage: f64,
    pub p95_coverage: f64,
    pub coverage_error: f64,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathRiskStructuralFoldReport {
    pub fold: PathRiskStructuralFold,
    pub phase_reports: Vec<PathRiskStructuralPhaseReport>,
    pub aggregate_pinball_loss: f64,
    pub aggregate_baseline_pinball_loss: f64,
    pub aggregate_improvement_ratio: f64,
    pub improves_over_baseline: bool,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathRiskStructuralCandidateOutput {
    pub candidate_id: String,
    pub kind: PathRiskVariantKind,
    pub recipe: PathRiskFeatureRecipe,
    pub l2: f64,
    pub source_identity_sha256: String,
    pub training_cutoff_ms: i64,
    pub model: FrozenPathRiskModel,
    pub fold_reports: Vec<PathRiskStructuralFoldReport>,
    pub blockers: Vec<String>,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathRiskStructuralSweepOutput {
    pub schema_version: String,
    pub sweep_id: String,
    pub source_identity_sha256: String,
    pub dataset_cutoff_ms: i64,
    pub l2: f64,
    pub min_training_windows: usize,
    pub requested_folds: usize,
    pub min_aggregate_improvement: f64,
    pub max_coverage_error: f64,
    pub candidates: Vec<PathRiskStructuralCandidateOutput>,
    pub actionable: bool,
}

impl PathRiskFeatureRecipe {
    pub fn for_kind(kind: PathRiskVariantKind) -> Self {
        Self {
            kind,
            source_feature_names: PATH_RISK_FEATURE_NAMES
                .iter()
                .map(|name| (*name).to_string())
                .collect(),
            transformed_feature_names: kind.transformed_feature_names(),
        }
    }
}

pub fn plan_path_risk_structural_folds(
    rows: &[PathRiskDatasetRow],
    min_training_windows: usize,
    requested_folds: usize,
    embargo_windows: usize,
) -> anyhow::Result<Vec<PathRiskStructuralFold>> {
    ensure!(
        min_training_windows > 0,
        "PathRisk structural minimum training windows must be positive"
    );
    ensure!(
        requested_folds >= 2,
        "PathRisk structural validation requires at least two folds"
    );
    let mut windows = BTreeMap::<String, (i64, BTreeSet<PathRiskPhase>)>::new();
    for row in rows {
        let entry = windows
            .entry(row.window_id.clone())
            .or_insert_with(|| (row.target_settlement_ms, BTreeSet::new()));
        ensure!(
            entry.0 == row.target_settlement_ms,
            "PathRisk structural window has inconsistent settlement"
        );
        entry.1.insert(row.phase);
    }
    let required_phases = PathRiskPhase::ALL.into_iter().collect::<BTreeSet<_>>();
    let mut complete_windows = windows
        .into_iter()
        .filter(|(_, (_, phases))| phases == &required_phases)
        .map(|(window_id, (target_ms, _))| (window_id, target_ms))
        .collect::<Vec<_>>();
    complete_windows.sort_by(|left, right| left.1.cmp(&right.1).then_with(|| left.0.cmp(&right.0)));
    let reserved = requested_folds
        .checked_mul(embargo_windows)
        .ok_or_else(|| anyhow::anyhow!("PathRisk structural fold count overflow"))?;
    let available_validation = complete_windows
        .len()
        .checked_sub(min_training_windows + reserved)
        .unwrap_or(0);
    ensure!(
        available_validation >= requested_folds,
        "PathRisk structural dataset cannot support the requested folds"
    );
    let base_validation = available_validation / requested_folds;
    let validation_remainder = available_validation % requested_folds;
    let mut cursor = min_training_windows;
    let mut folds = Vec::with_capacity(requested_folds);
    for fold_index in 0..requested_folds {
        let training = &complete_windows[..cursor];
        let embargo_end = cursor + embargo_windows;
        let embargoed = &complete_windows[cursor..embargo_end];
        let validation_count =
            base_validation + usize::from(fold_index >= requested_folds - validation_remainder);
        let validation_end = embargo_end + validation_count;
        let validation = &complete_windows[embargo_end..validation_end];
        let training_windows = training
            .iter()
            .map(|(window_id, _)| window_id.clone())
            .collect::<BTreeSet<_>>();
        let embargoed_windows = embargoed
            .iter()
            .map(|(window_id, _)| window_id.clone())
            .collect::<BTreeSet<_>>();
        let validation_windows = validation
            .iter()
            .map(|(window_id, _)| window_id.clone())
            .collect::<BTreeSet<_>>();
        let training_through_ms = training
            .last()
            .map(|(_, target_ms)| *target_ms)
            .ok_or_else(|| anyhow::anyhow!("PathRisk structural training fold is empty"))?;
        let validation_from_ms = rows
            .iter()
            .filter(|row| validation_windows.contains(&row.window_id))
            .map(|row| row.observation_time_ms)
            .min()
            .ok_or_else(|| anyhow::anyhow!("PathRisk structural validation fold is empty"))?;
        let validation_through_ms = validation
            .last()
            .map(|(_, target_ms)| *target_ms)
            .ok_or_else(|| anyhow::anyhow!("PathRisk structural validation fold is empty"))?;
        ensure!(
            training_through_ms < validation_from_ms,
            "PathRisk structural fold leaks settled labels"
        );
        folds.push(PathRiskStructuralFold {
            fold_index,
            training_windows,
            embargoed_windows,
            validation_windows,
            training_through_ms,
            validation_from_ms,
            validation_through_ms,
        });
        cursor = validation_end;
    }
    Ok(folds)
}

pub fn train_path_risk_structural_candidate(
    dataset: &PathRiskDataset,
    kind: PathRiskVariantKind,
    config: &PathRiskStructuralTrainingConfig,
) -> anyhow::Result<PathRiskStructuralCandidateOutput> {
    validate_structural_training_config(config)?;
    ensure!(
        !dataset.manifest.actionable && dataset.rows.iter().all(|row| !row.actionable),
        "PathRisk structural training data must be non-actionable"
    );
    let cutoff = dataset
        .manifest
        .dataset_cutoff_ms
        .ok_or_else(|| anyhow::anyhow!("PathRisk structural dataset cutoff is missing"))?;
    let recipe = PathRiskFeatureRecipe::for_kind(kind);
    let transformed_rows = transform_dataset_rows(&dataset.rows, &recipe)?;
    let folds = plan_path_risk_structural_folds(
        &transformed_rows,
        config.min_training_windows,
        config.requested_folds,
        config.embargo_windows,
    )?;
    let training_config = PathRiskTrainingConfig {
        min_windows_per_phase: config.min_training_windows,
        embargo_windows: config.embargo_windows,
        l2_grid: vec![config.l2],
        optimization_iterations: config.optimization_iterations,
        learning_rate: config.learning_rate,
    };
    let mut fold_reports = Vec::with_capacity(folds.len());
    for fold in &folds {
        let mut phase_reports = Vec::with_capacity(PathRiskPhase::ALL.len());
        if kind == PathRiskVariantKind::Pooled {
            let pooled_training = rows_for_windows(&transformed_rows, &fold.training_windows);
            let shared = fit_path_risk_phase_for_research(
                &pooled_training,
                PathRiskPhase::Seconds120,
                config.l2,
                &training_config,
            )?;
            for phase in PathRiskPhase::ALL {
                let phase_training =
                    rows_for_phase_and_windows(&transformed_rows, phase, &fold.training_windows);
                let holdout =
                    rows_for_phase_and_windows(&transformed_rows, phase, &fold.validation_windows);
                let model = pooled_phase_model(&shared, phase);
                let metrics =
                    evaluate_path_risk_phase_for_research(&model, &phase_training, &holdout)?;
                phase_reports.push(structural_phase_report(
                    phase,
                    pooled_training.len(),
                    &holdout,
                    metrics,
                ));
            }
        } else {
            for phase in PathRiskPhase::ALL {
                let training =
                    rows_for_phase_and_windows(&transformed_rows, phase, &fold.training_windows);
                let holdout =
                    rows_for_phase_and_windows(&transformed_rows, phase, &fold.validation_windows);
                let model = fit_path_risk_phase_for_research(
                    &training,
                    phase,
                    config.l2,
                    &training_config,
                )?;
                let metrics = evaluate_path_risk_phase_for_research(&model, &training, &holdout)?;
                phase_reports.push(structural_phase_report(
                    phase,
                    training.len(),
                    &holdout,
                    metrics,
                ));
            }
        }
        fold_reports.push(structural_fold_report(fold.clone(), phase_reports));
    }

    let complete_windows = folds
        .last()
        .map(|fold| {
            fold.training_windows
                .iter()
                .chain(&fold.embargoed_windows)
                .chain(&fold.validation_windows)
                .cloned()
                .collect::<BTreeSet<_>>()
        })
        .ok_or_else(|| anyhow::anyhow!("PathRisk structural folds are empty"))?;
    let phase_models = if kind == PathRiskVariantKind::Pooled {
        let rows = rows_for_windows(&transformed_rows, &complete_windows);
        let shared = fit_path_risk_phase_for_research(
            &rows,
            PathRiskPhase::Seconds120,
            config.l2,
            &training_config,
        )?;
        PathRiskPhase::ALL
            .into_iter()
            .map(|phase| pooled_phase_model(&shared, phase))
            .collect()
    } else {
        let mut phase_models = Vec::with_capacity(PathRiskPhase::ALL.len());
        for phase in PathRiskPhase::ALL {
            let rows = rows_for_phase_and_windows(&transformed_rows, phase, &complete_windows);
            phase_models.push(fit_path_risk_phase_for_research(
                &rows,
                phase,
                config.l2,
                &training_config,
            )?);
        }
        phase_models
    };
    let source_identity_sha256 = content_identity(&dataset.manifest)?;
    let mut model = FrozenPathRiskModel {
        schema_version: PATH_RISK_MODEL_SCHEMA_VERSION.to_string(),
        model_version: String::new(),
        training_cutoff_ms: cutoff,
        source_identity_sha256: source_identity_sha256.clone(),
        phase_models,
        state: PathRiskModelState::ResearchRejected,
        blockers: Vec::new(),
        actionable: false,
    };
    model.model_version = format!(
        "path-risk-structural-v1-{}",
        &content_identity(&model)?[7..31]
    );
    let candidate_id = content_identity(&(
        kind,
        &recipe,
        config.l2.to_bits(),
        &source_identity_sha256,
        cutoff,
        &model,
        &fold_reports,
    ))?;
    Ok(PathRiskStructuralCandidateOutput {
        candidate_id,
        kind,
        recipe,
        l2: config.l2,
        source_identity_sha256,
        training_cutoff_ms: cutoff,
        model,
        fold_reports,
        blockers: Vec::new(),
        actionable: false,
    })
}

pub fn train_path_risk_structural_sweep(
    dataset: &PathRiskDataset,
    config: &PathRiskStructuralTrainingConfig,
) -> anyhow::Result<PathRiskStructuralSweepOutput> {
    validate_structural_training_config(config)?;
    let mut candidates = Vec::with_capacity(PathRiskVariantKind::ALL.len());
    for kind in PathRiskVariantKind::ALL {
        let candidate = train_path_risk_structural_candidate(dataset, kind, config)?;
        candidates.push(finalize_structural_candidate(candidate, config)?);
    }
    let first = candidates
        .first()
        .context("PathRisk structural sweep produced no candidates")?;
    let source_identity_sha256 = first.source_identity_sha256.clone();
    let dataset_cutoff_ms = first.training_cutoff_ms;
    ensure!(
        candidates.iter().all(|candidate| {
            candidate.source_identity_sha256 == source_identity_sha256
                && candidate.training_cutoff_ms == dataset_cutoff_ms
                && !candidate.actionable
                && !candidate.model.actionable
        }),
        "PathRisk structural candidates do not share one dataset identity"
    );
    let sweep_id = content_identity(&serde_json::json!({
        "schema_version": PATH_RISK_STRUCTURAL_SWEEP_SCHEMA_VERSION,
        "source_identity_sha256": source_identity_sha256,
        "dataset_cutoff_ms": dataset_cutoff_ms,
        "l2_bits": config.l2.to_bits(),
        "min_training_windows": config.min_training_windows,
        "requested_folds": config.requested_folds,
        "min_aggregate_improvement_bits": config.min_aggregate_improvement.to_bits(),
        "max_coverage_error_bits": config.max_coverage_error.to_bits(),
        "candidate_ids": candidates.iter().map(|candidate| &candidate.candidate_id).collect::<Vec<_>>(),
    }))?;
    Ok(PathRiskStructuralSweepOutput {
        schema_version: PATH_RISK_STRUCTURAL_SWEEP_SCHEMA_VERSION.to_string(),
        sweep_id,
        source_identity_sha256,
        dataset_cutoff_ms,
        l2: config.l2,
        min_training_windows: config.min_training_windows,
        requested_folds: config.requested_folds,
        min_aggregate_improvement: config.min_aggregate_improvement,
        max_coverage_error: config.max_coverage_error,
        candidates,
        actionable: false,
    })
}

pub fn path_risk_structural_selection_blockers(
    candidate: &PathRiskStructuralCandidateOutput,
    config: &PathRiskStructuralTrainingConfig,
) -> Vec<String> {
    let mut blockers = Vec::new();
    if candidate.fold_reports.is_empty() {
        return vec!["missing_validation_folds".to_string()];
    }
    let folds = candidate.fold_reports.len() as f64;
    let aggregate_loss = candidate
        .fold_reports
        .iter()
        .map(|fold| fold.aggregate_pinball_loss)
        .sum::<f64>()
        / folds;
    let aggregate_baseline = candidate
        .fold_reports
        .iter()
        .map(|fold| fold.aggregate_baseline_pinball_loss)
        .sum::<f64>()
        / folds;
    if relative_improvement(aggregate_loss, aggregate_baseline) < config.min_aggregate_improvement {
        blockers.push("aggregate_pinball_improvement_below_minimum".to_string());
    }
    for phase in PathRiskPhase::ALL {
        let reports = candidate
            .fold_reports
            .iter()
            .flat_map(|fold| &fold.phase_reports)
            .filter(|report| report.phase == phase)
            .collect::<Vec<_>>();
        if reports.is_empty()
            || reports
                .iter()
                .map(|report| report.holdout_pinball_loss)
                .sum::<f64>()
                >= reports
                    .iter()
                    .map(|report| report.baseline_pinball_loss)
                    .sum::<f64>()
        {
            blockers.push(match phase {
                PathRiskPhase::Seconds120 => {
                    "seconds120_pinball_does_not_beat_baseline".to_string()
                }
                PathRiskPhase::Seconds180 => {
                    "seconds180_pinball_does_not_beat_baseline".to_string()
                }
            });
        }
    }
    if candidate
        .fold_reports
        .iter()
        .filter(|fold| fold.improves_over_baseline)
        .count()
        < 2
    {
        blockers.push("fewer_than_two_improving_folds".to_string());
    }
    if candidate
        .fold_reports
        .iter()
        .flat_map(|fold| &fold.phase_reports)
        .any(|phase| phase.coverage_error > config.max_coverage_error)
    {
        blockers.push("coverage_error_exceeds_tolerance".to_string());
    }
    blockers
}

pub fn persist_path_risk_structural_sweep_atomic(
    output_dir: &Path,
    manifest: &super::PathRiskDatasetManifest,
    output: &PathRiskStructuralSweepOutput,
) -> anyhow::Result<()> {
    ensure!(
        output.schema_version == PATH_RISK_STRUCTURAL_SWEEP_SCHEMA_VERSION && !output.actionable,
        "unsupported or actionable PathRisk structural sweep"
    );
    ensure!(
        !output_dir.exists(),
        "PathRisk structural sweep output already exists: {}",
        output_dir.display()
    );
    let parent = output_dir.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let file_name = output_dir
        .file_name()
        .and_then(|value| value.to_str())
        .context("PathRisk structural output directory name is invalid")?;
    let temporary = parent.join(format!(".{file_name}.tmp-{}", std::process::id()));
    ensure!(
        !temporary.exists(),
        "PathRisk structural temporary directory already exists"
    );
    fs::create_dir(&temporary)?;
    let result = (|| {
        for candidate in &output.candidates {
            ensure!(
                !candidate.actionable && !candidate.model.actionable,
                "PathRisk structural candidate must be non-actionable"
            );
            let candidate_dir = temporary.join(candidate.kind.artifact_slug());
            fs::create_dir(&candidate_dir)?;
            write_new_structural_json(
                &candidate_dir.join("path_risk_structural_v1.json"),
                candidate,
            )?;
        }
        write_new_structural_json(&temporary.join("dataset_manifest_v1.json"), manifest)?;
        write_new_structural_json(&temporary.join("structural_sweep_report_v1.json"), output)?;
        fs::rename(&temporary, output_dir)?;
        anyhow::Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&temporary);
    }
    result
}

pub fn load_path_risk_structural_candidate(
    path: &Path,
) -> anyhow::Result<PathRiskStructuralCandidateOutput> {
    let bytes = fs::read(path).with_context(|| format!("failed to read {}", path.display()))?;
    let candidate = serde_json::from_slice::<PathRiskStructuralCandidateOutput>(&bytes)
        .with_context(|| format!("invalid PathRisk structural candidate {}", path.display()))?;
    ensure!(
        candidate.recipe.kind == candidate.kind
            && candidate.recipe.transformed_feature_names
                == candidate.kind.transformed_feature_names(),
        "PathRisk structural candidate recipe mismatch"
    );
    ensure!(
        candidate.source_identity_sha256 == candidate.model.source_identity_sha256
            && candidate.training_cutoff_ms == candidate.model.training_cutoff_ms
            && !candidate.actionable,
        "PathRisk structural candidate identity mismatch"
    );
    super::validate_path_risk_model(&candidate.model)?;
    Ok(candidate)
}

pub fn predict_path_risk_structural_candidate(
    candidate: &PathRiskStructuralCandidateOutput,
    phase: PathRiskPhase,
    raw_feature_names: &[String],
    raw_feature_values: &[Option<f64>],
) -> anyhow::Result<PathDistributionPrediction> {
    let transformed = transform_path_risk_features(
        &candidate.recipe,
        phase,
        raw_feature_names,
        raw_feature_values,
    )?;
    predict_path_distribution(&candidate.model, phase, &transformed)
}

fn validate_structural_training_config(
    config: &PathRiskStructuralTrainingConfig,
) -> anyhow::Result<()> {
    ensure!(
        config.min_training_windows > 0
            && config.requested_folds >= 2
            && config.l2.is_finite()
            && config.l2 > 0.0
            && config.optimization_iterations > 0
            && config.learning_rate.is_finite()
            && config.learning_rate > 0.0
            && config.min_aggregate_improvement.is_finite()
            && config.min_aggregate_improvement >= 0.0
            && config.max_coverage_error.is_finite()
            && config.max_coverage_error >= 0.0,
        "PathRisk structural training config is invalid"
    );
    Ok(())
}

pub(super) fn transform_dataset_rows(
    rows: &[PathRiskDatasetRow],
    recipe: &PathRiskFeatureRecipe,
) -> anyhow::Result<Vec<PathRiskDatasetRow>> {
    rows.iter()
        .map(|row| {
            let mut transformed = row.clone();
            transformed.feature_values = transform_path_risk_features(
                recipe,
                row.phase,
                &row.feature_names,
                &row.feature_values,
            )?;
            transformed.feature_names = recipe.transformed_feature_names.clone();
            Ok(transformed)
        })
        .collect()
}

pub(super) fn rows_for_phase_and_windows<'a>(
    rows: &'a [PathRiskDatasetRow],
    phase: PathRiskPhase,
    windows: &BTreeSet<String>,
) -> Vec<&'a PathRiskDatasetRow> {
    rows.iter()
        .filter(|row| row.phase == phase && windows.contains(&row.window_id))
        .collect()
}

fn rows_for_windows<'a>(
    rows: &'a [PathRiskDatasetRow],
    windows: &BTreeSet<String>,
) -> Vec<&'a PathRiskDatasetRow> {
    rows.iter()
        .filter(|row| windows.contains(&row.window_id))
        .collect()
}

fn pooled_phase_model(shared: &PathRiskPhaseModel, phase: PathRiskPhase) -> PathRiskPhaseModel {
    let mut model = shared.clone();
    model.phase = phase;
    model.horizon_ms = 600_000 - phase.elapsed_ms();
    model
}

fn structural_phase_report(
    phase: PathRiskPhase,
    training_rows: usize,
    holdout: &[&PathRiskDatasetRow],
    metrics: super::training::PathRiskPurePathMetrics,
) -> PathRiskStructuralPhaseReport {
    let improvement_ratio =
        relative_improvement(metrics.holdout_pinball_loss, metrics.baseline_pinball_loss);
    let coverage_error = ((metrics.p50_coverage - 0.50).abs()
        + (metrics.p80_coverage - 0.80).abs()
        + (metrics.p95_coverage - 0.95).abs())
        / 3.0;
    PathRiskStructuralPhaseReport {
        phase,
        training_rows,
        holdout_rows: holdout.len(),
        holdout_pinball_loss: metrics.holdout_pinball_loss,
        baseline_pinball_loss: metrics.baseline_pinball_loss,
        improvement_ratio,
        p50_coverage: metrics.p50_coverage,
        p80_coverage: metrics.p80_coverage,
        p95_coverage: metrics.p95_coverage,
        coverage_error,
        actionable: false,
    }
}

fn structural_fold_report(
    fold: PathRiskStructuralFold,
    phase_reports: Vec<PathRiskStructuralPhaseReport>,
) -> PathRiskStructuralFoldReport {
    let count = phase_reports.len() as f64;
    let aggregate_pinball_loss = phase_reports
        .iter()
        .map(|phase| phase.holdout_pinball_loss)
        .sum::<f64>()
        / count;
    let aggregate_baseline_pinball_loss = phase_reports
        .iter()
        .map(|phase| phase.baseline_pinball_loss)
        .sum::<f64>()
        / count;
    PathRiskStructuralFoldReport {
        fold,
        phase_reports,
        aggregate_pinball_loss,
        aggregate_baseline_pinball_loss,
        aggregate_improvement_ratio: relative_improvement(
            aggregate_pinball_loss,
            aggregate_baseline_pinball_loss,
        ),
        improves_over_baseline: aggregate_pinball_loss < aggregate_baseline_pinball_loss,
        actionable: false,
    }
}

fn relative_improvement(loss: f64, baseline: f64) -> f64 {
    if baseline > 0.0 {
        (baseline - loss) / baseline
    } else {
        0.0
    }
}

fn finalize_structural_candidate(
    mut candidate: PathRiskStructuralCandidateOutput,
    config: &PathRiskStructuralTrainingConfig,
) -> anyhow::Result<PathRiskStructuralCandidateOutput> {
    let blockers = path_risk_structural_selection_blockers(&candidate, config);
    candidate.blockers = blockers.clone();
    candidate.model.blockers = blockers;
    candidate.model.state = if candidate.model.blockers.is_empty() {
        PathRiskModelState::CollectingOos
    } else {
        PathRiskModelState::ResearchRejected
    };
    candidate.model.model_version.clear();
    candidate.model.model_version = format!(
        "path-risk-structural-v1-{}",
        &content_identity(&candidate.model)?[7..31]
    );
    candidate.candidate_id = content_identity(&serde_json::json!({
        "schema_version": PATH_RISK_STRUCTURAL_SWEEP_SCHEMA_VERSION,
        "kind": candidate.kind,
        "recipe": candidate.recipe,
        "l2_bits": candidate.l2.to_bits(),
        "source_identity_sha256": candidate.source_identity_sha256,
        "training_cutoff_ms": candidate.training_cutoff_ms,
        "model": candidate.model,
        "fold_reports": candidate.fold_reports,
        "blockers": candidate.blockers,
    }))?;
    Ok(candidate)
}

fn write_new_structural_json<T: Serialize>(path: &Path, value: &T) -> anyhow::Result<()> {
    ensure!(
        !path.exists(),
        "PathRisk structural output already exists: {}",
        path.display()
    );
    atomic_json::write_pretty_new(path, value)
}

fn content_identity(value: &impl Serialize) -> anyhow::Result<String> {
    let bytes = serde_json::to_vec(value)?;
    Ok(sha256_prefixed(&bytes))
}

pub fn transform_path_risk_features(
    recipe: &PathRiskFeatureRecipe,
    phase: PathRiskPhase,
    raw_names: &[String],
    raw_values: &[Option<f64>],
) -> anyhow::Result<Vec<Option<f64>>> {
    ensure!(
        raw_names.len() == raw_values.len(),
        "PathRisk structural raw feature count mismatch"
    );
    ensure!(
        recipe.source_feature_names
            == PATH_RISK_FEATURE_NAMES
                .iter()
                .map(|name| (*name).to_string())
                .collect::<Vec<_>>(),
        "PathRisk structural recipe source contract is unsupported"
    );
    ensure!(
        recipe.transformed_feature_names == recipe.kind.transformed_feature_names(),
        "PathRisk structural recipe output contract is malformed"
    );
    let unique = raw_names.iter().collect::<BTreeSet<_>>();
    ensure!(
        unique.len() == raw_names.len(),
        "PathRisk structural raw features contain duplicates"
    );
    let values = raw_names
        .iter()
        .zip(raw_values)
        .map(|(name, value)| (name.as_str(), *value))
        .collect::<BTreeMap<_, _>>();
    for required in PATH_RISK_FEATURE_NAMES {
        ensure!(
            values.contains_key(required),
            "PathRisk structural raw feature `{required}` is missing"
        );
    }
    let value = |name: &str| values.get(name).copied().flatten();
    let mut transformed = STABLE_FEATURE_NAMES
        .iter()
        .map(|name| value(name))
        .collect::<Vec<_>>();

    match recipe.kind {
        PathRiskVariantKind::Stable => {}
        PathRiskVariantKind::Shape => {
            for name in [
                "price_change_10s_bps",
                "price_change_30s_bps",
                "price_change_60s_bps",
                "price_change_180s_bps",
            ] {
                transformed.push(value(name).map(f64::abs));
            }
            transformed.push(binary(
                &value,
                "price_change_10s_bps",
                "price_change_60s_bps",
                |a, b| a - b,
            ));
            transformed.push(binary(
                &value,
                "price_change_30s_bps",
                "price_change_180s_bps",
                |a, b| a - b,
            ));
            transformed.push(binary(&value, "cvd_delta_10s", "cvd_delta_60s", |a, b| {
                a - b
            }));
            transformed.push(binary(
                &value,
                "price_change_10s_bps",
                "cvd_delta_10s",
                |a, b| a * b,
            ));
            transformed.push(binary(
                &value,
                "price_change_60s_bps",
                "cvd_delta_60s",
                |a, b| a * b,
            ));
            transformed.push(binary(
                &value,
                "price_change_180s_bps",
                "vp_10m_delta",
                |a, b| a * b,
            ));
            transformed.push(binary(
                &value,
                "flow_decay_score",
                "price_change_60s_bps",
                |a, b| a * b.abs(),
            ));
        }
        PathRiskVariantKind::Pooled => {
            let phase_indicator = if phase == PathRiskPhase::Seconds180 {
                1.0
            } else {
                0.0
            };
            transformed.push(Some(phase_indicator));
            transformed.extend(
                STABLE_FEATURE_NAMES
                    .iter()
                    .map(|name| value(name).map(|raw| raw * phase_indicator)),
            );
        }
    }
    ensure!(
        transformed.len() == recipe.transformed_feature_names.len(),
        "PathRisk structural transformed feature count mismatch"
    );
    Ok(transformed)
}

fn binary(
    value: &impl Fn(&str) -> Option<f64>,
    left: &str,
    right: &str,
    operation: impl FnOnce(f64, f64) -> f64,
) -> Option<f64> {
    Some(operation(value(left)?, value(right)?))
}
