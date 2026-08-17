use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};

use crate::research::ten_minute_m2::M2Phase;

use super::{
    M4FitConfig, M4PostPairDataset, M4PostPairDatasetRow, M4PostPairInferenceInput,
    M4PostPairModelSpec, M4PostPairProbabilityModel, M4ProbabilityMetrics, M4ScoredRow,
    fit_m4_post_pair_model, m4_probability_diagnostics, predict_m4_post_pair_probability,
    validate_m4_post_pair_dataset, validate_m4_post_pair_model,
};

pub const M4_POST_PAIR_DATASET_FILE: &str = "m4_post_pair_dataset_v1.json";
pub const M4_POST_PAIR_RESEARCH_MODEL_FILE: &str = "m4_post_pair_research_model_v1.json";
pub const M4_POST_PAIR_TRAINING_REPORT_FILE: &str = "m4_post_pair_training_report_v1.json";
pub const M4_POST_PAIR_CANDIDATE_FILE: &str = "m4_post_pair_candidate_v1.json";
const M4_POST_PAIR_TRAINING_SCHEMA_VERSION: &str = "ten-minute-m4-post-pair-training.v1";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4PostPairTrainingConfig {
    pub holdout_events: usize,
    pub minimum_training_events: usize,
    pub fold_validation_events: usize,
    pub l2_grid: Vec<f64>,
    pub high_confidence_threshold: f64,
    pub max_holdout_ece: f64,
    pub max_ece_regression: f64,
}

impl Default for M4PostPairTrainingConfig {
    fn default() -> Self {
        Self {
            holdout_events: 100,
            minimum_training_events: 120,
            fold_validation_events: 40,
            l2_grid: vec![0.001, 0.01, 0.03, 0.10],
            high_confidence_threshold: 0.70,
            max_holdout_ece: 0.10,
            max_ece_regression: 0.01,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4PostPairWalkForwardFold {
    pub spec: M4PostPairModelSpec,
    pub l2_penalty: f64,
    pub train_events: usize,
    pub validation_events: usize,
    pub training_cutoff_ms: i64,
    pub validation_start_ms: i64,
    pub validation_end_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4PostPairDevelopmentCandidate {
    pub spec: M4PostPairModelSpec,
    pub l2_penalty: f64,
    pub feature_count: usize,
    pub fold_count: usize,
    pub oof_metrics: M4ProbabilityMetrics,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4PostPairBaselineMetrics {
    pub fixed_half: M4ProbabilityMetrics,
    pub m2_z: M4ProbabilityMetrics,
    pub m2_momentum: M4ProbabilityMetrics,
    pub m3: M4ProbabilityMetrics,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4PostPairTrainingReport {
    pub schema_version: String,
    pub dataset_sha256: String,
    pub total_events: usize,
    pub development_event_ids: Vec<String>,
    pub holdout_event_ids: Vec<String>,
    pub holdout_start_ms: i64,
    pub development_folds: Vec<M4PostPairWalkForwardFold>,
    pub development_candidates: Vec<M4PostPairDevelopmentCandidate>,
    pub selected_spec: M4PostPairModelSpec,
    pub selected_l2_penalty: f64,
    pub selected_holdout_metrics: M4ProbabilityMetrics,
    pub holdout_baselines: M4PostPairBaselineMetrics,
    pub blockers: Vec<String>,
    pub candidate_created: bool,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct M4PostPairTrainingOutput {
    pub report: M4PostPairTrainingReport,
    pub evaluation_model: M4PostPairProbabilityModel,
    pub research_model: M4PostPairProbabilityModel,
}

struct CandidateEvaluation {
    summary: M4PostPairDevelopmentCandidate,
    folds: Vec<M4PostPairWalkForwardFold>,
}

pub fn train_m4_post_pair(
    dataset: &M4PostPairDataset,
    config: &M4PostPairTrainingConfig,
) -> anyhow::Result<M4PostPairTrainingOutput> {
    validate_m4_post_pair_dataset(dataset)?;
    validate_training_config(config)?;
    ensure!(
        dataset.rows.len() > config.holdout_events + config.minimum_training_events,
        "M4 post-pair dataset is too small for development and holdout"
    );
    let holdout_index = dataset.rows.len() - config.holdout_events;
    let holdout = &dataset.rows[holdout_index..];
    let holdout_start_ms = holdout
        .first()
        .context("M4 post-pair holdout is empty")?
        .activated_at_ms;
    let development = &dataset.rows[..holdout_index];
    let evaluation_training = development
        .iter()
        .filter(|row| row.target_settlement_ms < holdout_start_ms)
        .cloned()
        .collect::<Vec<_>>();
    ensure!(
        evaluation_training.len() >= config.minimum_training_events,
        "M4 post-pair mature development labels are too small"
    );

    let mut evaluations = Vec::new();
    for spec in M4PostPairModelSpec::ALL {
        for l2_penalty in &config.l2_grid {
            if let Ok(evaluation) =
                evaluate_development_candidate(dataset, development, spec, *l2_penalty, config)
            {
                evaluations.push(evaluation);
            }
        }
    }
    ensure!(
        !evaluations.is_empty(),
        "M4 post-pair development produced no candidate"
    );
    evaluations.sort_by(|left, right| {
        left.summary
            .oof_metrics
            .log_loss
            .total_cmp(&right.summary.oof_metrics.log_loss)
            .then_with(|| {
                left.summary
                    .oof_metrics
                    .brier
                    .total_cmp(&right.summary.oof_metrics.brier)
            })
            .then_with(|| left.summary.feature_count.cmp(&right.summary.feature_count))
            .then_with(|| left.summary.spec.cmp(&right.summary.spec))
    });
    let selected = evaluations.first().context("missing selected candidate")?;
    let mut fit_config = M4FitConfig::default();
    fit_config.l2_penalty = selected.summary.l2_penalty;
    let evaluation_model = fit_m4_post_pair_model(
        &dataset.manifest.dataset_sha256,
        &evaluation_training,
        selected.summary.spec,
        &fit_config,
    )?;
    let selected_holdout_metrics =
        score_model(&evaluation_model, holdout, config.high_confidence_threshold)?;
    let holdout_baselines = baseline_metrics(holdout, config.high_confidence_threshold)?;
    let blockers = release_blockers(
        selected.summary.spec,
        &selected_holdout_metrics,
        &holdout_baselines,
        config,
    );
    let candidate_created = blockers.is_empty();
    let research_model = fit_m4_post_pair_model(
        &dataset.manifest.dataset_sha256,
        &dataset.rows,
        selected.summary.spec,
        &fit_config,
    )?;
    let report = M4PostPairTrainingReport {
        schema_version: M4_POST_PAIR_TRAINING_SCHEMA_VERSION.to_string(),
        dataset_sha256: dataset.manifest.dataset_sha256.clone(),
        total_events: dataset.rows.len(),
        development_event_ids: evaluation_training
            .iter()
            .map(|row| row.event_cluster_id.clone())
            .collect(),
        holdout_event_ids: holdout
            .iter()
            .map(|row| row.event_cluster_id.clone())
            .collect(),
        holdout_start_ms,
        development_folds: selected.folds.clone(),
        development_candidates: evaluations
            .iter()
            .map(|evaluation| evaluation.summary.clone())
            .collect(),
        selected_spec: selected.summary.spec,
        selected_l2_penalty: selected.summary.l2_penalty,
        selected_holdout_metrics,
        holdout_baselines,
        blockers,
        candidate_created,
        actionable: false,
    };
    Ok(M4PostPairTrainingOutput {
        report,
        evaluation_model,
        research_model,
    })
}

pub fn persist_m4_post_pair_training_outputs(
    output_dir: &Path,
    dataset: &M4PostPairDataset,
    output: &M4PostPairTrainingOutput,
) -> anyhow::Result<()> {
    validate_m4_post_pair_dataset(dataset)?;
    validate_m4_post_pair_model(&output.research_model)?;
    ensure!(
        output.report.schema_version == M4_POST_PAIR_TRAINING_SCHEMA_VERSION
            && output.report.dataset_sha256 == dataset.manifest.dataset_sha256
            && !output.report.actionable,
        "invalid M4 post-pair training output"
    );
    let required = [
        M4_POST_PAIR_DATASET_FILE,
        M4_POST_PAIR_RESEARCH_MODEL_FILE,
        M4_POST_PAIR_TRAINING_REPORT_FILE,
    ];
    for file in required {
        let path = output_dir.join(file);
        ensure!(
            !path.exists(),
            "refusing to overwrite M4 post-pair output {}",
            path.display()
        );
    }
    let candidate_path = output_dir.join(M4_POST_PAIR_CANDIDATE_FILE);
    ensure!(
        !candidate_path.exists(),
        "refusing to overwrite M4 post-pair output {}",
        candidate_path.display()
    );
    fs::create_dir_all(output_dir).with_context(|| {
        format!(
            "failed to create M4 post-pair output {}",
            output_dir.display()
        )
    })?;
    crate::storage::atomic_json::write_pretty_durable(
        &output_dir.join(M4_POST_PAIR_DATASET_FILE),
        dataset,
    )?;
    crate::storage::atomic_json::write_pretty_durable(
        &output_dir.join(M4_POST_PAIR_RESEARCH_MODEL_FILE),
        &output.research_model,
    )?;
    crate::storage::atomic_json::write_pretty_durable(
        &output_dir.join(M4_POST_PAIR_TRAINING_REPORT_FILE),
        &output.report,
    )?;
    if output.report.candidate_created {
        crate::storage::atomic_json::write_pretty_durable(&candidate_path, &output.research_model)?;
    }
    Ok(())
}

pub fn load_m4_post_pair_training_report(
    output_dir: &Path,
) -> anyhow::Result<M4PostPairTrainingReport> {
    let path = output_dir.join(M4_POST_PAIR_TRAINING_REPORT_FILE);
    let bytes = fs::read(&path)
        .with_context(|| format!("failed to read M4 post-pair report {}", path.display()))?;
    let report: M4PostPairTrainingReport = serde_json::from_slice(&bytes)
        .with_context(|| format!("invalid M4 post-pair report {}", path.display()))?;
    ensure!(
        report.schema_version == M4_POST_PAIR_TRAINING_SCHEMA_VERSION && !report.actionable,
        "unsupported or actionable M4 post-pair report"
    );
    Ok(report)
}

pub fn load_m4_post_pair_research_model(path: &Path) -> anyhow::Result<M4PostPairProbabilityModel> {
    let bytes = fs::read(path)
        .with_context(|| format!("failed to read M4 post-pair model {}", path.display()))?;
    let model: M4PostPairProbabilityModel = serde_json::from_slice(&bytes)
        .with_context(|| format!("invalid M4 post-pair model {}", path.display()))?;
    validate_m4_post_pair_model(&model)?;
    Ok(model)
}

fn evaluate_development_candidate(
    dataset: &M4PostPairDataset,
    development: &[M4PostPairDatasetRow],
    spec: M4PostPairModelSpec,
    l2_penalty: f64,
    config: &M4PostPairTrainingConfig,
) -> anyhow::Result<CandidateEvaluation> {
    let mut cursor = config.minimum_training_events;
    let mut folds = Vec::new();
    let mut scored = Vec::new();
    while cursor < development.len() {
        let train = &development[..cursor];
        let training_cutoff_ms = train
            .iter()
            .map(|row| row.target_settlement_ms)
            .max()
            .context("empty M4 post-pair fold training")?;
        let validation_start_index = development
            .partition_point(|row| row.activated_at_ms <= training_cutoff_ms)
            .max(cursor);
        if validation_start_index >= development.len() {
            break;
        }
        let validation_end_index =
            (validation_start_index + config.fold_validation_events).min(development.len());
        let validation = &development[validation_start_index..validation_end_index];
        let mut fit_config = M4FitConfig::default();
        fit_config.l2_penalty = l2_penalty;
        let model =
            fit_m4_post_pair_model(&dataset.manifest.dataset_sha256, train, spec, &fit_config)?;
        scored.extend(score_model_rows(&model, validation)?);
        folds.push(M4PostPairWalkForwardFold {
            spec,
            l2_penalty,
            train_events: train.len(),
            validation_events: validation.len(),
            training_cutoff_ms: model.training_cutoff_ms,
            validation_start_ms: validation
                .first()
                .context("empty M4 post-pair fold validation")?
                .activated_at_ms,
            validation_end_ms: validation
                .last()
                .context("empty M4 post-pair fold validation")?
                .activated_at_ms,
        });
        cursor = validation_end_index;
    }
    ensure!(
        !folds.is_empty() && !scored.is_empty(),
        "M4 post-pair walk-forward produced no folds"
    );
    let metrics = m4_probability_diagnostics(&scored, config.high_confidence_threshold)?.overall;
    Ok(CandidateEvaluation {
        summary: M4PostPairDevelopmentCandidate {
            spec,
            l2_penalty,
            feature_count: spec.feature_names().len(),
            fold_count: folds.len(),
            oof_metrics: metrics,
        },
        folds,
    })
}

fn score_model(
    model: &M4PostPairProbabilityModel,
    rows: &[M4PostPairDatasetRow],
    threshold: f64,
) -> anyhow::Result<M4ProbabilityMetrics> {
    let scored = score_model_rows(model, rows)?;
    Ok(m4_probability_diagnostics(&scored, threshold)?.overall)
}

fn score_model_rows(
    model: &M4PostPairProbabilityModel,
    rows: &[M4PostPairDatasetRow],
) -> anyhow::Result<Vec<M4ScoredRow>> {
    rows.iter()
        .map(|row| {
            let prediction = predict_m4_post_pair_probability(
                model,
                &M4PostPairInferenceInput {
                    event_cluster_id: row.event_cluster_id.clone(),
                    activated_at_ms: row.activated_at_ms,
                    m2_z_up_probability: Some(row.m2_z_up_probability),
                    m2_momentum_up_probability: Some(row.m2_momentum_up_probability),
                    m3_up_probability: Some(row.m3_up_probability),
                    actionable: false,
                },
            )?;
            Ok(M4ScoredRow {
                event_cluster_id: row.event_cluster_id.clone(),
                phase: M2Phase::M3,
                observation_time_ms: row.activated_at_ms,
                target_settlement_ms: row.target_settlement_ms,
                up_probability: prediction.up_probability,
                actual_up: row.actual_up,
                event_weight: 1.0,
                session: row.session.clone(),
                volatility_regime: row.volatility_regime.clone(),
            })
        })
        .collect()
}

fn baseline_metrics(
    rows: &[M4PostPairDatasetRow],
    threshold: f64,
) -> anyhow::Result<M4PostPairBaselineMetrics> {
    let score = |probability: fn(&M4PostPairDatasetRow) -> f64| {
        let scored = rows
            .iter()
            .map(|row| M4ScoredRow {
                event_cluster_id: row.event_cluster_id.clone(),
                phase: M2Phase::M3,
                observation_time_ms: row.activated_at_ms,
                target_settlement_ms: row.target_settlement_ms,
                up_probability: probability(row),
                actual_up: row.actual_up,
                event_weight: 1.0,
                session: row.session.clone(),
                volatility_regime: row.volatility_regime.clone(),
            })
            .collect::<Vec<_>>();
        Ok::<_, anyhow::Error>(m4_probability_diagnostics(&scored, threshold)?.overall)
    };
    Ok(M4PostPairBaselineMetrics {
        fixed_half: score(|_| 0.5)?,
        m2_z: score(|row| row.m2_z_up_probability)?,
        m2_momentum: score(|row| row.m2_momentum_up_probability)?,
        m3: score(|row| row.m3_up_probability)?,
    })
}

fn release_blockers(
    selected_spec: M4PostPairModelSpec,
    selected: &M4ProbabilityMetrics,
    baselines: &M4PostPairBaselineMetrics,
    config: &M4PostPairTrainingConfig,
) -> Vec<String> {
    let mut blockers = Vec::new();
    if !matches!(
        selected_spec,
        M4PostPairModelSpec::M2ZAndM3
            | M4PostPairModelSpec::M2MomentumAndM3
            | M4PostPairModelSpec::JointWithInteraction
    ) {
        blockers.push("selected_spec_is_not_joint".to_string());
    }
    let mut comparisons = BTreeMap::new();
    comparisons.insert("fixed_half", &baselines.fixed_half);
    comparisons.insert("m2_z", &baselines.m2_z);
    comparisons.insert("m2_momentum", &baselines.m2_momentum);
    comparisons.insert("m3", &baselines.m3);
    for (name, baseline) in comparisons {
        if selected.brier >= baseline.brier {
            blockers.push(format!("holdout_brier_not_better_than_{name}"));
        }
        if selected.log_loss >= baseline.log_loss {
            blockers.push(format!("holdout_log_loss_not_better_than_{name}"));
        }
    }
    let best_single_ece = baselines
        .m2_z
        .ece
        .min(baselines.m2_momentum.ece)
        .min(baselines.m3.ece);
    if selected.ece > config.max_holdout_ece {
        blockers.push("holdout_ece_above_limit".to_string());
    }
    if selected.ece > best_single_ece + config.max_ece_regression {
        blockers.push("holdout_ece_worse_than_best_single".to_string());
    }
    let best_single_high_confidence_error = [
        baselines.m2_z.high_confidence_error_rate,
        baselines.m2_momentum.high_confidence_error_rate,
        baselines.m3.high_confidence_error_rate,
    ]
    .into_iter()
    .flatten()
    .min_by(f64::total_cmp);
    if selected
        .high_confidence_error_rate
        .zip(best_single_high_confidence_error)
        .is_some_and(|(selected, baseline)| selected > baseline)
    {
        blockers.push("high_confidence_error_worse_than_best_single".to_string());
    }
    blockers
}

fn validate_training_config(config: &M4PostPairTrainingConfig) -> anyhow::Result<()> {
    ensure!(
        config.holdout_events > 0
            && config.minimum_training_events >= 4
            && config.fold_validation_events > 0
            && !config.l2_grid.is_empty()
            && config
                .l2_grid
                .iter()
                .all(|value| value.is_finite() && *value >= 0.0)
            && (0.5..1.0).contains(&config.high_confidence_threshold)
            && config.max_holdout_ece.is_finite()
            && config.max_holdout_ece >= 0.0
            && config.max_ece_regression.is_finite()
            && config.max_ece_regression >= 0.0,
        "invalid M4 post-pair training config"
    );
    Ok(())
}

pub fn m4_post_pair_output_paths(output_dir: &Path) -> BTreeMap<&'static str, PathBuf> {
    BTreeMap::from([
        ("dataset", output_dir.join(M4_POST_PAIR_DATASET_FILE)),
        (
            "research_model",
            output_dir.join(M4_POST_PAIR_RESEARCH_MODEL_FILE),
        ),
        ("report", output_dir.join(M4_POST_PAIR_TRAINING_REPORT_FILE)),
        ("candidate", output_dir.join(M4_POST_PAIR_CANDIDATE_FILE)),
    ])
}
