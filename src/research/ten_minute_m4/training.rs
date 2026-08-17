use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};

use super::{
    M4Dataset, M4DatasetRow, M4FitConfig, M4ProbabilityDiagnostics, M4ProbabilityModel,
    M4ScoredRow, fit_m4_model, m4_probability_diagnostics, predict_m4_probability,
    validate_m4_dataset,
};
use crate::research::oos_kernel::sha256_prefixed;

const FROZEN_L2_GRID: [f64; 6] = [0.001, 0.003, 0.01, 0.03, 0.1, 0.3];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4TrainingConfig {
    pub holdout_events: usize,
    pub initial_training_events: usize,
    pub fold_events: usize,
    pub embargo_events: usize,
    pub l2_grid: Vec<f64>,
    pub high_confidence_threshold: f64,
    pub max_iterations: usize,
    pub convergence_tolerance: f64,
}

impl Default for M4TrainingConfig {
    fn default() -> Self {
        Self {
            holdout_events: 120,
            initial_training_events: 80,
            fold_events: 40,
            embargo_events: 1,
            l2_grid: FROZEN_L2_GRID.to_vec(),
            high_confidence_threshold: 0.70,
            max_iterations: 200,
            convergence_tolerance: 1e-9,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4WalkForwardFold {
    pub training_event_ids: Vec<String>,
    pub validation_event_ids: Vec<String>,
    pub training_through_ms: i64,
    pub validation_from_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4DevelopmentTraining {
    pub development_event_ids: Vec<String>,
    pub holdout_event_ids: Vec<String>,
    pub development_dataset_sha256: String,
    pub selected_l2: f64,
    pub folds: Vec<M4WalkForwardFold>,
    pub oof_predictions: Vec<M4ScoredRow>,
    pub oof_diagnostics: M4ProbabilityDiagnostics,
    pub development_model: M4ProbabilityModel,
}

#[derive(Debug, Clone)]
struct EventTime {
    id: String,
    target_settlement_ms: i64,
    first_observation_ms: i64,
}

pub fn train_m4_development(
    dataset: &M4Dataset,
    config: &M4TrainingConfig,
) -> anyhow::Result<M4DevelopmentTraining> {
    validate_m4_dataset(dataset)?;
    validate_config(config)?;
    let events = sorted_events(&dataset.rows)?;
    ensure!(
        events.len() > config.holdout_events + config.initial_training_events,
        "M4 dataset is too small for development and sealed holdout"
    );
    let holdout_start = events.len() - config.holdout_events;
    let development_events = &events[..holdout_start];
    let holdout_events = &events[holdout_start..];
    let development_event_ids = development_events
        .iter()
        .map(|event| event.id.clone())
        .collect::<Vec<_>>();
    let holdout_event_ids = holdout_events
        .iter()
        .map(|event| event.id.clone())
        .collect::<Vec<_>>();
    let development_rows = rows_for_events(&dataset.rows, &development_event_ids);
    let development_dataset_sha256 = development_identity(&development_rows)?;
    let folds = build_folds(development_events, config)?;

    let mut best = None::<(usize, f64, f64, Vec<M4ScoredRow>)>;
    for (index, l2) in config.l2_grid.iter().copied().enumerate() {
        let predictions = score_folds(
            &dataset.rows,
            &folds,
            l2,
            config,
            &development_dataset_sha256,
        )?;
        let metrics = m4_probability_diagnostics(&predictions, config.high_confidence_threshold)?;
        let candidate = (
            index,
            metrics.overall.log_loss,
            metrics.overall.brier,
            predictions,
        );
        let replace = best.as_ref().is_none_or(|current| {
            (candidate.1, candidate.2, candidate.0) < (current.1, current.2, current.0)
        });
        if replace {
            best = Some(candidate);
        }
    }
    let (selected_index, _, _, oof_predictions) = best.context("M4 L2 grid is empty")?;
    let selected_l2 = config.l2_grid[selected_index];
    let oof_diagnostics =
        m4_probability_diagnostics(&oof_predictions, config.high_confidence_threshold)?;
    let development_model = fit_m4_model(
        &development_dataset_sha256,
        &development_rows,
        &fit_config(selected_l2, config),
    )?;
    Ok(M4DevelopmentTraining {
        development_event_ids,
        holdout_event_ids,
        development_dataset_sha256,
        selected_l2,
        folds,
        oof_predictions,
        oof_diagnostics,
        development_model,
    })
}

pub fn m4_preflight_blockers(
    dataset: &M4Dataset,
    config: &M4TrainingConfig,
) -> anyhow::Result<Vec<String>> {
    validate_m4_dataset(dataset)?;
    validate_config(config)?;
    let actual = sorted_events(&dataset.rows)?.len();
    let required = config.holdout_events + config.initial_training_events + 1;
    Ok(if actual < required {
        vec![format!(
            "insufficient_events_for_development_and_holdout:required={required}:actual={actual}"
        )]
    } else {
        Vec::new()
    })
}

fn validate_config(config: &M4TrainingConfig) -> anyhow::Result<()> {
    ensure!(
        config.holdout_events > 0
            && config.initial_training_events >= 2
            && config.fold_events > 0
            && config.embargo_events >= 1
            && config.l2_grid == FROZEN_L2_GRID
            && (0.5..1.0).contains(&config.high_confidence_threshold)
            && config.max_iterations > 0
            && config.convergence_tolerance.is_finite()
            && config.convergence_tolerance > 0.0,
        "invalid or non-frozen M4 training configuration"
    );
    Ok(())
}

fn sorted_events(rows: &[M4DatasetRow]) -> anyhow::Result<Vec<EventTime>> {
    let mut events = BTreeMap::<String, EventTime>::new();
    for row in rows {
        if let Some(event) = events.get_mut(&row.event_cluster_id) {
            ensure!(
                event.target_settlement_ms == row.target_settlement_ms,
                "M4 event target mismatch"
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
    let mut events = events.into_values().collect::<Vec<_>>();
    events.sort_by(|left, right| {
        left.target_settlement_ms
            .cmp(&right.target_settlement_ms)
            .then_with(|| left.id.cmp(&right.id))
    });
    Ok(events)
}

fn build_folds(
    events: &[EventTime],
    config: &M4TrainingConfig,
) -> anyhow::Result<Vec<M4WalkForwardFold>> {
    let mut folds = Vec::new();
    let mut validation_start = config.initial_training_events;
    while validation_start < events.len() {
        let validation_end = (validation_start + config.fold_events).min(events.len());
        let training_end = validation_start.saturating_sub(config.embargo_events);
        ensure!(training_end >= 2, "M4 fold training set is too small");
        let training = &events[..training_end];
        let validation = &events[validation_start..validation_end];
        let training_through_ms = training
            .iter()
            .map(|event| event.target_settlement_ms)
            .max()
            .context("M4 fold training events are empty")?;
        let validation_from_ms = validation
            .iter()
            .map(|event| event.first_observation_ms)
            .min()
            .context("M4 fold validation events are empty")?;
        ensure!(
            training_through_ms < validation_from_ms,
            "M4 fold violates settlement-before-observation causality"
        );
        folds.push(M4WalkForwardFold {
            training_event_ids: training.iter().map(|event| event.id.clone()).collect(),
            validation_event_ids: validation.iter().map(|event| event.id.clone()).collect(),
            training_through_ms,
            validation_from_ms,
        });
        validation_start = validation_end;
    }
    ensure!(!folds.is_empty(), "M4 walk-forward produced no folds");
    Ok(folds)
}

fn score_folds(
    all_rows: &[M4DatasetRow],
    folds: &[M4WalkForwardFold],
    l2: f64,
    config: &M4TrainingConfig,
    development_identity: &str,
) -> anyhow::Result<Vec<M4ScoredRow>> {
    let mut scored = Vec::new();
    for (fold_index, fold) in folds.iter().enumerate() {
        let training = rows_for_events(all_rows, &fold.training_event_ids);
        let validation = rows_for_events(all_rows, &fold.validation_event_ids);
        let fold_identity = format!("{development_identity}:fold:{fold_index}");
        let model = fit_m4_model(&fold_identity, &training, &fit_config(l2, config))?;
        for row in validation {
            let prediction = predict_m4_probability(&model, &row)?;
            scored.push(M4ScoredRow {
                event_cluster_id: row.event_cluster_id,
                phase: row.phase,
                observation_time_ms: row.observation_time_ms,
                target_settlement_ms: row.target_settlement_ms,
                up_probability: prediction.up_probability,
                actual_up: row.actual_up,
                event_weight: row.event_weight,
                session: row.session,
                volatility_regime: row.volatility_regime,
            });
        }
    }
    Ok(scored)
}

fn rows_for_events(rows: &[M4DatasetRow], event_ids: &[String]) -> Vec<M4DatasetRow> {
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

fn development_identity(rows: &[M4DatasetRow]) -> anyhow::Result<String> {
    #[derive(Serialize)]
    struct Identity<'a> {
        schema_version: &'static str,
        scope: &'static str,
        rows: &'a [M4DatasetRow],
    }
    let bytes = serde_json::to_vec(&Identity {
        schema_version: "ten-minute-m4-development-identity.v1",
        scope: "development_only",
        rows,
    })?;
    Ok(sha256_prefixed(&bytes))
}
