use super::*;

const MAX_SOURCE_CLOCK_SKEW_MS: i64 = 1_000;
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DepthSecondAccumulatorStats {
    pub emitted_seconds: u64,
    pub missing_seconds: u64,
    pub late_rows: u64,
    pub dropped_rows: u64,
}

#[derive(Debug)]
pub struct DepthSecondAccumulator {
    symbol: String,
    current: Option<DepthSecondState>,
    pending_behavior: BTreeMap<i64, DepthBehaviorWindowRow>,
    pending_late_rows: u64,
    pending_dropped_rows: u64,
    stats: DepthSecondAccumulatorStats,
}

#[derive(Debug)]
struct DepthSecondState {
    bucket_start_ms: i64,
    last_exchange_event_time_ms: Option<i64>,
    last_received_time_ms: i64,
    input_row_count: u64,
    update_ids: BTreeSet<u64>,
    bid_add_qty: f64,
    ask_add_qty: f64,
    bid_cancel_qty: f64,
    ask_cancel_qty: f64,
    bid_execute_qty: f64,
    ask_execute_qty: f64,
    bid_pulling_count: u64,
    ask_pulling_count: u64,
    bid_refill_count: u64,
    ask_refill_count: u64,
    max_churn_score: f64,
    max_vacuum_score: f64,
    execute_count: u64,
    delayed_source_rows: bool,
}

impl DepthSecondAccumulator {
    pub fn new(symbol: impl Into<String>) -> Self {
        Self {
            symbol: symbol.into(),
            current: None,
            pending_behavior: BTreeMap::new(),
            pending_late_rows: 0,
            pending_dropped_rows: 0,
            stats: DepthSecondAccumulatorStats::default(),
        }
    }

    pub fn stats(&self) -> DepthSecondAccumulatorStats {
        self.stats
    }

    pub fn push(
        &mut self,
        row: DepthDeltaTapeRow,
        behavior: Option<DepthBehaviorWindowRow>,
    ) -> anyhow::Result<Option<DepthCompactSecondV1>> {
        if let Some(behavior) = behavior {
            self.observe_behavior(behavior);
        }

        ensure!(
            row.symbol == self.symbol,
            "depth compact symbol mismatch: expected {}, found {}",
            self.symbol,
            row.symbol
        );
        ensure_finite_non_negative(&row)?;

        // Delivery age is not clock corruption. Retain past exchange events
        // in the factual receive bucket, but mark them unsuitable for strict
        // research coverage. Future or mutually inconsistent clocks still fail.
        let exchange_clocks = [row.exchange_event_time_ms, row.transaction_time_ms];
        let inconsistent_clocks = row.ts_ms.abs_diff(row.received_time_ms)
            > MAX_SOURCE_CLOCK_SKEW_MS as u64
            || exchange_clocks.iter().flatten().any(|time| {
                time.saturating_sub(row.ts_ms.min(row.received_time_ms)) > MAX_SOURCE_CLOCK_SKEW_MS
            })
            || row
                .exchange_event_time_ms
                .zip(row.transaction_time_ms)
                .is_some_and(|(event, transaction)| {
                    event.abs_diff(transaction) > MAX_SOURCE_CLOCK_SKEW_MS as u64
                });
        let latest_source_ms = effective_bucket_timestamp_ms(
            row.ts_ms,
            row.received_time_ms,
            row.exchange_event_time_ms,
            row.transaction_time_ms,
        );
        let earliest_source_ms = exchange_clocks
            .iter()
            .flatten()
            .copied()
            .fold(row.ts_ms.min(row.received_time_ms), i64::min);
        let delayed_source_rows =
            latest_source_ms.saturating_sub(earliest_source_ms) > MAX_SOURCE_CLOCK_SKEW_MS;
        if inconsistent_clocks {
            self.stats.dropped_rows = self.stats.dropped_rows.saturating_add(1);
            self.pending_dropped_rows = self.pending_dropped_rows.saturating_add(1);
            anyhow::bail!(
                "depth source clocks diverge by more than {MAX_SOURCE_CLOCK_SKEW_MS}ms for row {}",
                row.observation_id
            );
        }

        // Binance event/transaction time can cross a UTC-second boundary a few
        // milliseconds before the local receive clock. Bucket by the latest
        // factual source clock, while retaining the clock integrity guard above.
        let bucket_start_ms = latest_source_ms.div_euclid(SECOND_MS) * SECOND_MS;
        let bucket_end_ms = bucket_start_ms.saturating_add(SECOND_MS);
        if row.received_time_ms > bucket_end_ms
            || row
                .exchange_event_time_ms
                .is_some_and(|value| value > bucket_end_ms)
            || row
                .transaction_time_ms
                .is_some_and(|value| value > bucket_end_ms)
        {
            self.stats.dropped_rows = self.stats.dropped_rows.saturating_add(1);
            self.pending_dropped_rows = self.pending_dropped_rows.saturating_add(1);
            anyhow::bail!(
                "depth source timestamp exceeds bucket close {bucket_end_ms} for row {}",
                row.observation_id
            );
        }

        if self
            .current
            .as_ref()
            .is_some_and(|current| bucket_start_ms < current.bucket_start_ms)
        {
            self.stats.late_rows = self.stats.late_rows.saturating_add(1);
            self.pending_late_rows = self.pending_late_rows.saturating_add(1);
            return Ok(None);
        }

        let emitted = if let Some(current_start_ms) = self
            .current
            .as_ref()
            .map(|current| current.bucket_start_ms)
            .filter(|current_start_ms| bucket_start_ms > *current_start_ms)
        {
            let elapsed_seconds = bucket_start_ms
                .saturating_sub(current_start_ms)
                .div_euclid(SECOND_MS);
            self.stats.missing_seconds = self
                .stats
                .missing_seconds
                .saturating_add(elapsed_seconds.saturating_sub(1) as u64);
            self.emit_current()
        } else {
            None
        };

        let state = self
            .current
            .get_or_insert_with(|| DepthSecondState::new(bucket_start_ms));
        state.observe(&row);
        state.delayed_source_rows |= delayed_source_rows;
        Ok(emitted)
    }

    pub fn flush(&mut self) -> Option<DepthCompactSecondV1> {
        self.emit_current()
    }

    pub fn observe_behavior_window(&mut self, behavior: DepthBehaviorWindowRow) {
        self.observe_behavior(behavior);
    }

    fn observe_behavior(&mut self, behavior: DepthBehaviorWindowRow) {
        if behavior.window_secs != 1 {
            return;
        }
        if self
            .current
            .as_ref()
            .is_some_and(|current| behavior.window_start_ms < current.bucket_start_ms)
        {
            self.stats.late_rows = self
                .stats
                .late_rows
                .saturating_add(behavior.row_count as u64);
            self.pending_late_rows = self
                .pending_late_rows
                .saturating_add(behavior.row_count as u64);
            return;
        }
        self.pending_behavior
            .entry(behavior.window_start_ms)
            .and_modify(|existing| merge_behavior(existing, &behavior))
            .or_insert(behavior);
    }

    fn emit_current(&mut self) -> Option<DepthCompactSecondV1> {
        let current = self.current.take()?;
        let behavior = self.pending_behavior.remove(&current.bucket_start_ms);
        let late_rows = std::mem::take(&mut self.pending_late_rows);
        let dropped_rows = std::mem::take(&mut self.pending_dropped_rows);
        self.stats.emitted_seconds = self.stats.emitted_seconds.saturating_add(1);
        Some(current.finish(&self.symbol, behavior.as_ref(), late_rows, dropped_rows))
    }
}

impl DepthSecondState {
    fn new(bucket_start_ms: i64) -> Self {
        Self {
            bucket_start_ms,
            last_exchange_event_time_ms: None,
            last_received_time_ms: i64::MIN,
            input_row_count: 0,
            update_ids: BTreeSet::new(),
            bid_add_qty: 0.0,
            ask_add_qty: 0.0,
            bid_cancel_qty: 0.0,
            ask_cancel_qty: 0.0,
            bid_execute_qty: 0.0,
            ask_execute_qty: 0.0,
            bid_pulling_count: 0,
            ask_pulling_count: 0,
            bid_refill_count: 0,
            ask_refill_count: 0,
            max_churn_score: 0.0,
            max_vacuum_score: 0.0,
            execute_count: 0,
            delayed_source_rows: false,
        }
    }

    fn observe(&mut self, row: &DepthDeltaTapeRow) {
        self.input_row_count = self.input_row_count.saturating_add(1);
        self.update_ids.insert(row.final_update_id);
        self.last_exchange_event_time_ms =
            match (self.last_exchange_event_time_ms, row.exchange_event_time_ms) {
                (Some(left), Some(right)) => Some(left.max(right)),
                (None, value) | (value, None) => value,
            };
        self.last_received_time_ms = self.last_received_time_ms.max(row.received_time_ms);
        match row.side {
            PriceBucketSide::Bid => {
                self.bid_add_qty += row.add_qty;
                self.bid_cancel_qty += row.cancel_qty_est;
                self.bid_execute_qty += row.execute_qty_est;
            }
            PriceBucketSide::Ask => {
                self.ask_add_qty += row.add_qty;
                self.ask_cancel_qty += row.cancel_qty_est;
                self.ask_execute_qty += row.execute_qty_est;
            }
        }
        match (row.side, row.behavior.as_str()) {
            (PriceBucketSide::Bid, "BidPulling" | "BidPullingWithExecution") => {
                self.bid_pulling_count = self.bid_pulling_count.saturating_add(1)
            }
            (PriceBucketSide::Ask, "AskPulling" | "AskPullingWithExecution") => {
                self.ask_pulling_count = self.ask_pulling_count.saturating_add(1)
            }
            (PriceBucketSide::Bid, "Refill") => {
                self.bid_refill_count = self.bid_refill_count.saturating_add(1)
            }
            (PriceBucketSide::Ask, "Refill") => {
                self.ask_refill_count = self.ask_refill_count.saturating_add(1)
            }
            _ => {}
        }
        if row.execute_qty_est > 0.0 || row.behavior == "Execute" {
            self.execute_count = self.execute_count.saturating_add(1);
        }
        self.max_churn_score = self.max_churn_score.max(row.churn_score);
        self.max_vacuum_score = self.max_vacuum_score.max(row.vacuum_score);
    }

    fn finish(
        self,
        symbol: &str,
        behavior: Option<&DepthBehaviorWindowRow>,
        late_rows: u64,
        dropped_rows: u64,
    ) -> DepthCompactSecondV1 {
        let cancel_qty = self.bid_cancel_qty + self.ask_cancel_qty;
        let execute_qty = self.bid_execute_qty + self.ask_execute_qty;
        let cancel_to_execute_ratio = finite_ratio(cancel_qty, execute_qty);
        let cancel_asymmetry = if cancel_qty > f64::EPSILON {
            Some(((self.bid_cancel_qty - self.ask_cancel_qty) / cancel_qty).clamp(-1.0, 1.0))
        } else {
            None
        };
        let behavior_snapshot = behavior.map(DepthBehaviorSnapshotV1::from_window);
        let mut data_quality_flags = Vec::new();
        if late_rows > 0 {
            data_quality_flags.push("late_source_rows".into());
        }
        if dropped_rows > 0 {
            data_quality_flags.push("dropped_source_rows".into());
        }
        if self.delayed_source_rows {
            data_quality_flags.push("delayed_source_rows".into());
        }
        DepthCompactSecondV1 {
            schema_version: DEPTH_COMPACT_SCHEMA_V1.into(),
            symbol: symbol.into(),
            bucket_start_ms: self.bucket_start_ms,
            bucket_end_ms: self.bucket_start_ms.saturating_add(SECOND_MS),
            last_exchange_event_time_ms: self.last_exchange_event_time_ms,
            last_received_time_ms: self.last_received_time_ms,
            input_row_count: self.input_row_count,
            distinct_update_count: self.update_ids.len() as u64,
            bid_add_qty: self.bid_add_qty,
            ask_add_qty: self.ask_add_qty,
            bid_cancel_qty: self.bid_cancel_qty,
            ask_cancel_qty: self.ask_cancel_qty,
            bid_execute_qty: self.bid_execute_qty,
            ask_execute_qty: self.ask_execute_qty,
            bid_pulling_count: behavior
                .map(|row| row.bid_pulling_count as u64)
                .unwrap_or(self.bid_pulling_count),
            ask_pulling_count: behavior
                .map(|row| row.ask_pulling_count as u64)
                .unwrap_or(self.ask_pulling_count),
            bid_refill_count: behavior
                .map(|row| row.bid_refill_count as u64)
                .unwrap_or(self.bid_refill_count),
            ask_refill_count: behavior
                .map(|row| row.ask_refill_count as u64)
                .unwrap_or(self.ask_refill_count),
            bid_add_then_cancel_qty: behavior
                .map(|row| row.bid_add_then_cancel_qty)
                .unwrap_or(0.0),
            ask_add_then_cancel_qty: behavior
                .map(|row| row.ask_add_then_cancel_qty)
                .unwrap_or(0.0),
            bid_cancel_then_refill_qty: behavior
                .map(|row| row.bid_cancel_then_refill_qty)
                .unwrap_or(0.0),
            ask_cancel_then_refill_qty: behavior
                .map(|row| row.ask_cancel_then_refill_qty)
                .unwrap_or(0.0),
            cancel_to_execute_ratio,
            cancel_asymmetry,
            max_churn_score: behavior
                .map(|row| row.max_churn_score)
                .unwrap_or(self.max_churn_score)
                .max(self.max_churn_score),
            max_vacuum_score: behavior
                .map(|row| row.max_vacuum_score)
                .unwrap_or(self.max_vacuum_score)
                .max(self.max_vacuum_score),
            rapid_execution_count: behavior_snapshot
                .as_ref()
                .map(|row| u64::from(row.rapid_execution))
                .unwrap_or(self.execute_count.min(1)),
            suspected_spoof_count: behavior_snapshot
                .as_ref()
                .map(|row| u64::from(row.suspected_spoof_liquidity))
                .unwrap_or(0),
            late_source_row_count: late_rows,
            dropped_source_row_count: dropped_rows,
            data_quality_flags,
        }
    }
}

fn effective_bucket_timestamp_ms(
    observation_time_ms: i64,
    received_time_ms: i64,
    exchange_event_time_ms: Option<i64>,
    transaction_time_ms: Option<i64>,
) -> i64 {
    observation_time_ms
        .max(received_time_ms)
        .max(exchange_event_time_ms.unwrap_or(i64::MIN))
        .max(transaction_time_ms.unwrap_or(i64::MIN))
}

fn ensure_finite_non_negative(row: &DepthDeltaTapeRow) -> anyhow::Result<()> {
    for (name, value) in [
        ("add_qty", row.add_qty),
        ("cancel_qty_est", row.cancel_qty_est),
        ("execute_qty_est", row.execute_qty_est),
        ("churn_score", row.churn_score),
        ("vacuum_score", row.vacuum_score),
    ] {
        ensure!(
            value.is_finite() && value >= 0.0,
            "invalid {name} for depth row {}",
            row.observation_id
        );
    }
    ensure!(
        row.price.is_finite() && row.price > 0.0,
        "invalid price for depth row {}",
        row.observation_id
    );
    Ok(())
}

fn finite_ratio(numerator: f64, denominator: f64) -> Option<f64> {
    if numerator.is_finite() && denominator.is_finite() && denominator > f64::EPSILON {
        let ratio = numerator / denominator;
        ratio.is_finite().then_some(ratio)
    } else {
        None
    }
}

fn merge_behavior(target: &mut DepthBehaviorWindowRow, source: &DepthBehaviorWindowRow) {
    target.row_count = target.row_count.saturating_add(source.row_count);
    target.bid_pulling_count = target
        .bid_pulling_count
        .saturating_add(source.bid_pulling_count);
    target.ask_pulling_count = target
        .ask_pulling_count
        .saturating_add(source.ask_pulling_count);
    target.bid_refill_count = target
        .bid_refill_count
        .saturating_add(source.bid_refill_count);
    target.ask_refill_count = target
        .ask_refill_count
        .saturating_add(source.ask_refill_count);
    target.execute_count = target.execute_count.saturating_add(source.execute_count);
    target.cancel_qty_est += source.cancel_qty_est;
    target.add_qty += source.add_qty;
    target.execute_qty_est += source.execute_qty_est;
    target.max_churn_score = target.max_churn_score.max(source.max_churn_score);
    target.max_vacuum_score = target.max_vacuum_score.max(source.max_vacuum_score);
    target.bid_add_then_cancel_qty += source.bid_add_then_cancel_qty;
    target.ask_add_then_cancel_qty += source.ask_add_then_cancel_qty;
    target.bid_cancel_then_refill_qty += source.bid_cancel_then_refill_qty;
    target.ask_cancel_then_refill_qty += source.ask_cancel_then_refill_qty;
    target.bid_add_then_cancel_share = target
        .bid_add_then_cancel_share
        .max(source.bid_add_then_cancel_share);
    target.ask_add_then_cancel_share = target
        .ask_add_then_cancel_share
        .max(source.ask_add_then_cancel_share);
    target.bid_cancel_then_refill_share = target
        .bid_cancel_then_refill_share
        .max(source.bid_cancel_then_refill_share);
    target.ask_cancel_then_refill_share = target
        .ask_cancel_then_refill_share
        .max(source.ask_cancel_then_refill_share);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delayed_delivery_is_retained_but_range_quality_stays_degraded() {
        let mut accumulator = DepthSecondAccumulator::new("BTCUSDT");
        let mut delayed = row(1_789_638_134_026);
        delayed.exchange_event_time_ms = Some(1_789_638_132_659);
        delayed.transaction_time_ms = Some(1_789_638_132_658);
        accumulator.push(delayed, None).unwrap();
        let second = accumulator.flush().unwrap();
        assert_eq!(second.input_row_count, 1);
        assert_eq!(second.bid_add_qty, 1.0);
        assert_eq!(second.bucket_start_ms, 1_789_638_134_000);
        assert_eq!(second.last_exchange_event_time_ms, Some(1_789_638_132_659));
        assert_eq!(second.data_quality_flags, ["delayed_source_rows"]);
        assert_eq!(accumulator.stats().dropped_rows, 0);

        let directory = std::env::temp_dir().join(format!(
            "compact-delay-{}-{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap()
        ));
        let mut writer = DepthCompactArchiveWriter::open(&directory, "BTCUSDT", 7).unwrap();
        writer.append(second.clone()).unwrap();
        let range = load_compact_depth_range(
            &directory,
            "BTCUSDT",
            second.bucket_start_ms,
            second.bucket_end_ms,
        )
        .unwrap();
        assert_eq!(
            range.coverage.quality,
            DepthCompactCoverageQualityV1::Degraded
        );
        assert_eq!(range.coverage.source_quality_issue_rows, 1);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn future_exchange_or_inconsistent_exchange_clocks_are_still_rejected() {
        for (event, transaction) in [(Some(5_001), Some(5_000)), (Some(3_999), Some(2_000))] {
            let mut accumulator = DepthSecondAccumulator::new("BTCUSDT");
            let mut malformed = row(4_000);
            malformed.exchange_event_time_ms = event;
            malformed.transaction_time_ms = transaction;
            assert!(accumulator.push(malformed, None).is_err());
            assert_eq!(accumulator.stats().dropped_rows, 1);
            assert!(accumulator.flush().is_none());
        }
        let mut accumulator = DepthSecondAccumulator::new("BTCUSDT");
        let mut malformed = row(3_100);
        malformed.received_time_ms = 4_000;
        malformed.exchange_event_time_ms = Some(4_900);
        malformed.transaction_time_ms = Some(4_900);
        assert!(accumulator.push(malformed, None).is_err());
    }

    #[test]
    #[ignore = "read-only replay: set TRADING_COMPACT_REPLAY_CSV to a depth.v3 capture"]
    fn compact_replay_retains_all_valid_captured_rows() {
        let path = std::env::var("TRADING_COMPACT_REPLAY_CSV").unwrap();
        let mut lines = BufReader::new(std::fs::File::open(path).unwrap()).lines();
        let header = lines.next().unwrap().unwrap();
        assert_eq!(
            header,
            "schema_version,observation_id,symbol,ts_ms,exchange_event_time_ms,transaction_time_ms,received_time_ms,first_update_id,final_update_id,previous_final_update_id,side,price,old_qty,new_qty,add_qty,cancel_qty_est,execute_qty_est,cancel_rate,add_rate,churn_score,vacuum_score,behavior"
        );
        let mut accumulator = DepthSecondAccumulator::new("BTCUSDT");
        let mut input = 0_u64;
        let mut retained = 0_u64;
        let mut delayed = 0_u64;
        let mut flagged_seconds = 0_u64;
        for line in lines {
            let line = line.unwrap();
            let fields = line.split(',').collect::<Vec<_>>();
            assert_eq!(fields.len(), 22);
            let optional = |index: usize| {
                (!fields[index].is_empty()).then(|| fields[index].parse::<i64>().unwrap())
            };
            let mut value = row(fields[3].parse().unwrap());
            value.schema_version = fields[0].into();
            assert_eq!(value.schema_version, "depth.v3");
            value.observation_id = fields[1].into();
            value.symbol = fields[2].into();
            value.exchange_event_time_ms = optional(4);
            value.transaction_time_ms = optional(5);
            value.received_time_ms = fields[6].parse().unwrap();
            value.first_update_id = fields[7].parse().unwrap();
            value.final_update_id = fields[8].parse().unwrap();
            value.previous_final_update_id = optional(9).map(|v| u64::try_from(v).unwrap());
            value.side = match fields[10] {
                "Bid" => PriceBucketSide::Bid,
                "Ask" => PriceBucketSide::Ask,
                _ => panic!("invalid side"),
            };
            value.price = fields[11].parse().unwrap();
            value.old_qty = fields[12].parse().unwrap();
            value.new_qty = fields[13].parse().unwrap();
            value.add_qty = fields[14].parse().unwrap();
            value.cancel_qty_est = fields[15].parse().unwrap();
            value.execute_qty_est = fields[16].parse().unwrap();
            value.cancel_rate = fields[17].parse().unwrap();
            value.add_rate = fields[18].parse().unwrap();
            value.churn_score = fields[19].parse().unwrap();
            value.vacuum_score = fields[20].parse().unwrap();
            value.behavior = fields[21].into();
            delayed += u64::from(
                [value.exchange_event_time_ms, value.transaction_time_ms]
                    .iter()
                    .flatten()
                    .any(|time| value.received_time_ms.saturating_sub(*time) > 1_000),
            );
            input += 1;
            if let Some(second) = accumulator.push(value, None).unwrap() {
                retained += second.input_row_count;
                flagged_seconds += u64::from(!second.data_quality_flags.is_empty());
            }
        }
        if let Some(second) = accumulator.flush() {
            retained += second.input_row_count;
            flagged_seconds += u64::from(!second.data_quality_flags.is_empty());
        }
        assert_eq!(retained, input);
        assert_eq!(accumulator.stats().dropped_rows, 0);
        assert_eq!(accumulator.stats().late_rows, 0);
        writeln!(std::io::stdout(), "COMPACT_REPLAY input={input} retained={retained} delayed={delayed} flagged_seconds={flagged_seconds} missing_seconds={}", accumulator.stats().missing_seconds).unwrap();
    }

    #[test]
    fn exchange_clock_crossing_local_second_is_bucketed_without_dropping_the_row() {
        assert_eq!(
            effective_bucket_timestamp_ms(2_991, 2_991, Some(3_013), Some(3_011)),
            3_013
        );
        let mut accumulator = DepthSecondAccumulator::new("BTCUSDT");
        let mut row = row(2_991);
        row.exchange_event_time_ms = Some(3_013);
        row.transaction_time_ms = Some(3_011);
        accumulator.push(row, None).unwrap();
        let second = accumulator.flush().unwrap();
        assert_eq!(second.bucket_start_ms, 3_000);
        assert_eq!(second.last_exchange_event_time_ms, Some(3_013));
        assert_eq!(second.dropped_source_row_count, 0);
    }

    #[test]
    fn absent_exchange_clocks_preserve_the_local_observation_time() {
        assert_eq!(
            effective_bucket_timestamp_ms(2_991, 2_990, None, None),
            2_991
        );
    }

    fn row(ts_ms: i64) -> DepthDeltaTapeRow {
        DepthDeltaTapeRow {
            schema_version: "depth.v3".into(),
            observation_id: "depth:BTCUSDT:1".into(),
            symbol: "BTCUSDT".into(),
            ts_ms,
            exchange_event_time_ms: None,
            transaction_time_ms: None,
            received_time_ms: ts_ms,
            first_update_id: 1,
            final_update_id: 1,
            previous_final_update_id: Some(0),
            side: PriceBucketSide::Bid,
            price: 100.0,
            old_qty: 1.0,
            new_qty: 2.0,
            add_qty: 1.0,
            cancel_qty_est: 0.0,
            execute_qty_est: 0.0,
            cancel_rate: 0.0,
            add_rate: 1.0,
            churn_score: 0.0,
            vacuum_score: 0.0,
            behavior: "Refill".into(),
        }
    }
}
