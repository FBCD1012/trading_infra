pub use crate::liquidity::engine::{LiquidityEngineSnapshot, PinnedHighSignal};
pub use crate::liquidity::service::contracts::{
    BookTickerSnapshot, FeedLatencySnapshot, HighSignalDisplayMode, HighSignalSnapshot,
    LiquidityApiEventPayloadV1, LiquidityApiEventV1, LiquidityApiSnapshotV1, LiquidityEventKind,
    LiquidityLatencySnapshot, LiquiditySnapshotPayloadV1, MarketClockSnapshot,
    PinnedHighSignalSnapshot,
};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::liquidity::domain::types::{DataConfidence, OrderBookStatus};
use crate::open_interest::{OpenInterestAvailabilityV1, OpenInterestErrorKindV1};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LiquidityServiceHealthV1 {
    pub symbol: String,
    pub refresh_ms: u64,
    pub engine_started_at: DateTime<Utc>,
    pub feeds_connected: Vec<String>,
    pub high_confidence_ready: bool,
    pub missing_feeds: Vec<String>,
    pub latest_orderbook_status: OrderBookStatus,
    pub latest_data_confidence: DataConfidence,
    pub latest_execution_grade: bool,
    pub max_total_latency_ms: Option<i64>,
    pub max_orderbook_age_ms: Option<i64>,
    pub last_depth_age_ms: Option<i64>,
    pub last_agg_trade_age_ms: Option<i64>,
    pub last_book_ticker_age_ms: Option<i64>,
    pub liquidation_feed_observed: bool,
    pub liquidation_feed_fresh: bool,
    pub last_liquidation_age_ms: Option<i64>,
    pub liquidation_status_reason: String,
    pub trade_flow_ready: bool,
    #[serde(default)]
    pub realized_volatility_ready: bool,
    #[serde(default)]
    pub realized_volatility: crate::liquidity::volatility::RealizedVolatilitySnapshot,
    pub depth_pressure_ready: bool,
    pub book_ticker_ready: bool,
    #[serde(default)]
    pub open_interest_contract_version: u32,
    #[serde(default)]
    pub open_interest_availability: OpenInterestAvailabilityV1,
    #[serde(default)]
    pub open_interest_observed: bool,
    #[serde(default)]
    pub open_interest_fresh: bool,
    #[serde(default)]
    pub open_interest_age_ms: Option<i64>,
    #[serde(default)]
    pub open_interest_last_error: Option<String>,
    #[serde(default)]
    pub open_interest_last_error_kind: Option<OpenInterestErrorKindV1>,
    #[serde(default)]
    pub open_interest_last_attempt_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub open_interest_last_success_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub open_interest_last_refresh_latency_ms: Option<u64>,
    #[serde(default)]
    pub open_interest_last_attempts: usize,
    #[serde(default)]
    pub open_interest_consecutive_failures: u64,
}
