use std::collections::BTreeSet;

use anyhow::Context;
use serde::{Deserialize, Serialize};

use crate::research::ten_minute_m2::M2Phase;

use super::{
    M4Dataset, M4DatasetRow, M4DevelopmentTraining, M4FitConfig, M4ProbabilityDiagnostics,
    M4ScoredRow, M4TrainingConfig, fit_m4_model, m4_probability_diagnostics,
    predict_m4_probability, train_m4_development,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum M4PhaseStructure {
    Shared,
    PhaseIntercept,
    PhaseInterceptZSlope,
}

impl M4PhaseStructure {
    pub const ALL: [Self; 3] = [
        Self::Shared,
        Self::PhaseIntercept,
        Self::PhaseInterceptZSlope,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Shared => "shared",
            Self::PhaseIntercept => "phase_intercept",
            Self::PhaseInterceptZSlope => "phase_intercept_z_slope",
        }
    }

    pub const fn active_feature_indices(self) -> &'static [usize] {
        match self {
            Self::Shared => &[0, 1, 5],
            Self::PhaseIntercept => &[0, 1, 2, 5],
            Self::PhaseInterceptZSlope => &[0, 1, 2, 3, 5],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4PhaseStructureResult {
    pub structure: M4PhaseStructure,
    pub selected_l2: f64,
    pub diagnostics: M4ProbabilityDiagnostics,
    pub fold_diagnostics: Vec<M4ProbabilityDiagnostics>,
    pub oof_predictions: Vec<M4ScoredRow>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4PhaseStructureComparison {
    pub source_dataset_sha256: String,
    pub development_dataset_sha256: String,
    pub development_events: usize,
    pub holdout_event_ids: Vec<String>,
    pub fold_count: usize,
    pub incumbent_selected_l2: f64,
    pub incumbent_diagnostics: M4ProbabilityDiagnostics,
    pub incumbent_oof_predictions: Vec<M4ScoredRow>,
    pub results: Vec<M4PhaseStructureResult>,
    pub actionable: bool,
}

pub fn compare_m4_phase_structures(
    dataset: &M4Dataset,
    config: &M4TrainingConfig,
) -> anyhow::Result<M4PhaseStructureComparison> {
    let incumbent = train_m4_development(dataset, config)?;
    let mut results = Vec::with_capacity(M4PhaseStructure::ALL.len());
    for structure in M4PhaseStructure::ALL {
        results.push(select_structure(dataset, &incumbent, config, structure)?);
    }
    ensure_matching_oof_keys(&incumbent.oof_predictions, &results)?;
    Ok(M4PhaseStructureComparison {
        source_dataset_sha256: dataset.dataset_sha256.clone(),
        development_dataset_sha256: incumbent.development_dataset_sha256,
        development_events: incumbent.development_event_ids.len(),
        holdout_event_ids: incumbent.holdout_event_ids,
        fold_count: incumbent.folds.len(),
        incumbent_selected_l2: incumbent.selected_l2,
        incumbent_diagnostics: incumbent.oof_diagnostics,
        incumbent_oof_predictions: incumbent.oof_predictions,
        results,
        actionable: false,
    })
}

fn select_structure(
    dataset: &M4Dataset,
    training: &M4DevelopmentTraining,
    config: &M4TrainingConfig,
    structure: M4PhaseStructure,
) -> anyhow::Result<M4PhaseStructureResult> {
    let mut best = None::<(usize, M4PhaseStructureResult)>;
    for (index, l2) in config.l2_grid.iter().copied().enumerate() {
        let (oof_predictions, fold_diagnostics) =
            score_structure(dataset, training, config, structure, l2)?;
        let diagnostics =
            m4_probability_diagnostics(&oof_predictions, config.high_confidence_threshold)?;
        let candidate = M4PhaseStructureResult {
            structure,
            selected_l2: l2,
            diagnostics,
            fold_diagnostics,
            oof_predictions,
        };
        let replace = best.as_ref().is_none_or(|(current_index, current)| {
            (
                candidate.diagnostics.overall.log_loss,
                candidate.diagnostics.overall.brier,
                index,
            ) < (
                current.diagnostics.overall.log_loss,
                current.diagnostics.overall.brier,
                *current_index,
            )
        });
        if replace {
            best = Some((index, candidate));
        }
    }
    best.map(|(_, result)| result)
        .context("M4 phase-structure L2 grid is empty")
}

fn score_structure(
    dataset: &M4Dataset,
    training: &M4DevelopmentTraining,
    config: &M4TrainingConfig,
    structure: M4PhaseStructure,
    l2: f64,
) -> anyhow::Result<(Vec<M4ScoredRow>, Vec<M4ProbabilityDiagnostics>)> {
    let mut oof_predictions = Vec::new();
    let mut fold_diagnostics = Vec::with_capacity(training.folds.len());
    for (fold_index, fold) in training.folds.iter().enumerate() {
        let train_rows = projected_rows(&dataset.rows, &fold.training_event_ids, structure);
        let validation_rows = projected_rows(&dataset.rows, &fold.validation_event_ids, structure);
        let model = fit_m4_model(
            &format!(
                "sha256:{}:{}:{fold_index}:{l2}",
                training.development_dataset_sha256,
                structure.name()
            ),
            &train_rows,
            &M4FitConfig {
                l2_penalty: l2,
                max_iterations: config.max_iterations,
                convergence_tolerance: config.convergence_tolerance,
                ..M4FitConfig::default()
            },
        )?;
        let mut fold_predictions = validation_rows
            .iter()
            .map(|row| {
                let up_probability = predict_m4_probability(&model, row)?.up_probability;
                Ok(M4ScoredRow {
                    event_cluster_id: row.event_cluster_id.clone(),
                    phase: row.phase,
                    observation_time_ms: row.observation_time_ms,
                    target_settlement_ms: row.target_settlement_ms,
                    up_probability,
                    actual_up: row.actual_up,
                    event_weight: row.event_weight,
                    session: row.session.clone(),
                    volatility_regime: row.volatility_regime.clone(),
                })
            })
            .collect::<anyhow::Result<Vec<_>>>()?;
        sort_scored(&mut fold_predictions);
        fold_diagnostics.push(m4_probability_diagnostics(
            &fold_predictions,
            config.high_confidence_threshold,
        )?);
        oof_predictions.extend(fold_predictions);
    }
    sort_scored(&mut oof_predictions);
    Ok((oof_predictions, fold_diagnostics))
}

fn projected_rows(
    rows: &[M4DatasetRow],
    event_ids: &[String],
    structure: M4PhaseStructure,
) -> Vec<M4DatasetRow> {
    let event_ids = event_ids
        .iter()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    rows.iter()
        .filter(|row| event_ids.contains(row.event_cluster_id.as_str()))
        .map(|row| {
            let mut projected = row.clone();
            for index in 0..projected.features.len() {
                if !structure.active_feature_indices().contains(&index) {
                    projected.features[index] = 0.0;
                }
            }
            projected
        })
        .collect()
}

fn ensure_matching_oof_keys(
    incumbent: &[M4ScoredRow],
    results: &[M4PhaseStructureResult],
) -> anyhow::Result<()> {
    let incumbent = scored_keys(incumbent);
    for result in results {
        anyhow::ensure!(
            scored_keys(&result.oof_predictions) == incumbent,
            "M4 phase-structure OOF keys differ from incumbent"
        );
    }
    Ok(())
}

fn scored_keys(rows: &[M4ScoredRow]) -> BTreeSet<(String, M2Phase, i64, i64)> {
    rows.iter()
        .map(|row| {
            (
                row.event_cluster_id.clone(),
                row.phase,
                row.observation_time_ms,
                row.target_settlement_ms,
            )
        })
        .collect()
}

fn sort_scored(rows: &mut [M4ScoredRow]) {
    rows.sort_by(|left, right| {
        left.target_settlement_ms
            .cmp(&right.target_settlement_ms)
            .then_with(|| left.event_cluster_id.cmp(&right.event_cluster_id))
            .then_with(|| left.phase.cmp(&right.phase))
            .then_with(|| left.observation_time_ms.cmp(&right.observation_time_ms))
    });
}
