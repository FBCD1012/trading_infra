use super::*;

use super::sqlite_reconciliation::required_csv;

pub fn load_microstructure_source_files(
    depth_delta_path: &Path,
    behavior_path: &Path,
    state_samples_path: &Path,
    lower_ms: i64,
    cutoff_ms: i64,
) -> anyhow::Result<M0MicrostructureSourceV1> {
    ensure!(lower_ms <= cutoff_ms, "invalid microstructure source range");
    let mut source = M0MicrostructureSourceV1::default();
    visit_csv(depth_delta_path, |indexes, fields| {
        let get = |name: &str| {
            indexes
                .get(name)
                .and_then(|index| fields.get(*index))
                .map(String::as_str)
        };
        if get("schema_version") != Some("depth.v3") {
            anyhow::bail!("unsupported depth-delta schema");
        }
        let ts_ms = parse_required::<i64>(get("ts_ms"), "ts_ms")?;
        if (lower_ms..=cutoff_ms).contains(&ts_ms) {
            source.depth_deltas.push(M0DepthDeltaV1 {
                ts_ms,
                side: required_csv(get("side"))?.to_string(),
                add_qty: parse_required(get("add_qty"), "add_qty")?,
                cancel_qty: parse_required(get("cancel_qty_est"), "cancel_qty_est")?,
                execute_qty: parse_required(get("execute_qty_est"), "execute_qty_est")?,
                churn_score: parse_required(get("churn_score"), "churn_score")?,
                vacuum_score: parse_required(get("vacuum_score"), "vacuum_score")?,
                behavior: required_csv(get("behavior"))?.to_string(),
            });
        }
        Ok(())
    })?;
    visit_csv(behavior_path, |indexes, fields| {
        let get = |name: &str| {
            indexes
                .get(name)
                .and_then(|index| fields.get(*index))
                .map(String::as_str)
        };
        let start_ms = parse_required::<i64>(get("window_start_ms"), "window_start_ms")?;
        let window_secs = parse_required::<i64>(get("window_secs"), "window_secs")?;
        let observed_at_ms = start_ms.saturating_add(window_secs.saturating_mul(1_000));
        if (lower_ms..=cutoff_ms).contains(&observed_at_ms) {
            source.behavior_windows.push(M0BehaviorWindowV1 {
                observed_at_ms,
                bid_pulling_count: parse_required(get("bid_pulling_count"), "bid_pulling_count")?,
                ask_pulling_count: parse_required(get("ask_pulling_count"), "ask_pulling_count")?,
                bid_refill_count: parse_required(get("bid_refill_count"), "bid_refill_count")?,
                ask_refill_count: parse_required(get("ask_refill_count"), "ask_refill_count")?,
                execute_count: parse_required(get("execute_count"), "execute_count")?,
                cancel_qty: parse_required(get("cancel_qty_est"), "cancel_qty_est")?,
                add_qty: parse_required(get("add_qty"), "add_qty")?,
                execute_qty: parse_required(get("execute_qty_est"), "execute_qty_est")?,
                max_churn_score: parse_required(get("max_churn_score"), "max_churn_score")?,
                max_vacuum_score: parse_required(get("max_vacuum_score"), "max_vacuum_score")?,
                bid_add_then_cancel_qty: parse_required(
                    get("bid_add_then_cancel_qty"),
                    "bid_add_then_cancel_qty",
                )?,
                ask_add_then_cancel_qty: parse_required(
                    get("ask_add_then_cancel_qty"),
                    "ask_add_then_cancel_qty",
                )?,
                bid_cancel_then_refill_qty: parse_required(
                    get("bid_cancel_then_refill_qty"),
                    "bid_cancel_then_refill_qty",
                )?,
                ask_cancel_then_refill_qty: parse_required(
                    get("ask_cancel_then_refill_qty"),
                    "ask_cancel_then_refill_qty",
                )?,
            });
        }
        Ok(())
    })?;
    let mut seen_state = BTreeSet::new();
    visit_csv(state_samples_path, |indexes, fields| {
        let get = |name: &str| {
            indexes
                .get(name)
                .and_then(|index| fields.get(*index))
                .map(String::as_str)
        };
        if get("schema_version") != Some("microstructure.v3") {
            anyhow::bail!("unsupported microstructure-state schema");
        }
        let emitted_at_ms = parse_required::<i64>(get("emitted_time_ms"), "emitted_time_ms")?;
        let observation_id = required_csv(get("observation_id"))?;
        if (lower_ms..=cutoff_ms).contains(&emitted_at_ms)
            && seen_state.insert(observation_id.to_string())
        {
            source.state_samples.push(M0StateSampleV1 {
                emitted_at_ms,
                rapid_execution: parse_optional_bool(get("rapid_execution"))?,
                suspected_spoof_liquidity: parse_optional_bool(get("suspected_spoof_liquidity"))?,
            });
        }
        Ok(())
    })?;
    source.depth_deltas.sort_by_key(|row| row.ts_ms);
    source
        .behavior_windows
        .sort_by_key(|row| row.observed_at_ms);
    source.state_samples.sort_by_key(|row| row.emitted_at_ms);
    validate_microstructure_source(&source)?;
    Ok(source)
}

pub(super) fn visit_csv(
    path: &Path,
    mut visitor: impl FnMut(&BTreeMap<&str, usize>, &[String]) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    let file =
        fs::File::open(path).with_context(|| format!("failed to open {}", path.display()))?;
    let mut lines = BufReader::new(file).lines();
    let header = lines.next().transpose()?.context("CSV source is empty")?;
    let columns = trading_infra::storage::csv::parse_line(&header);
    let indexes = columns
        .iter()
        .enumerate()
        .map(|(index, name)| (name.as_str(), index))
        .collect::<BTreeMap<_, _>>();
    for line in lines {
        let fields = trading_infra::storage::csv::parse_line(&line?);
        if fields.iter().all(|field| field.trim().is_empty()) {
            continue;
        }
        visitor(&indexes, &fields)?;
    }
    Ok(())
}

pub(super) fn parse_required<T: std::str::FromStr>(
    value: Option<&str>,
    name: &str,
) -> anyhow::Result<T>
where
    T::Err: std::error::Error + Send + Sync + 'static,
{
    required_csv(value)?
        .parse()
        .with_context(|| format!("invalid CSV field {name}"))
}

fn parse_optional_bool(value: Option<&str>) -> anyhow::Result<Option<bool>> {
    match value.map(str::trim).filter(|value| !value.is_empty()) {
        None => Ok(None),
        Some("true" | "1") => Ok(Some(true)),
        Some("false" | "0") => Ok(Some(false)),
        Some(value) => anyhow::bail!("invalid optional boolean {value}"),
    }
}

pub(super) fn aggregate_causal_window(
    sample_time_ms: i64,
    lookback_secs: u32,
    source: &M0MicrostructureSourceV1,
) -> CausalWindowAggregateV1 {
    let lower = sample_time_ms.saturating_sub(i64::from(lookback_secs) * 1_000);
    let mut aggregate = CausalWindowAggregateV1 {
        lookback_secs,
        ..Default::default()
    };
    let depth_start = source.depth_deltas.partition_point(|row| row.ts_ms < lower);
    let depth_end = source
        .depth_deltas
        .partition_point(|row| row.ts_ms <= sample_time_ms);
    for row in &source.depth_deltas[depth_start..depth_end] {
        observe_source_time(&mut aggregate, row.ts_ms);
        aggregate.depth_row_count += 1;
        let bid = row.side.eq_ignore_ascii_case("bid");
        if bid {
            aggregate.bid_add_qty += row.add_qty;
            aggregate.bid_cancel_qty += row.cancel_qty;
            aggregate.bid_execute_qty += row.execute_qty;
        } else {
            aggregate.ask_add_qty += row.add_qty;
            aggregate.ask_cancel_qty += row.cancel_qty;
            aggregate.ask_execute_qty += row.execute_qty;
        }
        aggregate.max_churn_score = aggregate.max_churn_score.max(row.churn_score);
        aggregate.max_vacuum_score = aggregate.max_vacuum_score.max(row.vacuum_score);
    }
    let behavior_start = source
        .behavior_windows
        .partition_point(|row| row.observed_at_ms < lower);
    let behavior_end = source
        .behavior_windows
        .partition_point(|row| row.observed_at_ms <= sample_time_ms);
    for row in &source.behavior_windows[behavior_start..behavior_end] {
        observe_source_time(&mut aggregate, row.observed_at_ms);
        aggregate.behavior_row_count += 1;
        aggregate.bid_pulling_count += row.bid_pulling_count;
        aggregate.ask_pulling_count += row.ask_pulling_count;
        aggregate.bid_refill_count += row.bid_refill_count;
        aggregate.ask_refill_count += row.ask_refill_count;
        aggregate.execute_count += row.execute_count;
        aggregate.behavior_cancel_qty += row.cancel_qty;
        aggregate.behavior_add_qty += row.add_qty;
        aggregate.behavior_execute_qty += row.execute_qty;
        aggregate.max_churn_score = aggregate.max_churn_score.max(row.max_churn_score);
        aggregate.max_vacuum_score = aggregate.max_vacuum_score.max(row.max_vacuum_score);
        aggregate.bid_add_then_cancel_qty += row.bid_add_then_cancel_qty;
        aggregate.ask_add_then_cancel_qty += row.ask_add_then_cancel_qty;
        aggregate.bid_cancel_then_refill_qty += row.bid_cancel_then_refill_qty;
        aggregate.ask_cancel_then_refill_qty += row.ask_cancel_then_refill_qty;
    }
    let state_start = source
        .state_samples
        .partition_point(|row| row.emitted_at_ms < lower);
    let state_end = source
        .state_samples
        .partition_point(|row| row.emitted_at_ms <= sample_time_ms);
    for row in &source.state_samples[state_start..state_end] {
        observe_source_time(&mut aggregate, row.emitted_at_ms);
        aggregate.state_row_count += 1;
        aggregate.rapid_execution_count += u64::from(row.rapid_execution == Some(true));
        aggregate.suspected_spoof_count += u64::from(row.suspected_spoof_liquidity == Some(true));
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

pub(super) fn observe_source_time(aggregate: &mut CausalWindowAggregateV1, timestamp: i64) {
    aggregate.first_source_ts_ms = Some(
        aggregate
            .first_source_ts_ms
            .map_or(timestamp, |value| value.min(timestamp)),
    );
    aggregate.last_source_ts_ms = Some(
        aggregate
            .last_source_ts_ms
            .map_or(timestamp, |value| value.max(timestamp)),
    );
}

pub(super) fn validate_microstructure_source(
    source: &M0MicrostructureSourceV1,
) -> anyhow::Result<()> {
    for row in &source.depth_deltas {
        ensure!(row.ts_ms >= 0, "depth timestamp is negative");
        ensure!(
            row.side.eq_ignore_ascii_case("bid") || row.side.eq_ignore_ascii_case("ask"),
            "depth side is unsupported"
        );
        for value in [
            row.add_qty,
            row.cancel_qty,
            row.execute_qty,
            row.churn_score,
            row.vacuum_score,
        ] {
            ensure!(value.is_finite() && value >= 0.0, "invalid depth value");
        }
    }
    for row in &source.behavior_windows {
        ensure!(row.observed_at_ms >= 0, "behavior timestamp is negative");
        for value in [
            row.cancel_qty,
            row.add_qty,
            row.execute_qty,
            row.max_churn_score,
            row.max_vacuum_score,
            row.bid_add_then_cancel_qty,
            row.ask_add_then_cancel_qty,
            row.bid_cancel_then_refill_qty,
            row.ask_cancel_then_refill_qty,
        ] {
            ensure!(value.is_finite() && value >= 0.0, "invalid behavior value");
        }
    }
    ensure!(
        source
            .state_samples
            .iter()
            .all(|row| row.emitted_at_ms >= 0),
        "state-sample timestamp is negative"
    );
    Ok(())
}
