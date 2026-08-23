use super::*;

pub fn filter_recent_records(
    records: &[MicrostructureMarkoutRecord],
    recent_hours: u64,
) -> Vec<MicrostructureMarkoutRecord> {
    let Some(latest_ts_ms) = records
        .iter()
        .filter_map(|record| parse_sample_time_ms(&record.sample_time))
        .max()
    else {
        return Vec::new();
    };
    let cutoff_ts_ms = latest_ts_ms - (recent_hours as i64) * 60 * 60 * 1_000;
    records
        .iter()
        .filter(|record| {
            parse_sample_time_ms(&record.sample_time).is_some_and(|ts_ms| ts_ms >= cutoff_ts_ms)
        })
        .cloned()
        .collect()
}

pub fn build_windowed_edge_baseline_reports(
    records: &[MicrostructureMarkoutRecord],
    config: EdgeBaselineConfig,
    window_hours: u64,
) -> Vec<WindowedEdgeBaselineReport> {
    let window_hours = window_hours.max(1);
    let window_ms = (window_hours as i64) * 60 * 60 * 1_000;
    let mut buckets = BTreeMap::<i64, Vec<MicrostructureMarkoutRecord>>::new();
    for record in records {
        let Some(ts_ms) = parse_sample_time_ms(&record.sample_time) else {
            continue;
        };
        let window_start_ms = (ts_ms / window_ms) * window_ms;
        buckets
            .entry(window_start_ms)
            .or_default()
            .push(record.clone());
    }

    buckets
        .into_iter()
        .map(|(window_start_ms, rows)| WindowedEdgeBaselineReport {
            window_start: format_time_ms(window_start_ms),
            window_end: format_time_ms(window_start_ms + window_ms),
            report: build_edge_baseline_report(&rows, config),
        })
        .collect()
}

pub fn build_forward_window_edge_report(
    records: &[MicrostructureMarkoutRecord],
    config: EdgeBaselineConfig,
    spec: ForwardWindowSpec,
) -> anyhow::Result<ForwardWindowEdgeReport> {
    anyhow::ensure!(
        spec.window_end_ms > spec.window_start_ms,
        "forward window end must be after start"
    );
    anyhow::ensure!(
        spec.window_start_ms
            == spec.slot_start_ms + (spec.random_offset_minutes as i64) * 60 * 1_000,
        "forward window start must match slot start plus random offset"
    );
    anyhow::ensure!(
        spec.finalized_at_ms >= spec.window_end_ms + (spec.settlement_delay_sec as i64) * 1_000,
        "forward window finalized before settlement delay elapsed"
    );

    let rows = records
        .iter()
        .filter(|record| {
            parse_sample_time_ms(&record.sample_time)
                .is_some_and(|ts_ms| ts_ms >= spec.window_start_ms && ts_ms < spec.window_end_ms)
        })
        .cloned()
        .collect::<Vec<_>>();

    Ok(ForwardWindowEdgeReport {
        report_kind: "realized_edge_report",
        signal_time_field: "sample_time",
        schedule: ForwardWindowSchedule {
            schedule_seed: spec.schedule_seed,
            slot_start: format_time_ms(spec.slot_start_ms),
            random_offset_minutes: spec.random_offset_minutes,
            window_start: format_time_ms(spec.window_start_ms),
            window_end: format_time_ms(spec.window_end_ms),
            settlement_delay_sec: spec.settlement_delay_sec,
            finalized_at: format_time_ms(spec.finalized_at_ms),
        },
        coverage: None,
        report: build_edge_baseline_report(&rows, config),
    })
}

pub fn build_freeze_window_metrics(
    records: &[MicrostructureMarkoutRecord],
    config: EdgeBaselineConfig,
    window_start_ms: i64,
    window_end_ms: i64,
) -> Vec<FreezeWindowMetric> {
    if window_end_ms <= window_start_ms {
        return Vec::new();
    }
    let mut eligible = records
        .iter()
        .filter(|record| record_eligible(record, config))
        .filter(|record| is_modern_schema(record) && has_complete_context(record))
        .filter_map(|record| {
            parse_sample_time_ms(&record.sample_time).and_then(|ts_ms| {
                (ts_ms >= window_start_ms && ts_ms < window_end_ms)
                    .then(|| (ts_ms, hour_bucket_ms(ts_ms), record))
            })
        })
        .collect::<Vec<_>>();
    eligible.sort_by_key(|(ts_ms, _, _)| *ts_ms);
    let clustered =
        cluster_eligible_records(&eligible, (config.cluster_gap_sec.max(1) as i64) * 1_000);

    let mut hourly_baseline = BTreeMap::<(String, String, String, DirectionalSide), Stats>::new();
    for (_, hour, record) in &clustered {
        let market_session = normalized_context(&record.market_session);
        let volatility_bucket = volatility_bucket(record.volatility_60s_bps).to_string();
        for side in [DirectionalSide::Up, DirectionalSide::Down] {
            hourly_baseline
                .entry((
                    hour.clone(),
                    market_session.clone(),
                    volatility_bucket.clone(),
                    side,
                ))
                .or_default()
                .record(record.raw_markout_bps, side);
        }
    }

    let mut accumulators = BTreeMap::<String, (CandidateSignature, FreezeMetricAccumulator)>::new();
    for (ts_ms, hour, record) in &clustered {
        for trade_side in [TradeSide::FollowCvd, TradeSide::ReverseCvd] {
            let Some(actual_side) = actual_side(record.cvd_trend.as_str(), trade_side) else {
                continue;
            };
            let market_session = normalized_context(&record.market_session);
            let volatility_bucket = volatility_bucket(record.volatility_60s_bps).to_string();
            let Some(baseline) = hourly_baseline.get(&(
                hour.clone(),
                market_session.clone(),
                volatility_bucket.clone(),
                actual_side,
            )) else {
                continue;
            };
            let signature = CandidateSignature {
                schema_version: record.schema_version.clone(),
                feature_version: record.feature_version.clone(),
                cluster_gap_sec: config.cluster_gap_sec,
                flow_state: record.flow_state.clone(),
                cvd_trend: record.cvd_trend.clone(),
                depth_pressure: record.depth_pressure.clone(),
                trade_side: match trade_side {
                    TradeSide::FollowCvd => "FollowCvd",
                    TradeSide::ReverseCvd => "ReverseCvd",
                }
                .to_string(),
                vp_10m_position: normalized_context(&record.vp_10m_position),
                market_session,
                volatility_bucket,
                horizon_sec: SETTLEMENT_HORIZON_SECS,
                payout_r: STANDARD_WIN_R,
            };
            let condition_hash = signature.condition_hash();
            let accumulator = &mut accumulators
                .entry(condition_hash)
                .or_insert_with(|| (signature, FreezeMetricAccumulator::default()))
                .1;
            accumulator
                .stats
                .record(record.raw_markout_bps, actual_side);
            accumulator.baseline_ev_sum += baseline.ev();
            let condition_result_r = EventContractPayoff::standard().realized_r(
                if actual_side.signed_bps(record.raw_markout_bps) > 0.0 {
                    EventOutcome::Win
                } else {
                    EventOutcome::Loss
                },
            );
            accumulator
                .condition_points
                .push((*ts_ms, condition_result_r));
            accumulator
                .edge_points
                .push((*ts_ms, condition_result_r - baseline.ev()));
        }
    }

    let mut metrics = accumulators
        .into_values()
        .filter(|(_, accumulator)| accumulator.stats.samples >= config.min_samples)
        .map(|(signature, accumulator)| {
            let samples = accumulator.stats.samples;
            let baseline_ev_r = accumulator.baseline_ev_sum / samples as f64;
            let condition_ev_r = accumulator.stats.ev();
            let condition_ev_ci_lower_r = block_bootstrap_ci(&accumulator.condition_points).0;
            let edge_ci_lower_r = block_bootstrap_ci(&accumulator.edge_points).0;
            let distinct_10m_blocks = accumulator
                .edge_points
                .iter()
                .map(|(ts_ms, _)| ts_ms / BLOCK_BOOTSTRAP_MS)
                .collect::<std::collections::BTreeSet<_>>()
                .len();
            let mut blocks = BTreeMap::<i64, FreezeBlockEvidence>::new();
            for ((ts_ms, condition_result_r), (_, edge_r)) in accumulator
                .condition_points
                .iter()
                .zip(&accumulator.edge_points)
            {
                let block_start_ms = (ts_ms / BLOCK_BOOTSTRAP_MS) * BLOCK_BOOTSTRAP_MS;
                let block = blocks
                    .entry(block_start_ms)
                    .or_insert_with(|| FreezeBlockEvidence {
                        block_start_ms,
                        samples: 0,
                        wins: 0,
                        condition_payoff_sum_r: 0.0,
                        edge_sum_r: 0.0,
                    });
                block.samples += 1;
                block.wins += usize::from(*condition_result_r > 0.0);
                block.condition_payoff_sum_r += condition_result_r;
                block.edge_sum_r += edge_r;
            }
            FreezeWindowMetric {
                signature,
                samples,
                wins: accumulator.stats.wins,
                distinct_10m_blocks,
                condition_ev_r,
                baseline_ev_r,
                edge_vs_baseline_r: condition_ev_r - baseline_ev_r,
                condition_ev_ci_lower_r,
                edge_ci_lower_r,
                blocks: blocks.into_values().collect(),
            }
        })
        .collect::<Vec<_>>();
    metrics.sort_by(|a, b| {
        b.edge_vs_baseline_r
            .total_cmp(&a.edge_vs_baseline_r)
            .then_with(|| b.samples.cmp(&a.samples))
    });
    metrics
}

pub fn build_out_of_sample_edge_report(
    records: &[MicrostructureMarkoutRecord],
    config: EdgeBaselineConfig,
    train_fraction: f64,
) -> anyhow::Result<OutOfSampleEdgeReport> {
    anyhow::ensure!(
        train_fraction > 0.0 && train_fraction < 1.0,
        "train fraction must be between 0 and 1"
    );
    let mut chronological = records
        .iter()
        .filter(|record| record_eligible(record, config) && has_complete_context(record))
        .filter_map(|record| parse_sample_time_ms(&record.sample_time).map(|ts| (ts, record)))
        .collect::<Vec<_>>();
    chronological.sort_by_key(|(ts, _)| *ts);
    let split = ((chronological.len() as f64) * train_fraction).floor() as usize;
    anyhow::ensure!(
        split > 0 && split < chronological.len(),
        "insufficient rows for split"
    );

    let train_records = chronological[..split]
        .iter()
        .map(|(_, record)| (*record).clone())
        .collect::<Vec<_>>();
    let evaluation_records = chronological[split..]
        .iter()
        .map(|(_, record)| (*record).clone())
        .collect::<Vec<_>>();
    let train = build_edge_baseline_report(&train_records, config);
    let selected_signatures = train
        .groups
        .iter()
        .map(group_signature)
        .collect::<std::collections::BTreeSet<_>>();
    let selected_train_groups = selected_signatures.len();
    let mut evaluation = build_edge_baseline_report(&evaluation_records, config);
    evaluation
        .groups
        .retain(|group| selected_signatures.contains(&group_signature(group)));

    Ok(OutOfSampleEdgeReport {
        train_fraction,
        selected_train_groups,
        train,
        evaluation,
    })
}
