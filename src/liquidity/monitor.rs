use chrono::{DateTime, Duration, Utc};

use crate::{
    buffer::rolling::RollingBuffer,
    config::Config,
    liquidity::{
        domain::types::{
            AbsorptionSignal, CvdTrend, DataConfidence, DepthBandTrend, DepthPressure,
            LiquidityMap, LiquiditySide, MonitorSnapshot, OrderBookStatus, PriceVolumeRelation,
            SpoofRisk, TradeFlowSummary, TradeWindowFlow, WallEventSummary, WallQuality,
        },
        orderbook::OrderBook,
    },
};

#[derive(Debug, Clone, PartialEq)]
pub struct AggTradeSample {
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

pub fn build_monitor_snapshot(
    config: &Config,
    map: &LiquidityMap,
    orderbook: Option<&OrderBook>,
    trade_buffer: &RollingBuffer<AggTradeSample>,
    depth_history: &RollingBuffer<DepthSample>,
    now: DateTime<Utc>,
) -> MonitorSnapshot {
    let orderbook_age_ms =
        orderbook.map(|book| (now - book.updated_at()).num_milliseconds().max(0));
    let trade_flow = build_trade_flow_summary(
        trade_buffer,
        now,
        Duration::milliseconds(config.liquidity.agg_trade_ws_idle_timeout_ms as i64),
    );
    let depth_bands = build_depth_band_trends(depth_history, now);
    let depth_pressure = classify_depth_pressure(&depth_bands);
    let wall_events = build_wall_events(config, map, trade_buffer, now);
    let data_confidence = classify_data_confidence(map.orderbook_status, orderbook_age_ms);

    MonitorSnapshot {
        data_confidence,
        orderbook_age_ms,
        trade_flow,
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

fn side_notional_within_bps(
    levels: Vec<crate::liquidity::orderbook::OrderBookLevel>,
    current_price: f64,
    max_bps: f64,
) -> f64 {
    levels
        .into_iter()
        .filter(|level| distance_bps(level.price, current_price) <= max_bps)
        .map(|level| level.price * level.quantity)
        .sum()
}

fn build_trade_flow_summary(
    trades: &RollingBuffer<AggTradeSample>,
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

    let last_10s = summarize_trade_window(trades, now, 10);
    let last_60s = summarize_trade_window(trades, now, 60);

    Some(TradeFlowSummary {
        price_change_10s_bps: price_change_bps(trades, now, 10),
        price_change_60s_bps: price_change_bps(trades, now, 60),
        cvd_delta_10s: last_10s.net_qty,
        cvd_delta_60s: last_60s.net_qty,
        cvd_trend: classify_cvd_trend(last_10s.net_qty, last_60s.net_qty),
        price_volume_relation: classify_price_volume_relation(
            price_change_bps(trades, now, 10),
            last_10s.net_qty,
        ),
        window_10s: last_10s,
        window_60s: last_60s,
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
    config: &Config,
    map: &LiquidityMap,
    trades: &RollingBuffer<AggTradeSample>,
    now: DateTime<Utc>,
) -> Vec<WallEventSummary> {
    let mut events = Vec::new();
    for profile in &map.structure_profiles {
        if let Some(wall) = profile_primary_wall(profile) {
            let trade_qty = wall_trade_confirmation_qty(config, trades, wall, now);
            let quality = classify_wall_quality(config, profile, wall, trade_qty);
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
    config: &Config,
    profile: &crate::liquidity::domain::types::StructureLiquidityProfile,
    wall: &crate::liquidity::domain::types::LiquidityWallSnapshot,
    trade_qty: f64,
) -> WallQualityDecision {
    let short_lived = profile.wall_persistence_secs < config.liquidity.spoof_short_lived_secs;
    let no_trade_confirmation = trade_qty < config.liquidity.wall_quality_min_trade_qty_btc;
    let repeat_churn = profile.wall_disappear_count >= 2 || profile.wall_reappear_count >= 3;
    let refill_confirmed =
        profile.wall_refill_ratio >= config.liquidity.wall_refill_ratio_threshold;

    let mut spoof_score = 0_u32;
    if short_lived && wall.notional_usdt >= config.liquidity.min_wall_notional_usdt {
        spoof_score += 45;
    }
    if profile.wall_recently_disappeared_after_short_life {
        spoof_score += 25;
    }
    spoof_score += (profile.wall_disappear_count.min(3) * 10) as u32;
    if repeat_churn {
        spoof_score += 15;
    }
    if no_trade_confirmation && wall.notional_usdt >= config.liquidity.min_wall_notional_usdt {
        spoof_score += 15;
    }
    spoof_score = spoof_score.min(100);

    let mut absorption_score = 0_u32;
    if trade_qty >= config.liquidity.wall_quality_min_trade_qty_btc {
        absorption_score += 45;
    }
    if refill_confirmed {
        absorption_score += 30;
    }
    if profile.wall_persistence_secs >= config.liquidity.confirmed_wall_secs {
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
    } else if profile.wall_persistence_secs >= config.liquidity.confirmed_wall_secs
        && spoof_score < 40
    {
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
    if trade_qty >= config.liquidity.wall_quality_min_trade_qty_btc {
        reasons.push("主动成交打入墙附近".to_string());
    }
    if refill_confirmed {
        reasons.push("墙体补回明显".to_string());
    }
    if profile.wall_persistence_secs >= config.liquidity.confirmed_wall_secs {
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
    config: &Config,
    trades: &RollingBuffer<AggTradeSample>,
    wall: &crate::liquidity::domain::types::LiquidityWallSnapshot,
    now: DateTime<Utc>,
) -> f64 {
    let cutoff = now - Duration::seconds(config.liquidity.absorption_trade_window_secs);
    trades
        .iter()
        .rev()
        .take_while(|trade| trade.ts >= cutoff)
        .filter(|trade| {
            distance_bps(trade.price, wall.price) <= config.liquidity.wall_near_touch_bps
        })
        .filter(|trade| match wall.side {
            LiquiditySide::Above => trade.aggressive_buy,
            LiquiditySide::Below => !trade.aggressive_buy,
        })
        .map(|trade| trade.quantity)
        .sum()
}

fn profile_primary_wall(
    profile: &crate::liquidity::domain::types::StructureLiquidityProfile,
) -> Option<&crate::liquidity::domain::types::LiquidityWallSnapshot> {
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
    use super::{AggTradeSample, DepthSample, build_trade_flow_summary, classify_wall_quality};
    use crate::buffer::rolling::RollingBuffer;
    use crate::config::Config;
    use crate::liquidity::domain::types::{
        AbsorptionSignal, LiquiditySide, LiquiditySource, LiquidityWallSnapshot,
        NeighborhoodBandProfile, SpoofRisk, StructureLiquidityProfile, SweepRisk,
        WallPersistenceState, WallQuality,
    };
    use chrono::{Duration, Utc};

    #[test]
    fn computes_trade_flow_from_aggressive_side() {
        let now = Utc::now();
        let mut buffer = RollingBuffer::new(16);
        buffer.push(AggTradeSample {
            ts: now - Duration::seconds(8),
            price: 100.0,
            quantity: 2.0,
            aggressive_buy: true,
            exchange_event_time: Some(now - Duration::seconds(8)),
            transaction_time: Some(now - Duration::seconds(8)),
            local_received_at: now - Duration::seconds(8),
        });
        buffer.push(AggTradeSample {
            ts: now - Duration::seconds(5),
            price: 100.1,
            quantity: 1.0,
            aggressive_buy: false,
            exchange_event_time: Some(now - Duration::seconds(5)),
            transaction_time: Some(now - Duration::seconds(5)),
            local_received_at: now - Duration::seconds(5),
        });
        buffer.push(AggTradeSample {
            ts: now - Duration::seconds(1),
            price: 100.2,
            quantity: 3.0,
            aggressive_buy: true,
            exchange_event_time: Some(now - Duration::seconds(1)),
            transaction_time: Some(now - Duration::seconds(1)),
            local_received_at: now - Duration::seconds(1),
        });

        let summary =
            build_trade_flow_summary(&buffer, now, Duration::seconds(10)).expect("summary");
        assert_eq!(summary.window_10s.aggressive_buy_qty, 5.0);
        assert_eq!(summary.window_10s.aggressive_sell_qty, 1.0);
        assert!(summary.price_change_10s_bps.expect("bps") > 0.0);
    }

    #[test]
    fn drops_trade_flow_when_latest_agg_trade_is_stale() {
        let now = Utc::now();
        let mut buffer = RollingBuffer::new(16);
        buffer.push(AggTradeSample {
            ts: now - Duration::seconds(30),
            price: 100.0,
            quantity: 2.0,
            aggressive_buy: true,
            exchange_event_time: Some(now - Duration::seconds(30)),
            transaction_time: Some(now - Duration::seconds(30)),
            local_received_at: now - Duration::seconds(30),
        });

        let summary = build_trade_flow_summary(&buffer, now, Duration::seconds(10));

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
        let config = Config::default();
        let wall = LiquidityWallSnapshot {
            price: 100_000.0,
            qty: 90.0,
            notional_usdt: 9_000_000.0,
            distance_bps: 2.0,
            side: LiquiditySide::Above,
        };
        let mut profile = profile_with_wall(wall.clone());
        profile.wall_persistence_secs = 5;

        let decision = classify_wall_quality(&config, &profile, &wall, 0.0);

        assert_eq!(decision.quality, WallQuality::SuspectSpoof);
        assert_eq!(decision.spoof_risk, SpoofRisk::High);
        assert_eq!(decision.absorption_signal, AbsorptionSignal::None);
    }

    #[test]
    fn classifies_trade_confirmed_refill_as_absorbing_wall() {
        let config = Config::default();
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

        let decision = classify_wall_quality(&config, &profile, &wall, 8.0);

        assert_eq!(decision.quality, WallQuality::Absorbing);
        assert_eq!(decision.spoof_risk, SpoofRisk::Low);
        assert_eq!(decision.absorption_signal, AbsorptionSignal::Strong);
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
