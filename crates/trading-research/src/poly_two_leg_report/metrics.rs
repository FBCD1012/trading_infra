use super::*;

pub(super) fn chronological_partition(
    rows: &[PolyTwoLegReportRow],
    train_fraction: f64,
    training_event_count: Option<usize>,
) -> (
    Vec<PolyTwoLegReportRow>,
    Vec<PolyTwoLegReportRow>,
    Option<i64>,
) {
    if training_event_count.is_none() && train_fraction <= 0.0 {
        return (
            Vec::new(),
            rows.to_vec(),
            rows.iter().map(|row| row.sample_time_ms).min(),
        );
    }
    let mut events = BTreeMap::<&str, i64>::new();
    for row in rows {
        events
            .entry(row.event_cluster_id.as_str())
            .and_modify(|time| *time = (*time).min(row.sample_time_ms))
            .or_insert(row.sample_time_ms);
    }
    let mut events = events.into_iter().collect::<Vec<_>>();
    events.sort_by_key(|(_, time)| *time);
    let split = training_event_count
        .unwrap_or_else(|| (events.len() as f64 * train_fraction).floor() as usize)
        .min(events.len());
    let validation_ids = events[split..]
        .iter()
        .map(|(event_id, _)| *event_id)
        .collect::<BTreeSet<_>>();
    let training_ids = events[..split]
        .iter()
        .map(|(event_id, _)| *event_id)
        .collect::<BTreeSet<_>>();
    let training = rows
        .iter()
        .filter(|row| training_ids.contains(row.event_cluster_id.as_str()))
        .cloned()
        .collect::<Vec<_>>();
    let validation = rows
        .iter()
        .filter(|row| validation_ids.contains(row.event_cluster_id.as_str()))
        .cloned()
        .collect::<Vec<_>>();
    let validation_from_ms = validation.iter().map(|row| row.sample_time_ms).min();
    (training, validation, validation_from_ms)
}

pub(super) fn event_weighted_up_rate(rows: &[PolyTwoLegReportRow]) -> Option<f64> {
    let outcomes = rows.iter().filter(|row| row.outcome != "FLAT").fold(
        BTreeMap::<&str, bool>::new(),
        |mut events, row| {
            events
                .entry(row.event_cluster_id.as_str())
                .or_insert(row.up_win);
            events
        },
    );
    mean(
        outcomes
            .into_values()
            .map(|up_win| if up_win { 1.0 } else { 0.0 }),
    )
}

pub(super) fn logistic_predictions(
    training: &[PolyTwoLegReportRow],
    validation: &[PolyTwoLegReportRow],
) -> BTreeMap<String, f64> {
    let Some(training_through_ms) = training.iter().map(|row| row.target_markout_ms).max() else {
        return BTreeMap::new();
    };
    let training_examples = benchmark_examples(training);
    let validation_rows = validation
        .iter()
        .filter(|row| row.sample_time_ms > training_through_ms)
        .cloned()
        .collect::<Vec<_>>();
    let validation_examples = benchmark_examples(&validation_rows);
    fit_logistic_benchmark(&training_examples, &validation_examples)
        .unwrap_or_default()
        .into_iter()
        .map(|prediction| (prediction.observation_id, prediction.up_probability))
        .collect()
}

pub(super) fn benchmark_examples(rows: &[PolyTwoLegReportRow]) -> Vec<FusionBenchmarkExample> {
    let mut sorted = rows.iter().collect::<Vec<_>>();
    sorted.sort_by_key(|row| (row.event_cluster_id.as_str(), row.sample_time_ms));
    sorted.into_iter().filter_map(benchmark_example).collect()
}

pub(super) fn benchmark_example(row: &PolyTwoLegReportRow) -> Option<FusionBenchmarkExample> {
    if row.outcome == "FLAT" {
        return None;
    }
    let phase = parse_phase(&row.sample_phase)?;
    let poly = row
        .poly_path_ready
        .then_some(row.poly_path_up_probability)
        .flatten()?;
    let binance = row
        .binance_ready
        .then_some(row.binance_fair_up_probability)
        .flatten()?;
    Some(FusionBenchmarkExample {
        event_id: row.event_cluster_id.clone(),
        observation_id: row.sample_id.clone(),
        sample_time_ms: row.sample_time_ms,
        target_markout_ms: row.target_markout_ms,
        actual_up: row.up_win,
        features: FusionBenchmarkFeaturesV1 {
            sample_phase: phase,
            poly_up_probability: poly,
            binance_up_probability: binance,
            logit_probability_gap: probability_logit(poly) - probability_logit(binance),
            gap_change_10s: row.probability_change_10s?,
            gap_change_30s: row.probability_change_30s?,
            quote_age_ms: row.active_leg_quote_age_ms?,
            spread: row.active_leg_spread?,
            volatility_bucket: volatility_bucket(row.remaining_volatility_bps?),
        },
    })
}

pub(super) fn volatility_bucket(remaining_volatility_bps: f64) -> u8 {
    [10.0, 20.0, 35.0, 60.0]
        .iter()
        .take_while(|boundary| remaining_volatility_bps >= **boundary)
        .count() as u8
}

pub(super) fn parse_phase(value: &str) -> Option<SamplePhase> {
    match value {
        "M0" | "m0" => Some(SamplePhase::M0),
        "M3" | "m3" => Some(SamplePhase::M3),
        "M5" | "m5" => Some(SamplePhase::M5),
        "M8" | "m8" => Some(SamplePhase::M8),
        _ => None,
    }
}

pub(super) fn probability_logit(probability: f64) -> f64 {
    let probability = probability.clamp(1e-6, 1.0 - 1e-6);
    (probability / (1.0 - probability)).ln()
}

pub(super) fn channel_metrics(
    rows: &[PolyTwoLegReportRow],
    ece_bins: usize,
    probability: impl Fn(&PolyTwoLegReportRow) -> Option<f64>,
) -> ProbabilityChannelMetrics {
    let selected = rows
        .iter()
        .filter(|row| row.outcome != "FLAT")
        .filter_map(|row| probability(row).map(|probability| (row, probability)))
        .filter(|(_, probability)| probability.is_finite() && (0.0..=1.0).contains(probability))
        .collect::<Vec<_>>();
    if selected.is_empty() {
        return ProbabilityChannelMetrics::default();
    }
    let event_counts =
        selected
            .iter()
            .fold(BTreeMap::<&str, usize>::new(), |mut counts, (row, _)| {
                *counts.entry(row.event_cluster_id.as_str()).or_default() += 1;
                counts
            });
    let total_weight = event_counts.len() as f64;
    let mut brier = 0.0;
    let mut log_loss = 0.0;
    let mut bins = vec![(0.0_f64, 0.0_f64, 0.0_f64); ece_bins];
    for (row, probability) in &selected {
        let actual = f64::from(row.up_win);
        let weight = 1.0 / event_counts[row.event_cluster_id.as_str()] as f64;
        let probability = probability.clamp(1e-9, 1.0 - 1e-9);
        brier += weight * (probability - actual).powi(2);
        log_loss +=
            weight * -(actual * probability.ln() + (1.0 - actual) * (1.0 - probability).ln());
        let index = (probability * ece_bins as f64)
            .floor()
            .clamp(0.0, (ece_bins - 1) as f64) as usize;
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
    ProbabilityChannelMetrics {
        samples: selected.len(),
        independent_events: event_counts.len(),
        brier: Some(brier / total_weight),
        log_loss: Some(log_loss / total_weight),
        ece: Some(ece),
    }
}

#[derive(Debug, Clone)]
pub(super) struct EdgePoint {
    pub(super) event_id: String,
    sample_time_ms: i64,
    pub(super) condition_r: f64,
    pub(super) baseline_r: f64,
    pub(super) edge_r: f64,
}

pub(super) fn edge_points(rows: &[PolyTwoLegReportRow]) -> Vec<EdgePoint> {
    rows.iter()
        .filter_map(|row| {
            let fused = row
                .fused_ready
                .then_some(row.fused_up_probability)
                .flatten()?;
            let binance = row
                .binance_ready
                .then_some(row.binance_fair_up_probability)
                .flatten()?;
            let condition_r = realized_guidance_r(fused, &row.outcome, row.up_win)?;
            let baseline_r = realized_guidance_r(binance, &row.outcome, row.up_win).unwrap_or(0.0);
            Some(EdgePoint {
                event_id: row.event_cluster_id.clone(),
                sample_time_ms: row.sample_time_ms,
                condition_r,
                baseline_r,
                edge_r: condition_r - baseline_r,
            })
        })
        .collect()
}

pub(super) fn realized_guidance_r(probability: f64, outcome: &str, up_win: bool) -> Option<f64> {
    let payoff = EventContractPayoff::standard();
    let up_threshold = payoff.break_even_probability();
    let down_threshold = 1.0 - up_threshold;
    if probability > up_threshold {
        Some(payoff.realized_r(if outcome == "FLAT" {
            EventOutcome::Loss
        } else if up_win {
            EventOutcome::Win
        } else {
            EventOutcome::Loss
        }))
    } else if probability < down_threshold {
        Some(payoff.realized_r(if outcome == "FLAT" || up_win {
            EventOutcome::Loss
        } else {
            EventOutcome::Win
        }))
    } else {
        None
    }
}

pub(super) fn event_average_edges(points: &[EdgePoint]) -> Vec<f64> {
    let mut grouped = BTreeMap::<&str, Vec<f64>>::new();
    for point in points {
        grouped
            .entry(point.event_id.as_str())
            .or_default()
            .push(point.edge_r);
    }
    grouped
        .into_values()
        .filter_map(|values| mean(values))
        .collect()
}

pub(super) fn event_average_condition_returns(points: &[EdgePoint]) -> Vec<f64> {
    let mut grouped = BTreeMap::<&str, Vec<f64>>::new();
    for point in points {
        grouped
            .entry(point.event_id.as_str())
            .or_default()
            .push(point.condition_r);
    }
    grouped
        .into_values()
        .filter_map(|values| mean(values))
        .collect()
}

pub(super) fn positive_window_ratio(points: &[EdgePoint]) -> (usize, Option<f64>) {
    const TWO_HOURS_MS: i64 = 7_200_000;
    let mut windows = BTreeMap::<i64, Vec<f64>>::new();
    for point in points {
        windows
            .entry(point.sample_time_ms.div_euclid(TWO_HOURS_MS))
            .or_default()
            .push(point.edge_r);
    }
    let total = windows.len();
    if total == 0 {
        return (0, None);
    }
    let positive = windows
        .values()
        .filter(|values| mean(values.iter().copied()).is_some_and(|value| value > 0.0))
        .count();
    (total, Some(positive as f64 / total as f64))
}

pub(super) fn lead_lag_summary(
    rows: &[PolyTwoLegReportRow],
) -> (BTreeMap<String, usize>, usize, Option<f64>) {
    let mut grouped = BTreeMap::<&str, Vec<&PolyTwoLegReportRow>>::new();
    for row in rows {
        grouped
            .entry(row.event_cluster_id.as_str())
            .or_default()
            .push(row);
    }
    let mut counts = BTreeMap::new();
    let mut recovery_secs = Vec::new();
    for event_rows in grouped.values_mut() {
        event_rows.sort_by_key(|row| row.sample_time_ms);
        for pair in event_rows.windows(2) {
            let (Some(previous_poly), Some(current_poly), Some(previous_bn), Some(current_bn)) = (
                pair[0].poly_path_up_probability,
                pair[1].poly_path_up_probability,
                pair[0].binance_fair_up_probability,
                pair[1].binance_fair_up_probability,
            ) else {
                continue;
            };
            let poly_change = (current_poly - previous_poly).abs();
            let binance_change = (current_bn - previous_bn).abs();
            let label = if poly_change > binance_change + 0.02 {
                "PolyLeading"
            } else if binance_change > poly_change + 0.02 {
                "BinanceLeading"
            } else {
                "Synchronous"
            };
            *counts.entry(label.to_string()).or_default() += 1;
            if (current_poly - current_bn).abs() < (previous_poly - previous_bn).abs() {
                recovery_secs.push(
                    pair[1]
                        .sample_time_ms
                        .saturating_sub(pair[0].sample_time_ms) as f64
                        / 1_000.0,
                );
            }
        }
    }
    (counts, recovery_secs.len(), mean(recovery_secs.into_iter()))
}

pub(super) fn bootstrap_interval(values: &[f64], iterations: usize) -> (Option<f64>, Option<f64>) {
    iid_mean_ci_lcg_round(
        values,
        iterations,
        0xd1b5_4a32_d192_ed03 ^ values.len() as u64,
    )
}

pub(super) fn insert_version(
    versions: &mut BTreeMap<String, BTreeSet<String>>,
    channel: &str,
    version: &str,
) {
    if !version.is_empty() {
        versions
            .entry(channel.to_string())
            .or_default()
            .insert(version.to_string());
    }
}

pub(super) fn mean(values: impl IntoIterator<Item = f64>) -> Option<f64> {
    let values = values.into_iter().collect::<Vec<_>>();
    (!values.is_empty()).then(|| values.iter().sum::<f64>() / values.len() as f64)
}

pub(super) fn format_optional(value: Option<f64>) -> String {
    value
        .map(|value| format!("{value:+.4}"))
        .unwrap_or_else(|| "--".to_string())
}
