use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, ensure};
use chrono::{Timelike, Utc};
use serde::{Deserialize, Serialize};

use super::model::feature_values;
use super::{
    FrozenM2ProbabilityModel, M2Candidate, M2DatasetRow, M2ModelState, M2ProbabilityMetrics,
    candidate_feature_names, freeze_m2_model, m2_probability_metrics, predict_m2_probability,
};

#[derive(Debug, Clone, PartialEq)]
pub struct M2TrainingConfig {
    pub min_events: usize,
    pub initial_walk_forward_events: usize,
    pub walk_forward_fold_events: usize,
    pub embargo_events: usize,
    pub bootstrap_samples: usize,
    pub bootstrap_block_events: usize,
    pub high_confidence_threshold: f64,
    pub seed: u64,
    pub l2_grid: Vec<f64>,
    pub max_iterations: usize,
    pub convergence_tolerance: f64,
}

impl Default for M2TrainingConfig {
    fn default() -> Self {
        Self {
            min_events: 120,
            initial_walk_forward_events: 120,
            walk_forward_fold_events: 40,
            embargo_events: 1,
            bootstrap_samples: 2_000,
            bootstrap_block_events: 20,
            high_confidence_threshold: 0.65,
            seed: 7_341_991,
            l2_grid: vec![0.001, 0.003, 0.01, 0.03, 0.1, 0.3],
            max_iterations: 100,
            convergence_tolerance: 1e-8,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M2EventSplit {
    pub training_events: BTreeSet<String>,
    pub selection_events: BTreeSet<String>,
    pub holdout_events: BTreeSet<String>,
    pub embargoed_events: BTreeSet<String>,
    pub training_through_ms: i64,
    pub selection_from_ms: i64,
    pub selection_through_ms: i64,
    pub holdout_from_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M2WalkForwardFold {
    pub training_events: usize,
    pub validation_events: usize,
    pub training_through_ms: i64,
    pub validation_from_ms: i64,
    pub selected_l2: f64,
    pub metrics: M2ProbabilityMetrics,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M2Coverage {
    pub sessions: Vec<String>,
    pub volatility_regimes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M2CandidateTrainingReport {
    pub candidate: M2Candidate,
    pub discovery_events: usize,
    pub training_events: usize,
    pub selection_events: usize,
    pub holdout_events: usize,
    pub selected_l2: f64,
    pub selection_metrics: M2ProbabilityMetrics,
    pub holdout_metrics: M2ProbabilityMetrics,
    pub walk_forward_metrics: M2ProbabilityMetrics,
    pub walk_forward_folds: Vec<M2WalkForwardFold>,
    pub brier_improvement_ci95: (f64, f64),
    pub coverage: M2Coverage,
    pub state: M2ModelState,
    pub blockers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M2CandidateTrainingOutput {
    pub model: FrozenM2ProbabilityModel,
    pub report: M2CandidateTrainingReport,
}

#[derive(Debug, Clone, PartialEq)]
pub struct M2GateEvidence {
    pub independent_events: usize,
    pub brier: f64,
    pub log_loss: f64,
    pub brier_improvement_ci95: (f64, f64),
    pub calibration_intercept: f64,
    pub calibration_slope: f64,
    pub high_confidence_events: usize,
    pub high_confidence_error_rate: Option<f64>,
    pub sessions: Vec<String>,
    pub volatility_regimes: Vec<String>,
    pub sealed_future_oos: bool,
}

pub fn chronological_event_split(
    rows: &[M2DatasetRow],
    candidate: M2Candidate,
    training_events: usize,
    selection_events: usize,
    embargo_events: usize,
) -> anyhow::Result<M2EventSplit> {
    let events = sorted_candidate_events(rows, candidate)?;
    let needed = training_events + selection_events + embargo_events * 2 + 1;
    ensure!(
        events.len() >= needed,
        "M2 chronological split requires at least {needed} events"
    );
    let first_embargo_start = training_events;
    let selection_start = first_embargo_start + embargo_events;
    let second_embargo_start = selection_start + selection_events;
    let holdout_start = second_embargo_start + embargo_events;
    let training = &events[..training_events];
    let first_embargo = &events[first_embargo_start..selection_start];
    let selection = &events[selection_start..second_embargo_start];
    let second_embargo = &events[second_embargo_start..holdout_start];
    let holdout = &events[holdout_start..];
    let training_through_ms = training
        .iter()
        .map(|event| event.target_settlement_ms)
        .max()
        .context("M2 training split is empty")?;
    let selection_from_ms = selection
        .iter()
        .map(|event| event.observation_time_ms)
        .min()
        .context("M2 selection split is empty")?;
    let selection_through_ms = selection
        .iter()
        .map(|event| event.target_settlement_ms)
        .max()
        .context("M2 selection split is empty")?;
    let holdout_from_ms = holdout
        .iter()
        .map(|event| event.observation_time_ms)
        .min()
        .context("M2 holdout split is empty")?;
    ensure!(
        training_through_ms < selection_from_ms && selection_through_ms < holdout_from_ms,
        "M2 chronological split leaks settled labels across a boundary"
    );
    Ok(M2EventSplit {
        training_events: ids(training),
        selection_events: ids(selection),
        holdout_events: ids(holdout),
        embargoed_events: first_embargo
            .iter()
            .chain(second_embargo)
            .map(|event| event.event_cluster_id.clone())
            .collect(),
        training_through_ms,
        selection_from_ms,
        selection_through_ms,
        holdout_from_ms,
    })
}

pub fn train_m2_candidate(
    rows: &[M2DatasetRow],
    candidate: M2Candidate,
    protocol_hash: &str,
    config: &M2TrainingConfig,
) -> anyhow::Result<M2CandidateTrainingOutput> {
    validate_config(config)?;
    let eligible = eligible_rows(rows, candidate)?;
    ensure!(
        eligible.len() >= config.min_events,
        "M2 candidate requires at least {} independent events",
        config.min_events
    );
    let training_events = eligible.len() * 3 / 5;
    let selection_events = eligible.len() / 5;
    let split = chronological_event_split(
        &eligible,
        candidate,
        training_events,
        selection_events,
        config.embargo_events,
    )?;
    let training = rows_for_ids(&eligible, &split.training_events);
    let selection = rows_for_ids(&eligible, &split.selection_events);
    let holdout = rows_for_ids(&eligible, &split.holdout_events);
    let (selected_l2, selection_metrics) =
        select_l2(&training, &selection, candidate, protocol_hash, config)?;
    let mut evaluation_training = training.clone();
    evaluation_training.extend(selection.iter().cloned());
    evaluation_training.sort_by_key(|row| row.target_settlement_ms);
    let evaluation_model = fit_candidate_model(
        &evaluation_training,
        candidate,
        protocol_hash,
        selected_l2,
        config,
    )?;
    let holdout_predictions = predict_rows(&evaluation_model, &holdout)?;
    let holdout_metrics =
        m2_probability_metrics(&holdout_predictions, config.high_confidence_threshold)?;
    let (walk_forward_predictions, walk_forward_folds) =
        expanding_walk_forward(&eligible, candidate, protocol_hash, config)?;
    let walk_forward_metrics =
        m2_probability_metrics(&walk_forward_predictions, config.high_confidence_threshold)?;
    let brier_improvement_ci95 = bootstrap_brier_improvement_ci(
        &walk_forward_predictions,
        config.bootstrap_samples,
        config.bootstrap_block_events,
        config.seed,
    )?;
    let predicted_times = walk_forward_predictions
        .iter()
        .map(|(timestamp, _, _)| *timestamp)
        .collect::<BTreeSet<_>>();
    let predicted_rows = eligible
        .iter()
        .filter(|row| predicted_times.contains(&row.observation_time_ms))
        .cloned()
        .collect::<Vec<_>>();
    let coverage = coverage(&predicted_rows);
    let blockers = m2_release_blockers(&M2GateEvidence {
        independent_events: walk_forward_metrics.events,
        brier: walk_forward_metrics.brier,
        log_loss: walk_forward_metrics.log_loss,
        brier_improvement_ci95,
        calibration_intercept: walk_forward_metrics.calibration_intercept,
        calibration_slope: walk_forward_metrics.calibration_slope,
        high_confidence_events: walk_forward_metrics.high_confidence_events,
        high_confidence_error_rate: walk_forward_metrics.high_confidence_error_rate,
        sessions: coverage.sessions.clone(),
        volatility_regimes: coverage.volatility_regimes.clone(),
        sealed_future_oos: false,
    });
    let state = if walk_forward_metrics.brier >= 0.25
        || walk_forward_metrics.log_loss >= std::f64::consts::LN_2
    {
        M2ModelState::ResearchRejected
    } else {
        M2ModelState::CollectingOos
    };
    let mut model = fit_candidate_model(&eligible, candidate, protocol_hash, selected_l2, config)?;
    model.state = state;
    model.blockers = blockers.clone();
    model.actionable = false;
    Ok(M2CandidateTrainingOutput {
        model,
        report: M2CandidateTrainingReport {
            candidate,
            discovery_events: eligible.len(),
            training_events: training.len(),
            selection_events: selection.len(),
            holdout_events: holdout.len(),
            selected_l2,
            selection_metrics,
            holdout_metrics,
            walk_forward_metrics,
            walk_forward_folds,
            brier_improvement_ci95,
            coverage,
            state,
            blockers,
        },
    })
}

pub fn m2_release_blockers(evidence: &M2GateEvidence) -> Vec<String> {
    let mut blockers = Vec::new();
    if evidence.independent_events < 1_000 {
        blockers.push("insufficient_independent_events".to_string());
    }
    if evidence.brier >= 0.25 {
        blockers.push("brier_not_better_than_half".to_string());
    }
    if evidence.log_loss >= std::f64::consts::LN_2 {
        blockers.push("log_loss_not_better_than_half".to_string());
    }
    if evidence.brier_improvement_ci95.0 <= 0.0 {
        blockers.push("brier_improvement_interval_crosses_zero".to_string());
    }
    if evidence.calibration_intercept.abs() > 0.1 {
        blockers.push("calibration_intercept_out_of_range".to_string());
    }
    if !(0.8..=1.2).contains(&evidence.calibration_slope) {
        blockers.push("calibration_slope_out_of_range".to_string());
    }
    if evidence.high_confidence_events >= 20
        && evidence
            .high_confidence_error_rate
            .is_some_and(|rate| rate > 0.20)
    {
        blockers.push("high_confidence_error_rate_too_high".to_string());
    }
    if evidence.sessions.len() < 2 {
        blockers.push("insufficient_session_coverage".to_string());
    }
    if evidence.volatility_regimes.len() < 2 {
        blockers.push("insufficient_volatility_regime_coverage".to_string());
    }
    if !evidence.sealed_future_oos {
        blockers.push("historical_discovery_not_sealed_oos".to_string());
    }
    blockers
}

#[derive(Debug, Clone)]
struct EventTime {
    event_cluster_id: String,
    observation_time_ms: i64,
    target_settlement_ms: i64,
}

fn sorted_candidate_events(
    rows: &[M2DatasetRow],
    candidate: M2Candidate,
) -> anyhow::Result<Vec<EventTime>> {
    let mut events = BTreeMap::<String, EventTime>::new();
    for row in rows.iter().filter(|row| row.phase == candidate.phase()) {
        if feature_values(candidate, row).is_err() {
            continue;
        }
        events
            .entry(row.event_cluster_id.clone())
            .and_modify(|event| {
                event.observation_time_ms = event.observation_time_ms.min(row.observation_time_ms);
                event.target_settlement_ms =
                    event.target_settlement_ms.max(row.target_settlement_ms);
            })
            .or_insert_with(|| EventTime {
                event_cluster_id: row.event_cluster_id.clone(),
                observation_time_ms: row.observation_time_ms,
                target_settlement_ms: row.target_settlement_ms,
            });
    }
    let mut events = events.into_values().collect::<Vec<_>>();
    events.sort_by(|left, right| {
        left.target_settlement_ms
            .cmp(&right.target_settlement_ms)
            .then_with(|| left.event_cluster_id.cmp(&right.event_cluster_id))
    });
    ensure!(!events.is_empty(), "M2 candidate has no eligible events");
    Ok(events)
}

fn eligible_rows(
    rows: &[M2DatasetRow],
    candidate: M2Candidate,
) -> anyhow::Result<Vec<M2DatasetRow>> {
    let events = sorted_candidate_events(rows, candidate)?;
    let by_id = rows
        .iter()
        .filter(|row| row.phase == candidate.phase() && feature_values(candidate, row).is_ok())
        .map(|row| (row.event_cluster_id.as_str(), row))
        .collect::<BTreeMap<_, _>>();
    Ok(events
        .iter()
        .filter_map(|event| {
            by_id
                .get(event.event_cluster_id.as_str())
                .map(|row| (*row).clone())
        })
        .collect())
}

fn ids(events: &[EventTime]) -> BTreeSet<String> {
    events
        .iter()
        .map(|event| event.event_cluster_id.clone())
        .collect()
}

fn rows_for_ids(rows: &[M2DatasetRow], ids: &BTreeSet<String>) -> Vec<M2DatasetRow> {
    rows.iter()
        .filter(|row| ids.contains(&row.event_cluster_id))
        .cloned()
        .collect()
}

fn select_l2(
    training: &[M2DatasetRow],
    selection: &[M2DatasetRow],
    candidate: M2Candidate,
    protocol_hash: &str,
    config: &M2TrainingConfig,
) -> anyhow::Result<(f64, M2ProbabilityMetrics)> {
    let mut best = None::<(f64, M2ProbabilityMetrics)>;
    for l2 in &config.l2_grid {
        let model = fit_candidate_model(training, candidate, protocol_hash, *l2, config)?;
        let predictions = predict_rows(&model, selection)?;
        let metrics = m2_probability_metrics(&predictions, config.high_confidence_threshold)?;
        let replace = best.as_ref().is_none_or(|(_, current)| {
            (metrics.brier, metrics.log_loss) < (current.brier, current.log_loss)
        });
        if replace {
            best = Some((*l2, metrics));
        }
    }
    best.context("M2 L2 grid is empty")
}

fn fit_candidate_model(
    rows: &[M2DatasetRow],
    candidate: M2Candidate,
    protocol_hash: &str,
    l2_penalty: f64,
    config: &M2TrainingConfig,
) -> anyhow::Result<FrozenM2ProbabilityModel> {
    let trained_through_ms = rows
        .iter()
        .map(|row| row.target_settlement_ms)
        .max()
        .context("M2 training rows are empty")?;
    let width = candidate_feature_names(candidate).len() + 1;
    let preprocessing = freeze_m2_model(
        candidate,
        protocol_hash,
        trained_through_ms,
        rows,
        vec![0.0; width],
        l2_penalty,
    )?;
    let design = rows
        .iter()
        .map(|row| {
            let values = feature_values(candidate, row)?;
            let mut encoded = vec![1.0];
            encoded.extend(
                values
                    .iter()
                    .zip(&preprocessing.feature_means)
                    .zip(&preprocessing.feature_scales)
                    .map(|((value, mean), scale)| (value - mean) / scale),
            );
            Ok(encoded)
        })
        .collect::<anyhow::Result<Vec<Vec<f64>>>>()?;
    let outcomes = rows
        .iter()
        .map(|row| f64::from(row.actual_up))
        .collect::<Vec<_>>();
    let coefficients = fit_logistic(&design, &outcomes, l2_penalty, config)?;
    freeze_m2_model(
        candidate,
        protocol_hash,
        trained_through_ms,
        rows,
        coefficients,
        l2_penalty,
    )
}

fn predict_rows(
    model: &FrozenM2ProbabilityModel,
    rows: &[M2DatasetRow],
) -> anyhow::Result<Vec<(i64, f64, bool)>> {
    rows.iter()
        .map(|row| {
            let prediction = predict_m2_probability(model, row)?;
            Ok((
                row.observation_time_ms,
                prediction.up_probability,
                row.actual_up,
            ))
        })
        .collect()
}

fn expanding_walk_forward(
    rows: &[M2DatasetRow],
    candidate: M2Candidate,
    protocol_hash: &str,
    config: &M2TrainingConfig,
) -> anyhow::Result<(Vec<(i64, f64, bool)>, Vec<M2WalkForwardFold>)> {
    ensure!(
        rows.len() > config.initial_walk_forward_events,
        "M2 walk-forward has no future events"
    );
    let mut predictions = Vec::new();
    let mut folds = Vec::new();
    let mut validation_start = config.initial_walk_forward_events;
    while validation_start < rows.len() {
        let validation_end = (validation_start + config.walk_forward_fold_events).min(rows.len());
        let past = &rows[..validation_start];
        let inner_selection = (past.len() / 5).max(1);
        let inner_training_end = past
            .len()
            .saturating_sub(inner_selection + config.embargo_events);
        ensure!(
            inner_training_end >= 2,
            "M2 inner training split is too small"
        );
        let training = &past[..inner_training_end];
        let selection = &past[inner_training_end + config.embargo_events..];
        let (l2, _) = select_l2(training, selection, candidate, protocol_hash, config)?;
        let model = fit_candidate_model(past, candidate, protocol_hash, l2, config)?;
        let validation = &rows[validation_start..validation_end];
        let training_through_ms = past
            .iter()
            .map(|row| row.target_settlement_ms)
            .max()
            .context("M2 walk-forward training is empty")?;
        let validation_from_ms = validation
            .iter()
            .map(|row| row.observation_time_ms)
            .min()
            .context("M2 walk-forward validation is empty")?;
        ensure!(
            training_through_ms < validation_from_ms,
            "M2 walk-forward validation is not strictly after training labels"
        );
        let fold_predictions = predict_rows(&model, validation)?;
        let metrics = m2_probability_metrics(&fold_predictions, config.high_confidence_threshold)?;
        folds.push(M2WalkForwardFold {
            training_events: past.len(),
            validation_events: validation.len(),
            training_through_ms,
            validation_from_ms,
            selected_l2: l2,
            metrics,
        });
        predictions.extend(fold_predictions);
        validation_start = validation_end;
    }
    Ok((predictions, folds))
}

fn fit_logistic(
    design: &[Vec<f64>],
    outcomes: &[f64],
    l2_penalty: f64,
    config: &M2TrainingConfig,
) -> anyhow::Result<Vec<f64>> {
    ensure!(
        !design.is_empty() && design.len() == outcomes.len(),
        "invalid M2 logistic matrix"
    );
    let width = design[0].len();
    ensure!(
        width > 0 && design.iter().all(|row| row.len() == width),
        "ragged M2 logistic matrix"
    );
    let base_rate = outcomes.iter().sum::<f64>() / outcomes.len() as f64;
    let rate = base_rate.clamp(1e-6, 1.0 - 1e-6);
    let mut coefficients = vec![0.0; width];
    coefficients[0] = (rate / (1.0 - rate)).ln();
    for _ in 0..config.max_iterations {
        let mut gradient = vec![0.0; width];
        let mut hessian = vec![vec![0.0; width]; width];
        for (row, outcome) in design.iter().zip(outcomes) {
            let probability = sigmoid(dot(row, &coefficients));
            let residual = probability - outcome;
            let curvature = (probability * (1.0 - probability)).max(1e-9);
            for column in 0..width {
                gradient[column] += residual * row[column] / design.len() as f64;
                for other in 0..width {
                    hessian[column][other] +=
                        curvature * row[column] * row[other] / design.len() as f64;
                }
            }
        }
        for column in 1..width {
            gradient[column] += l2_penalty * coefficients[column];
            hessian[column][column] += l2_penalty;
        }
        for column in 0..width {
            hessian[column][column] += 1e-8;
        }
        let delta = solve_linear_system(hessian, gradient)?;
        let max_delta = delta.iter().map(|value| value.abs()).fold(0.0, f64::max);
        for (coefficient, delta) in coefficients.iter_mut().zip(delta) {
            *coefficient -= delta.clamp(-5.0, 5.0);
        }
        ensure!(
            coefficients.iter().all(|value| value.is_finite()),
            "M2 logistic coefficients became non-finite"
        );
        if max_delta <= config.convergence_tolerance {
            return Ok(coefficients);
        }
    }
    anyhow::bail!("M2 logistic optimizer did not converge")
}

fn solve_linear_system(mut matrix: Vec<Vec<f64>>, mut rhs: Vec<f64>) -> anyhow::Result<Vec<f64>> {
    for pivot in 0..rhs.len() {
        let best = (pivot..rhs.len())
            .max_by(|left, right| {
                matrix[*left][pivot]
                    .abs()
                    .total_cmp(&matrix[*right][pivot].abs())
            })
            .context("empty M2 linear system")?;
        ensure!(
            matrix[best][pivot].abs() > 1e-12,
            "singular M2 logistic Hessian"
        );
        matrix.swap(pivot, best);
        rhs.swap(pivot, best);
        let divisor = matrix[pivot][pivot];
        for column in pivot..rhs.len() {
            matrix[pivot][column] /= divisor;
        }
        rhs[pivot] /= divisor;
        for row in 0..rhs.len() {
            if row == pivot {
                continue;
            }
            let factor = matrix[row][pivot];
            for column in pivot..rhs.len() {
                matrix[row][column] -= factor * matrix[pivot][column];
            }
            rhs[row] -= factor * rhs[pivot];
        }
    }
    Ok(rhs)
}

fn bootstrap_brier_improvement_ci(
    predictions: &[(i64, f64, bool)],
    samples: usize,
    block_events: usize,
    seed: u64,
) -> anyhow::Result<(f64, f64)> {
    ensure!(
        samples >= 20 && block_events > 0,
        "invalid M2 bootstrap configuration"
    );
    let improvements = predictions
        .iter()
        .map(|(_, probability, actual)| 0.25 - (probability - f64::from(*actual)).powi(2))
        .collect::<Vec<_>>();
    let blocks = improvements.chunks(block_events).collect::<Vec<_>>();
    ensure!(!blocks.is_empty(), "M2 bootstrap has no blocks");
    let mut rng_state = seed;
    let mut means = Vec::with_capacity(samples);
    for _ in 0..samples {
        let mut sum = 0.0;
        let mut count = 0;
        while count < improvements.len() {
            let block = blocks[next_index(&mut rng_state, blocks.len())];
            for value in block {
                if count == improvements.len() {
                    break;
                }
                sum += value;
                count += 1;
            }
        }
        means.push(sum / count as f64);
    }
    means.sort_by(f64::total_cmp);
    Ok((quantile(&means, 0.025), quantile(&means, 0.975)))
}

fn coverage(rows: &[M2DatasetRow]) -> M2Coverage {
    let sessions = rows
        .iter()
        .filter_map(|row| chrono::DateTime::<Utc>::from_timestamp_millis(row.observation_time_ms))
        .map(|time| match time.hour() {
            0..=7 => "asia",
            8..=15 => "eu",
            _ => "us",
        })
        .map(str::to_string)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let volatility_regimes = rows
        .iter()
        .map(|row| {
            if row.m0_remaining_volatility_bps < 15.0 {
                "low"
            } else if row.m0_remaining_volatility_bps < 30.0 {
                "medium"
            } else {
                "high"
            }
        })
        .map(str::to_string)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    M2Coverage {
        sessions,
        volatility_regimes,
    }
}

fn validate_config(config: &M2TrainingConfig) -> anyhow::Result<()> {
    ensure!(
        config.min_events >= 10
            && config.initial_walk_forward_events >= 5
            && config.walk_forward_fold_events > 0
            && config.bootstrap_samples >= 20
            && config.bootstrap_block_events > 0
            && (0.5..1.0).contains(&config.high_confidence_threshold)
            && !config.l2_grid.is_empty()
            && config
                .l2_grid
                .iter()
                .all(|value| value.is_finite() && *value >= 0.0)
            && config.max_iterations > 0
            && config.convergence_tolerance > 0.0,
        "invalid M2 training configuration"
    );
    Ok(())
}

fn dot(left: &[f64], right: &[f64]) -> f64 {
    left.iter()
        .zip(right)
        .map(|(left, right)| left * right)
        .sum()
}

fn sigmoid(value: f64) -> f64 {
    let value = value.clamp(-35.0, 35.0);
    if value >= 0.0 {
        1.0 / (1.0 + (-value).exp())
    } else {
        let exp = value.exp();
        exp / (1.0 + exp)
    }
}

fn quantile(values: &[f64], probability: f64) -> f64 {
    if values.len() == 1 {
        return values[0];
    }
    let position = probability * (values.len() - 1) as f64;
    let lower = position.floor() as usize;
    let upper = position.ceil() as usize;
    if lower == upper {
        values[lower]
    } else {
        let weight = position - lower as f64;
        values[lower] * (1.0 - weight) + values[upper] * weight
    }
}

fn next_index(state: &mut u64, upper: usize) -> usize {
    *state = state
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(1_442_695_040_888_963_407);
    ((*state >> 32) as usize) % upper
}
