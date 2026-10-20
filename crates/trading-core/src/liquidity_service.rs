use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::liquidity_domain::{
    DataConfidence, LiquidityMap, LiquiditySide, LiquiditySource, OrderBookStatus, WallQuality,
    WallQualitySnapshot,
};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum HighSignalType {
    AbovePressure,
    BelowSupport,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum HighSignalDisplayMode {
    Live,
    Pinned,
    None,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LiquidityEventKind {
    SnapshotUpdated,
    HighSignalChanged,
    OrderbookStatusChanged,
    WallQualityChanged,
    LatencyUpdated,
    BookTickerUpdated,
    ExecutionSignalInvalidated,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LiquidityFeedKind {
    Depth,
    AggTrade,
    BookTicker,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FeedTimingMetricsV2 {
    pub schema_version: String,
    pub snapshot_started_at: DateTime<Utc>,
    /// Snapshot minus exchange event time: a cross-clock freshness estimate.
    pub event_age_ms: Option<i64>,
    /// Snapshot minus local decoded-message receipt.
    pub received_age_ms: Option<i64>,
    /// Local receipt to driver consumption, including queue residence.
    pub queue_delay_ms: Option<i64>,
    /// Monotonic ingestion duration; excludes snapshot computation/export.
    pub processing_latency_us: Option<u64>,
    pub processing_completed_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FeedLatencySnapshot {
    pub feed: LiquidityFeedKind,
    pub exchange_event_time: Option<DateTime<Utc>>,
    pub transaction_time: Option<DateTime<Utc>>,
    pub local_received_at: Option<DateTime<Utc>>,
    /// Legacy snapshot-assembly clock; true message completion is in timing_v2.
    pub engine_processed_at: DateTime<Utc>,
    pub emitted_at: DateTime<Utc>,
    /// Receipt minus exchange event timestamp; not pure network delay.
    pub feed_latency_ms: Option<i64>,
    /// V2: measured receipt-to-ingestion completion, null if unmeasured.
    pub engine_latency_ms: Option<i64>,
    /// V2: event-to-ingestion completion estimate, not snapshot age.
    pub total_latency_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timing_v2: Option<FeedTimingMetricsV2>,
}

impl FeedLatencySnapshot {
    /// Legacy records used total_latency_ms for event age. V2 must not fall
    /// back to measured latency when an explicit age is unavailable.
    pub fn event_age_ms(&self) -> Option<i64> {
        match &self.timing_v2 {
            Some(timing) if timing.schema_version == "feed_timing.v2" => timing.event_age_ms,
            Some(_) => None,
            None => self.total_latency_ms,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LiquidityLatencySnapshot {
    pub depth: Option<FeedLatencySnapshot>,
    pub agg_trade: Option<FeedLatencySnapshot>,
    pub book_ticker: Option<FeedLatencySnapshot>,
    pub freshest: Option<FeedLatencySnapshot>,
    pub max_total_latency_ms: Option<i64>,
    pub max_orderbook_age_ms: Option<i64>,
    pub is_execution_grade: bool,
}

impl LiquidityLatencySnapshot {
    pub fn max_event_age_ms(&self) -> Option<i64> {
        if [&self.depth, &self.agg_trade, &self.book_ticker]
            .into_iter()
            .flatten()
            .any(|feed| feed.timing_v2.is_some())
        {
            [&self.depth, &self.agg_trade, &self.book_ticker]
                .into_iter()
                .flatten()
                .filter_map(FeedLatencySnapshot::event_age_ms)
                .max()
        } else {
            self.max_total_latency_ms
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MarketClockSnapshot {
    pub latest_exchange_event_time: Option<DateTime<Utc>>,
    pub latest_transaction_time: Option<DateTime<Utc>>,
    pub latest_local_received_at: Option<DateTime<Utc>>,
    pub engine_processed_at: DateTime<Utc>,
    pub emitted_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ClosedKlineHealthV1 {
    #[serde(default)]
    pub closed_count_10m: usize,
    pub last_closed_age_ms: Option<i64>,
    pub gap_count_10m: usize,
    pub seed_in_flight: bool,
    pub seed_last_success_at: Option<DateTime<Utc>>,
    pub seed_last_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AggTradeSnapshot {
    pub aggregate_trade_id: Option<u64>,
    #[serde(default)]
    pub first_trade_id: Option<u64>,
    #[serde(default)]
    pub last_trade_id: Option<u64>,
    pub ts: DateTime<Utc>,
    pub price: f64,
    pub quantity: f64,
    pub aggressive_buy: bool,
    pub exchange_event_time: Option<DateTime<Utc>>,
    pub transaction_time: Option<DateTime<Utc>>,
    pub local_received_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub committed_frame: Option<crate::market_ingress::CommittedMarketFrameEvidenceV1>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BookTickerSnapshot {
    pub update_id: u64,
    pub symbol: String,
    pub bid_price: f64,
    pub bid_qty: f64,
    pub ask_price: f64,
    pub ask_qty: f64,
    pub spread: f64,
    pub spread_bps: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HighSignalSnapshot {
    pub signal_type: HighSignalType,
    pub signal_label: String,
    pub structure_price: f64,
    pub distance_bps: f64,
    pub strength: u32,
    pub level_side: LiquiditySide,
    pub level_sources: Vec<LiquiditySource>,
    pub same_side_notional_5bps: f64,
    pub opposite_side_notional_5bps: f64,
    pub wall_notional: f64,
    pub wall_quality: Option<WallQuality>,
    pub wall_persistence_secs: u64,
    pub signal_price: f64,
    pub captured_at: DateTime<Utc>,
    pub signal_age_ms: Option<i64>,
    pub data_latency_ms: Option<i64>,
    pub is_execution_grade: bool,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PinnedHighSignalSnapshot {
    pub signal_type: HighSignalType,
    pub message: String,
    pub snapshot_map: LiquidityMap,
    pub api_snapshot: HighSignalSnapshot,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LiquiditySnapshotPayloadV1 {
    pub liquidity_map: LiquidityMap,
    pub monitor: Option<crate::liquidity_domain::MonitorSnapshot>,
    pub high_signal: Option<HighSignalSnapshot>,
    pub pinned_high_signal: Option<PinnedHighSignalSnapshot>,
    pub high_signal_display_mode: HighSignalDisplayMode,
    pub orderbook_status: OrderBookStatus,
    pub data_confidence: DataConfidence,
    pub latency: LiquidityLatencySnapshot,
    pub market_clock: MarketClockSnapshot,
    #[serde(default)]
    pub closed_kline_health: ClosedKlineHealthV1,
    #[serde(default)]
    pub recent_agg_trades: Vec<AggTradeSnapshot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub depth_behavior: Option<crate::liquidity_microstructure::DepthBehaviorSnapshotV1>,
    #[serde(default)]
    pub depth_behavior_health: crate::liquidity_microstructure::DepthBehaviorHealthV1,
    #[serde(default)]
    pub open_interest: crate::open_interest::OpenInterestSnapshotV1,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ten_minute_pricing: Option<crate::ten_minute_context::TenMinuteBaseFeaturesV1>,
    pub signal_age_ms: Option<i64>,
    pub is_execution_grade: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AggTradeTransportV1 {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ingestion: Option<AggTradeIngestionV1>,
    pub schema_version: String,
    pub observed_at_ms: i64,
    pub connected: bool,
    pub connected_at_ms: Option<i64>,
    pub outage_started_ms: Option<i64>,
}

/// Evidence about locally observed processing, not proof of remote exchange silence.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AggTradeIngestionV1 {
    pub schema_version: String,
    pub observed_at_ms: i64,
    pub received_sequence: u64,
    pub durable_sequence: u64,
    pub consumed_sequence: u64,
    pub runtime_queue_frames: usize,
    pub applied_trade_id: Option<u64>,
    pub gap_count: u64,
    pub parse_rejections: u64,
    pub healthy: bool,
}
impl AggTradeIngestionV1 {
    pub fn caught_up(&self, now: i64, trade_id: Option<u64>) -> bool {
        self.schema_version == "agg_trade_ingestion.v1"
            && self.healthy
            && self.observed_at_ms <= now
            && now - self.observed_at_ms <= 2000
            && self.received_sequence > 0
            && self.received_sequence == self.durable_sequence
            && self.durable_sequence == self.consumed_sequence
            && self.runtime_queue_frames == 0
            && trade_id.is_some()
            && self.applied_trade_id == trade_id
    }
}
#[cfg(test)]
mod ingestion_tests {
    use super::*;
    #[test]
    fn observed_quiet_requires_fresh_drained_known_evidence() {
        let good = AggTradeIngestionV1 {
            schema_version: "agg_trade_ingestion.v1".into(),
            observed_at_ms: 10000,
            received_sequence: 42,
            durable_sequence: 42,
            consumed_sequence: 42,
            runtime_queue_frames: 0,
            applied_trade_id: Some(100),
            gap_count: 0,
            parse_rejections: 0,
            healthy: true,
        };
        assert!(good.caught_up(10500, Some(100)));
        for i in 0..6 {
            let mut bad = good.clone();
            match i {
                0 => bad.durable_sequence = 41,
                1 => bad.consumed_sequence = 41,
                2 => bad.runtime_queue_frames = 1,
                3 => bad.healthy = false,
                4 => bad.observed_at_ms = 0,
                _ => bad.applied_trade_id = None,
            }
            assert!(!bad.caught_up(10500, Some(100)));
        }
        assert!(!good.caught_up(9999, Some(100)));
        assert!(!good.caught_up(10500, Some(101)));
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MarketFeedTransportV1 {
    pub schema_version: String,
    pub feed: String,
    pub observed_at_ms: i64,
    pub connected: bool,
    pub connected_at_ms: Option<i64>,
    pub outage_started_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LiquidityApiSnapshotV1 {
    pub schema_version: String,
    pub generated_at: DateTime<Utc>,
    pub symbol: String,
    pub refresh_ms: u64,
    /// Transport evidence, not proof that a quiet stream contains no missed trades.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agg_trade_transport: Option<AggTradeTransportV1>,
    pub snapshot: LiquiditySnapshotPayloadV1,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct OrderBookStatusChangeEvent {
    pub previous_status: Option<OrderBookStatus>,
    pub current_status: OrderBookStatus,
    pub previous_confidence: Option<DataConfidence>,
    pub current_confidence: DataConfidence,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WallQualityChangeEvent {
    pub previous: Option<WallQualitySnapshot>,
    pub current: WallQualitySnapshot,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum LiquidityApiEventPayloadV1 {
    SnapshotUpdated {
        snapshot: LiquiditySnapshotPayloadV1,
    },
    HighSignalChanged {
        previous: Option<HighSignalSnapshot>,
        current: Option<HighSignalSnapshot>,
    },
    OrderbookStatusChanged {
        change: OrderBookStatusChangeEvent,
    },
    WallQualityChanged {
        change: WallQualityChangeEvent,
    },
    LatencyUpdated {
        latency: LiquidityLatencySnapshot,
    },
    BookTickerUpdated {
        book_ticker: BookTickerSnapshot,
        latency: Option<FeedLatencySnapshot>,
    },
    ExecutionSignalInvalidated {
        previous: Option<HighSignalSnapshot>,
        reason: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LiquidityApiEventV1 {
    pub schema_version: String,
    pub generated_at: DateTime<Utc>,
    pub symbol: String,
    pub refresh_ms: u64,
    pub kind: LiquidityEventKind,
    pub payload: LiquidityApiEventPayloadV1,
}
