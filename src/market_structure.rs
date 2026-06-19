use serde::{Deserialize, Serialize};

use crate::{
    config::Config,
    liquidity::{
        domain::types::{
            DataConfidence, LiquidityMap, LiquiditySide, OrderBookStatus, WallEventSummary,
            WallQuality,
        },
        service::contracts::LiquidityApiSnapshotV1,
    },
    types::{DataHealth, FeatureSnapshot, LiveWindowState, MarketDirection},
};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum MarketStructurePhase {
    NoTradeMiddle,
    ObserveTrigger,
    SweepInProgress,
    ConfirmationPending,
    EntryWindowOpen,
    EntryExpired,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum SetupType {
    None,
    BreakdownRetestShort,
    BreakoutRetestLong,
    UpperSweepFailureShort,
    LowerSweepFailureLong,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum SafetyBufferGrade {
    A,
    B,
    C,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct PriceZone {
    pub low: f64,
    pub high: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MarketStructureContext {
    pub setup_type: SetupType,
    pub phase: MarketStructurePhase,
    pub trigger_level: Option<f64>,
    pub confirmation_level: Option<f64>,
    pub entry_zone: Option<PriceZone>,
    pub invalidation_level: Option<f64>,
    pub first_target: Option<f64>,
    pub safety_buffer_grade: SafetyBufferGrade,
    pub liquidity_reason: String,
    pub execution_allowed: bool,
}

pub fn evaluate_market_structure(
    config: &Config,
    features: &FeatureSnapshot,
    liquidity: &LiquidityApiSnapshotV1,
    live_window: &LiveWindowState,
    health: DataHealth,
    strategy_direction: MarketDirection,
) -> MarketStructureContext {
    let map = &liquidity.snapshot.liquidity_map;
    let current_price = if map.current_price > 0.0 {
        map.current_price
    } else {
        live_window.current_price
    };
    let data_ok = liquidity.snapshot.is_execution_grade
        && liquidity.snapshot.data_confidence != DataConfidence::Low
        && liquidity.snapshot.orderbook_status == OrderBookStatus::Ready
        && health == DataHealth::Ready;

    if live_window.minute_in_window >= config.event_window.no_trade_after_minute {
        return no_trade("距离结算过近，禁止新开");
    }

    if let Some(reason) = suspect_spoof_reason(map, current_price) {
        return MarketStructureContext {
            setup_type: SetupType::None,
            phase: MarketStructurePhase::ConfirmationPending,
            trigger_level: nearest_trigger_level(map, current_price),
            confirmation_level: None,
            entry_zone: None,
            invalidation_level: None,
            first_target: None,
            safety_buffer_grade: SafetyBufferGrade::C,
            liquidity_reason: reason,
            execution_allowed: false,
        };
    }

    if !data_ok {
        let Some(mut context) = candidate_observation_context(
            map,
            current_price,
            strategy_direction,
            "候选位置：盘口未达执行级或延迟超标，仅生成计划，禁止开仓",
        ) else {
            return MarketStructureContext {
                setup_type: SetupType::None,
                phase: MarketStructurePhase::ObserveTrigger,
                trigger_level: directional_trigger_level(map, current_price, strategy_direction),
                confirmation_level: None,
                entry_zone: None,
                invalidation_level: None,
                first_target: None,
                safety_buffer_grade: SafetyBufferGrade::C,
                liquidity_reason: "盘口低可信或延迟超标，只允许观察".to_string(),
                execution_allowed: false,
            };
        };
        context.phase = phase_for_trigger_distance(current_price, context.trigger_level);
        return context;
    }

    if is_middle_noise(features, map, current_price) {
        let Some(mut context) = candidate_observation_context(
            map,
            current_price,
            strategy_direction,
            "区间中位且结构倾斜不足，仅生成候选位置，不开放执行",
        ) else {
            return no_trade("区间中位且结构倾斜不足，横盘不做");
        };
        context.phase = phase_for_trigger_distance(current_price, context.trigger_level);
        return context;
    }

    match strategy_direction {
        MarketDirection::Long => {
            if let Some(context) = lower_sweep_context(config, map, current_price) {
                return context;
            }
        }
        MarketDirection::Short => {
            if let Some(context) = upper_sweep_context(config, map, current_price) {
                return context;
            }
        }
        MarketDirection::Range => {
            if let Some(context) = lower_sweep_context(config, map, current_price) {
                return context;
            }
            if let Some(context) = upper_sweep_context(config, map, current_price) {
                return context;
            }
        }
    }

    observe_context(map, current_price, strategy_direction)
}

fn lower_sweep_context(
    config: &Config,
    map: &LiquidityMap,
    current_price: f64,
) -> Option<MarketStructureContext> {
    let trigger = map.range_low?;
    let wall = confirmed_wall_near(map, LiquiditySide::Below, trigger)?;
    let target = map.range_high.or(map.window_high)?;
    let invalidation = trigger - (current_price * 0.0008).max(20.0);
    Some(build_directional_context(
        config,
        SetupType::LowerSweepFailureLong,
        trigger,
        trigger + (current_price * 0.0005).max(10.0),
        PriceZone {
            low: trigger,
            high: trigger + (current_price * 0.0015).max(30.0),
        },
        invalidation,
        target,
        current_price,
        wall,
        "下沿承接确认，公共盘口显示吸收/补单代理",
    ))
}

fn upper_sweep_context(
    config: &Config,
    map: &LiquidityMap,
    current_price: f64,
) -> Option<MarketStructureContext> {
    let trigger = map.range_high?;
    let wall = confirmed_wall_near(map, LiquiditySide::Above, trigger)?;
    let target = map.range_low.or(map.window_low)?;
    let invalidation = trigger + (current_price * 0.0008).max(20.0);
    Some(build_directional_context(
        config,
        SetupType::UpperSweepFailureShort,
        trigger,
        trigger - (current_price * 0.0005).max(10.0),
        PriceZone {
            low: trigger - (current_price * 0.0015).max(30.0),
            high: trigger,
        },
        invalidation,
        target,
        current_price,
        wall,
        "上沿压制确认，公共盘口显示吸收/压制代理",
    ))
}

fn build_directional_context(
    _config: &Config,
    setup_type: SetupType,
    trigger: f64,
    confirmation: f64,
    entry_zone: PriceZone,
    invalidation: f64,
    first_target: f64,
    current_price: f64,
    wall: &WallEventSummary,
    base_reason: &str,
) -> MarketStructureContext {
    let trigger_distance = distance_bps(current_price, trigger);
    let invalidation_distance = (current_price - invalidation).abs();
    let target_distance = (first_target - current_price).abs();
    let entry_progress = entry_zone_progress(setup_type, entry_zone, current_price);
    let near_target = target_distance <= invalidation_distance * 0.25;
    let late_chase = entry_progress.is_some_and(|progress| progress >= 0.70);
    let missed_entry = entry_progress.is_some_and(|progress| progress >= 0.90) || near_target;
    let safety_buffer_grade =
        if missed_entry || late_chase || target_distance <= invalidation_distance {
            SafetyBufferGrade::C
        } else if trigger_distance <= 8.0 && target_distance >= invalidation_distance * 1.5 {
            SafetyBufferGrade::A
        } else {
            SafetyBufferGrade::B
        };

    let phase = if safety_buffer_grade == SafetyBufferGrade::C || trigger_distance > 40.0 {
        MarketStructurePhase::EntryExpired
    } else if trigger_distance > 15.0 {
        MarketStructurePhase::ConfirmationPending
    } else {
        MarketStructurePhase::EntryWindowOpen
    };
    let execution_allowed = matches!(
        (phase, safety_buffer_grade),
        (
            MarketStructurePhase::EntryWindowOpen,
            SafetyBufferGrade::A | SafetyBufferGrade::B
        )
    );

    MarketStructureContext {
        setup_type,
        phase,
        trigger_level: Some(trigger),
        confirmation_level: Some(confirmation),
        entry_zone: Some(entry_zone),
        invalidation_level: Some(invalidation),
        first_target: Some(first_target),
        safety_buffer_grade,
        liquidity_reason: format!(
            "{base_reason}; wall_quality={:?}; persistence={}s; target_vs_invalidation={:.2}x",
            wall.quality,
            wall.persistence_secs,
            if invalidation_distance <= f64::EPSILON {
                0.0
            } else {
                target_distance / invalidation_distance
            }
        ) + &late_entry_reason(missed_entry, late_chase),
        execution_allowed,
    }
}

fn entry_zone_progress(
    setup_type: SetupType,
    entry_zone: PriceZone,
    current_price: f64,
) -> Option<f64> {
    let width = entry_zone.high - entry_zone.low;
    if width <= f64::EPSILON {
        return None;
    }
    match setup_type {
        SetupType::UpperSweepFailureShort | SetupType::BreakdownRetestShort => {
            Some(((entry_zone.high - current_price) / width).clamp(0.0, 1.0))
        }
        SetupType::LowerSweepFailureLong | SetupType::BreakoutRetestLong => {
            Some(((current_price - entry_zone.low) / width).clamp(0.0, 1.0))
        }
        SetupType::None => None,
    }
}

fn late_entry_reason(missed_entry: bool, late_chase: bool) -> String {
    if missed_entry {
        "；已接近第一目标，错过入场，不追".to_string()
    } else if late_chase {
        "；开仓区下沿/末端追价，等待反抽重进".to_string()
    } else {
        String::new()
    }
}

fn observe_context(
    map: &LiquidityMap,
    current_price: f64,
    strategy_direction: MarketDirection,
) -> MarketStructureContext {
    let candidate = candidate_observation_context(
        map,
        current_price,
        strategy_direction,
        "候选位置：关键位未完成成交/盘口确认，只生成计划，不开放执行",
    );
    let trigger_level = candidate
        .as_ref()
        .and_then(|context| context.trigger_level)
        .or_else(|| directional_trigger_level(map, current_price, strategy_direction));
    let phase = phase_for_trigger_distance(current_price, trigger_level);

    if let Some(mut context) = candidate {
        context.phase = phase;
        return context;
    }

    no_trade("关键位未形成，无法生成候选位置")
}

fn phase_for_trigger_distance(
    current_price: f64,
    trigger_level: Option<f64>,
) -> MarketStructurePhase {
    if trigger_level
        .map(|level| distance_bps(current_price, level) <= 15.0)
        .unwrap_or(false)
    {
        MarketStructurePhase::ObserveTrigger
    } else {
        MarketStructurePhase::NoTradeMiddle
    }
}

fn candidate_observation_context(
    map: &LiquidityMap,
    current_price: f64,
    strategy_direction: MarketDirection,
    reason: &str,
) -> Option<MarketStructureContext> {
    let trigger = directional_trigger_level(map, current_price, strategy_direction)?;
    let confirm_gap = (current_price * 0.0005).max(10.0);
    let stop_gap = (current_price * 0.0008).max(20.0);
    let entry_gap = (current_price * 0.0015).max(30.0);

    let (setup_type, confirmation, entry_zone, invalidation, first_target) =
        if matches!(strategy_direction, MarketDirection::Short) {
            (
                if trigger >= current_price {
                    SetupType::UpperSweepFailureShort
                } else {
                    SetupType::BreakdownRetestShort
                },
                trigger - confirm_gap,
                PriceZone {
                    low: trigger - entry_gap,
                    high: trigger,
                },
                trigger + stop_gap,
                short_target(map, current_price, trigger, entry_gap),
            )
        } else if matches!(strategy_direction, MarketDirection::Long) {
            (
                if trigger <= current_price {
                    SetupType::LowerSweepFailureLong
                } else {
                    SetupType::BreakoutRetestLong
                },
                trigger + confirm_gap,
                PriceZone {
                    low: trigger,
                    high: trigger + entry_gap,
                },
                trigger - stop_gap,
                long_target(map, current_price, trigger, entry_gap),
            )
        } else if trigger >= current_price {
            (
                SetupType::UpperSweepFailureShort,
                trigger - confirm_gap,
                PriceZone {
                    low: trigger - entry_gap,
                    high: trigger,
                },
                trigger + stop_gap,
                short_target(map, current_price, trigger, entry_gap),
            )
        } else {
            (
                SetupType::LowerSweepFailureLong,
                trigger + confirm_gap,
                PriceZone {
                    low: trigger,
                    high: trigger + entry_gap,
                },
                trigger - stop_gap,
                long_target(map, current_price, trigger, entry_gap),
            )
        };

    Some(MarketStructureContext {
        setup_type,
        phase: MarketStructurePhase::ObserveTrigger,
        trigger_level: Some(trigger),
        confirmation_level: Some(confirmation),
        entry_zone: Some(entry_zone),
        invalidation_level: Some(invalidation),
        first_target: Some(first_target),
        safety_buffer_grade: SafetyBufferGrade::C,
        liquidity_reason: reason.to_string(),
        execution_allowed: false,
    })
}

fn no_trade(reason: &str) -> MarketStructureContext {
    MarketStructureContext {
        setup_type: SetupType::None,
        phase: MarketStructurePhase::NoTradeMiddle,
        trigger_level: None,
        confirmation_level: None,
        entry_zone: None,
        invalidation_level: None,
        first_target: None,
        safety_buffer_grade: SafetyBufferGrade::C,
        liquidity_reason: reason.to_string(),
        execution_allowed: false,
    }
}

fn is_middle_noise(features: &FeatureSnapshot, map: &LiquidityMap, current_price: f64) -> bool {
    let Some(range_high) = map.range_high else {
        return false;
    };
    let Some(range_low) = map.range_low else {
        return false;
    };
    let distance_to_high = distance_bps(current_price, range_high);
    let distance_to_low = distance_bps(current_price, range_low);
    let middle = distance_to_high > 20.0 && distance_to_low > 20.0;
    let noisy = features.window_cross_count >= 3
        || features.fakeout_rate >= 0.5
        || features.wick_noise >= 0.75;
    middle && noisy
}

fn confirmed_wall_near(
    map: &LiquidityMap,
    side: LiquiditySide,
    level: f64,
) -> Option<&WallEventSummary> {
    map.monitor
        .as_ref()?
        .wall_events
        .iter()
        .filter(|event| event.side == side && distance_bps(event.price, level) <= 5.0)
        .filter(|event| {
            matches!(
                event.quality,
                WallQuality::Confirmed | WallQuality::Absorbing | WallQuality::PossibleIceberg
            )
        })
        .max_by(|a, b| a.notional_usdt.total_cmp(&b.notional_usdt))
}

fn suspect_spoof_reason(map: &LiquidityMap, current_price: f64) -> Option<String> {
    let event = map.monitor.as_ref()?.wall_events.iter().find(|event| {
        event.quality == WallQuality::SuspectSpoof
            && distance_bps(event.price, current_price) <= 30.0
    })?;
    Some(format!(
        "附近墙质量=SuspectSpoof，不能作为执行确认; wall={:.2}; notional={:.1}M",
        event.price,
        event.notional_usdt / 1_000_000.0
    ))
}

fn nearest_trigger_level(map: &LiquidityMap, current_price: f64) -> Option<f64> {
    [
        map.range_high,
        map.range_low,
        map.window_high,
        map.window_low,
    ]
    .into_iter()
    .flatten()
    .min_by(|a, b| distance_bps(*a, current_price).total_cmp(&distance_bps(*b, current_price)))
}

fn directional_trigger_level(
    map: &LiquidityMap,
    current_price: f64,
    strategy_direction: MarketDirection,
) -> Option<f64> {
    let levels = [
        map.range_high,
        map.range_low,
        map.window_high,
        map.window_low,
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>();

    match strategy_direction {
        MarketDirection::Long => levels
            .iter()
            .copied()
            .filter(|level| *level <= current_price)
            .min_by(|a, b| {
                distance_bps(*a, current_price).total_cmp(&distance_bps(*b, current_price))
            })
            .or_else(|| nearest_trigger_level(map, current_price)),
        MarketDirection::Short => levels
            .iter()
            .copied()
            .filter(|level| *level >= current_price)
            .min_by(|a, b| {
                distance_bps(*a, current_price).total_cmp(&distance_bps(*b, current_price))
            })
            .or_else(|| nearest_trigger_level(map, current_price)),
        MarketDirection::Range => nearest_trigger_level(map, current_price),
    }
}

fn short_target(map: &LiquidityMap, current_price: f64, trigger: f64, entry_gap: f64) -> f64 {
    [map.range_low, map.window_low]
        .into_iter()
        .flatten()
        .filter(|target| *target < current_price && *target < trigger)
        .max_by(|a, b| a.total_cmp(b))
        .unwrap_or(trigger - entry_gap)
}

fn long_target(map: &LiquidityMap, current_price: f64, trigger: f64, entry_gap: f64) -> f64 {
    [map.range_high, map.window_high]
        .into_iter()
        .flatten()
        .filter(|target| *target > current_price && *target > trigger)
        .min_by(|a, b| a.total_cmp(b))
        .unwrap_or(trigger + entry_gap)
}

fn distance_bps(a: f64, b: f64) -> f64 {
    let base = b.abs().max(1.0);
    ((a - b).abs() / base) * 10_000.0
}
