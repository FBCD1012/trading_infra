use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::{
    liquidity_domain::{
        DataConfidence, LiquidityMap, OrderBookStatus, WallQuality, WallQualitySnapshot,
    },
    liquidity_microstructure::{DepthBehaviorHealthV1, DepthBehaviorSnapshotV1},
    liquidity_service::{
        AggTradeSnapshot, BookTickerSnapshot, ClosedKlineHealthV1, HighSignalDisplayMode,
        HighSignalSnapshot, LiquidityApiEventPayloadV1, LiquidityApiEventV1,
        LiquidityApiSnapshotV1, LiquidityEventKind, LiquidityLatencySnapshot,
        LiquiditySnapshotPayloadV1, MarketClockSnapshot, MarketFeedTransportV1,
        OrderBookStatusChangeEvent, PinnedHighSignalSnapshot, WallQualityChangeEvent,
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
    pub closed_kline_health: ClosedKlineHealthV1,
    pub signal_age_ms: Option<i64>,
    pub is_execution_grade: bool,
    pub book_ticker: Option<BookTickerSnapshot>,
    pub recent_agg_trades: Vec<AggTradeSnapshot>,
    pub depth_behavior: Option<DepthBehaviorSnapshotV1>,
    pub depth_behavior_health: DepthBehaviorHealthV1,
    pub open_interest: OpenInterestSnapshotV1,
    pub ten_minute_pricing: Option<crate::ten_minute_context::TenMinuteBaseFeaturesV1>,
}

impl LiquidityEngineSnapshot {
    pub fn to_api_snapshot(&self) -> LiquidityApiSnapshotV1 {
        let mut liquidity_map = self.map.clone();
        liquidity_map.monitor = None;
        LiquidityApiSnapshotV1 {
            agg_trade_transport: None,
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
                closed_kline_health: self.closed_kline_health.clone(),
                recent_agg_trades: self.recent_agg_trades.clone(),
                depth_behavior: self.depth_behavior.clone(),
                depth_behavior_health: self.depth_behavior_health.clone(),
                open_interest: self.open_interest.clone(),
                ten_minute_pricing: self.ten_minute_pricing.clone(),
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
    #[serde(default)]
    pub feed_transports: BTreeMap<String, MarketFeedTransportV1>,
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
    #[serde(default)]
    pub last_closed_kline_age_ms: Option<i64>,
    #[serde(default)]
    pub closed_kline_gap_count_10m: usize,
    #[serde(default)]
    pub kline_seed_in_flight: bool,
    #[serde(default)]
    pub kline_seed_last_success_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub kline_seed_last_error: Option<String>,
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
    pub depth_behavior_health: DepthBehaviorHealthV1,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiquidityHealthPolicy {
    pub max_signal_latency_ms: i64,
    pub max_orderbook_age_ms: i64,
    pub liquidation_idle_timeout_ms: i64,
}

pub fn missing_liquidity_feeds(
    policy: LiquidityHealthPolicy,
    snapshot: Option<&LiquidityApiSnapshotV1>,
) -> Vec<String> {
    let Some(snapshot) = snapshot else {
        return vec![
            "depth".to_string(),
            "agg_trade".to_string(),
            "book_ticker".to_string(),
        ];
    };
    let latency = &snapshot.snapshot.latency;
    [
        ("depth", latency.depth.as_ref()),
        ("agg_trade", latency.agg_trade.as_ref()),
        ("book_ticker", latency.book_ticker.as_ref()),
    ]
    .into_iter()
    .filter_map(|(name, feed)| (!feed_latency_is_fresh(policy, feed)).then(|| name.to_string()))
    .collect()
}

pub fn high_confidence_liquidity_ready(
    policy: LiquidityHealthPolicy,
    snapshot: &LiquidityApiSnapshotV1,
) -> bool {
    let latency = &snapshot.snapshot.latency;
    snapshot.snapshot.data_confidence == DataConfidence::High
        && snapshot.snapshot.orderbook_status == OrderBookStatus::Ready
        && snapshot.snapshot.is_execution_grade
        && feed_latency_is_fresh(policy, latency.depth.as_ref())
        && feed_latency_is_fresh(policy, latency.agg_trade.as_ref())
        && feed_latency_is_fresh(policy, latency.book_ticker.as_ref())
        && latency.is_execution_grade
        && latency
            .max_event_age_ms()
            .is_some_and(|value| value <= policy.max_signal_latency_ms)
        && latency
            .max_orderbook_age_ms
            .is_some_and(|value| value <= policy.max_orderbook_age_ms)
}

pub fn build_liquidity_service_health(
    policy: LiquidityHealthPolicy,
    snapshot: &LiquidityApiSnapshotV1,
    engine_started_at: DateTime<Utc>,
    now: DateTime<Utc>,
) -> LiquidityServiceHealthV1 {
    let missing_feeds = missing_liquidity_feeds(policy, Some(snapshot));
    let latency = &snapshot.snapshot.latency;
    let monitor = snapshot.snapshot.monitor.as_ref().or(snapshot
        .snapshot
        .liquidity_map
        .monitor
        .as_ref());
    let last_liquidation_age_ms = monitor
        .and_then(|monitor| monitor.liquidation_flow.as_ref())
        .and_then(|flow| flow.last_age_ms);
    let liquidation_feed_fresh =
        last_liquidation_age_ms.is_some_and(|age| age <= policy.liquidation_idle_timeout_ms);
    let realized_volatility = monitor
        .and_then(|monitor| monitor.trade_flow.as_ref())
        .map(|flow| flow.realized_volatility.clone())
        .unwrap_or_else(RealizedVolatilitySnapshot::unavailable);

    LiquidityServiceHealthV1 {
        symbol: snapshot.symbol.clone(),
        refresh_ms: snapshot.refresh_ms,
        engine_started_at,
        feeds_connected: [
            ("depth", latency.depth.as_ref()),
            ("agg_trade", latency.agg_trade.as_ref()),
            ("book_ticker", latency.book_ticker.as_ref()),
        ]
        .into_iter()
        .filter_map(|(name, feed)| feed_latency_is_usable(feed).then(|| name.to_string()))
        .collect(),
        feed_transports: BTreeMap::new(),
        high_confidence_ready: high_confidence_liquidity_ready(policy, snapshot),
        missing_feeds,
        latest_orderbook_status: snapshot.snapshot.orderbook_status,
        latest_data_confidence: snapshot.snapshot.data_confidence,
        latest_execution_grade: snapshot.snapshot.is_execution_grade,
        max_total_latency_ms: latency.max_total_latency_ms,
        max_orderbook_age_ms: latency.max_orderbook_age_ms,
        last_depth_age_ms: feed_age_ms(latency.depth.as_ref(), now),
        last_agg_trade_age_ms: feed_age_ms(latency.agg_trade.as_ref(), now),
        last_book_ticker_age_ms: feed_age_ms(latency.book_ticker.as_ref(), now),
        last_closed_kline_age_ms: snapshot.snapshot.closed_kline_health.last_closed_age_ms,
        closed_kline_gap_count_10m: snapshot.snapshot.closed_kline_health.gap_count_10m,
        kline_seed_in_flight: snapshot.snapshot.closed_kline_health.seed_in_flight,
        kline_seed_last_success_at: snapshot.snapshot.closed_kline_health.seed_last_success_at,
        kline_seed_last_error: snapshot
            .snapshot
            .closed_kline_health
            .seed_last_error
            .clone(),
        liquidation_feed_observed: last_liquidation_age_ms.is_some(),
        liquidation_feed_fresh,
        last_liquidation_age_ms,
        liquidation_status_reason: match last_liquidation_age_ms {
            None => "never_observed",
            Some(_) if liquidation_feed_fresh => "fresh",
            Some(_) => "idle_timeout_elapsed",
        }
        .to_string(),
        trade_flow_ready: monitor
            .and_then(|monitor| monitor.trade_flow.as_ref())
            .is_some_and(|flow| flow.cvd_trend != crate::liquidity_domain::CvdTrend::Unavailable),
        realized_volatility_ready: realized_volatility.all_ready(),
        realized_volatility,
        depth_pressure_ready: monitor.is_some_and(|monitor| {
            monitor.depth_pressure != crate::liquidity_domain::DepthPressure::Unavailable
        }),
        book_ticker_ready: feed_latency_is_fresh(policy, latency.book_ticker.as_ref()),
        depth_behavior_health: snapshot.snapshot.depth_behavior_health.clone(),
        open_interest_contract_version: snapshot.snapshot.open_interest.contract_version,
        open_interest_availability: snapshot.snapshot.open_interest.availability,
        open_interest_observed: snapshot.snapshot.open_interest.value.is_some(),
        open_interest_fresh: snapshot.snapshot.open_interest.fresh,
        open_interest_age_ms: snapshot.snapshot.open_interest.age_ms,
        open_interest_last_error: snapshot.snapshot.open_interest.last_error.clone(),
        open_interest_last_error_kind: snapshot.snapshot.open_interest.last_error_kind,
        open_interest_last_attempt_at: snapshot.snapshot.open_interest.last_attempt_at,
        open_interest_last_success_at: snapshot.snapshot.open_interest.last_success_at,
        open_interest_last_refresh_latency_ms: snapshot
            .snapshot
            .open_interest
            .last_refresh_latency_ms,
        open_interest_last_attempts: snapshot.snapshot.open_interest.last_attempts,
        open_interest_consecutive_failures: snapshot.snapshot.open_interest.consecutive_failures,
    }
}

fn feed_latency_is_usable(feed: Option<&crate::liquidity_service::FeedLatencySnapshot>) -> bool {
    feed.is_some_and(|feed| feed.event_age_ms().is_some())
}

fn feed_age_ms(
    feed: Option<&crate::liquidity_service::FeedLatencySnapshot>,
    now: DateTime<Utc>,
) -> Option<i64> {
    feed.and_then(|feed| feed.local_received_at)
        .map(|received_at| (now - received_at).num_milliseconds().max(0))
}

fn feed_latency_is_fresh(
    policy: LiquidityHealthPolicy,
    feed: Option<&crate::liquidity_service::FeedLatencySnapshot>,
) -> bool {
    feed.and_then(|feed| feed.event_age_ms())
        .is_some_and(|value| value <= policy.max_signal_latency_ms)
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
