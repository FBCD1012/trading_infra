use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};

use super::{
    ten_minute_fair_value::{GamTrainingConfig, fit_weighted_logistic},
    ten_minute_m0_probability::M0ScoredEvent,
};

const HOUR_MS: i64 = 3_600_000;
pub const M0_VALIDATION_SCHEMA_VERSION: &str = "ten-minute-m0-validation.v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum M0ProbabilityReadiness {
    ResearchProbability,
    FutureOosPassed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M0ValidationRequirements {
    pub min_future_events: usize,
    pub min_future_span_hours: u64,
    pub min_events_per_session: usize,
    pub min_events_per_volatility_bucket: usize,
    pub min_high_confidence_events: usize,
    pub max_ece: f64,
    pub min_calibration_slope: f64,
    pub max_calibration_slope: f64,
    pub max_abs_calibration_intercept: f64,
    pub max_high_confidence_calibration_gap: f64,
    pub min_slice_events: usize,
    pub max_slice_brier_degradation: f64,
    pub bootstrap_iterations: usize,
    pub bootstrap_seed: u64,
}

impl Default for M0ValidationRequirements {
    fn default() -> Self {
        Self {
            min_future_events: 240,
            min_future_span_hours: 48,
            min_events_per_session: 50,
            min_events_per_volatility_bucket: 50,
            min_high_confidence_events: 50,
            max_ece: 0.04,
            min_calibration_slope: 0.80,
            max_calibration_slope: 1.20,
            max_abs_calibration_intercept: 0.15,
            max_high_confidence_calibration_gap: 0.10,
            min_slice_events: 30,
            max_slice_brier_degradation: 0.02,
            bootstrap_iterations: 2_000,
            bootstrap_seed: 0x4d30_4f4f_5301,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct M0MetricSummary {
    pub events: usize,
    pub up_rate: f64,
    pub mean_probability: f64,
    pub brier: f64,
    pub raw_brier: f64,
    pub base_brier: f64,
    pub log_loss: f64,
    pub raw_log_loss: f64,
    pub base_log_loss: f64,
    pub ece: f64,
    pub calibration_intercept: Option<f64>,
    pub calibration_slope: Option<f64>,
    pub high_confidence_events: usize,
    pub high_confidence_accuracy: Option<f64>,
    pub high_confidence_mean_confidence: Option<f64>,
    pub high_confidence_calibration_gap: Option<f64>,
    pub brier_improvement_ci_low: Option<f64>,
    pub brier_improvement_ci_high: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct M0ChallengerComparison {
    pub matched_events: usize,
    pub internal_brier: f64,
    pub poly_brier: f64,
    pub internal_log_loss: f64,
    pub poly_log_loss: f64,
    pub brier_delta_ci_low: Option<f64>,
    pub brier_delta_ci_high: Option<f64>,
    pub enhancement_useful: bool,
    pub blockers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M0ValidationReport {
    pub readiness: M0ProbabilityReadiness,
    pub internal: M0MetricSummary,
    pub session_events: BTreeMap<String, usize>,
    pub volatility_events: BTreeMap<String, usize>,
    pub slice_metrics: BTreeMap<String, M0MetricSummary>,
    pub poly_comparison: Option<M0ChallengerComparison>,
    pub blockers: Vec<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum M0HistoricalEvaluationKind {
    #[default]
    SealedOos,
    HistoricalChronologicalHoldout,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M0ValidationStateV1 {
    pub schema_version: String,
    pub protocol_hash: String,
    pub internal_model_version: String,
    pub poly_model_version: Option<String>,
    pub frozen_at_ms: i64,
    #[serde(default)]
    pub historical_evaluation_kind: M0HistoricalEvaluationKind,
    pub sealed_oos_internal_events: Vec<M0ScoredEvent>,
    pub sealed_oos_poly_events: Vec<M0ScoredEvent>,
    pub sealed_oos_report: M0ValidationReport,
    pub future_internal_events: Vec<M0ScoredEvent>,
    pub future_poly_events: Vec<M0ScoredEvent>,
    pub future_report: M0ValidationReport,
}

pub fn persist_m0_validation_state_atomic(
    path: &Path,
    state: &M0ValidationStateV1,
    expected_protocol_hash: &str,
) -> anyhow::Result<()> {
    validate_m0_validation_state(state, expected_protocol_hash)?;
    trading_infra::storage::atomic_json::write_pretty_durable(path, state)
        .with_context(|| format!("failed to persist M0 validation state {}", path.display()))
}

pub fn load_m0_validation_state(
    path: &Path,
    expected_protocol_hash: &str,
) -> anyhow::Result<M0ValidationStateV1> {
    let bytes = fs::read(path)
        .with_context(|| format!("failed to read M0 validation state {}", path.display()))?;
    let state: M0ValidationStateV1 = serde_json::from_slice(&bytes)
        .with_context(|| format!("failed to decode M0 validation state {}", path.display()))?;
    validate_m0_validation_state(&state, expected_protocol_hash)?;
    Ok(state)
}

fn validate_m0_validation_state(
    state: &M0ValidationStateV1,
    expected_protocol_hash: &str,
) -> anyhow::Result<()> {
    ensure!(
        state.schema_version == M0_VALIDATION_SCHEMA_VERSION,
        "unsupported M0 validation state schema"
    );
    ensure!(
        !expected_protocol_hash.trim().is_empty() && state.protocol_hash == expected_protocol_hash,
        "M0 validation state protocol mismatch"
    );
    ensure!(
        !state.internal_model_version.trim().is_empty(),
        "M0 validation state is missing Internal model identity"
    );
    ensure!(
        state.frozen_at_ms >= 0,
        "M0 validation state frozen timestamp is invalid"
    );
    Ok(())
}

pub fn evaluate_m0_future_oos(
    internal_events: &[M0ScoredEvent],
    poly_events: &[M0ScoredEvent],
    trained_through_ms: i64,
    volatility_low_upper: f64,
    volatility_mid_upper: f64,
    requirements: &M0ValidationRequirements,
) -> M0ValidationReport {
    let mut blockers =
        validate_requirements(volatility_low_upper, volatility_mid_upper, requirements);
    let internal = unique_valid_future_events(
        internal_events,
        trained_through_ms,
        "internal",
        &mut blockers,
    );
    let internal_refs = internal.values().copied().collect::<Vec<_>>();
    let metrics = metric_summary(&internal_refs, requirements);

    let span_hours = internal_refs
        .iter()
        .map(|event| event.target_ms)
        .min()
        .zip(internal_refs.iter().map(|event| event.target_ms).max())
        .map(|(first, last)| last.saturating_sub(first) as f64 / HOUR_MS as f64)
        .unwrap_or(0.0);
    if internal_refs.len() < requirements.min_future_events {
        blockers.push(format!("events<{}", requirements.min_future_events));
    }
    if span_hours < requirements.min_future_span_hours as f64 {
        blockers.push(format!("span<{}h", requirements.min_future_span_hours));
    }

    let session_events = count_labels(&internal_refs, |event| market_session(event.target_ms));
    for label in ["asia", "europe", "us"] {
        if session_events.get(label).copied().unwrap_or(0) < requirements.min_events_per_session {
            blockers.push(format!(
                "session:{label}<{}",
                requirements.min_events_per_session
            ));
        }
    }
    let volatility_events = count_labels(&internal_refs, |event| {
        volatility_bucket(event, volatility_low_upper, volatility_mid_upper)
    });
    for label in ["low", "mid", "high"] {
        if volatility_events.get(label).copied().unwrap_or(0)
            < requirements.min_events_per_volatility_bucket
        {
            blockers.push(format!(
                "volatility:{label}<{}",
                requirements.min_events_per_volatility_bucket
            ));
        }
    }

    apply_probability_gates(&metrics, requirements, &mut blockers);
    let slice_metrics = build_slice_metrics(
        &internal_refs,
        volatility_low_upper,
        volatility_mid_upper,
        requirements,
        &mut blockers,
    );
    let poly_comparison = (!poly_events.is_empty())
        .then(|| compare_poly_challenger(&internal, poly_events, trained_through_ms, requirements));

    blockers.sort();
    blockers.dedup();
    M0ValidationReport {
        readiness: if blockers.is_empty() {
            M0ProbabilityReadiness::FutureOosPassed
        } else {
            M0ProbabilityReadiness::ResearchProbability
        },
        internal: metrics,
        session_events,
        volatility_events,
        slice_metrics,
        poly_comparison,
        blockers,
    }
}

pub fn evaluate_m0_probability_quality(
    events: &[M0ScoredEvent],
    requirements: &M0ValidationRequirements,
) -> (M0MetricSummary, Vec<String>) {
    let refs = events.iter().collect::<Vec<_>>();
    let metrics = metric_summary(&refs, requirements);
    let mut blockers = Vec::new();
    apply_probability_gates(&metrics, requirements, &mut blockers);
    blockers.sort();
    blockers.dedup();
    (metrics, blockers)
}

fn validate_requirements(
    volatility_low_upper: f64,
    volatility_mid_upper: f64,
    requirements: &M0ValidationRequirements,
) -> Vec<String> {
    let valid = requirements.min_future_events > 0
        && requirements.min_future_span_hours > 0
        && requirements.min_events_per_session > 0
        && requirements.min_events_per_volatility_bucket > 0
        && requirements.min_high_confidence_events > 0
        && requirements.max_ece.is_finite()
        && (0.0..1.0).contains(&requirements.max_ece)
        && requirements.min_calibration_slope.is_finite()
        && requirements.max_calibration_slope.is_finite()
        && requirements.min_calibration_slope > 0.0
        && requirements.max_calibration_slope >= requirements.min_calibration_slope
        && requirements.max_abs_calibration_intercept.is_finite()
        && requirements.max_abs_calibration_intercept >= 0.0
        && requirements.max_high_confidence_calibration_gap.is_finite()
        && requirements.max_high_confidence_calibration_gap >= 0.0
        && requirements.min_slice_events > 0
        && requirements.max_slice_brier_degradation.is_finite()
        && requirements.max_slice_brier_degradation >= 0.0
        && requirements.bootstrap_iterations > 0
        && volatility_low_upper.is_finite()
        && volatility_mid_upper.is_finite()
        && volatility_low_upper < volatility_mid_upper;
    if valid {
        Vec::new()
    } else {
        vec!["invalid_validation_requirements".to_string()]
    }
}

fn unique_valid_future_events<'a>(
    events: &'a [M0ScoredEvent],
    trained_through_ms: i64,
    channel: &str,
    blockers: &mut Vec<String>,
) -> BTreeMap<String, &'a M0ScoredEvent> {
    let mut result = BTreeMap::new();
    for event in events {
        if event.sample_time_ms <= trained_through_ms {
            blockers.push(format!("{channel}_event_not_strictly_future"));
            continue;
        }
        if !valid_event(event) {
            blockers.push(format!("{channel}_event_invalid"));
            continue;
        }
        if result
            .insert(event.event_cluster_id.clone(), event)
            .is_some()
        {
            blockers.push(format!("duplicate_{channel}_event"));
        }
    }
    result
}

fn valid_event(event: &M0ScoredEvent) -> bool {
    !event.event_cluster_id.trim().is_empty()
        && event.target_ms > event.sample_time_ms
        && event.probability.is_finite()
        && (0.0..=1.0).contains(&event.probability)
        && event.raw_structural_up_probability.is_finite()
        && (0.0..=1.0).contains(&event.raw_structural_up_probability)
        && event.actual_up.is_finite()
        && (0.0..=1.0).contains(&event.actual_up)
}

fn metric_summary(
    events: &[&M0ScoredEvent],
    requirements: &M0ValidationRequirements,
) -> M0MetricSummary {
    if events.is_empty() {
        return M0MetricSummary::default();
    }
    let count = events.len() as f64;
    let up_rate = events.iter().map(|event| event.actual_up).sum::<f64>() / count;
    let base_probability = up_rate.clamp(1e-9, 1.0 - 1e-9);
    let mean_probability = events.iter().map(|event| event.probability).sum::<f64>() / count;
    let brier = mean(events, |event| {
        (event.probability - event.actual_up).powi(2)
    });
    let raw_brier = mean(events, |event| {
        (event.raw_structural_up_probability - event.actual_up).powi(2)
    });
    let base_brier = mean(events, |event| (base_probability - event.actual_up).powi(2));
    let log_loss = mean(events, |event| {
        binary_log_loss(event.probability, event.actual_up)
    });
    let raw_log_loss = mean(events, |event| {
        binary_log_loss(event.raw_structural_up_probability, event.actual_up)
    });
    let base_log_loss = mean(events, |event| {
        binary_log_loss(base_probability, event.actual_up)
    });
    let ece = expected_calibration_error(events, 10);
    let (calibration_intercept, calibration_slope) = calibration_regression(events)
        .map(|(intercept, slope)| (Some(intercept), Some(slope)))
        .unwrap_or((None, None));
    let high = events
        .iter()
        .copied()
        .filter(|event| event.probability >= 0.65 || event.probability <= 0.35)
        .collect::<Vec<_>>();
    let (high_confidence_accuracy, high_confidence_mean_confidence) = if high.is_empty() {
        (None, None)
    } else {
        let accuracy = high
            .iter()
            .filter(|event| (event.probability >= 0.5) == (event.actual_up >= 0.5) && !event.flat)
            .count() as f64
            / high.len() as f64;
        let confidence = high
            .iter()
            .map(|event| event.probability.max(1.0 - event.probability))
            .sum::<f64>()
            / high.len() as f64;
        (Some(accuracy), Some(confidence))
    };
    let high_confidence_calibration_gap = high_confidence_accuracy
        .zip(high_confidence_mean_confidence)
        .map(|(accuracy, confidence)| (accuracy - confidence).abs());
    let (benchmark_kind, _) = [
        (Benchmark::Half, 0.25),
        (Benchmark::Base(base_probability), base_brier),
        (Benchmark::Raw, raw_brier),
    ]
    .into_iter()
    .min_by(|left, right| left.1.total_cmp(&right.1))
    .expect("three benchmarks");
    let deltas = events
        .iter()
        .map(|event| {
            let benchmark_probability = match benchmark_kind {
                Benchmark::Half => 0.5,
                Benchmark::Base(probability) => probability,
                Benchmark::Raw => event.raw_structural_up_probability,
            };
            (event.probability - event.actual_up).powi(2)
                - (benchmark_probability - event.actual_up).powi(2)
        })
        .collect::<Vec<_>>();
    let (brier_improvement_ci_low, brier_improvement_ci_high) = bootstrap_mean_ci(
        &deltas,
        requirements.bootstrap_iterations,
        requirements.bootstrap_seed,
    );

    M0MetricSummary {
        events: events.len(),
        up_rate,
        mean_probability,
        brier,
        raw_brier,
        base_brier,
        log_loss,
        raw_log_loss,
        base_log_loss,
        ece,
        calibration_intercept,
        calibration_slope,
        high_confidence_events: high.len(),
        high_confidence_accuracy,
        high_confidence_mean_confidence,
        high_confidence_calibration_gap,
        brier_improvement_ci_low,
        brier_improvement_ci_high,
    }
}

#[derive(Clone, Copy)]
enum Benchmark {
    Half,
    Base(f64),
    Raw,
}

fn apply_probability_gates(
    metrics: &M0MetricSummary,
    requirements: &M0ValidationRequirements,
    blockers: &mut Vec<String>,
) {
    if metrics.brier >= 0.25 {
        blockers.push("brier_not_better_than_0.25".to_string());
    }
    if metrics.brier >= metrics.base_brier {
        blockers.push("brier_not_better_than_base".to_string());
    }
    if metrics.brier >= metrics.raw_brier {
        blockers.push("brier_not_better_than_raw".to_string());
    }
    if metrics
        .brier_improvement_ci_high
        .is_none_or(|value| value >= 0.0)
    {
        blockers.push("brier_improvement_ci_crosses_zero".to_string());
    }
    if metrics.log_loss >= metrics.base_log_loss {
        blockers.push("log_loss_not_better_than_base".to_string());
    }
    if metrics.log_loss >= metrics.raw_log_loss {
        blockers.push("log_loss_not_better_than_raw".to_string());
    }
    if metrics.ece > requirements.max_ece {
        blockers.push("ece_above_limit".to_string());
    }
    if metrics.calibration_slope.is_none_or(|slope| {
        slope < requirements.min_calibration_slope || slope > requirements.max_calibration_slope
    }) {
        blockers.push("calibration_slope_out_of_range".to_string());
    }
    if metrics
        .calibration_intercept
        .is_none_or(|intercept| intercept.abs() > requirements.max_abs_calibration_intercept)
    {
        blockers.push("calibration_intercept_out_of_range".to_string());
    }
    if metrics.high_confidence_events < requirements.min_high_confidence_events {
        blockers.push(format!(
            "high_confidence_events<{}",
            requirements.min_high_confidence_events
        ));
    } else if metrics
        .high_confidence_calibration_gap
        .is_none_or(|gap| gap > requirements.max_high_confidence_calibration_gap)
    {
        blockers.push("high_confidence_miscalibrated".to_string());
    }
}

fn build_slice_metrics(
    events: &[&M0ScoredEvent],
    volatility_low_upper: f64,
    volatility_mid_upper: f64,
    requirements: &M0ValidationRequirements,
    blockers: &mut Vec<String>,
) -> BTreeMap<String, M0MetricSummary> {
    let mut slices = BTreeMap::<String, Vec<&M0ScoredEvent>>::new();
    for event in events {
        let labels = [
            format!("session:{}", market_session(event.target_ms)),
            format!(
                "volatility:{}",
                volatility_bucket(event, volatility_low_upper, volatility_mid_upper)
            ),
            format!(
                "direction:{}",
                if event.probability >= 0.5 {
                    "up"
                } else {
                    "down"
                }
            ),
            format!(
                "missingness:{}",
                if event.internal_missing_count == 0 {
                    "complete"
                } else {
                    "missing"
                }
            ),
        ];
        for label in labels {
            slices.entry(label).or_default().push(event);
        }
    }
    slices
        .into_iter()
        .map(|(label, events)| {
            let metrics = metric_summary(&events, requirements);
            if metrics.events >= requirements.min_slice_events
                && metrics.brier > metrics.base_brier + requirements.max_slice_brier_degradation
            {
                blockers.push(format!("slice_degradation:{label}"));
            }
            (label, metrics)
        })
        .collect()
}

fn compare_poly_challenger(
    internal: &BTreeMap<String, &M0ScoredEvent>,
    poly_events: &[M0ScoredEvent],
    trained_through_ms: i64,
    requirements: &M0ValidationRequirements,
) -> M0ChallengerComparison {
    let mut blockers = Vec::new();
    let poly = unique_valid_future_events(poly_events, trained_through_ms, "poly", &mut blockers);
    if poly.keys().any(|event_id| !internal.contains_key(event_id)) {
        blockers.push("poly_event_set_not_a_subset_of_internal".to_string());
    }
    let matched_ids = poly
        .keys()
        .filter(|event_id| internal.contains_key(*event_id))
        .cloned()
        .collect::<BTreeSet<_>>();
    let internal_matched = matched_ids
        .iter()
        .filter_map(|event_id| internal.get(event_id).copied())
        .collect::<Vec<_>>();
    let poly_matched = matched_ids
        .iter()
        .filter_map(|event_id| poly.get(event_id).copied())
        .collect::<Vec<_>>();
    let internal_metrics = metric_summary(&internal_matched, requirements);
    let poly_metrics = metric_summary(&poly_matched, requirements);
    let deltas = internal_matched
        .iter()
        .zip(&poly_matched)
        .map(|(internal, poly)| {
            (poly.probability - poly.actual_up).powi(2)
                - (internal.probability - internal.actual_up).powi(2)
        })
        .collect::<Vec<_>>();
    let (brier_delta_ci_low, brier_delta_ci_high) = bootstrap_mean_ci(
        &deltas,
        requirements.bootstrap_iterations,
        requirements.bootstrap_seed ^ 0x504f_4c59,
    );
    if matched_ids.is_empty() {
        blockers.push("poly_matched_events_empty".to_string());
    }
    if poly_metrics.brier >= internal_metrics.brier {
        blockers.push("poly_brier_not_better".to_string());
    }
    if poly_metrics.log_loss >= internal_metrics.log_loss {
        blockers.push("poly_log_loss_not_better".to_string());
    }
    if brier_delta_ci_high.is_none_or(|value| value >= 0.0) {
        blockers.push("poly_brier_improvement_ci_crosses_zero".to_string());
    }
    blockers.sort();
    blockers.dedup();
    M0ChallengerComparison {
        matched_events: matched_ids.len(),
        internal_brier: internal_metrics.brier,
        poly_brier: poly_metrics.brier,
        internal_log_loss: internal_metrics.log_loss,
        poly_log_loss: poly_metrics.log_loss,
        brier_delta_ci_low,
        brier_delta_ci_high,
        enhancement_useful: blockers.is_empty(),
        blockers,
    }
}

fn count_labels(
    events: &[&M0ScoredEvent],
    label: impl Fn(&M0ScoredEvent) -> &'static str,
) -> BTreeMap<String, usize> {
    let mut counts = BTreeMap::new();
    for event in events {
        *counts.entry(label(event).to_string()).or_default() += 1;
    }
    counts
}

fn market_session(timestamp_ms: i64) -> &'static str {
    match timestamp_ms.div_euclid(HOUR_MS).rem_euclid(24) {
        0..=7 => "asia",
        8..=15 => "europe",
        _ => "us",
    }
}

fn volatility_bucket(event: &M0ScoredEvent, low_upper: f64, mid_upper: f64) -> &'static str {
    match event.remaining_volatility_bps {
        Some(value) if value <= low_upper => "low",
        Some(value) if value <= mid_upper => "mid",
        Some(_) => "high",
        None => "missing",
    }
}

fn calibration_regression(events: &[&M0ScoredEvent]) -> Option<(f64, f64)> {
    let design = events
        .iter()
        .map(|event| {
            let probability = event.probability.clamp(1e-6, 1.0 - 1e-6);
            vec![1.0, (probability / (1.0 - probability)).ln()]
        })
        .collect::<Vec<_>>();
    let outcomes = events
        .iter()
        .map(|event| event.actual_up)
        .collect::<Vec<_>>();
    let weights = vec![1.0; events.len()];
    let config = GamTrainingConfig {
        max_iterations: 200,
        learning_rate: 1.0,
        l2_penalty: 1e-4,
        convergence_tolerance: 1e-7,
        ..Default::default()
    };
    let coefficients = fit_weighted_logistic(&design, &outcomes, &weights, 1e-4, &config).ok()?;
    (coefficients.len() == 2).then_some((coefficients[0], coefficients[1]))
}

fn expected_calibration_error(events: &[&M0ScoredEvent], bins: usize) -> f64 {
    let mut totals = vec![(0_usize, 0.0_f64, 0.0_f64); bins];
    for event in events {
        let index = ((event.probability * bins as f64).floor() as usize).min(bins - 1);
        totals[index].0 += 1;
        totals[index].1 += event.probability;
        totals[index].2 += event.actual_up;
    }
    totals
        .into_iter()
        .filter(|(count, _, _)| *count > 0)
        .map(|(count, probability, actual)| {
            count as f64 / events.len() as f64
                * (probability / count as f64 - actual / count as f64).abs()
        })
        .sum()
}

fn mean(events: &[&M0ScoredEvent], value: impl Fn(&M0ScoredEvent) -> f64) -> f64 {
    events.iter().map(|event| value(event)).sum::<f64>() / events.len().max(1) as f64
}

fn binary_log_loss(probability: f64, actual: f64) -> f64 {
    let probability = probability.clamp(1e-9, 1.0 - 1e-9);
    -(actual * probability.ln() + (1.0 - actual) * (1.0 - probability).ln())
}

fn bootstrap_mean_ci(
    values: &[f64],
    iterations: usize,
    mut state: u64,
) -> (Option<f64>, Option<f64>) {
    if values.is_empty() || iterations == 0 {
        return (None, None);
    }
    let mut means = Vec::with_capacity(iterations);
    for _ in 0..iterations {
        let mut total = 0.0;
        for _ in 0..values.len() {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            total += values[state as usize % values.len()];
        }
        means.push(total / values.len() as f64);
    }
    means.sort_by(f64::total_cmp);
    let low = means[((means.len() - 1) as f64 * 0.025).round() as usize];
    let high = means[((means.len() - 1) as f64 * 0.975).round() as usize];
    (Some(low), Some(high))
}
