use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

pub use trading_core::feature_facts::*;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MarketDecision {
    pub ts: i64,
    pub window_start: i64,
    pub scan_minute: u32,
    pub data_health: DataHealth,
    pub grade: MarketGrade,
    pub state: MarketState,
    pub direction: MarketDirection,
    pub advice: MarketAdvice,
    pub severity: AlertSeverity,
    pub score: u32,
    pub oi_state: OiState,
    pub reasons: Vec<String>,
    pub alpha_decision: Option<crate::alpha::AlphaDecision>,
    #[serde(default)]
    pub alpha_candidates: Vec<crate::alpha::AlphaCandidate>,
    #[serde(default)]
    pub alpha_window_event: Option<crate::alpha::AlphaWindowEvent>,
    #[serde(default)]
    pub alpha_triggered_now: Vec<crate::alpha::AlphaWindowTrigger>,
    pub market_structure_context: Option<crate::market_structure::MarketStructureContext>,
    pub liquidity_context: Option<LiquidityApiSnapshotV1>,
    pub features: FeatureSnapshot,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LiquidityReadinessDiagnostics {
    pub checked_at: DateTime<Utc>,
    pub high_confidence_ready: bool,
    pub waited_ms: u64,
    pub poll_count: u32,
    pub scan_minute: Option<u32>,
    pub grade: Option<MarketGrade>,
    pub market_state: Option<MarketState>,
    pub direction: Option<MarketDirection>,
    pub advice: Option<MarketAdvice>,
    pub score: Option<u32>,
    pub decision_reasons: Vec<String>,
    pub snapshot_seen: bool,
    pub blockers: Vec<String>,
    pub data_health: DataHealth,
    pub data_confidence: Option<DataConfidence>,
    pub orderbook_status: Option<OrderBookStatus>,
    pub snapshot_execution_grade: Option<bool>,
    pub latency_execution_grade: Option<bool>,
    pub missing_feeds: Vec<String>,
    /// Historical readiness-diagnostic alias for max event age, not processing.
    pub max_total_latency_ms: Option<i64>,
    pub max_orderbook_age_ms: Option<i64>,
    pub max_signal_latency_ms: i64,
    pub max_allowed_orderbook_age_ms: i64,
    /// Historical diagnostic age aliases; feed timing.v2 has actual measurements.
    pub depth_total_latency_ms: Option<i64>,
    pub agg_trade_total_latency_ms: Option<i64>,
    pub book_ticker_total_latency_ms: Option<i64>,
    pub snapshot_generated_at: Option<DateTime<Utc>>,
}
