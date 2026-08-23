use super::*;

pub(super) fn segment_report(
    events: &[Vec<PricingMarkoutRecord>],
    baseline_up_probability: f64,
    ece_bins: usize,
    bootstrap_iterations: usize,
    bootstrap_seed: u64,
) -> TenMinutePricingSegmentReport {
    let rows = events.iter().flatten().collect::<Vec<_>>();
    let actuals = rows
        .iter()
        .map(|record| if record.up_win { 1.0 } else { 0.0 })
        .collect::<Vec<_>>();
    let brier_score = mean(
        rows.iter()
            .zip(&actuals)
            .map(|(record, actual)| (record.up_probability - actual).powi(2)),
    );
    let baseline_brier_score = mean(
        actuals
            .iter()
            .map(|actual| (baseline_up_probability - actual).powi(2)),
    );
    let brier_skill_score =
        (baseline_brier_score > f64::EPSILON).then_some(1.0 - brier_score / baseline_brier_score);
    let log_loss = mean(rows.iter().zip(&actuals).map(|(record, actual)| {
        let probability = record.up_probability.clamp(1e-12, 1.0 - 1e-12);
        -(actual * probability.ln() + (1.0 - actual) * (1.0 - probability).ln())
    }));
    let ece = expected_calibration_error(&rows, ece_bins);

    let mut directional_results = Vec::new();
    let mut directional_wins = 0;
    let mut event_results = Vec::new();
    let mut entry_results = Vec::new();
    let mut two_hour = BTreeMap::<i64, Vec<f64>>::new();
    let mut entry_two_hour = BTreeMap::<i64, Vec<f64>>::new();
    for event in events {
        let mut results = Vec::new();
        for record in event {
            let result = directional_result(record);
            if let Some(result) = result {
                directional_wins += usize::from(result > 0.0);
                directional_results.push(result);
                results.push(result);
                two_hour
                    .entry(record.sample_time_ms.div_euclid(7_200_000))
                    .or_default()
                    .push(result);
            }
        }
        if !results.is_empty() {
            event_results.push(mean(results.into_iter()));
        }
        if let Some((record, result)) = first_actionable_result(event) {
            entry_results.push(result);
            entry_two_hour
                .entry(record.sample_time_ms.div_euclid(7_200_000))
                .or_default()
                .push(result);
        }
    }
    let expectancy_r =
        (!directional_results.is_empty()).then(|| mean(directional_results.iter().copied()));
    let directional_win_rate = (!directional_results.is_empty())
        .then(|| directional_wins as f64 / directional_results.len() as f64);
    let entry_wins = entry_results.iter().filter(|result| **result > 0.0).count();
    let entry_win_rate =
        (!entry_results.is_empty()).then(|| entry_wins as f64 / entry_results.len() as f64);
    let entry_expectancy_r =
        (!entry_results.is_empty()).then(|| mean(entry_results.iter().copied()));
    let (entry_bootstrap_ev_ci_low, entry_bootstrap_ev_ci_high) = bootstrap_mean_ci(
        &entry_results,
        bootstrap_iterations,
        bootstrap_seed ^ 0xa17e_0001,
    );
    let entry_positive_two_hour_windows = entry_two_hour
        .values()
        .filter(|results| mean(results.iter().copied()) > 0.0)
        .count();
    let entry_positive_two_hour_window_ratio = (!entry_two_hour.is_empty())
        .then(|| entry_positive_two_hour_windows as f64 / entry_two_hour.len() as f64);
    let (bootstrap_ev_ci_low, bootstrap_ev_ci_high) =
        bootstrap_mean_ci(&event_results, bootstrap_iterations, bootstrap_seed);
    let positive_two_hour_windows = two_hour
        .values()
        .filter(|results| mean(results.iter().copied()) > 0.0)
        .count();
    let positive_two_hour_window_ratio =
        (!two_hour.is_empty()).then(|| positive_two_hour_windows as f64 / two_hour.len() as f64);

    TenMinutePricingSegmentReport {
        rows: rows.len(),
        calibrated_rows: rows.iter().filter(|record| record.calibrated).count(),
        model_actionable_rows: rows
            .iter()
            .filter(|record| record.shadow_actionable)
            .count(),
        independent_events: events.len(),
        up_event_rate: unique_event_up_rate(events),
        baseline_up_probability,
        brier_score,
        baseline_brier_score,
        brier_skill_score,
        log_loss,
        ece,
        actionable_rows: directional_results.len(),
        directional_wins,
        directional_win_rate,
        expectancy_r,
        path_actionable_rows: directional_results.len(),
        path_directional_wins: directional_wins,
        path_directional_accuracy: directional_win_rate,
        entry_events: entry_results.len(),
        entry_wins,
        entry_win_rate,
        entry_expectancy_r,
        entry_bootstrap_ev_ci_low,
        entry_bootstrap_ev_ci_high,
        entry_two_hour_windows: entry_two_hour.len(),
        entry_positive_two_hour_windows,
        entry_positive_two_hour_window_ratio,
        bootstrap_ev_ci_low,
        bootstrap_ev_ci_high,
        two_hour_windows: two_hour.len(),
        positive_two_hour_windows,
        positive_two_hour_window_ratio,
        phase_diagnostics: build_phase_diagnostics(&rows),
    }
}

pub(super) fn build_phase_diagnostics(
    rows: &[&PricingMarkoutRecord],
) -> Vec<TenMinutePhaseDiagnostic> {
    [0_i64, 3, 5, 8]
        .into_iter()
        .map(|phase_minute| {
            let phase_rows = rows
                .iter()
                .copied()
                .filter(|record| sample_phase_minute(record) == phase_minute)
                .collect::<Vec<_>>();
            let path_results = phase_rows
                .iter()
                .filter_map(|record| directional_result(record))
                .collect::<Vec<_>>();
            let actionable_path_wins = path_results.iter().filter(|result| **result > 0.0).count();
            let current_side_results = phase_rows
                .iter()
                .filter_map(|record| {
                    let distance = record
                        .context
                        .as_ref()?
                        .base
                        .distance_to_strike_bps
                        .filter(|distance| distance.is_finite() && distance.abs() > f64::EPSILON)?;
                    Some((distance > 0.0) == record.up_win)
                })
                .collect::<Vec<_>>();
            let current_side_wins = current_side_results.iter().filter(|won| **won).count();
            TenMinutePhaseDiagnostic {
                phase_minute,
                observations: phase_rows.len(),
                actionable_path_observations: path_results.len(),
                actionable_path_wins,
                actionable_path_accuracy: (!path_results.is_empty())
                    .then(|| actionable_path_wins as f64 / path_results.len() as f64),
                current_side_observations: current_side_results.len(),
                current_side_wins,
                current_side_accuracy: (!current_side_results.is_empty())
                    .then(|| current_side_wins as f64 / current_side_results.len() as f64),
            }
        })
        .collect()
}

pub(super) fn sample_phase_minute(record: &PricingMarkoutRecord) -> i64 {
    let window_start_ms = record.target_markout_ms.saturating_sub(600_000);
    record
        .sample_time_ms
        .saturating_sub(window_start_ms)
        .div_euclid(60_000)
}

pub(super) fn first_actionable_result(
    event: &[PricingMarkoutRecord],
) -> Option<(&PricingMarkoutRecord, f64)> {
    event
        .iter()
        .filter_map(|record| directional_result(record).map(|result| (record, result)))
        .min_by_key(|(record, _)| record.sample_time_ms)
}

pub(super) fn directional_result(record: &PricingMarkoutRecord) -> Option<f64> {
    let down_probability = 1.0 - record.up_probability;
    let payoff = EventContractPayoff::standard();
    if record.up_probability >= BREAK_EVEN_PROBABILITY {
        return Some(record.up_result_r);
    }
    if down_probability >= BREAK_EVEN_PROBABILITY {
        if record.flat {
            return Some(payoff.realized_r(EventOutcome::Flat));
        }
        return Some(payoff.realized_r(if record.up_win {
            EventOutcome::Loss
        } else {
            EventOutcome::Win
        }));
    }
    None
}

pub(super) fn unique_event_up_rate(events: &[Vec<PricingMarkoutRecord>]) -> f64 {
    if events.is_empty() {
        return 0.5;
    }
    let up = events
        .iter()
        .filter(|event| event.first().is_some_and(|record| record.up_win))
        .count();
    up as f64 / events.len() as f64
}

pub(super) fn independent_direction_counts(events: &[Vec<PricingMarkoutRecord>]) -> (usize, usize) {
    let mut up = 0;
    let mut down = 0;
    for event in events {
        let Some(record) = event.iter().min_by_key(|record| record.sample_time_ms) else {
            continue;
        };
        if record.up_probability >= BREAK_EVEN_PROBABILITY {
            up += 1;
        } else if 1.0 - record.up_probability >= BREAK_EVEN_PROBABILITY {
            down += 1;
        }
    }
    (up, down)
}

pub(super) fn expected_calibration_error(rows: &[&PricingMarkoutRecord], bins: usize) -> f64 {
    if rows.is_empty() {
        return 0.0;
    }
    let mut bucketed = vec![Vec::<&PricingMarkoutRecord>::new(); bins];
    for record in rows {
        let index = ((record.up_probability * bins as f64).floor() as usize).min(bins - 1);
        bucketed[index].push(record);
    }
    bucketed
        .iter()
        .filter(|bucket| !bucket.is_empty())
        .map(|bucket| {
            let confidence = mean(bucket.iter().map(|record| record.up_probability));
            let frequency = mean(
                bucket
                    .iter()
                    .map(|record| if record.up_win { 1.0 } else { 0.0 }),
            );
            bucket.len() as f64 / rows.len() as f64 * (confidence - frequency).abs()
        })
        .sum()
}

pub(super) fn bootstrap_mean_ci(
    values: &[f64],
    iterations: usize,
    mut state: u64,
) -> (Option<f64>, Option<f64>) {
    if values.is_empty() {
        return (None, None);
    }
    let mut means = Vec::with_capacity(iterations);
    for _ in 0..iterations {
        let sampled = (0..values.len()).map(|_| values[sample_index(&mut state, values.len())]);
        means.push(mean(sampled));
    }
    means.sort_by(f64::total_cmp);
    let low = ((means.len() - 1) as f64 * 0.025).floor() as usize;
    let high = ((means.len() - 1) as f64 * 0.975).ceil() as usize;
    (Some(means[low]), Some(means[high.min(means.len() - 1)]))
}

pub(super) fn sample_index(state: &mut u64, len: usize) -> usize {
    (((splitmix64(state) as u128) * (len as u128)) >> 64) as usize
}

pub(super) fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut value = *state;
    value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    value ^ (value >> 31)
}

pub(super) fn mean(values: impl Iterator<Item = f64>) -> f64 {
    let mut total = 0.0;
    let mut count = 0usize;
    for value in values {
        total += value;
        count += 1;
    }
    if count == 0 {
        0.0
    } else {
        total / count as f64
    }
}

pub(super) fn format_segment(segment: &TenMinutePricingSegmentReport) -> String {
    format!(
        "events={} rows={} | Brier={:.4} baseline={:.4} | logloss={:.4} ECE={:.4} | entries={}/{} entry_win={} entry_EV={} entry_CI={} entry_2h+={} | path_obs={}/{} path_acc={} path_EV={} path_CI={} path_2h+={} | phases={}",
        segment.independent_events,
        segment.rows,
        segment.brier_score,
        segment.baseline_brier_score,
        segment.log_loss,
        segment.ece,
        segment.entry_wins,
        segment.entry_events,
        segment
            .entry_win_rate
            .map(|value| format!("{:.1}%", value * 100.0))
            .unwrap_or_else(|| "--".to_string()),
        segment
            .entry_expectancy_r
            .map(|value| format!("{value:+.3}R"))
            .unwrap_or_else(|| "--".to_string()),
        segment
            .entry_bootstrap_ev_ci_low
            .zip(segment.entry_bootstrap_ev_ci_high)
            .map(|(low, high)| format!("[{low:+.3},{high:+.3}]"))
            .unwrap_or_else(|| "--".to_string()),
        segment
            .entry_positive_two_hour_window_ratio
            .map(|value| format!("{:.1}%", value * 100.0))
            .unwrap_or_else(|| "--".to_string()),
        segment.path_directional_wins,
        segment.path_actionable_rows,
        segment
            .path_directional_accuracy
            .map(|value| format!("{:.1}%", value * 100.0))
            .unwrap_or_else(|| "--".to_string()),
        segment
            .expectancy_r
            .map(|value| format!("{value:+.3}R"))
            .unwrap_or_else(|| "--".to_string()),
        segment
            .bootstrap_ev_ci_low
            .zip(segment.bootstrap_ev_ci_high)
            .map(|(low, high)| format!("[{low:+.3},{high:+.3}]"))
            .unwrap_or_else(|| "--".to_string()),
        segment
            .positive_two_hour_window_ratio
            .map(|value| format!("{:.1}%", value * 100.0))
            .unwrap_or_else(|| "--".to_string()),
        format_phase_diagnostics(&segment.phase_diagnostics),
    )
}

pub(super) fn format_phase_diagnostics(phases: &[TenMinutePhaseDiagnostic]) -> String {
    phases
        .iter()
        .map(|phase| {
            format!(
                "M{} path={}/{}({}) side={}/{}({})",
                phase.phase_minute,
                phase.actionable_path_wins,
                phase.actionable_path_observations,
                phase
                    .actionable_path_accuracy
                    .map(|value| format!("{:.1}%", value * 100.0))
                    .unwrap_or_else(|| "--".to_string()),
                phase.current_side_wins,
                phase.current_side_observations,
                phase
                    .current_side_accuracy
                    .map(|value| format!("{:.1}%", value * 100.0))
                    .unwrap_or_else(|| "--".to_string()),
            )
        })
        .collect::<Vec<_>>()
        .join(";")
}

pub(super) fn nonempty(value: Option<&str>) -> Option<&str> {
    value.filter(|value| !value.trim().is_empty())
}

pub(super) fn parse_bool(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "true" | "1" => Some(true),
        "false" | "0" => Some(false),
        _ => None,
    }
}

pub(super) fn parse_probability(value: &str) -> Option<f64> {
    let value = value.parse::<f64>().ok()?;
    (value.is_finite() && (0.0..=1.0).contains(&value)).then_some(value)
}

pub(super) fn parse_timestamp_ms(value: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|value| value.timestamp_millis())
        .or_else(|| value.parse().ok())
}
