use std::collections::BTreeMap;

use chrono::{DateTime, Duration, Utc};

use trading_core::{
    liquidity_domain::{
        AbsorptionSignal, CvdTrend, DataConfidence, DepthBandTrend, DepthPressure,
        FlowWindowSummary, LiquidationFlowSummary, LiquidationWindowFlow, LiquidityMap,
        LiquiditySide, MonitorSnapshot, OrderBookStatus, PriceVolumeRelation, SpoofRisk,
        TickVolumeProfileSnapshot, TradeFlowSummary, TradeWindowFlow, VolumeProfileNode,
        VolumeProfilePosition, WallEventSummary, WallQuality,
    },
    liquidity_microstructure::classify_multi_window_flow,
    realized_volatility::RealizedVolatilityTracker,
    rolling_buffer::RollingBuffer,
};
use trading_infra::orderbook::{OrderBook, OrderBookLevel};

mod volume_profile;
pub use volume_profile::{
    MinuteVolumeBuckets, build_tick_volume_profile, build_tick_volume_profiles,
    build_tick_volume_profiles_from_buckets,
};

const STANDARD_FLOW_WINDOWS: [(i64, f64); 6] = [
    (10, 1.00),
    (30, 0.85),
    (60, 0.70),
    (180, 0.45),
    (300, 0.30),
    (600, 0.20),
];

#[derive(Debug, Clone, PartialEq)]
pub struct AggTradeSample {
    pub aggregate_trade_id: Option<u64>,
    pub first_trade_id: Option<u64>,
    pub last_trade_id: Option<u64>,
    pub ts: DateTime<Utc>,
    pub price: f64,
    pub quantity: f64,
    pub aggressive_buy: bool,
    pub exchange_event_time: Option<DateTime<Utc>>,
    pub transaction_time: Option<DateTime<Utc>>,
    pub local_received_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DepthSample {
    pub ts: DateTime<Utc>,
    pub bid_5_notional: f64,
    pub ask_5_notional: f64,
    pub bid_10_notional: f64,
    pub ask_10_notional: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LiquidationSample {
    pub ts: DateTime<Utc>,
    pub symbol: String,
    pub side: String,
    pub quantity: f64,
    pub avg_price: f64,
    pub notional_usdt: f64,
    pub is_long_liquidation: bool,
    pub exchange_event_time: Option<DateTime<Utc>>,
    pub transaction_time: Option<DateTime<Utc>>,
    pub local_received_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LiquidityMonitorPolicy {
    pub agg_trade_idle_timeout_ms: u64,
    pub spoof_short_lived_secs: u64,
    pub wall_quality_min_trade_qty_btc: f64,
    pub wall_refill_ratio_threshold: f64,
    pub min_wall_notional_usdt: f64,
    pub confirmed_wall_secs: u64,
    pub absorption_trade_window_secs: i64,
    pub wall_near_touch_bps: f64,
}

pub fn build_monitor_snapshot_with_policy(
    policy: LiquidityMonitorPolicy,
    map: &LiquidityMap,
    orderbook: Option<&OrderBook>,
    trade_buffer: &RollingBuffer<AggTradeSample>,
    realized_volatility: &RealizedVolatilityTracker,
    minute_volume_buckets: &MinuteVolumeBuckets,
    liquidation_buffer: &RollingBuffer<LiquidationSample>,
    depth_history: &RollingBuffer<DepthSample>,
    now: DateTime<Utc>,
) -> MonitorSnapshot {
    let orderbook_age_ms =
        orderbook.map(|book| (now - book.updated_at()).num_milliseconds().max(0));
    let trade_flow = build_trade_flow_summary(
        trade_buffer,
        realized_volatility,
        now,
        Duration::milliseconds(policy.agg_trade_idle_timeout_ms as i64),
    );
    let liquidation_flow = build_liquidation_flow_summary(liquidation_buffer, now);
    let volume_profiles =
        build_tick_volume_profiles_from_buckets(minute_volume_buckets, now, map.current_price);
    let tick_volume_profile = volume_profiles.first().cloned();
    let depth_bands = build_depth_band_trends(depth_history, now);
    let depth_pressure = classify_depth_pressure(&depth_bands);
    let wall_events = build_wall_events(policy, map, trade_buffer, now);
    let data_confidence = classify_data_confidence(map.orderbook_status, orderbook_age_ms);

    MonitorSnapshot {
        data_confidence,
        orderbook_age_ms,
        trade_flow,
        tick_volume_profile,
        volume_profiles,
        liquidation_flow,
        estimated_liquidation_map: None,
        retail_crowding: None,
        depth_bands,
        depth_pressure,
        wall_events,
    }
}

pub fn sample_depth(
    orderbook: Option<&OrderBook>,
    current_price: f64,
    now: DateTime<Utc>,
) -> Option<DepthSample> {
    let book = orderbook?;
    if book.status() != OrderBookStatus::Ready || current_price <= 0.0 {
        return None;
    }

    Some(DepthSample {
        ts: now,
        bid_5_notional: side_notional_within_bps(book.bids(), current_price, 5.0),
        ask_5_notional: side_notional_within_bps(book.asks(), current_price, 5.0),
        bid_10_notional: side_notional_within_bps(book.bids(), current_price, 10.0),
        ask_10_notional: side_notional_within_bps(book.asks(), current_price, 10.0),
    })
}

fn side_notional_within_bps(levels: Vec<OrderBookLevel>, current_price: f64, max_bps: f64) -> f64 {
    levels
        .into_iter()
        .filter(|level| distance_bps(level.price, current_price) <= max_bps)
        .map(|level| level.price * level.quantity)
        .sum()
}

fn build_trade_flow_summary(
    trades: &RollingBuffer<AggTradeSample>,
    realized_volatility: &RealizedVolatilityTracker,
    now: DateTime<Utc>,
    max_trade_age: Duration,
) -> Option<TradeFlowSummary> {
    if trades.is_empty() {
        return None;
    }
    let latest = trades.last()?;
    if now - latest.local_received_at > max_trade_age {
        return None;
    }

    let flow_windows = STANDARD_FLOW_WINDOWS
        .iter()
        .map(|(window_secs, weight)| {
            let window = summarize_trade_window(trades, now, *window_secs);
            FlowWindowSummary::new(
                *window_secs as u64,
                *weight,
                window.aggressive_buy_qty,
                window.aggressive_sell_qty,
                price_change_bps(trades, now, *window_secs),
            )
        })
        .collect::<Vec<_>>();
    let multi_window_profile = classify_multi_window_flow(flow_windows);
    let last_10s = summarize_trade_window(trades, now, 10);
    let last_60s = summarize_trade_window(trades, now, 60);

    let realized_volatility = realized_volatility.all_windows(now);
    Some(TradeFlowSummary {
        price_change_10s_bps: price_change_bps(trades, now, 10),
        price_change_60s_bps: price_change_bps(trades, now, 60),
        realized_volatility_60s_bps: realized_volatility.window_60s.value_bps,
        realized_volatility_180s_bps: realized_volatility.window_180s.value_bps,
        realized_volatility_600s_bps: realized_volatility.window_600s.value_bps,
        realized_volatility,
        cvd_delta_10s: last_10s.net_qty,
        cvd_delta_60s: last_60s.net_qty,
        cvd_trend: classify_cvd_trend(last_10s.net_qty, last_60s.net_qty),
        price_volume_relation: classify_price_volume_relation(
            price_change_bps(trades, now, 10),
            last_10s.net_qty,
        ),
        window_10s: last_10s,
        window_60s: last_60s,
        flow_windows: multi_window_profile.windows,
        flow_decay_score: multi_window_profile.flow_decay_score,
        multi_window_flow_state: multi_window_profile.state,
    })
}

fn summarize_trade_window(
    trades: &RollingBuffer<AggTradeSample>,
    now: DateTime<Utc>,
    window_secs: i64,
) -> TradeWindowFlow {
    let cutoff = now - Duration::seconds(window_secs);
    let mut buy = 0.0;
    let mut sell = 0.0;
    for trade in trades.iter().rev() {
        if trade.ts < cutoff {
            break;
        }
        if trade.aggressive_buy {
            buy += trade.quantity;
        } else {
            sell += trade.quantity;
        }
    }
    TradeWindowFlow {
        aggressive_buy_qty: buy,
        aggressive_sell_qty: sell,
        net_qty: buy - sell,
    }
}

fn price_change_bps(
    trades: &RollingBuffer<AggTradeSample>,
    now: DateTime<Utc>,
    window_secs: i64,
) -> Option<f64> {
    let cutoff = now - Duration::seconds(window_secs);
    let latest = trades.last()?;
    let base = trades.iter().find(|trade| trade.ts >= cutoff)?;
    if base.price <= 0.0 {
        return None;
    }
    Some((latest.price / base.price - 1.0) * 10_000.0)
}

pub fn build_liquidation_flow_summary(
    liquidations: &RollingBuffer<LiquidationSample>,
    now: DateTime<Utc>,
) -> Option<LiquidationFlowSummary> {
    let latest = liquidations
        .iter()
        .max_by_key(|liquidation| liquidation.local_received_at)?;
    let window_1m = summarize_liquidation_window(liquidations, now, 60);
    let window_5m = summarize_liquidation_window(liquidations, now, 300);
    let window_10m = summarize_liquidation_window(liquidations, now, 600);
    let largest_liq_usdt_5m = largest_liquidation_notional(liquidations, now, 300);
    let largest_liq_usdt_10m = largest_liquidation_notional(liquidations, now, 600);

    Some(LiquidationFlowSummary {
        window_1m,
        window_5m,
        window_10m,
        largest_liq_usdt_5m,
        largest_liq_usdt_10m,
        last_side: Some(latest.side.clone()),
        last_notional_usdt: Some(latest.notional_usdt),
        last_age_ms: Some((now - latest.local_received_at).num_milliseconds().max(0)),
    })
}

fn summarize_liquidation_window(
    liquidations: &RollingBuffer<LiquidationSample>,
    now: DateTime<Utc>,
    window_secs: i64,
) -> LiquidationWindowFlow {
    let cutoff = now - Duration::seconds(window_secs);
    let mut long_liq_usdt = 0.0;
    let mut short_liq_usdt = 0.0;
    let mut event_count = 0usize;
    for liquidation in liquidations.iter().rev() {
        if liquidation.ts < cutoff {
            continue;
        }
        event_count += 1;
        if liquidation.is_long_liquidation {
            long_liq_usdt += liquidation.notional_usdt;
        } else {
            short_liq_usdt += liquidation.notional_usdt;
        }
    }
    LiquidationWindowFlow {
        long_liq_usdt,
        short_liq_usdt,
        net_long_minus_short_usdt: long_liq_usdt - short_liq_usdt,
        event_count,
    }
}

fn largest_liquidation_notional(
    liquidations: &RollingBuffer<LiquidationSample>,
    now: DateTime<Utc>,
    window_secs: i64,
) -> f64 {
    let cutoff = now - Duration::seconds(window_secs);
    liquidations
        .iter()
        .rev()
        .filter(|liquidation| liquidation.ts >= cutoff)
        .map(|liquidation| liquidation.notional_usdt)
        .fold(0.0, f64::max)
}

fn classify_cvd_trend(delta_10s: f64, delta_60s: f64) -> CvdTrend {
    let signal = if delta_10s.abs() >= 1.0 {
        delta_10s
    } else {
        delta_60s
    };
    if signal > 0.0 {
        CvdTrend::Up
    } else if signal < 0.0 {
        CvdTrend::Down
    } else {
        CvdTrend::Flat
    }
}

fn classify_price_volume_relation(
    price_change_bps: Option<f64>,
    net_qty: f64,
) -> PriceVolumeRelation {
    let Some(price_change_bps) = price_change_bps else {
        return PriceVolumeRelation::Unavailable;
    };
    if price_change_bps.abs() < 0.5 || net_qty.abs() < 1.0 {
        return PriceVolumeRelation::Unavailable;
    }
    let same_direction =
        (price_change_bps > 0.0 && net_qty > 0.0) || (price_change_bps < 0.0 && net_qty < 0.0);
    if same_direction {
        PriceVolumeRelation::Consistent
    } else {
        PriceVolumeRelation::Divergent
    }
}

fn build_depth_band_trends(
    history: &RollingBuffer<DepthSample>,
    now: DateTime<Utc>,
) -> Vec<DepthBandTrend> {
    let Some(current) = history.last() else {
        return Vec::new();
    };
    let previous = history
        .iter()
        .rev()
        .find(|sample| sample.ts <= now - Duration::seconds(30))
        .or_else(|| history.iter().next());

    let Some(previous) = previous else {
        return Vec::new();
    };

    vec![
        DepthBandTrend {
            band_bps: 5.0,
            bid_notional_usdt: current.bid_5_notional,
            ask_notional_usdt: current.ask_5_notional,
            bid_change_pct_30s: pct_change(previous.bid_5_notional, current.bid_5_notional),
            ask_change_pct_30s: pct_change(previous.ask_5_notional, current.ask_5_notional),
        },
        DepthBandTrend {
            band_bps: 10.0,
            bid_notional_usdt: current.bid_10_notional,
            ask_notional_usdt: current.ask_10_notional,
            bid_change_pct_30s: pct_change(previous.bid_10_notional, current.bid_10_notional),
            ask_change_pct_30s: pct_change(previous.ask_10_notional, current.ask_10_notional),
        },
    ]
}

fn pct_change(previous: f64, current: f64) -> Option<f64> {
    if previous <= 0.0 {
        return None;
    }
    Some((current / previous - 1.0) * 100.0)
}

fn classify_depth_pressure(bands: &[DepthBandTrend]) -> DepthPressure {
    let Some(band_5) = bands
        .iter()
        .find(|band| (band.band_bps - 5.0).abs() < 0.001)
    else {
        return DepthPressure::Unavailable;
    };
    match (band_5.bid_change_pct_30s, band_5.ask_change_pct_30s) {
        (Some(bid), Some(ask)) if bid >= 5.0 && ask <= -5.0 => DepthPressure::BuyStrengthening,
        (Some(bid), Some(ask)) if ask >= 5.0 && bid <= -5.0 => DepthPressure::SellStrengthening,
        (Some(_), Some(_)) => DepthPressure::Mixed,
        _ => DepthPressure::Unavailable,
    }
}

fn build_wall_events(
    policy: LiquidityMonitorPolicy,
    map: &LiquidityMap,
    trades: &RollingBuffer<AggTradeSample>,
    now: DateTime<Utc>,
) -> Vec<WallEventSummary> {
    let mut events = Vec::new();
    for profile in &map.structure_profiles {
        if let Some(wall) = profile_primary_wall(profile) {
            let trade_qty = wall_trade_confirmation_qty(policy, trades, wall, now);
            let quality = classify_wall_quality(policy, profile, wall, trade_qty);
            events.push(WallEventSummary {
                price: wall.price,
                side: wall.side,
                notional_usdt: wall.notional_usdt,
                persistence_secs: profile.wall_persistence_secs,
                reliable: matches!(
                    quality.quality,
                    WallQuality::Confirmed | WallQuality::Absorbing | WallQuality::PossibleIceberg
                ),
                quality: quality.quality,
                spoof_risk: quality.spoof_risk,
                absorption_signal: quality.absorption_signal,
                spoof_score: quality.spoof_score,
                absorption_score: quality.absorption_score,
                trade_confirmation_qty: trade_qty,
                refill_ratio: profile.wall_refill_ratio,
                reasons: quality.reasons,
            });
        }
    }
    events
}

#[derive(Debug, Clone)]
struct WallQualityDecision {
    quality: WallQuality,
    spoof_risk: SpoofRisk,
    absorption_signal: AbsorptionSignal,
    spoof_score: u32,
    absorption_score: u32,
    reasons: Vec<String>,
}

fn classify_wall_quality(
    policy: LiquidityMonitorPolicy,
    profile: &trading_core::liquidity_domain::StructureLiquidityProfile,
    wall: &trading_core::liquidity_domain::LiquidityWallSnapshot,
    trade_qty: f64,
) -> WallQualityDecision {
    let short_lived = profile.wall_persistence_secs < policy.spoof_short_lived_secs;
    let no_trade_confirmation = trade_qty < policy.wall_quality_min_trade_qty_btc;
    let repeat_churn = profile.wall_disappear_count >= 2 || profile.wall_reappear_count >= 3;
    let refill_confirmed = profile.wall_refill_ratio >= policy.wall_refill_ratio_threshold;

    let mut spoof_score = 0_u32;
    if short_lived && wall.notional_usdt >= policy.min_wall_notional_usdt {
        spoof_score += 45;
    }
    if profile.wall_recently_disappeared_after_short_life {
        spoof_score += 25;
    }
    spoof_score += (profile.wall_disappear_count.min(3) * 10) as u32;
    if repeat_churn {
        spoof_score += 15;
    }
    if no_trade_confirmation && wall.notional_usdt >= policy.min_wall_notional_usdt {
        spoof_score += 15;
    }
    spoof_score = spoof_score.min(100);

    let mut absorption_score = 0_u32;
    if trade_qty >= policy.wall_quality_min_trade_qty_btc {
        absorption_score += 45;
    }
    if refill_confirmed {
        absorption_score += 30;
    }
    if profile.wall_persistence_secs >= policy.confirmed_wall_secs {
        absorption_score += 20;
    }
    if wall.notional_usdt >= profile.wall_max_notional_usdt * 0.7
        && profile.wall_max_notional_usdt > 0.0
    {
        absorption_score += 5;
    }
    absorption_score = absorption_score.min(100);

    let spoof_risk = if spoof_score >= 60 {
        SpoofRisk::High
    } else if spoof_score >= 30 {
        SpoofRisk::Medium
    } else {
        SpoofRisk::Low
    };
    let absorption_signal = if absorption_score >= 70 {
        AbsorptionSignal::Strong
    } else if absorption_score >= 40 {
        AbsorptionSignal::Weak
    } else {
        AbsorptionSignal::None
    };

    let quality = if absorption_score >= 70 {
        WallQuality::Absorbing
    } else if absorption_score >= 55 && refill_confirmed {
        WallQuality::PossibleIceberg
    } else if spoof_score >= 60 {
        WallQuality::SuspectSpoof
    } else if profile.wall_persistence_secs >= policy.confirmed_wall_secs && spoof_score < 40 {
        WallQuality::Confirmed
    } else {
        WallQuality::Weak
    };

    let mut reasons = Vec::new();
    if short_lived {
        reasons.push("短命大墙".to_string());
    }
    if repeat_churn {
        reasons.push("反复挂撤".to_string());
    }
    if no_trade_confirmation {
        reasons.push("缺少主动成交确认".to_string());
    }
    if trade_qty >= policy.wall_quality_min_trade_qty_btc {
        reasons.push("主动成交打入墙附近".to_string());
    }
    if refill_confirmed {
        reasons.push("墙体补回明显".to_string());
    }
    if profile.wall_persistence_secs >= policy.confirmed_wall_secs {
        reasons.push("持续时间达标".to_string());
    }
    reasons.truncate(3);

    WallQualityDecision {
        quality,
        spoof_risk,
        absorption_signal,
        spoof_score,
        absorption_score,
        reasons,
    }
}

fn wall_trade_confirmation_qty(
    policy: LiquidityMonitorPolicy,
    trades: &RollingBuffer<AggTradeSample>,
    wall: &trading_core::liquidity_domain::LiquidityWallSnapshot,
    now: DateTime<Utc>,
) -> f64 {
    let cutoff = now - Duration::seconds(policy.absorption_trade_window_secs);
    trades
        .iter()
        .rev()
        .take_while(|trade| trade.ts >= cutoff)
        .filter(|trade| distance_bps(trade.price, wall.price) <= policy.wall_near_touch_bps)
        .filter(|trade| match wall.side {
            LiquiditySide::Above => trade.aggressive_buy,
            LiquiditySide::Below => !trade.aggressive_buy,
        })
        .map(|trade| trade.quantity)
        .sum()
}

fn profile_primary_wall(
    profile: &trading_core::liquidity_domain::StructureLiquidityProfile,
) -> Option<&trading_core::liquidity_domain::LiquidityWallSnapshot> {
    for band_bps in [5.0, 10.0, 3.0] {
        if let Some(band) = profile
            .bands
            .iter()
            .find(|band| (band.band_bps - band_bps).abs() < 0.001)
        {
            let wall = match profile.level_side {
                LiquiditySide::Above => band.largest_ask_wall.as_ref(),
                LiquiditySide::Below => band.largest_bid_wall.as_ref(),
            };
            if wall.is_some() {
                return wall;
            }
        }
    }
    None
}

fn classify_data_confidence(status: OrderBookStatus, age_ms: Option<i64>) -> DataConfidence {
    match (status, age_ms.unwrap_or(i64::MAX)) {
        (OrderBookStatus::Ready, age) if age <= 1_000 => DataConfidence::High,
        (OrderBookStatus::Ready, age) if age <= 3_000 => DataConfidence::Medium,
        (OrderBookStatus::Stale, _) => DataConfidence::Low,
        _ => DataConfidence::Low,
    }
}

fn distance_bps(target: f64, current: f64) -> f64 {
    if current.abs() < f64::EPSILON {
        0.0
    } else {
        ((target - current).abs() / current) * 10_000.0
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AggTradeSample, DepthSample, LiquidationSample, LiquidityMonitorPolicy,
        MinuteVolumeBuckets, build_liquidation_flow_summary, build_tick_volume_profile,
        build_tick_volume_profiles, build_tick_volume_profiles_from_buckets,
        build_trade_flow_summary, classify_wall_quality,
    };
    use chrono::{Duration, Utc};
    use trading_core::liquidity_domain::{
        AbsorptionSignal, LiquiditySide, LiquiditySource, LiquidityWallSnapshot,
        MultiWindowFlowState, NeighborhoodBandProfile, SpoofRisk, StructureLiquidityProfile,
        SweepRisk, VolumeProfilePosition, WallPersistenceState, WallQuality,
    };
    use trading_core::{
        realized_volatility::RealizedVolatilityTracker, rolling_buffer::RollingBuffer,
    };

    fn test_policy() -> LiquidityMonitorPolicy {
        LiquidityMonitorPolicy {
            agg_trade_idle_timeout_ms: 30_000,
            spoof_short_lived_secs: 10,
            wall_quality_min_trade_qty_btc: 5.0,
            wall_refill_ratio_threshold: 0.5,
            min_wall_notional_usdt: 1_000_000.0,
            confirmed_wall_secs: 30,
            absorption_trade_window_secs: 30,
            wall_near_touch_bps: 5.0,
        }
    }

    #[test]
    fn computes_trade_flow_from_aggressive_side() {
        let now = Utc::now();
        let mut buffer = RollingBuffer::new(16);
        buffer.push(AggTradeSample {
            aggregate_trade_id: None,
            first_trade_id: None,
            last_trade_id: None,
            ts: now - Duration::seconds(8),
            price: 100.0,
            quantity: 2.0,
            aggressive_buy: true,
            exchange_event_time: Some(now - Duration::seconds(8)),
            transaction_time: Some(now - Duration::seconds(8)),
            local_received_at: now - Duration::seconds(8),
        });
        buffer.push(AggTradeSample {
            aggregate_trade_id: None,
            first_trade_id: None,
            last_trade_id: None,
            ts: now - Duration::seconds(5),
            price: 100.1,
            quantity: 1.0,
            aggressive_buy: false,
            exchange_event_time: Some(now - Duration::seconds(5)),
            transaction_time: Some(now - Duration::seconds(5)),
            local_received_at: now - Duration::seconds(5),
        });
        buffer.push(AggTradeSample {
            aggregate_trade_id: None,
            first_trade_id: None,
            last_trade_id: None,
            ts: now - Duration::seconds(1),
            price: 100.2,
            quantity: 3.0,
            aggressive_buy: true,
            exchange_event_time: Some(now - Duration::seconds(1)),
            transaction_time: Some(now - Duration::seconds(1)),
            local_received_at: now - Duration::seconds(1),
        });

        let tracker = RealizedVolatilityTracker::default();
        let summary = build_trade_flow_summary(&buffer, &tracker, now, Duration::seconds(10))
            .expect("summary");
        assert_eq!(summary.window_10s.aggressive_buy_qty, 5.0);
        assert_eq!(summary.window_10s.aggressive_sell_qty, 1.0);
        assert!(summary.price_change_10s_bps.expect("bps") > 0.0);
    }

    #[test]
    fn trade_flow_summary_includes_standard_multi_window_confirmed_absorption_state() {
        let now = Utc::now();
        let mut buffer = RollingBuffer::new(32);
        for (offset, price, qty, aggressive_buy) in [
            (580, 100.00, 10.0, true),
            (260, 100.01, 22.0, false),
            (170, 99.98, 28.0, false),
            (55, 100.00, 40.0, false),
            (35, 99.98, 30.0, false),
            (8, 99.99, 20.0, false),
            (4, 99.99, 6.0, true),
            (1, 99.99, 8.0, false),
        ] {
            buffer.push(AggTradeSample {
                aggregate_trade_id: None,
                first_trade_id: None,
                last_trade_id: None,
                ts: now - Duration::seconds(offset),
                price,
                quantity: qty,
                aggressive_buy,
                exchange_event_time: None,
                transaction_time: None,
                local_received_at: now - Duration::seconds(offset),
            });
        }

        let mut tracker = RealizedVolatilityTracker::default();
        for offset in (0..=120).rev().map(|step| step * 5) {
            tracker.observe(
                now - Duration::seconds(offset),
                100.0 + offset as f64 * 0.001,
            );
        }
        let summary = build_trade_flow_summary(&buffer, &tracker, now, Duration::seconds(10))
            .expect("summary");

        assert_eq!(
            summary
                .flow_windows
                .iter()
                .map(|window| window.window_secs)
                .collect::<Vec<_>>(),
            vec![10, 30, 60, 180, 300, 600]
        );
        assert_eq!(
            summary.multi_window_flow_state,
            MultiWindowFlowState::AbsorptionConfirmed
        );
        assert!(summary.flow_decay_score < 0.0);
        assert_eq!(summary.window_60s.net_qty, summary.cvd_delta_60s);
        assert!(summary.realized_volatility_60s_bps.is_some());
        assert!(summary.realized_volatility_180s_bps.is_some());
        assert!(summary.realized_volatility_600s_bps.is_some());
    }

    #[test]
    fn realized_volatility_requires_its_own_window_coverage() {
        let now = Utc::now();
        let mut buffer = RollingBuffer::new(32);
        for step in (0..=11).rev() {
            let offset = step * 5;
            buffer.push(AggTradeSample {
                aggregate_trade_id: Some(offset as u64),
                first_trade_id: None,
                last_trade_id: None,
                ts: now - Duration::seconds(offset),
                price: 100.0 + offset as f64 * 0.001,
                quantity: 1.0,
                aggressive_buy: offset % 10 == 0,
                exchange_event_time: None,
                transaction_time: None,
                local_received_at: now - Duration::seconds(offset),
            });
        }

        let mut tracker = RealizedVolatilityTracker::default();
        for trade in buffer.iter() {
            tracker.observe(trade.ts, trade.price);
        }
        let summary = build_trade_flow_summary(&buffer, &tracker, now, Duration::seconds(10))
            .expect("summary");

        assert!(summary.realized_volatility_60s_bps.is_some());
        assert_eq!(summary.realized_volatility_180s_bps, None);
        assert_eq!(summary.realized_volatility_600s_bps, None);
    }

    #[test]
    fn trade_flow_uses_time_bucket_tracker_when_raw_buffer_only_contains_recent_trades() {
        let now = Utc::now();
        let mut tracker = RealizedVolatilityTracker::default();
        for offset in (0..=120).rev().map(|step| step * 5) {
            tracker.observe(
                now - Duration::seconds(offset),
                100.0 + offset as f64 * 0.001,
            );
        }
        let mut buffer = RollingBuffer::new(2);
        for offset in [1, 0] {
            buffer.push(AggTradeSample {
                aggregate_trade_id: Some(offset as u64),
                first_trade_id: None,
                last_trade_id: None,
                ts: now - Duration::seconds(offset),
                price: 100.0,
                quantity: 1.0,
                aggressive_buy: true,
                exchange_event_time: None,
                transaction_time: None,
                local_received_at: now - Duration::seconds(offset),
            });
        }

        let summary = build_trade_flow_summary(&buffer, &tracker, now, Duration::seconds(10))
            .expect("summary");

        assert!(summary.realized_volatility_600s_bps.is_some());
    }

    #[test]
    fn builds_tick_volume_profile_from_recent_agg_trades() {
        let now = Utc::now();
        let mut trades = RollingBuffer::new(16);
        for (offset, price, qty, aggressive_buy) in [
            (50, 100.1, 2.0, true),
            (45, 100.2, 3.0, true),
            (40, 100.2, 5.0, false),
            (35, 101.0, 1.0, false),
            (30, 99.4, 4.0, true),
            (20, 98.8, 1.0, false),
        ] {
            trades.push(AggTradeSample {
                aggregate_trade_id: None,
                first_trade_id: None,
                last_trade_id: None,
                ts: now - Duration::seconds(offset),
                price,
                quantity: qty,
                aggressive_buy,
                exchange_event_time: None,
                transaction_time: None,
                local_received_at: now - Duration::seconds(offset),
            });
        }

        let profile = build_tick_volume_profile(&trades, now, 100.0, 60, 50.0, 0.70, 3)
            .expect("profile should be built from recent trades");

        assert!(profile.ready);
        assert_eq!(profile.window_secs, 60);
        assert_eq!(profile.coverage_secs, 50);
        assert_eq!(profile.trade_count, 6);
        assert_eq!(profile.poc_price, Some(100.0));
        assert_eq!(profile.buy_poc_price, Some(100.0));
        assert_eq!(profile.sell_poc_price, Some(100.0));
        assert_eq!(profile.delta_poc_price, Some(99.0));
        assert_eq!(
            profile.nearest_upper_hvn.as_ref().map(|node| node.price),
            Some(100.0)
        );
        assert_eq!(
            profile.nearest_lower_hvn.as_ref().map(|node| node.price),
            Some(99.0)
        );
        assert!(profile.buy_volume > 0.0);
        assert!(profile.sell_volume > 0.0);
        assert_eq!(
            profile.current_position,
            VolumeProfilePosition::InsideValueArea
        );
    }

    #[test]
    fn builds_multi_window_tick_volume_profiles_from_agg_trades() {
        let now = Utc::now();
        let mut trades = RollingBuffer::new(16);
        for (offset, price, qty, aggressive_buy) in [
            (10_000, 99.0, 7.0, false),
            (2_000, 101.0, 5.0, true),
            (500, 100.5, 3.0, false),
            (60, 100.0, 2.0, true),
        ] {
            trades.push(AggTradeSample {
                aggregate_trade_id: None,
                first_trade_id: None,
                last_trade_id: None,
                ts: now - Duration::seconds(offset),
                price,
                quantity: qty,
                aggressive_buy,
                exchange_event_time: None,
                transaction_time: None,
                local_received_at: now - Duration::seconds(offset),
            });
        }

        let profiles = build_tick_volume_profiles(&trades, now, 100.0);

        assert_eq!(
            profiles
                .iter()
                .map(|profile| profile.window_secs)
                .collect::<Vec<_>>(),
            vec![600, 3_600, 14_400, 86_400]
        );
        assert_eq!(profiles[0].trade_count, 2);
        assert_eq!(profiles[1].trade_count, 3);
        assert_eq!(profiles[2].trade_count, 4);
        assert_eq!(profiles[3].trade_count, 4);
        assert_eq!(profiles[3].coverage_secs, 10_000);
    }

    #[test]
    fn long_volume_profiles_are_not_ready_during_short_warmup() {
        let now = Utc::now();
        let mut trades = RollingBuffer::new(1024);
        for offset in (0..600).rev() {
            trades.push(AggTradeSample {
                aggregate_trade_id: None,
                first_trade_id: None,
                last_trade_id: None,
                ts: now - Duration::seconds(offset),
                price: 100.0,
                quantity: 1.0,
                aggressive_buy: offset % 2 == 0,
                exchange_event_time: None,
                transaction_time: None,
                local_received_at: now - Duration::seconds(offset),
            });
        }

        let profiles = build_tick_volume_profiles(&trades, now, 100.0);
        assert!(
            profiles
                .iter()
                .any(|profile| profile.window_secs == 600 && profile.ready)
        );
        assert!(
            profiles
                .iter()
                .any(|profile| profile.window_secs == 3_600 && !profile.ready)
        );
    }

    #[test]
    fn minute_volume_buckets_keep_independent_profile_coverage() {
        let now = Utc::now();
        let mut buckets = MinuteVolumeBuckets::new(24 * 60 + 1);
        for offset in [3_600, 1_800, 0] {
            buckets.push(AggTradeSample {
                aggregate_trade_id: None,
                first_trade_id: None,
                last_trade_id: None,
                ts: now - Duration::seconds(offset),
                price: 100.0,
                quantity: 2.0,
                aggressive_buy: offset != 1_800,
                exchange_event_time: None,
                transaction_time: None,
                local_received_at: now - Duration::seconds(offset),
            });
        }

        let profiles = build_tick_volume_profiles_from_buckets(&buckets, now, 100.0);
        let profile_1h = profiles
            .iter()
            .find(|profile| profile.window_secs == 3_600)
            .unwrap();
        let profile_4h = profiles
            .iter()
            .find(|profile| profile.window_secs == 14_400)
            .unwrap();
        let profile_24h = profiles
            .iter()
            .find(|profile| profile.window_secs == 86_400)
            .unwrap();

        assert!(profile_1h.ready);
        assert_eq!(profile_1h.coverage_secs, 3_600);
        assert!(!profile_4h.ready);
        assert!(!profile_24h.ready);
        assert_eq!(profile_1h.trade_count, 3);
        assert_eq!(profile_1h.buy_volume, 4.0);
        assert_eq!(profile_1h.sell_volume, 2.0);
    }

    #[test]
    fn drops_trade_flow_when_latest_agg_trade_is_stale() {
        let now = Utc::now();
        let mut buffer = RollingBuffer::new(16);
        buffer.push(AggTradeSample {
            aggregate_trade_id: None,
            first_trade_id: None,
            last_trade_id: None,
            ts: now - Duration::seconds(30),
            price: 100.0,
            quantity: 2.0,
            aggressive_buy: true,
            exchange_event_time: Some(now - Duration::seconds(30)),
            transaction_time: Some(now - Duration::seconds(30)),
            local_received_at: now - Duration::seconds(30),
        });

        let tracker = RealizedVolatilityTracker::default();
        let summary = build_trade_flow_summary(&buffer, &tracker, now, Duration::seconds(10));

        assert!(summary.is_none());
    }

    #[test]
    fn depth_sample_struct_can_hold_band_data() {
        let now = Utc::now();
        let sample = DepthSample {
            ts: now,
            bid_5_notional: 10.0,
            ask_5_notional: 12.0,
            bid_10_notional: 20.0,
            ask_10_notional: 25.0,
        };
        assert_eq!(sample.bid_10_notional, 20.0);
    }

    #[test]
    fn classifies_short_lived_large_wall_as_suspect_spoof() {
        let policy = test_policy();
        let wall = LiquidityWallSnapshot {
            price: 100_000.0,
            qty: 90.0,
            notional_usdt: 9_000_000.0,
            distance_bps: 2.0,
            side: LiquiditySide::Above,
        };
        let mut profile = profile_with_wall(wall.clone());
        profile.wall_persistence_secs = 5;

        let decision = classify_wall_quality(policy, &profile, &wall, 0.0);

        assert_eq!(decision.quality, WallQuality::SuspectSpoof);
        assert_eq!(decision.spoof_risk, SpoofRisk::High);
        assert_eq!(decision.absorption_signal, AbsorptionSignal::None);
    }

    #[test]
    fn classifies_trade_confirmed_refill_as_absorbing_wall() {
        let policy = test_policy();
        let wall = LiquidityWallSnapshot {
            price: 100_000.0,
            qty: 90.0,
            notional_usdt: 9_000_000.0,
            distance_bps: 2.0,
            side: LiquiditySide::Below,
        };
        let mut profile = profile_with_wall(wall.clone());
        profile.level_side = LiquiditySide::Below;
        profile.wall_persistence_secs = 35;
        profile.wall_refill_ratio = 0.8;
        profile.wall_max_notional_usdt = 10_000_000.0;

        let decision = classify_wall_quality(policy, &profile, &wall, 8.0);

        assert_eq!(decision.quality, WallQuality::Absorbing);
        assert_eq!(decision.spoof_risk, SpoofRisk::Low);
        assert_eq!(decision.absorption_signal, AbsorptionSignal::Strong);
    }

    #[test]
    fn computes_liquidation_flow_windows() {
        let now = Utc::now();
        let mut liquidations = RollingBuffer::new(16);
        liquidations.push(LiquidationSample {
            ts: now - Duration::seconds(20),
            symbol: "BTCUSDT".to_string(),
            side: "SELL".to_string(),
            quantity: 1.0,
            avg_price: 64_000.0,
            notional_usdt: 64_000.0,
            is_long_liquidation: true,
            exchange_event_time: Some(now - Duration::seconds(20)),
            transaction_time: Some(now - Duration::seconds(20)),
            local_received_at: now - Duration::seconds(20),
        });
        liquidations.push(LiquidationSample {
            ts: now - Duration::seconds(40),
            symbol: "BTCUSDT".to_string(),
            side: "BUY".to_string(),
            quantity: 0.5,
            avg_price: 64_000.0,
            notional_usdt: 32_000.0,
            is_long_liquidation: false,
            exchange_event_time: Some(now - Duration::seconds(40)),
            transaction_time: Some(now - Duration::seconds(40)),
            local_received_at: now - Duration::seconds(40),
        });
        liquidations.push(LiquidationSample {
            ts: now - Duration::seconds(90),
            symbol: "BTCUSDT".to_string(),
            side: "SELL".to_string(),
            quantity: 2.0,
            avg_price: 64_000.0,
            notional_usdt: 128_000.0,
            is_long_liquidation: true,
            exchange_event_time: Some(now - Duration::seconds(90)),
            transaction_time: Some(now - Duration::seconds(90)),
            local_received_at: now - Duration::seconds(90),
        });

        let flow = build_liquidation_flow_summary(&liquidations, now)
            .expect("recent liquidation flow should summarize");

        assert_eq!(flow.window_1m.long_liq_usdt, 64_000.0);
        assert_eq!(flow.window_1m.short_liq_usdt, 32_000.0);
        assert_eq!(flow.window_1m.net_long_minus_short_usdt, 32_000.0);
        assert_eq!(flow.window_5m.long_liq_usdt, 192_000.0);
        assert_eq!(flow.window_5m.short_liq_usdt, 32_000.0);
        assert_eq!(flow.window_10m.long_liq_usdt, 192_000.0);
        assert_eq!(flow.window_10m.short_liq_usdt, 32_000.0);
        assert_eq!(flow.window_10m.net_long_minus_short_usdt, 160_000.0);
        assert_eq!(flow.largest_liq_usdt_5m, 128_000.0);
        assert_eq!(flow.largest_liq_usdt_10m, 128_000.0);
        assert_eq!(flow.last_side.as_deref(), Some("SELL"));
        assert_eq!(flow.last_age_ms, Some(20_000));
    }

    fn profile_with_wall(wall: LiquidityWallSnapshot) -> StructureLiquidityProfile {
        StructureLiquidityProfile {
            level_price: wall.price,
            level_side: wall.side,
            level_sources: vec![LiquiditySource::RangeHigh],
            level_strength: 80,
            level_distance_bps: 2.0,
            bands: vec![NeighborhoodBandProfile {
                band_bps: 5.0,
                visible_bid_qty: 0.0,
                visible_ask_qty: wall.qty,
                visible_bid_notional_usdt: 0.0,
                visible_ask_notional_usdt: wall.notional_usdt,
                largest_bid_wall: if wall.side == LiquiditySide::Below {
                    Some(wall.clone())
                } else {
                    None
                },
                largest_ask_wall: if wall.side == LiquiditySide::Above {
                    Some(wall.clone())
                } else {
                    None
                },
            }],
            wall_persistence_secs: 0,
            wall_persistence_state: WallPersistenceState::Active,
            sweep_risk: SweepRisk::Medium,
            sweep_risk_reasons: Vec::new(),
            wall_disappear_count: 0,
            wall_reappear_count: 1,
            wall_current_notional_usdt: wall.notional_usdt,
            wall_min_notional_usdt: wall.notional_usdt,
            wall_max_notional_usdt: wall.notional_usdt,
            wall_refill_ratio: 0.0,
            wall_recently_disappeared_after_short_life: false,
        }
    }
}
