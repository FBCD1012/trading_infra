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
pub struct FeedLatencySnapshot {
    pub feed: LiquidityFeedKind,
    pub exchange_event_time: Option<DateTime<Utc>>,
    pub transaction_time: Option<DateTime<Utc>>,
    pub local_received_at: Option<DateTime<Utc>>,
    pub engine_processed_at: DateTime<Utc>,
    pub emitted_at: DateTime<Utc>,
    pub feed_latency_ms: Option<i64>,
    pub engine_latency_ms: Option<i64>,
    pub total_latency_ms: Option<i64>,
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
    pub open_interest: crate::open_interest::OpenInterestSnapshotV1,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ten_minute_pricing: Option<crate::ten_minute_context::TenMinuteBaseFeaturesV1>,
    pub signal_age_ms: Option<i64>,
    pub is_execution_grade: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LiquidityApiSnapshotV1 {
    pub schema_version: String,
    pub generated_at: DateTime<Utc>,
    pub symbol: String,
    pub refresh_ms: u64,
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
