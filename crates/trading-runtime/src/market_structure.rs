use serde::{Deserialize, Serialize};

use crate::{
    config::Config,
    liquidity::{
        domain::types::{DataConfidence, LiquidityMap, LiquiditySide, OrderBookStatus},
        service::contracts::LiquidityApiSnapshotV1,
    },
    types::{DataHealth, FeatureSnapshot, LiveWindowState, MarketDirection},
};
use trading_core::liquidity_wall_v2::{LiquidityApiSnapshotV2, WallObservationV2};
pub use trading_core::market_facts::{PriceZone, SetupType};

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
pub enum SafetyBufferGrade {
    A,
    B,
    C,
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
    evaluate_market_structure_with_wall_v2(
        config,
        features,
        liquidity,
        None,
        live_window,
        health,
        strategy_direction,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn evaluate_market_structure_with_wall_v2(
    config: &Config,
    features: &FeatureSnapshot,
    liquidity: &LiquidityApiSnapshotV1,
    wall_v2: Option<&LiquidityApiSnapshotV2>,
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

    if let Some(reason) = suspect_spoof_reason(wall_v2, current_price) {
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
            if let Some(context) = lower_sweep_context(config, map, wall_v2, current_price) {
                return context;
            }
        }
        MarketDirection::Short => {
            if let Some(context) = upper_sweep_context(config, map, wall_v2, current_price) {
                return context;
            }
        }
        MarketDirection::Range => {
            if let Some(context) = lower_sweep_context(config, map, wall_v2, current_price) {
                return context;
            }
            if let Some(context) = upper_sweep_context(config, map, wall_v2, current_price) {
                return context;
            }
        }
    }

    observe_context(map, current_price, strategy_direction)
}

fn lower_sweep_context(
    config: &Config,
    map: &LiquidityMap,
    wall_v2: Option<&LiquidityApiSnapshotV2>,
    current_price: f64,
) -> Option<MarketStructureContext> {
    let trigger = map.range_low?;
    let wall = confirmed_wall_near(wall_v2, LiquiditySide::Below, trigger)?;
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
    wall_v2: Option<&LiquidityApiSnapshotV2>,
    current_price: f64,
) -> Option<MarketStructureContext> {
    let trigger = map.range_high?;
    let wall = confirmed_wall_near(wall_v2, LiquiditySide::Above, trigger)?;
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
    wall: &WallObservationV2,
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
            "{base_reason}; wall_v2={:?}; evidence={:?}; target_vs_invalidation={:.2}x",
            wall.interpretation,
            wall.evidence,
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
    wall_v2: Option<&LiquidityApiSnapshotV2>,
    side: LiquiditySide,
    level: f64,
) -> Option<&WallObservationV2> {
    let snapshot = wall_v2.filter(|snapshot| snapshot.ready_for_wall_consumers())?;
    snapshot
        .walls
        .iter()
        .filter(|wall| wall.side == side && distance_bps(wall.inner_price, level) <= 5.0)
        .filter(|wall| wall.confirms_liquidity_for_downstream())
        .max_by(|left, right| {
            left.current_notional_usdt
                .total_cmp(&right.current_notional_usdt)
        })
}

fn suspect_spoof_reason(
    wall_v2: Option<&LiquidityApiSnapshotV2>,
    current_price: f64,
) -> Option<String> {
    let snapshot = wall_v2.filter(|snapshot| snapshot.ready_for_wall_consumers())?;
    let wall = snapshot.walls.iter().find(|wall| {
        wall.vetoes_liquidity_for_downstream()
            && distance_bps(wall.inner_price, current_price) <= 30.0
    })?;
    Some(format!(
        "附近墙V2严格证据=SuspectedSpoof，不能作为执行确认; wall={:.2}; notional={:.1}M",
        wall.inner_price,
        wall.current_notional_usdt / 1_000_000.0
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

#[cfg(test)]
mod tests {
    use chrono::{TimeZone, Utc};
    use trading_core::liquidity_wall_v2::{
        LiquidityApiSnapshotV2, WallEvidenceReasonV2, WallInterpretationV2, WallLifecycleStateV2,
        WallObservationV2,
    };

    use super::{confirmed_wall_near, suspect_spoof_reason};
    use crate::types::LiquiditySide;

    fn wall(interpretation: WallInterpretationV2) -> WallObservationV2 {
        WallObservationV2 {
            book_presence: None,
            wall_id: "bid:100:1".into(),
            observed_at: Utc.timestamp_millis_opt(1_000).unwrap(),
            side: LiquiditySide::Below,
            inner_price: 100.0,
            outer_price: 100.0,
            current_quantity: 10.0,
            min_quantity: 8.0,
            max_quantity: 10.0,
            peak_quantity: 10.0,
            current_notional_usdt: 1_000_000.0,
            min_notional_usdt: 800_000.0,
            max_notional_usdt: 1_000_000.0,
            peak_notional_usdt: 1_000_000.0,
            side_notional_share: 0.1,
            segment_notional_share: 0.4,
            local_median_multiple: 5.0,
            side_notional_rank: 1,
            side_notional_percentile: 0.99,
            notional_before_wall: 100_000.0,
            notional_after_wall: 500_000.0,
            opposite_cumulative_notional_ratio: Some(2.0),
            initial_distance_bps: 8.0,
            current_distance_bps: 2.0,
            minimum_distance_bps: 2.0,
            added_quantity: 0.0,
            estimated_cancelled_quantity: 0.0,
            matched_trade_quantity: 2.0,
            refilled_quantity: 1.2,
            appeared_count: 1,
            disappeared_count: 0,
            reappeared_count: 0,
            moved_count: 0,
            consecutive_updates: 4,
            first_depth_update_id: 1,
            last_depth_update_id: 4,
            first_aggregate_trade_id: Some(10),
            last_aggregate_trade_id: Some(11),
            state: WallLifecycleStateV2::Standing,
            interpretation,
            evidence: vec![WallEvidenceReasonV2::AttributionComplete],
            attribution_pending: false,
            sources_fresh: true,
            depth_sequence_continuous: true,
            config_hash: "test".into(),
        }
    }

    fn snapshot(wall: WallObservationV2) -> LiquidityApiSnapshotV2 {
        LiquidityApiSnapshotV2 {
            trade_input: None,
            aggregate_depth: None,
            adaptive_depth: None,
            near_book: None,
            schema_version: "liquidity_api_snapshot.v2".into(),
            generated_at: Utc.timestamp_millis_opt(1_000).unwrap(),
            symbol: "BTCUSDT".into(),
            run_id: "test".into(),
            config_hash: "test".into(),
            warmed_up: true,
            trustworthy_bid_coverage_bps: 50.0,
            trustworthy_ask_coverage_bps: 50.0,
            topology_observed_at: Some(Utc.timestamp_millis_opt(1_000).unwrap()),
            depth_sequence_continuous: true,
            depth_age_ms: Some(10),
            book_ticker_age_ms: Some(10),
            agg_trade_age_ms: Some(10),
            pending_attributions: 0,
            persistence_paused_low_disk: false,
            persistence_worker_running: true,
            persistence_topology_rows_rejected: 0,
            persistence_available_bytes: None,
            persistence_last_error: None,
            persistence_topology_logical_bytes: 0,
            persistence_topology_compressed_bytes: 0,
            persistence_topology_compression_ratio: None,
            persistence_topology_projected_bytes_per_day: None,
            bid_segments: vec![],
            ask_segments: vec![],
            vacuum_regions: vec![],
            walls: vec![wall],
        }
    }

    #[test]
    fn market_structure_only_accepts_confirmed_v2_wall_near_trigger() {
        let confirmed = snapshot(wall(WallInterpretationV2::ConfirmedLiquidity));
        assert!(confirmed_wall_near(Some(&confirmed), LiquiditySide::Below, 100.02).is_some());

        let unresolved = snapshot(wall(WallInterpretationV2::Unresolved));
        assert!(confirmed_wall_near(Some(&unresolved), LiquiditySide::Below, 100.02).is_none());
        assert!(confirmed_wall_near(None, LiquiditySide::Below, 100.02).is_none());
    }

    #[test]
    fn market_structure_only_vetoes_complete_v2_spoof_evidence() {
        let spoof = snapshot(wall(WallInterpretationV2::SuspectedSpoof));
        assert!(suspect_spoof_reason(Some(&spoof), 100.02).is_some());

        let mut pending = spoof.clone();
        pending.walls[0].attribution_pending = true;
        assert!(suspect_spoof_reason(Some(&pending), 100.02).is_none());

        let mut stale = spoof;
        stale.walls[0].sources_fresh = false;
        assert!(suspect_spoof_reason(Some(&stale), 100.02).is_none());
    }
}
