use super::*;

use super::microstructure::{
    aggregate_causal_window, observe_source_time, validate_microstructure_source,
};

pub fn audit_feature_eligibility(
    observations: &[M0FeatureObservationV1],
    config: &M0DatasetQualityConfigV1,
) -> anyhow::Result<M0FeatureAuditV1> {
    validate_quality_config(config)?;
    ensure!(!observations.is_empty(), "M0 feature audit is empty");
    let mut feature_names = BTreeSet::new();
    for observation in observations {
        ensure!(
            !observation.event_id.trim().is_empty() && observation.timestamp_ms >= 0,
            "invalid M0 feature observation identity"
        );
        feature_names.extend(observation.values.keys().cloned());
    }
    let mut features = BTreeMap::new();
    for feature in feature_names {
        features.insert(
            feature.clone(),
            audit_one_feature(&feature, observations, config),
        );
    }
    Ok(M0FeatureAuditV1 {
        observations: observations.len(),
        features,
    })
}

fn audit_one_feature(
    feature: &str,
    observations: &[M0FeatureObservationV1],
    config: &M0DatasetQualityConfigV1,
) -> M0FeatureQualityV1 {
    let mut finite_values = Vec::new();
    let mut non_finite = 0_usize;
    let mut session_total = BTreeMap::<String, usize>::new();
    let mut session_present = BTreeMap::<String, usize>::new();
    let mut daily_total = BTreeMap::<i64, usize>::new();
    let mut daily_present = BTreeMap::<i64, usize>::new();
    for observation in observations {
        let session = dataset_session(observation.timestamp_ms).to_string();
        let day = observation.timestamp_ms.div_euclid(86_400_000);
        *session_total.entry(session.clone()).or_default() += 1;
        *daily_total.entry(day).or_default() += 1;
        if let Some(value) = observation.values.get(feature).copied().flatten() {
            if value.is_finite() {
                finite_values.push(value);
                *session_present.entry(session).or_default() += 1;
                *daily_present.entry(day).or_default() += 1;
            } else {
                non_finite += 1;
            }
        }
    }
    let present = finite_values.len();
    let total = observations.len();
    let coverage = present as f64 / total as f64;
    let session_coverage = session_total
        .iter()
        .map(|(session, total)| {
            (
                session.clone(),
                session_present.get(session).copied().unwrap_or(0) as f64 / *total as f64,
            )
        })
        .collect::<BTreeMap<_, _>>();
    let daily_coverage = daily_total
        .iter()
        .map(|(day, total)| {
            (
                *day,
                daily_present.get(day).copied().unwrap_or(0) as f64 / *total as f64,
            )
        })
        .collect::<BTreeMap<_, _>>();
    let minimum = finite_values.iter().copied().reduce(f64::min);
    let maximum = finite_values.iter().copied().reduce(f64::max);
    let mut blockers = Vec::new();
    if present == 0 {
        blockers.push(M0FeatureQualityBlockerV1::CompletelyMissing);
    } else {
        if minimum == maximum {
            blockers.push(M0FeatureQualityBlockerV1::Constant);
        }
        if coverage < config.min_overall_coverage {
            blockers.push(M0FeatureQualityBlockerV1::OverallCoverage);
        }
        if session_coverage
            .values()
            .any(|coverage| *coverage < config.min_session_coverage)
        {
            blockers.push(M0FeatureQualityBlockerV1::SessionCoverage);
        }
        if daily_coverage
            .values()
            .any(|coverage| *coverage < config.min_daily_coverage)
        {
            blockers.push(M0FeatureQualityBlockerV1::DailyCoverage);
        }
        if let (Some(low), Some(high)) = (
            daily_coverage.values().copied().reduce(f64::min),
            daily_coverage.values().copied().reduce(f64::max),
        ) && high - low > config.max_daily_coverage_spread
        {
            blockers.push(M0FeatureQualityBlockerV1::DailyCoverageSpread);
        }
    }
    if non_finite > 0 {
        blockers.push(M0FeatureQualityBlockerV1::NonFinite);
    }
    blockers.sort();
    blockers.dedup();
    M0FeatureQualityV1 {
        eligible: blockers.is_empty(),
        total,
        present,
        coverage,
        minimum,
        maximum,
        session_coverage,
        daily_coverage,
        blockers,
    }
}

fn dataset_session(timestamp_ms: i64) -> &'static str {
    match timestamp_ms.div_euclid(3_600_000).rem_euclid(24) {
        0..=7 => "asia",
        8..=15 => "europe",
        _ => "us",
    }
}

fn validate_quality_config(config: &M0DatasetQualityConfigV1) -> anyhow::Result<()> {
    for (name, value) in [
        ("min_overall_coverage", config.min_overall_coverage),
        ("min_session_coverage", config.min_session_coverage),
        ("min_daily_coverage", config.min_daily_coverage),
        (
            "max_daily_coverage_spread",
            config.max_daily_coverage_spread,
        ),
    ] {
        ensure!(
            value.is_finite() && (0.0..=1.0).contains(&value),
            "M0 quality threshold {name} is invalid"
        );
    }
    ensure!(
        config.min_enhanced_events > 0
            && config.min_enhanced_span_hours > 0
            && config.min_enhanced_events_per_session > 0,
        "M0 enhancement quality minimums must be positive"
    );
    Ok(())
}

pub fn aggregate_causal_microstructure(
    core: &M0CoreRowV1,
    source: &M0MicrostructureSourceV1,
) -> anyhow::Result<M0MicrostructureRowV1> {
    validate_microstructure_source(source)?;
    let mut windows = BTreeMap::new();
    for lookback_secs in [5_u32, 15, 30, 60, 120] {
        windows.insert(
            lookback_secs,
            aggregate_causal_window(core.sample_time_ms, lookback_secs, source),
        );
    }
    let future_rows_excluded = source.depth_deltas.len()
        - source
            .depth_deltas
            .partition_point(|row| row.ts_ms <= core.sample_time_ms)
        + source.behavior_windows.len()
        - source
            .behavior_windows
            .partition_point(|row| row.observed_at_ms <= core.sample_time_ms)
        + source.state_samples.len()
        - source
            .state_samples
            .partition_point(|row| row.emitted_at_ms <= core.sample_time_ms);
    Ok(M0MicrostructureRowV1 {
        schema_version: "ten_minute_m0_microstructure.v1".to_string(),
        source_protocol: default_legacy_microstructure_source_protocol(),
        event_cluster_id: core.event_cluster_id.clone(),
        sample_time_ms: core.sample_time_ms,
        windows,
        future_rows_excluded,
    })
}

pub fn aggregate_compact_causal_microstructure(
    core: &M0CoreRowV1,
    source: &[DepthCompactSecondV1],
) -> anyhow::Result<M0MicrostructureRowV1> {
    ensure!(
        source
            .windows(2)
            .all(|rows| rows[0].bucket_start_ms < rows[1].bucket_start_ms),
        "compact microstructure rows are not strictly chronological"
    );
    ensure!(
        source.iter().all(|row| {
            row.schema_version == DEPTH_COMPACT_SCHEMA_V1
                && row.bucket_end_ms == row.bucket_start_ms.saturating_add(1_000)
                && row.last_received_time_ms <= row.bucket_end_ms
        }),
        "compact microstructure source is invalid"
    );
    if let Some(first) = source.first() {
        ensure!(
            source.iter().all(|row| row.symbol == first.symbol),
            "compact microstructure symbols are mixed"
        );
    }
    let windows = [5_u32, 15, 30, 60, 120]
        .into_iter()
        .map(|lookback_secs| {
            (
                lookback_secs,
                aggregate_compact_causal_window(core.sample_time_ms, lookback_secs, source),
            )
        })
        .collect();
    Ok(M0MicrostructureRowV1 {
        schema_version: "ten_minute_m0_microstructure.depth_compact.v1".into(),
        source_protocol: DEPTH_COMPACT_SCHEMA_V1.into(),
        event_cluster_id: core.event_cluster_id.clone(),
        sample_time_ms: core.sample_time_ms,
        windows,
        future_rows_excluded: source.len()
            - source.partition_point(|row| row.bucket_end_ms <= core.sample_time_ms),
    })
}

fn aggregate_compact_causal_window(
    sample_time_ms: i64,
    lookback_secs: u32,
    source: &[DepthCompactSecondV1],
) -> CausalWindowAggregateV1 {
    let lower_ms = sample_time_ms.saturating_sub(i64::from(lookback_secs) * 1_000);
    let mut aggregate = CausalWindowAggregateV1 {
        lookback_secs,
        ..Default::default()
    };
    let start = source.partition_point(|row| row.bucket_end_ms <= lower_ms);
    let end = source.partition_point(|row| row.bucket_end_ms <= sample_time_ms);
    for row in &source[start..end] {
        observe_source_time(&mut aggregate, row.bucket_end_ms);
        aggregate.depth_row_count = aggregate
            .depth_row_count
            .saturating_add(row.input_row_count);
        aggregate.behavior_row_count = aggregate.behavior_row_count.saturating_add(1);
        aggregate.state_row_count = aggregate.state_row_count.saturating_add(1);
        aggregate.bid_add_qty += row.bid_add_qty;
        aggregate.ask_add_qty += row.ask_add_qty;
        aggregate.bid_cancel_qty += row.bid_cancel_qty;
        aggregate.ask_cancel_qty += row.ask_cancel_qty;
        aggregate.bid_execute_qty += row.bid_execute_qty;
        aggregate.ask_execute_qty += row.ask_execute_qty;
        aggregate.bid_pulling_count = aggregate
            .bid_pulling_count
            .saturating_add(row.bid_pulling_count);
        aggregate.ask_pulling_count = aggregate
            .ask_pulling_count
            .saturating_add(row.ask_pulling_count);
        aggregate.bid_refill_count = aggregate
            .bid_refill_count
            .saturating_add(row.bid_refill_count);
        aggregate.ask_refill_count = aggregate
            .ask_refill_count
            .saturating_add(row.ask_refill_count);
        aggregate.execute_count = aggregate
            .execute_count
            .saturating_add(row.rapid_execution_count);
        aggregate.behavior_cancel_qty += row.bid_cancel_qty + row.ask_cancel_qty;
        aggregate.behavior_add_qty += row.bid_add_qty + row.ask_add_qty;
        aggregate.behavior_execute_qty += row.bid_execute_qty + row.ask_execute_qty;
        aggregate.max_churn_score = aggregate.max_churn_score.max(row.max_churn_score);
        aggregate.max_vacuum_score = aggregate.max_vacuum_score.max(row.max_vacuum_score);
        aggregate.bid_add_then_cancel_qty += row.bid_add_then_cancel_qty;
        aggregate.ask_add_then_cancel_qty += row.ask_add_then_cancel_qty;
        aggregate.bid_cancel_then_refill_qty += row.bid_cancel_then_refill_qty;
        aggregate.ask_cancel_then_refill_qty += row.ask_cancel_then_refill_qty;
        aggregate.rapid_execution_count = aggregate
            .rapid_execution_count
            .saturating_add(row.rapid_execution_count);
        aggregate.suspected_spoof_count = aggregate
            .suspected_spoof_count
            .saturating_add(row.suspected_spoof_count);
    }
    aggregate.cancel_execute_ratio = (aggregate.behavior_execute_qty > 0.0)
        .then_some(aggregate.behavior_cancel_qty / aggregate.behavior_execute_qty);
    let total_side_cancel = aggregate.bid_cancel_qty + aggregate.ask_cancel_qty;
    aggregate.side_cancel_asymmetry = (total_side_cancel > 0.0)
        .then_some((aggregate.bid_cancel_qty - aggregate.ask_cancel_qty) / total_side_cancel);
    if let (Some(first), Some(last)) = (aggregate.first_source_ts_ms, aggregate.last_source_ts_ms) {
        aggregate.covered_ms = last.saturating_sub(first);
        aggregate.last_source_age_ms = Some(sample_time_ms.saturating_sub(last));
    }
    aggregate
}

pub(super) fn default_legacy_microstructure_source_protocol() -> String {
    "depth.v3+depth_behavior_windows.v3+microstructure.v3".into()
}

pub fn core_feature_observations(
    core: &[M0CoreRowV1],
) -> anyhow::Result<Vec<M0FeatureObservationV1>> {
    core.iter()
        .map(|row| {
            let input = build_m0_internal_input(&row.feature_context)?;
            let values = M0InternalFeature::ALL
                .into_iter()
                .map(|feature| {
                    let value = match input.values.get(&feature) {
                        Some(M0FeatureValue::Numeric(value)) => Some(*value),
                        Some(M0FeatureValue::Category(value)) => Some(category_audit_code(value)),
                        None => None,
                    };
                    (feature.name().to_string(), value)
                })
                .collect();
            Ok(M0FeatureObservationV1 {
                event_id: row.event_cluster_id.clone(),
                timestamp_ms: row.sample_time_ms,
                values,
            })
        })
        .collect()
}

fn category_audit_code(value: &str) -> f64 {
    let digest = Sha256::digest(value.as_bytes());
    u64::from_be_bytes([
        0, 0, digest[0], digest[1], digest[2], digest[3], digest[4], digest[5],
    ]) as f64
}
