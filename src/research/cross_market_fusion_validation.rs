use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, ensure};

use crate::{
    alpha::sigmoid,
    event_contract::{EventContractPayoff, EventOutcome},
    features::poly_two_leg_time::SamplePhase,
};

pub const FUSION_BENCHMARK_FEATURE_ALLOWLIST: [&str; 9] = [
    "sample_phase",
    "poly_up_probability",
    "binance_up_probability",
    "logit_probability_gap",
    "gap_change_10s",
    "gap_change_30s",
    "quote_age_ms",
    "spread",
    "volatility_bucket",
];

#[derive(Debug, Clone, PartialEq)]
pub struct FusionBenchmarkFeaturesV1 {
    pub sample_phase: SamplePhase,
    pub poly_up_probability: f64,
    pub binance_up_probability: f64,
    pub logit_probability_gap: f64,
    pub gap_change_10s: f64,
    pub gap_change_30s: f64,
    pub quote_age_ms: i64,
    pub spread: f64,
    pub volatility_bucket: u8,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FusionBenchmarkExample {
    pub event_id: String,
    pub observation_id: String,
    pub sample_time_ms: i64,
    pub target_markout_ms: i64,
    pub actual_up: bool,
    pub features: FusionBenchmarkFeaturesV1,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FusionBenchmarkPrediction {
    pub observation_id: String,
    pub up_probability: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FusionValidationRow {
    pub event_id: String,
    pub observation_id: String,
    pub phase: SamplePhase,
    pub sample_time_ms: i64,
    pub target_markout_ms: i64,
    pub actual_up: bool,
    pub base_rate_up_probability: f64,
    pub poly_up_probability: f64,
    pub binance_up_probability: f64,
    pub logistic_up_probability: f64,
    pub fused_up_probability: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChronologicalFusionSplit {
    pub training_events: BTreeSet<String>,
    pub validation_events: BTreeSet<String>,
    pub training_through_ms: i64,
    pub validation_from_ms: i64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ProbabilityValidationMetrics {
    pub brier: f64,
    pub log_loss: f64,
    pub ece: f64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct FusionValidationSummary {
    pub independent_events: usize,
    pub rows: usize,
    pub fused: ProbabilityValidationMetrics,
    pub base_rate: ProbabilityValidationMetrics,
    pub poly_only: ProbabilityValidationMetrics,
    pub binance_only: ProbabilityValidationMetrics,
    pub logistic: ProbabilityValidationMetrics,
    pub calibration_slope: Option<f64>,
    pub calibration_intercept: Option<f64>,
    pub event_payoff_ev: Option<f64>,
    pub event_payoff_ev_ci_lower: Option<f64>,
    pub event_payoff_ev_ci_upper: Option<f64>,
    pub shadow_actionable: bool,
    pub blockers: Vec<String>,
}

pub fn chronological_event_split(
    rows: &[FusionValidationRow],
    training_fraction: f64,
) -> anyhow::Result<ChronologicalFusionSplit> {
    ensure!(
        training_fraction.is_finite() && training_fraction > 0.0 && training_fraction < 1.0,
        "training fraction must be inside (0, 1)"
    );
    let mut events = BTreeMap::<String, (i64, i64)>::new();
    for row in rows {
        let entry = events
            .entry(row.event_id.clone())
            .or_insert((row.sample_time_ms, row.target_markout_ms));
        entry.0 = entry.0.min(row.sample_time_ms);
        entry.1 = entry.1.max(row.target_markout_ms);
    }
    ensure!(events.len() >= 2, "at least two events are required");
    let mut events = events.into_iter().collect::<Vec<_>>();
    events.sort_by_key(|(_, (sample_time_ms, _))| *sample_time_ms);
    let split_index =
        ((events.len() as f64 * training_fraction).floor() as usize).clamp(1, events.len() - 1);
    let training = &events[..split_index];
    let validation = &events[split_index..];
    let training_through_ms = training
        .iter()
        .map(|(_, (_, target_ms))| *target_ms)
        .max()
        .context("training events are empty")?;
    let validation_from_ms = validation
        .iter()
        .map(|(_, (sample_ms, _))| *sample_ms)
        .min()
        .context("validation events are empty")?;
    ensure!(
        training_through_ms < validation_from_ms,
        "training settlement is not strictly prior to validation"
    );
    Ok(ChronologicalFusionSplit {
        training_events: training
            .iter()
            .map(|(event_id, _)| event_id.clone())
            .collect(),
        validation_events: validation
            .iter()
            .map(|(event_id, _)| event_id.clone())
            .collect(),
        training_through_ms,
        validation_from_ms,
    })
}

pub fn event_group_weights(rows: &[FusionValidationRow]) -> Vec<f64> {
    grouped_weights(rows.iter().map(|row| row.event_id.as_str()))
}

pub fn fit_logistic_benchmark(
    training: &[FusionBenchmarkExample],
    validation: &[FusionBenchmarkExample],
) -> anyhow::Result<Vec<FusionBenchmarkPrediction>> {
    ensure!(!training.is_empty(), "benchmark training rows are empty");
    ensure!(
        !validation.is_empty(),
        "benchmark validation rows are empty"
    );
    let training_events = training
        .iter()
        .map(|row| row.event_id.as_str())
        .collect::<BTreeSet<_>>();
    let validation_events = validation
        .iter()
        .map(|row| row.event_id.as_str())
        .collect::<BTreeSet<_>>();
    ensure!(
        training_events.is_disjoint(&validation_events),
        "benchmark event groups overlap"
    );
    let trained_through_ms = training
        .iter()
        .map(|row| row.target_markout_ms)
        .max()
        .context("benchmark training rows are empty")?;
    let validation_from_ms = validation
        .iter()
        .map(|row| row.sample_time_ms)
        .min()
        .context("benchmark validation rows are empty")?;
    ensure!(
        trained_through_ms < validation_from_ms,
        "benchmark training is not strictly prior to validation"
    );

    let raw_training = training
        .iter()
        .map(|row| benchmark_vector(&row.features))
        .collect::<anyhow::Result<Vec<_>>>()?;
    let raw_validation = validation
        .iter()
        .map(|row| benchmark_vector(&row.features))
        .collect::<anyhow::Result<Vec<_>>>()?;
    let (centers, scales) = feature_scaling(&raw_training);
    let training_vectors = raw_training
        .iter()
        .map(|values| standardized_vector(values, &centers, &scales))
        .collect::<Vec<_>>();
    let validation_vectors = raw_validation
        .iter()
        .map(|values| standardized_vector(values, &centers, &scales))
        .collect::<Vec<_>>();
    let row_weights = grouped_weights(training.iter().map(|row| row.event_id.as_str()));
    let coefficients = fit_logistic_coefficients(training, &training_vectors, &row_weights);

    Ok(validation
        .iter()
        .zip(validation_vectors)
        .map(|(row, vector)| FusionBenchmarkPrediction {
            observation_id: row.observation_id.clone(),
            up_probability: sigmoid(dot(&coefficients, &vector)),
        })
        .collect())
}

pub fn evaluate_future_fusion_validation(
    rows: &[FusionValidationRow],
    model_trained_through_ms: i64,
    min_independent_events: usize,
    bootstrap_iterations: usize,
) -> FusionValidationSummary {
    let eligible = rows
        .iter()
        .filter(|row| {
            row.sample_time_ms > model_trained_through_ms
                && row.target_markout_ms >= row.sample_time_ms
                && row.event_id.len() > 0
                && all_probabilities_valid(row)
        })
        .cloned()
        .collect::<Vec<_>>();
    let weights = event_group_weights(&eligible);
    let independent_events = eligible
        .iter()
        .map(|row| row.event_id.as_str())
        .collect::<BTreeSet<_>>()
        .len();
    let fused = probability_metrics(&eligible, &weights, |row| row.fused_up_probability);
    let base_rate = probability_metrics(&eligible, &weights, |row| row.base_rate_up_probability);
    let poly_only = probability_metrics(&eligible, &weights, |row| row.poly_up_probability);
    let binance_only = probability_metrics(&eligible, &weights, |row| row.binance_up_probability);
    let logistic = probability_metrics(&eligible, &weights, |row| row.logistic_up_probability);
    let (calibration_intercept, calibration_slope) = fit_calibration(&eligible, &weights);
    let event_returns = event_payoff_returns(&eligible);
    let event_payoff_ev = mean(&event_returns);
    let (event_payoff_ev_ci_lower, event_payoff_ev_ci_upper) =
        bootstrap_mean_interval(&event_returns, bootstrap_iterations);
    let mut blockers = Vec::new();
    if independent_events < min_independent_events {
        blockers.push(format!("events<{min_independent_events}"));
    }
    if fused.brier >= base_rate.brier {
        blockers.push("fused_brier_not_better_than_base_rate".to_string());
    }
    if fused.brier >= poly_only.brier {
        blockers.push("fused_brier_not_better_than_poly".to_string());
    }
    if fused.brier >= binance_only.brier {
        blockers.push("fused_brier_not_better_than_binance".to_string());
    }
    if fused.brier >= logistic.brier {
        blockers.push("fused_brier_not_better_than_logistic".to_string());
    }
    if event_payoff_ev_ci_lower.is_none_or(|lower| lower <= 0.0) {
        blockers.push("event_payoff_ev_ci_not_positive".to_string());
    }
    blockers.sort();
    blockers.dedup();
    FusionValidationSummary {
        independent_events,
        rows: eligible.len(),
        fused,
        base_rate,
        poly_only,
        binance_only,
        logistic,
        calibration_slope,
        calibration_intercept,
        event_payoff_ev,
        event_payoff_ev_ci_lower,
        event_payoff_ev_ci_upper,
        shadow_actionable: blockers.is_empty(),
        blockers,
    }
}

fn benchmark_vector(features: &FusionBenchmarkFeaturesV1) -> anyhow::Result<Vec<f64>> {
    let values = vec![
        phase_rank(features.sample_phase) as f64 / 3.0,
        features.poly_up_probability,
        features.binance_up_probability,
        features.logit_probability_gap,
        features.gap_change_10s,
        features.gap_change_30s,
        features.quote_age_ms as f64 / 2_000.0,
        features.spread,
        f64::from(features.volatility_bucket) / 4.0,
    ];
    ensure!(
        values.iter().all(|value| value.is_finite()),
        "non-finite logistic benchmark feature"
    );
    ensure!(
        [
            features.poly_up_probability,
            features.binance_up_probability,
        ]
        .iter()
        .all(|value| (0.0..=1.0).contains(value)),
        "invalid logistic benchmark probability"
    );
    Ok(values)
}

fn feature_scaling(rows: &[Vec<f64>]) -> (Vec<f64>, Vec<f64>) {
    let width = rows.first().map_or(0, Vec::len);
    let mut centers = vec![0.0; width];
    for row in rows {
        for (center, value) in centers.iter_mut().zip(row) {
            *center += value;
        }
    }
    for center in &mut centers {
        *center /= rows.len() as f64;
    }
    let mut scales = vec![0.0; width];
    for row in rows {
        for index in 0..width {
            scales[index] += (row[index] - centers[index]).powi(2);
        }
    }
    for scale in &mut scales {
        *scale = (*scale / rows.len() as f64).sqrt().max(1e-6);
    }
    (centers, scales)
}

fn standardized_vector(values: &[f64], centers: &[f64], scales: &[f64]) -> Vec<f64> {
    std::iter::once(1.0)
        .chain(
            values
                .iter()
                .enumerate()
                .map(|(index, value)| (value - centers[index]) / scales[index]),
        )
        .collect()
}

fn fit_logistic_coefficients(
    rows: &[FusionBenchmarkExample],
    vectors: &[Vec<f64>],
    row_weights: &[f64],
) -> Vec<f64> {
    let mut coefficients = vec![0.0; vectors.first().map_or(0, Vec::len)];
    let total_weight = row_weights.iter().sum::<f64>().max(1.0);
    for _ in 0..600 {
        let mut gradient = vec![0.0; coefficients.len()];
        for ((row, vector), weight) in rows.iter().zip(vectors).zip(row_weights) {
            let error = sigmoid(dot(&coefficients, vector)) - f64::from(row.actual_up);
            for index in 0..gradient.len() {
                gradient[index] += weight * error * vector[index];
            }
        }
        for index in 0..coefficients.len() {
            let regularization = if index == 0 {
                0.0
            } else {
                0.01 * coefficients[index]
            };
            coefficients[index] -= 0.20 * (gradient[index] / total_weight + regularization);
        }
    }
    coefficients
}

fn grouped_weights<'a>(event_ids: impl Iterator<Item = &'a str>) -> Vec<f64> {
    let event_ids = event_ids.collect::<Vec<_>>();
    let counts = event_ids
        .iter()
        .fold(BTreeMap::<&str, usize>::new(), |mut counts, event_id| {
            *counts.entry(*event_id).or_default() += 1;
            counts
        });
    event_ids
        .iter()
        .map(|event_id| 1.0 / counts[event_id] as f64)
        .collect()
}

fn probability_metrics(
    rows: &[FusionValidationRow],
    weights: &[f64],
    probability: impl Fn(&FusionValidationRow) -> f64,
) -> ProbabilityValidationMetrics {
    let total_weight = weights.iter().sum::<f64>();
    if total_weight <= 0.0 {
        return ProbabilityValidationMetrics::default();
    }
    let mut brier = 0.0;
    let mut log_loss = 0.0;
    let mut bins = [(0.0_f64, 0.0_f64, 0.0_f64); 10];
    for (row, weight) in rows.iter().zip(weights) {
        let actual = f64::from(row.actual_up);
        let probability = probability(row).clamp(1e-9, 1.0 - 1e-9);
        brier += weight * (probability - actual).powi(2);
        log_loss +=
            weight * -(actual * probability.ln() + (1.0 - actual) * (1.0 - probability).ln());
        let index = (probability * 10.0).floor().clamp(0.0, 9.0) as usize;
        bins[index].0 += weight;
        bins[index].1 += weight * probability;
        bins[index].2 += weight * actual;
    }
    let ece = bins
        .iter()
        .filter(|(weight, _, _)| *weight > 0.0)
        .map(|(weight, predicted, actual)| {
            weight / total_weight * (predicted / weight - actual / weight).abs()
        })
        .sum();
    ProbabilityValidationMetrics {
        brier: brier / total_weight,
        log_loss: log_loss / total_weight,
        ece,
    }
}

fn fit_calibration(rows: &[FusionValidationRow], weights: &[f64]) -> (Option<f64>, Option<f64>) {
    if rows.is_empty() {
        return (None, None);
    }
    let total_weight = weights.iter().sum::<f64>().max(1.0);
    let mut intercept = 0.0;
    let mut slope = 1.0;
    for _ in 0..400 {
        let mut intercept_gradient = 0.0;
        let mut slope_gradient = 0.0;
        for (row, weight) in rows.iter().zip(weights) {
            let predictor = logit(row.fused_up_probability);
            let error = sigmoid(intercept + slope * predictor) - f64::from(row.actual_up);
            intercept_gradient += weight * error;
            slope_gradient += weight * error * predictor;
        }
        intercept -= 0.10 * intercept_gradient / total_weight;
        slope -= 0.10 * slope_gradient / total_weight;
    }
    if intercept.is_finite() && slope.is_finite() {
        (Some(intercept), Some(slope))
    } else {
        (None, None)
    }
}

fn event_payoff_returns(rows: &[FusionValidationRow]) -> Vec<f64> {
    let payoff = EventContractPayoff::standard();
    let up_threshold = payoff.break_even_probability();
    let down_threshold = 1.0 - up_threshold;
    let mut returns = BTreeMap::<&str, Vec<f64>>::new();
    for row in rows {
        let realized = if row.fused_up_probability > up_threshold {
            if row.actual_up {
                payoff.realized_r(EventOutcome::Win)
            } else {
                payoff.realized_r(EventOutcome::Loss)
            }
        } else if row.fused_up_probability < down_threshold {
            if row.actual_up {
                payoff.realized_r(EventOutcome::Loss)
            } else {
                payoff.realized_r(EventOutcome::Win)
            }
        } else {
            0.0
        };
        returns
            .entry(row.event_id.as_str())
            .or_default()
            .push(realized);
    }
    returns
        .into_values()
        .filter_map(|values| mean(&values))
        .collect()
}

fn bootstrap_mean_interval(values: &[f64], iterations: usize) -> (Option<f64>, Option<f64>) {
    if values.is_empty() || iterations == 0 {
        return (None, None);
    }
    if values.len() == 1 {
        return (Some(values[0]), Some(values[0]));
    }
    let mut state = 0x9e3779b97f4a7c15_u64 ^ values.len() as u64;
    let mut estimates = Vec::with_capacity(iterations);
    for _ in 0..iterations {
        let mut total = 0.0;
        for _ in 0..values.len() {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            total += values[(state as usize) % values.len()];
        }
        estimates.push(total / values.len() as f64);
    }
    estimates.sort_by(f64::total_cmp);
    let lower = quantile(&estimates, 0.025);
    let upper = quantile(&estimates, 0.975);
    (Some(lower), Some(upper))
}

fn quantile(values: &[f64], probability: f64) -> f64 {
    let index = ((values.len() - 1) as f64 * probability).round() as usize;
    values[index.min(values.len() - 1)]
}

fn all_probabilities_valid(row: &FusionValidationRow) -> bool {
    [
        row.base_rate_up_probability,
        row.poly_up_probability,
        row.binance_up_probability,
        row.logistic_up_probability,
        row.fused_up_probability,
    ]
    .iter()
    .all(|value| value.is_finite() && (0.0..=1.0).contains(value))
}

fn phase_rank(phase: SamplePhase) -> u8 {
    match phase {
        SamplePhase::M0 => 0,
        SamplePhase::M3 => 1,
        SamplePhase::M5 => 2,
        SamplePhase::M8 => 3,
    }
}

fn dot(coefficients: &[f64], values: &[f64]) -> f64 {
    coefficients
        .iter()
        .zip(values)
        .map(|(left, right)| left * right)
        .sum()
}

fn logit(probability: f64) -> f64 {
    let probability = probability.clamp(1e-6, 1.0 - 1e-6);
    (probability / (1.0 - probability)).ln()
}

fn mean(values: &[f64]) -> Option<f64> {
    (!values.is_empty()).then(|| values.iter().sum::<f64>() / values.len() as f64)
}
