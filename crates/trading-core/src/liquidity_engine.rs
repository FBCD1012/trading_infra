use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::{
    liquidity_domain::{
        DataConfidence, LiquidityMap, OrderBookStatus, WallQuality, WallQualitySnapshot,
    },
    liquidity_microstructure::DepthBehaviorSnapshotV1,
    liquidity_service::{
        AggTradeSnapshot, BookTickerSnapshot, HighSignalDisplayMode, HighSignalSnapshot,
        LiquidityApiEventPayloadV1, LiquidityApiEventV1, LiquidityApiSnapshotV1,
        LiquidityEventKind, LiquidityLatencySnapshot, LiquiditySnapshotPayloadV1,
        MarketClockSnapshot, OrderBookStatusChangeEvent, PinnedHighSignalSnapshot,
        WallQualityChangeEvent,
    },
    open_interest::{OpenInterestAvailabilityV1, OpenInterestErrorKindV1, OpenInterestSnapshotV1},
    realized_volatility::RealizedVolatilitySnapshot,
};

pub const LIQUIDITY_SCHEMA_VERSION: &str = "v1";

pub type PinnedHighSignal = PinnedHighSignalSnapshot;

#[derive(Debug, Clone, PartialEq)]
pub struct LiquidityEngineSnapshot {
    pub generated_at: DateTime<Utc>,
    pub symbol: String,
    pub refresh_ms: u64,
    pub map: LiquidityMap,
    pub high_signal: Option<HighSignalSnapshot>,
    pub pinned_high_signal: Option<PinnedHighSignal>,
    pub latency: LiquidityLatencySnapshot,
    pub market_clock: MarketClockSnapshot,
    pub signal_age_ms: Option<i64>,
    pub is_execution_grade: bool,
    pub book_ticker: Option<BookTickerSnapshot>,
    pub recent_agg_trades: Vec<AggTradeSnapshot>,
    pub depth_behavior: Option<DepthBehaviorSnapshotV1>,
    pub open_interest: OpenInterestSnapshotV1,
}

impl LiquidityEngineSnapshot {
    pub fn to_api_snapshot(&self) -> LiquidityApiSnapshotV1 {
        let mut liquidity_map = self.map.clone();
        liquidity_map.monitor = None;
        LiquidityApiSnapshotV1 {
            schema_version: LIQUIDITY_SCHEMA_VERSION.to_string(),
            generated_at: self.generated_at,
            symbol: self.symbol.clone(),
            refresh_ms: self.refresh_ms,
            snapshot: LiquiditySnapshotPayloadV1 {
                liquidity_map,
                monitor: self.map.monitor.clone(),
                high_signal: self.high_signal.clone(),
                pinned_high_signal: self.pinned_high_signal.clone(),
                high_signal_display_mode: match (
                    self.high_signal.is_some(),
                    self.pinned_high_signal.is_some(),
                ) {
                    (true, _) => HighSignalDisplayMode::Live,
                    (false, true) => HighSignalDisplayMode::Pinned,
                    (false, false) => HighSignalDisplayMode::None,
                },
                orderbook_status: self.map.orderbook_status,
                data_confidence: self
                    .map
                    .monitor
                    .as_ref()
                    .map(|monitor| monitor.data_confidence)
                    .unwrap_or(DataConfidence::Low),
                latency: self.latency.clone(),
                market_clock: self.market_clock.clone(),
                recent_agg_trades: self.recent_agg_trades.clone(),
                depth_behavior: self.depth_behavior.clone(),
                open_interest: self.open_interest.clone(),
                signal_age_ms: self.signal_age_ms,
                is_execution_grade: self.is_execution_grade,
            },
        }
    }
}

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
    pub realized_volatility: RealizedVolatilitySnapshot,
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

fn distance_bps(a: f64, b: f64) -> f64 {
    if b.abs() < f64::EPSILON {
        0.0
    } else {
        ((a - b).abs() / b) * 10_000.0
    }
}

pub fn build_api_events(
    previous: Option<&LiquidityEngineSnapshot>,
    current: &LiquidityEngineSnapshot,
) -> Vec<LiquidityApiEventV1> {
    let mut events = vec![LiquidityApiEventV1 {
        schema_version: LIQUIDITY_SCHEMA_VERSION.to_string(),
        generated_at: current.generated_at,
        symbol: current.symbol.clone(),
        refresh_ms: current.refresh_ms,
        kind: LiquidityEventKind::SnapshotUpdated,
        payload: LiquidityApiEventPayloadV1::SnapshotUpdated {
            snapshot: current.to_api_snapshot().snapshot,
        },
    }];

    if previous.map(|snapshot| snapshot.high_signal.as_ref()) != Some(current.high_signal.as_ref())
    {
        events.push(LiquidityApiEventV1 {
            schema_version: LIQUIDITY_SCHEMA_VERSION.to_string(),
            generated_at: current.generated_at,
            symbol: current.symbol.clone(),
            refresh_ms: current.refresh_ms,
            kind: LiquidityEventKind::HighSignalChanged,
            payload: LiquidityApiEventPayloadV1::HighSignalChanged {
                previous: previous.and_then(|snapshot| snapshot.high_signal.clone()),
                current: current.high_signal.clone(),
            },
        });
    }

    if previous.map(|snapshot| &snapshot.latency) != Some(&current.latency) {
        events.push(LiquidityApiEventV1 {
            schema_version: LIQUIDITY_SCHEMA_VERSION.to_string(),
            generated_at: current.generated_at,
            symbol: current.symbol.clone(),
            refresh_ms: current.refresh_ms,
            kind: LiquidityEventKind::LatencyUpdated,
            payload: LiquidityApiEventPayloadV1::LatencyUpdated {
                latency: current.latency.clone(),
            },
        });
    }

    if previous.and_then(|snapshot| snapshot.book_ticker.as_ref()) != current.book_ticker.as_ref() {
        if let Some(book_ticker) = current.book_ticker.clone() {
            events.push(LiquidityApiEventV1 {
                schema_version: LIQUIDITY_SCHEMA_VERSION.to_string(),
                generated_at: current.generated_at,
                symbol: current.symbol.clone(),
                refresh_ms: current.refresh_ms,
                kind: LiquidityEventKind::BookTickerUpdated,
                payload: LiquidityApiEventPayloadV1::BookTickerUpdated {
                    book_ticker,
                    latency: current.latency.book_ticker.clone(),
                },
            });
        }
    }

    if previous
        .and_then(|snapshot| snapshot.high_signal.clone())
        .is_some()
        && current.high_signal.is_none()
        && !current.is_execution_grade
    {
        events.push(LiquidityApiEventV1 {
            schema_version: LIQUIDITY_SCHEMA_VERSION.to_string(),
            generated_at: current.generated_at,
            symbol: current.symbol.clone(),
            refresh_ms: current.refresh_ms,
            kind: LiquidityEventKind::ExecutionSignalInvalidated,
            payload: LiquidityApiEventPayloadV1::ExecutionSignalInvalidated {
                previous: previous.and_then(|snapshot| snapshot.high_signal.clone()),
                reason: "latency exceeded execution-grade threshold".to_string(),
            },
        });
    }

    let previous_status = previous.map(|snapshot| snapshot.map.orderbook_status);
    let current_confidence = current
        .map
        .monitor
        .as_ref()
        .map(|monitor| monitor.data_confidence)
        .unwrap_or(DataConfidence::Low);
    let previous_confidence = previous.and_then(|snapshot| {
        snapshot
            .map
            .monitor
            .as_ref()
            .map(|monitor| monitor.data_confidence)
    });
    if previous_status != Some(current.map.orderbook_status)
        || previous_confidence != Some(current_confidence)
    {
        events.push(LiquidityApiEventV1 {
            schema_version: LIQUIDITY_SCHEMA_VERSION.to_string(),
            generated_at: current.generated_at,
            symbol: current.symbol.clone(),
            refresh_ms: current.refresh_ms,
            kind: LiquidityEventKind::OrderbookStatusChanged,
            payload: LiquidityApiEventPayloadV1::OrderbookStatusChanged {
                change: OrderBookStatusChangeEvent {
                    previous_status,
                    current_status: current.map.orderbook_status,
                    previous_confidence,
                    current_confidence,
                },
            },
        });
    }

    let previous_walls = previous
        .map(|snapshot| key_wall_quality_snapshots(&snapshot.map))
        .unwrap_or_default();
    let current_walls = key_wall_quality_snapshots(&current.map);
    for current_wall in &current_walls {
        let previous_wall = previous_walls
            .iter()
            .find(|wall| wall.price == current_wall.price && wall.side == current_wall.side);
        if previous_wall != Some(current_wall) {
            events.push(LiquidityApiEventV1 {
                schema_version: LIQUIDITY_SCHEMA_VERSION.to_string(),
                generated_at: current.generated_at,
                symbol: current.symbol.clone(),
                refresh_ms: current.refresh_ms,
                kind: LiquidityEventKind::WallQualityChanged,
                payload: LiquidityApiEventPayloadV1::WallQualityChanged {
                    change: WallQualityChangeEvent {
                        previous: previous_wall.cloned(),
                        current: current_wall.clone(),
                    },
                },
            });
        }
    }

    events
}

fn key_wall_quality_snapshots(map: &LiquidityMap) -> Vec<WallQualitySnapshot> {
    let Some(monitor) = map.monitor.as_ref() else {
        return Vec::new();
    };

    monitor
        .wall_events
        .iter()
        .filter(|event| {
            let is_near_structure = map.structure_profiles.iter().any(|profile| {
                profile.level_side == event.side
                    && distance_bps(profile.level_price, event.price) <= 10.0
            });
            is_near_structure
                || event.reliable
                || !matches!(event.quality, WallQuality::Weak)
                || event.trade_confirmation_qty > 0.0
        })
        .map(|event| WallQualitySnapshot {
            price: event.price,
            side: event.side,
            notional_usdt: event.notional_usdt,
            persistence_secs: event.persistence_secs,
            spoof_score: event.spoof_score,
            absorption_score: event.absorption_score,
            quality: event.quality,
            spoof_risk: event.spoof_risk,
            absorption_signal: event.absorption_signal,
            reasons: event.reasons.clone(),
        })
        .collect()
}
