use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::research::ten_minute_m2::M2Phase;

use super::{
    M4DualHeadDataset, M4DualHeadDatasetRow, M4DualHeadProbabilityModel, M4FitConfig,
    M4ProbabilityDiagnostics, M4RecoveryLedger, M4RecoveryQuality, M4ScoredRow, M4TrainingConfig,
    M4WalkForwardFold, build_m4_dual_head_datasets_with_weights, fit_m4_dual_head_model,
    m4_probability_diagnostics, predict_m4_dual_head_probability, validate_m4_dual_head_dataset,
};

pub const M4_DUAL_HEAD_TRAINING_COMPARISON_FILE: &str = "m4_dual_head_training_comparison_v3.json";
pub const M4_DUAL_HEAD_EXACT_DATASET_FILE: &str = "m4_dual_head_exact_dataset_v3.json";
pub const M4_DUAL_HEAD_BLENDED_DATASET_FILE: &str = "m4_dual_head_blended_dataset_v3.json";
pub const M4_DUAL_HEAD_EXACT_MODEL_FILE: &str = "m4_dual_head_exact_model_v3.json";
pub const M4_DUAL_HEAD_BLENDED_MODEL_FILE: &str = "m4_dual_head_blended_model_v3.json";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4DualHeadTrainingConfig {
    pub training: M4TrainingConfig,
    pub m2_recovery_weight_grid: Vec<f64>,
    pub m3_recovery_weight_grid: Vec<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4DualHeadDevelopmentTraining {
    pub development_event_ids: Vec<String>,
    pub holdout_event_ids: Vec<String>,
    pub selected_l2: f64,
    pub folds: Vec<M4WalkForwardFold>,
    pub oof_predictions: Vec<M4ScoredRow>,
    pub oof_diagnostics: M4ProbabilityDiagnostics,
    pub development_model: M4DualHeadProbabilityModel,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4DualHeadTrainingComparison {
    pub selected_m2_recovery_weight: f64,
    pub selected_m3_recovery_weight: f64,
    pub holdout_event_ids: Vec<String>,
    pub excluded_post_boundary_recovered_events: Vec<String>,
    pub recovered_m2_training_rows: usize,
    pub recovered_m3_training_rows: usize,
    pub exact_training: M4DualHeadDevelopmentTraining,
    pub blended_training: M4DualHeadDevelopmentTraining,
    pub exact_holdout: M4ProbabilityDiagnostics,
    pub blended_holdout: M4ProbabilityDiagnostics,
    pub blockers: Vec<String>,
    pub candidate_created: bool,
    pub actionable: bool,
}

#[derive(Debug, Clone)]
struct EventTime {
    id: String,
    target_settlement_ms: i64,
    first_observation_ms: i64,
}

pub fn train_m4_dual_head_recovery_comparison(
    ledger: &M4RecoveryLedger,
    config: &M4DualHeadTrainingConfig,
) -> anyhow::Result<M4DualHeadTrainingComparison> {
    validate_config(config)?;
    let first = build_m4_dual_head_datasets_with_weights(
        ledger,
        config.m2_recovery_weight_grid[0],
        config.m3_recovery_weight_grid[0],
    )?;
    let exact_events = sorted_events(&first.exact_only.rows)?;
    ensure!(
        exact_events.len()
            > config.training.holdout_events + config.training.initial_training_events,
        "M4 dual-head exact dataset is too small for development and holdout"
    );
    let holdout = &exact_events[exact_events.len() - config.training.holdout_events..];
    let holdout_event_ids = holdout
        .iter()
        .map(|event| event.id.clone())
        .collect::<Vec<_>>();
    let holdout_set = holdout_event_ids
        .iter()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    let holdout_first_observation = holdout
        .iter()
        .map(|event| event.first_observation_ms)
        .min()
        .context("M4 dual-head holdout is empty")?;
    let exact_aligned = align_dataset(&first.exact_only, &holdout_set, holdout_first_observation)?;
    let exact_training = train_aligned(&exact_aligned, &holdout_event_ids, &config.training)?;

    let mut best = None::<(
        usize,
        f64,
        f64,
        M4DualHeadDataset,
        M4DualHeadDevelopmentTraining,
        Vec<String>,
    )>;
    for (m2_index, m2_weight) in config.m2_recovery_weight_grid.iter().copied().enumerate() {
        for (m3_index, m3_weight) in config.m3_recovery_weight_grid.iter().copied().enumerate() {
            let pair = build_m4_dual_head_datasets_with_weights(ledger, m2_weight, m3_weight)?;
            let (aligned, excluded) =
                align_blended(&pair.blended, &holdout_set, holdout_first_observation)?;
            let training = train_aligned(&aligned, &holdout_event_ids, &config.training)?;
            let index = m2_index * config.m3_recovery_weight_grid.len() + m3_index;
            let candidate = (
                index,
                training.oof_diagnostics.overall.log_loss,
                training.oof_diagnostics.overall.brier,
                aligned,
                training,
                excluded,
            );
            if best.as_ref().is_none_or(|current| {
                (candidate.1, candidate.2, candidate.0) < (current.1, current.2, current.0)
            }) {
                best = Some(candidate);
            }
        }
    }
    let (selected_index, _, _, blended_aligned, blended_training, excluded) =
        best.context("M4 dual-head recovery weight grid is empty")?;
    let holdout_rows = rows_for_events(&exact_aligned.rows, &holdout_event_ids);
    let exact_scores = score_rows(&exact_training.development_model, &holdout_rows)?;
    let blended_scores = score_rows(&blended_training.development_model, &holdout_rows)?;
    let exact_holdout =
        m4_probability_diagnostics(&exact_scores, config.training.high_confidence_threshold)?;
    let blended_holdout =
        m4_probability_diagnostics(&blended_scores, config.training.high_confidence_threshold)?;
    let development_set = blended_training
        .development_event_ids
        .iter()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    let recovered_m2_training_rows = blended_aligned
        .rows
        .iter()
        .filter(|row| {
            development_set.contains(row.event_cluster_id.as_str())
                && row.phase == M2Phase::M2
                && row.source_quality != M4RecoveryQuality::Exact
        })
        .count();
    let recovered_m3_training_rows = blended_aligned
        .rows
        .iter()
        .filter(|row| {
            development_set.contains(row.event_cluster_id.as_str())
                && row.phase == M2Phase::M3
                && row.source_quality != M4RecoveryQuality::Exact
        })
        .count();
    let blockers = comparison_blockers(&exact_holdout, &blended_holdout);
    let selected_m2_index = selected_index / config.m3_recovery_weight_grid.len();
    let selected_m3_index = selected_index % config.m3_recovery_weight_grid.len();
    Ok(M4DualHeadTrainingComparison {
        selected_m2_recovery_weight: config.m2_recovery_weight_grid[selected_m2_index],
        selected_m3_recovery_weight: config.m3_recovery_weight_grid[selected_m3_index],
        holdout_event_ids,
        excluded_post_boundary_recovered_events: excluded,
        recovered_m2_training_rows,
        recovered_m3_training_rows,
        exact_training,
        blended_training,
        exact_holdout,
        blended_holdout,
        blockers,
        candidate_created: false,
        actionable: false,
    })
}

pub fn persist_m4_dual_head_training_outputs(
    output_dir: &Path,
    ledger: &M4RecoveryLedger,
    comparison: &M4DualHeadTrainingComparison,
) -> anyhow::Result<()> {
    validate_comparison(comparison)?;
    let datasets = build_m4_dual_head_datasets_with_weights(
        ledger,
        comparison.selected_m2_recovery_weight,
        comparison.selected_m3_recovery_weight,
    )?;
    let outputs = [
        M4_DUAL_HEAD_TRAINING_COMPARISON_FILE,
        M4_DUAL_HEAD_EXACT_DATASET_FILE,
        M4_DUAL_HEAD_BLENDED_DATASET_FILE,
        M4_DUAL_HEAD_EXACT_MODEL_FILE,
        M4_DUAL_HEAD_BLENDED_MODEL_FILE,
    ];
    for name in outputs {
        ensure!(
            !output_dir.join(name).exists(),
            "refusing to overwrite M4 dual-head output {}",
            output_dir.join(name).display()
        );
    }
    crate::storage::atomic_json::write_pretty_durable(
        &output_dir.join(M4_DUAL_HEAD_EXACT_DATASET_FILE),
        &datasets.exact_only,
    )?;
    crate::storage::atomic_json::write_pretty_durable(
        &output_dir.join(M4_DUAL_HEAD_BLENDED_DATASET_FILE),
        &datasets.blended,
    )?;
    crate::storage::atomic_json::write_pretty_durable(
        &output_dir.join(M4_DUAL_HEAD_EXACT_MODEL_FILE),
        &comparison.exact_training.development_model,
    )?;
    crate::storage::atomic_json::write_pretty_durable(
        &output_dir.join(M4_DUAL_HEAD_BLENDED_MODEL_FILE),
        &comparison.blended_training.development_model,
    )?;
    crate::storage::atomic_json::write_pretty_durable(
        &output_dir.join(M4_DUAL_HEAD_TRAINING_COMPARISON_FILE),
        comparison,
    )
}

pub fn load_m4_dual_head_training_comparison(
    output_dir: &Path,
) -> anyhow::Result<M4DualHeadTrainingComparison> {
    let path = output_dir.join(M4_DUAL_HEAD_TRAINING_COMPARISON_FILE);
    let comparison: M4DualHeadTrainingComparison = serde_json::from_slice(
        &fs::read(&path).with_context(|| format!("failed to read {}", path.display()))?,
    )
    .with_context(|| format!("invalid M4 dual-head report {}", path.display()))?;
    validate_comparison(&comparison)?;
    Ok(comparison)
}

fn validate_comparison(comparison: &M4DualHeadTrainingComparison) -> anyhow::Result<()> {
    ensure!(
        !comparison.actionable
            && !comparison.candidate_created
            && valid_recovery_weight(comparison.selected_m2_recovery_weight)
            && valid_recovery_weight(comparison.selected_m3_recovery_weight)
            && !comparison.holdout_event_ids.is_empty()
            && comparison.exact_training.holdout_event_ids == comparison.holdout_event_ids
            && comparison.blended_training.holdout_event_ids == comparison.holdout_event_ids,
        "invalid or actionable M4 dual-head training comparison"
    );
    Ok(())
}

fn train_aligned(
    dataset: &M4DualHeadDataset,
    holdout_event_ids: &[String],
    config: &M4TrainingConfig,
) -> anyhow::Result<M4DualHeadDevelopmentTraining> {
    validate_m4_dual_head_dataset(dataset)?;
    let holdout = holdout_event_ids
        .iter()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    let development_events = sorted_events(&dataset.rows)?
        .into_iter()
        .filter(|event| !holdout.contains(event.id.as_str()))
        .collect::<Vec<_>>();
    ensure!(
        development_events.len() > config.initial_training_events,
        "M4 dual-head development set is too small"
    );
    let development_event_ids = development_events
        .iter()
        .map(|event| event.id.clone())
        .collect::<Vec<_>>();
    let development_rows = rows_for_events(&dataset.rows, &development_event_ids);
    let identity = development_identity(&development_rows)?;
    let folds = build_folds(&development_events, &dataset.rows, config)?;
    let mut best = None::<(usize, f64, f64, Vec<M4ScoredRow>)>;
    for (index, l2) in config.l2_grid.iter().copied().enumerate() {
        let predictions = score_folds(&dataset.rows, &folds, l2, config, &identity)?;
        let diagnostics =
            m4_probability_diagnostics(&predictions, config.high_confidence_threshold)?;
        let candidate = (
            index,
            diagnostics.overall.log_loss,
            diagnostics.overall.brier,
            predictions,
        );
        if best.as_ref().is_none_or(|current| {
            (candidate.1, candidate.2, candidate.0) < (current.1, current.2, current.0)
        }) {
            best = Some(candidate);
        }
    }
    let (selected_index, _, _, oof_predictions) = best.context("M4 dual-head L2 grid is empty")?;
    let selected_l2 = config.l2_grid[selected_index];
    let development_model = fit_m4_dual_head_model(
        &identity,
        &development_rows,
        &fit_config(selected_l2, config),
    )?;
    Ok(M4DualHeadDevelopmentTraining {
        development_event_ids,
        holdout_event_ids: holdout_event_ids.to_vec(),
        selected_l2,
        folds,
        oof_diagnostics: m4_probability_diagnostics(
            &oof_predictions,
            config.high_confidence_threshold,
        )?,
        oof_predictions,
        development_model,
    })
}

fn align_dataset(
    dataset: &M4DualHeadDataset,
    holdout: &BTreeSet<&str>,
    holdout_first_observation: i64,
) -> anyhow::Result<M4DualHeadDataset> {
    validate_m4_dual_head_dataset(dataset)?;
    rebuild_dataset(
        dataset,
        dataset
            .rows
            .iter()
            .filter(|row| {
                holdout.contains(row.event_cluster_id.as_str())
                    || row.target_settlement_ms < holdout_first_observation
            })
            .cloned()
            .collect(),
    )
}

fn align_blended(
    dataset: &M4DualHeadDataset,
    holdout: &BTreeSet<&str>,
    holdout_first_observation: i64,
) -> anyhow::Result<(M4DualHeadDataset, Vec<String>)> {
    let excluded = dataset
        .rows
        .iter()
        .filter(|row| {
            row.source_quality != M4RecoveryQuality::Exact
                && !holdout.contains(row.event_cluster_id.as_str())
                && row.target_settlement_ms >= holdout_first_observation
        })
        .map(|row| row.event_cluster_id.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    Ok((
        align_dataset(dataset, holdout, holdout_first_observation)?,
        excluded,
    ))
}

fn rebuild_dataset(
    source: &M4DualHeadDataset,
    mut rows: Vec<M4DualHeadDatasetRow>,
) -> anyhow::Result<M4DualHeadDataset> {
    let mut raw_totals = BTreeMap::<String, f64>::new();
    for row in &rows {
        *raw_totals.entry(row.event_cluster_id.clone()).or_default() += row.event_weight;
    }
    for row in &mut rows {
        row.event_weight /= raw_totals[&row.event_cluster_id];
    }
    let mut dataset = source.clone();
    dataset.rows = rows;
    dataset.independent_events = dataset
        .rows
        .iter()
        .map(|row| row.event_cluster_id.as_str())
        .collect::<BTreeSet<_>>()
        .len();
    dataset.dataset_sha256 = dual_dataset_hash(&dataset)?;
    validate_m4_dual_head_dataset(&dataset)?;
    Ok(dataset)
}

fn sorted_events(rows: &[M4DualHeadDatasetRow]) -> anyhow::Result<Vec<EventTime>> {
    let mut events = BTreeMap::<String, EventTime>::new();
    for row in rows {
        if let Some(event) = events.get_mut(&row.event_cluster_id) {
            ensure!(
                event.target_settlement_ms == row.target_settlement_ms,
                "event target mismatch"
            );
            event.first_observation_ms = event.first_observation_ms.min(row.observation_time_ms);
        } else {
            events.insert(
                row.event_cluster_id.clone(),
                EventTime {
                    id: row.event_cluster_id.clone(),
                    target_settlement_ms: row.target_settlement_ms,
                    first_observation_ms: row.observation_time_ms,
                },
            );
        }
    }
    let mut values = events.into_values().collect::<Vec<_>>();
    values.sort_by(|left, right| {
        left.target_settlement_ms
            .cmp(&right.target_settlement_ms)
            .then_with(|| left.id.cmp(&right.id))
    });
    Ok(values)
}

fn build_folds(
    events: &[EventTime],
    rows: &[M4DualHeadDatasetRow],
    config: &M4TrainingConfig,
) -> anyhow::Result<Vec<M4WalkForwardFold>> {
    let mut folds = Vec::new();
    let mut validation_start = config.initial_training_events;
    while validation_start < events.len() {
        let validation_end = (validation_start + config.fold_events).min(events.len());
        let training_end = validation_start.saturating_sub(config.embargo_events);
        let training = &events[..training_end];
        let validation = &events[validation_start..validation_end];
        let training_ids = training
            .iter()
            .map(|event| event.id.clone())
            .collect::<Vec<_>>();
        if !both_phase_heads_are_fit_ready(&rows_for_events(rows, &training_ids)) {
            validation_start = validation_end;
            continue;
        }
        let training_through_ms = training
            .iter()
            .map(|event| event.target_settlement_ms)
            .max()
            .context("empty M4 dual-head fold training")?;
        let validation_from_ms = validation
            .iter()
            .map(|event| event.first_observation_ms)
            .min()
            .context("empty M4 dual-head fold validation")?;
        ensure!(
            training_through_ms < validation_from_ms,
            "non-causal dual-head fold"
        );
        folds.push(M4WalkForwardFold {
            training_event_ids: training_ids,
            validation_event_ids: validation.iter().map(|event| event.id.clone()).collect(),
            training_through_ms,
            validation_from_ms,
        });
        validation_start = validation_end;
    }
    ensure!(
        !folds.is_empty(),
        "M4 dual-head walk-forward produced no folds"
    );
    Ok(folds)
}

fn both_phase_heads_are_fit_ready(rows: &[M4DualHeadDatasetRow]) -> bool {
    [M2Phase::M2, M2Phase::M3].into_iter().all(|phase| {
        let phase_rows = rows
            .iter()
            .filter(|row| row.phase == phase)
            .collect::<Vec<_>>();
        phase_rows.len() >= 2
            && phase_rows.iter().any(|row| row.actual_up)
            && phase_rows.iter().any(|row| !row.actual_up)
    })
}

fn score_folds(
    rows: &[M4DualHeadDatasetRow],
    folds: &[M4WalkForwardFold],
    l2: f64,
    config: &M4TrainingConfig,
    identity: &str,
) -> anyhow::Result<Vec<M4ScoredRow>> {
    let mut scores = Vec::new();
    for (index, fold) in folds.iter().enumerate() {
        let training = rows_for_events(rows, &fold.training_event_ids);
        let validation = rows_for_events(rows, &fold.validation_event_ids);
        let model = fit_m4_dual_head_model(
            &format!("{identity}:fold:{index}"),
            &training,
            &fit_config(l2, config),
        )?;
        scores.extend(score_rows(&model, &validation)?);
    }
    Ok(scores)
}

fn score_rows(
    model: &M4DualHeadProbabilityModel,
    rows: &[M4DualHeadDatasetRow],
) -> anyhow::Result<Vec<M4ScoredRow>> {
    rows.iter()
        .map(|row| {
            let prediction = predict_m4_dual_head_probability(model, row)?;
            Ok(M4ScoredRow {
                event_cluster_id: row.event_cluster_id.clone(),
                phase: row.phase,
                observation_time_ms: row.observation_time_ms,
                target_settlement_ms: row.target_settlement_ms,
                up_probability: prediction.up_probability,
                actual_up: row.actual_up,
                event_weight: row.event_weight,
                session: "recovery".to_string(),
                volatility_regime: "phase_specific".to_string(),
            })
        })
        .collect()
}

fn rows_for_events(
    rows: &[M4DualHeadDatasetRow],
    event_ids: &[String],
) -> Vec<M4DualHeadDatasetRow> {
    let ids = event_ids
        .iter()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    rows.iter()
        .filter(|row| ids.contains(row.event_cluster_id.as_str()))
        .cloned()
        .collect()
}

fn fit_config(l2_penalty: f64, config: &M4TrainingConfig) -> M4FitConfig {
    M4FitConfig {
        l2_penalty,
        max_iterations: config.max_iterations,
        convergence_tolerance: config.convergence_tolerance,
        ..M4FitConfig::default()
    }
}

fn validate_config(config: &M4DualHeadTrainingConfig) -> anyhow::Result<()> {
    ensure!(
        config.training.holdout_events > 0
            && config.training.initial_training_events >= 2
            && config.training.fold_events > 0
            && config.training.embargo_events >= 1
            && !config.training.l2_grid.is_empty()
            && config
                .training
                .l2_grid
                .iter()
                .all(|value| value.is_finite() && *value > 0.0)
            && (0.5..1.0).contains(&config.training.high_confidence_threshold)
            && !config.m2_recovery_weight_grid.is_empty()
            && !config.m3_recovery_weight_grid.is_empty()
            && config
                .m2_recovery_weight_grid
                .iter()
                .all(|value| valid_recovery_weight(*value))
            && config
                .m3_recovery_weight_grid
                .iter()
                .all(|value| valid_recovery_weight(*value))
            && config
                .m2_recovery_weight_grid
                .windows(2)
                .all(|pair| pair[0] < pair[1])
            && config
                .m3_recovery_weight_grid
                .windows(2)
                .all(|pair| pair[0] < pair[1]),
        "invalid M4 dual-head training configuration"
    );
    Ok(())
}

fn valid_recovery_weight(weight: f64) -> bool {
    weight.is_finite() && ((0.0..1.0).contains(&weight) || weight == 0.0)
}

fn comparison_blockers(
    exact: &M4ProbabilityDiagnostics,
    blended: &M4ProbabilityDiagnostics,
) -> Vec<String> {
    let mut blockers = Vec::new();
    if blended.overall.brier >= exact.overall.brier {
        blockers.push("dual_head_blended_overall_brier_not_better".to_string());
    }
    if blended.overall.log_loss >= exact.overall.log_loss {
        blockers.push("dual_head_blended_overall_log_loss_not_better".to_string());
    }
    if blended.overall.ece > exact.overall.ece {
        blockers.push("dual_head_blended_overall_ece_worse".to_string());
    }
    if let (Some(exact_m3), Some(blended_m3)) = (&exact.m3, &blended.m3) {
        if blended_m3.log_loss >= exact_m3.log_loss {
            blockers.push("dual_head_blended_m3_log_loss_not_better".to_string());
        }
        if blended_m3.ece > exact_m3.ece {
            blockers.push("dual_head_blended_m3_ece_worse".to_string());
        }
    }
    blockers
}

fn development_identity(rows: &[M4DualHeadDatasetRow]) -> anyhow::Result<String> {
    Ok(format!(
        "sha256:{:x}",
        Sha256::digest(serde_json::to_vec(rows)?)
    ))
}

fn dual_dataset_hash(dataset: &M4DualHeadDataset) -> anyhow::Result<String> {
    let mut unsigned = dataset.clone();
    unsigned.dataset_sha256.clear();
    Ok(format!(
        "sha256:{:x}",
        Sha256::digest(serde_json::to_vec(&unsigned)?)
    ))
}
