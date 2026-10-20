//! Per-message measurements, never recomputed from a later snapshot clock.
use chrono::{DateTime, Utc};
use std::time::Instant;
use trading_core::liquidity_service::{FeedLatencySnapshot, LiquidityLatencySnapshot};

pub(crate) struct ProcessingStarted {
    sequence: u64,
    received_at: DateTime<Utc>,
    started_at: DateTime<Utc>,
    monotonic: Instant,
}

impl ProcessingStarted {
    pub(crate) fn new(sequence: u64, received_at: DateTime<Utc>) -> Self {
        Self {
            sequence,
            received_at,
            started_at: Utc::now(),
            monotonic: Instant::now(),
        }
    }
    pub(crate) fn finish(self) -> ProcessingMeasurement {
        ProcessingMeasurement {
            sequence: self.sequence,
            received_at: self.received_at,
            started_at: self.started_at,
            completed_at: Utc::now(),
            processing_us: u64::try_from(self.monotonic.elapsed().as_micros()).unwrap_or(u64::MAX),
        }
    }
}

pub(crate) struct ProcessingMeasurement {
    sequence: u64,
    received_at: DateTime<Utc>,
    started_at: DateTime<Utc>,
    completed_at: DateTime<Utc>,
    processing_us: u64,
}

#[derive(Default)]
pub(crate) struct ProcessingTimings {
    pub depth: Option<ProcessingMeasurement>,
    pub agg_trade: Option<ProcessingMeasurement>,
    pub book_ticker: Option<ProcessingMeasurement>,
}

impl ProcessingTimings {
    pub(crate) fn apply_to(
        &self,
        latency: &mut LiquidityLatencySnapshot,
        sequences: [Option<u64>; 3],
    ) {
        for (feed, measured, sequence) in [
            (&mut latency.depth, &self.depth, sequences[0]),
            (&mut latency.agg_trade, &self.agg_trade, sequences[1]),
            (&mut latency.book_ticker, &self.book_ticker, sequences[2]),
        ] {
            if let (Some(feed), Some(measured)) = (feed.as_mut(), measured.as_ref()) {
                measured.apply_to(feed, sequence);
            }
        }
        latency.max_total_latency_ms = [&latency.depth, &latency.agg_trade, &latency.book_ticker]
            .into_iter()
            .flatten()
            .filter_map(|feed| feed.total_latency_ms)
            .max();
        latency.freshest = [&latency.depth, &latency.agg_trade, &latency.book_ticker]
            .into_iter()
            .flatten()
            .filter(|feed| feed.event_age_ms().is_some())
            .min_by_key(|feed| feed.event_age_ms())
            .cloned();
    }
}

impl ProcessingMeasurement {
    fn apply_to(&self, feed: &mut FeedLatencySnapshot, sequence: Option<u64>) {
        if sequence != Some(self.sequence) || feed.local_received_at != Some(self.received_at) {
            return;
        }
        let Some(timing) = feed.timing_v2.as_mut() else {
            return;
        };
        if timing.schema_version != "feed_timing.v2" {
            return;
        }
        let queue_ms = (self.started_at - self.received_at).num_milliseconds();
        let clock_valid =
            self.started_at >= self.received_at && self.completed_at >= self.started_at;
        timing.queue_delay_ms = clock_valid.then_some(queue_ms);
        timing.processing_latency_us = Some(self.processing_us);
        timing.processing_completed_at = clock_valid.then_some(self.completed_at);
        feed.engine_latency_ms = timing.queue_delay_ms.and_then(|queue| {
            i64::try_from(self.processing_us / 1_000)
                .ok()
                .and_then(|processing| queue.checked_add(processing))
        });
        feed.total_latency_ms = feed.engine_latency_ms.and_then(|engine| {
            feed.feed_latency_ms
                .and_then(|delta| delta.checked_add(engine))
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use trading_core::liquidity_service::{FeedTimingMetricsV2, LiquidityFeedKind};

    fn at(ms: i64) -> DateTime<Utc> {
        Utc.timestamp_millis_opt(ms).single().unwrap()
    }

    fn feed(snapshot_ms: i64) -> FeedLatencySnapshot {
        FeedLatencySnapshot {
            feed: LiquidityFeedKind::AggTrade,
            exchange_event_time: Some(at(1000)),
            transaction_time: Some(at(990)),
            local_received_at: Some(at(1013)),
            engine_processed_at: at(snapshot_ms),
            emitted_at: at(snapshot_ms),
            feed_latency_ms: Some(13),
            engine_latency_ms: None,
            total_latency_ms: None,
            timing_v2: Some(FeedTimingMetricsV2 {
                schema_version: "feed_timing.v2".into(),
                snapshot_started_at: at(snapshot_ms),
                event_age_ms: Some(snapshot_ms - 1000),
                received_age_ms: Some(snapshot_ms - 1013),
                queue_delay_ms: None,
                processing_latency_us: None,
                processing_completed_at: None,
            }),
        }
    }

    fn measurement() -> ProcessingMeasurement {
        ProcessingMeasurement {
            sequence: 42,
            received_at: at(1013),
            started_at: at(1018),
            completed_at: at(1020),
            processing_us: 2000,
        }
    }

    #[test]
    fn quiet_period_only_ages_facts_not_measured_message_latency() {
        let measurement = measurement();
        let mut before = feed(1100);
        let mut after = feed(5000);
        measurement.apply_to(&mut before, Some(42));
        measurement.apply_to(&mut after, Some(42));
        assert_eq!(before.event_age_ms(), Some(100));
        assert_eq!(after.event_age_ms(), Some(4000));
        assert_eq!(before.engine_latency_ms, Some(7));
        assert_eq!(after.engine_latency_ms, Some(7));
        assert_eq!(before.total_latency_ms, Some(20));
        assert_eq!(after.total_latency_ms, Some(20));
        assert_eq!(
            after.timing_v2.as_ref().unwrap().processing_completed_at,
            Some(at(1020))
        );
        assert_eq!(after.timing_v2.unwrap().processing_latency_us, Some(2000));
    }

    #[test]
    fn unknown_or_replaced_message_never_receives_someone_elses_measurement() {
        let mut wrong_sequence = feed(5000);
        measurement().apply_to(&mut wrong_sequence, Some(43));
        assert_eq!(wrong_sequence.engine_latency_ms, None);
        assert_eq!(wrong_sequence.total_latency_ms, None);
        let mut replaced_receive = feed(5000);
        replaced_receive.local_received_at = Some(at(1014));
        measurement().apply_to(&mut replaced_receive, Some(42));
        assert_eq!(
            replaced_receive
                .timing_v2
                .as_ref()
                .unwrap()
                .processing_completed_at,
            None
        );
        assert_eq!(replaced_receive.timing_v2.unwrap().queue_delay_ms, None);
    }

    #[test]
    fn clock_regression_is_unknown_not_fake_zero_delay() {
        let mut measured = measurement();
        measured.started_at = at(1012);
        let mut observed = feed(1100);
        measured.apply_to(&mut observed, Some(42));
        assert_eq!(observed.engine_latency_ms, None);
        assert_eq!(observed.total_latency_ms, None);
        assert_eq!(
            observed.timing_v2.as_ref().unwrap().processing_completed_at,
            None
        );
        assert_eq!(observed.timing_v2.as_ref().unwrap().queue_delay_ms, None);
        // Monotonic processing duration remains measurable even if wall clock fails.
        assert_eq!(
            observed.timing_v2.unwrap().processing_latency_us,
            Some(2000)
        );
        let mut completed_before_start = measurement();
        completed_before_start.completed_at = at(1017);
        let mut feed = feed(1100);
        completed_before_start.apply_to(&mut feed, Some(42));
        assert_eq!(feed.engine_latency_ms, None);
        assert_eq!(feed.timing_v2.unwrap().processing_completed_at, None);
    }

    #[test]
    fn legacy_json_is_readable_but_legacy_age_is_not_new_latency() {
        let mut legacy = feed(1100);
        legacy.timing_v2 = None;
        legacy.engine_processed_at = at(1100);
        legacy.engine_latency_ms = Some(87);
        legacy.total_latency_ms = Some(100);
        let json = serde_json::to_string(&legacy).unwrap();
        assert!(!json.contains("timing_v2"));
        let mut read: FeedLatencySnapshot = serde_json::from_str(&json).unwrap();
        assert_eq!(read.event_age_ms(), Some(100));
        read.timing_v2 = Some(feed(5000).timing_v2.unwrap());
        read.timing_v2.as_mut().unwrap().event_age_ms = None;
        assert_eq!(
            read.event_age_ms(),
            None,
            "v2 missing age cannot fall back to historical latency"
        );
        read.timing_v2.as_mut().unwrap().schema_version = "unknown".into();
        read.timing_v2.as_mut().unwrap().event_age_ms = Some(100);
        assert_eq!(read.event_age_ms(), None);
        measurement().apply_to(&mut read, Some(42));
        assert_eq!(read.timing_v2.unwrap().processing_latency_us, None);
    }

    #[test]
    fn fast_processing_cannot_make_an_old_snapshot_execution_grade() {
        use crate::liquidity_engine_snapshot::{
            LiquiditySnapshotPolicy, build_latency_snapshot_with_policy,
        };
        use crate::liquidity_monitor::AggTradeSample;
        let policy = LiquiditySnapshotPolicy {
            symbol: "BTCUSDT".into(),
            levels: crate::liquidity_levels::LiquidityLevelPolicy {
                range_window_1m: 60,
                swing_left_right: 2,
                equal_level_tolerance_bps: 2.0,
                wall_search_bps: 25.0,
                top_n_levels: 10,
                profile_top_n: 10,
            },
            monitor: crate::liquidity_monitor::LiquidityMonitorPolicy {
                agg_trade_idle_timeout_ms: 30_000,
            },
            max_signal_latency_ms: 2000,
            max_orderbook_age_ms: 2000,
            open_interest_stale_after_secs: 60,
        };
        let trade = AggTradeSample {
            aggregate_trade_id: Some(42),
            first_trade_id: None,
            last_trade_id: None,
            ts: at(990),
            price: 100.0,
            quantity: 1.0,
            aggressive_buy: true,
            exchange_event_time: Some(at(1000)),
            transaction_time: Some(at(990)),
            local_received_at: at(1013),
            committed_frame: None,
        };
        use trading_infra::{
            binance_ws::BookTickerEvent,
            orderbook::{DepthSnapshot, DepthUpdate, OrderBook},
        };
        let mut book = OrderBook::from_snapshot(DepthSnapshot {
            last_update_id: 1,
            bids: vec![],
            asks: vec![],
        });
        assert!(book.apply_update(DepthUpdate {
            event_time: 4900,
            transaction_time: Some(4900),
            local_received_at: at(4913),
            first_update_id: 1,
            final_update_id: 1,
            previous_final_update_id: None,
            bids: vec![],
            asks: vec![],
        }));
        let ticker = BookTickerEvent {
            event_time: 4900,
            transaction_time: 4900,
            update_id: 1,
            symbol: "BTCUSDT".into(),
            bid_price: "99".into(),
            bid_qty: "1".into(),
            ask_price: "101".into(),
            ask_qty: "1".into(),
            local_received_at: at(4913),
        };
        let fresh_trade = AggTradeSample {
            ts: at(4890),
            exchange_event_time: Some(at(4900)),
            transaction_time: Some(at(4890)),
            local_received_at: at(4913),
            ..trade.clone()
        };
        assert!(
            build_latency_snapshot_with_policy(
                &policy,
                Some(&book),
                Some(&fresh_trade),
                Some(&ticker),
                at(5000),
                at(5000)
            )
            .is_execution_grade
        );
        let mut latency = build_latency_snapshot_with_policy(
            &policy,
            Some(&book),
            Some(&trade),
            Some(&ticker),
            at(5000),
            at(5000),
        );
        let timings = ProcessingTimings {
            agg_trade: Some(measurement()),
            ..Default::default()
        };
        timings.apply_to(&mut latency, [Some(1), Some(42), Some(1)]);
        assert_eq!(latency.max_total_latency_ms, Some(20));
        assert_eq!(latency.max_event_age_ms(), Some(4000));
        assert!(!latency.is_execution_grade);
    }
}
