use crate::liquidity::domain::types::{
    MonitorSnapshot, MultiWindowFlowState, TickVolumeProfileSnapshot, TradeFlowSummary,
    VolumeProfilePosition,
};
use crate::{
    liquidity::service::contracts::LiquiditySnapshotPayloadV1,
    types::{
        CvdTrend, DataConfidence, DepthPressure, LiquidityApiSnapshotV1, LiquiditySide,
        MarketDirection,
    },
};

use super::types::{AlphaLiquidityConfirmation, AlphaRuleId, AlphaSignal};
use trading_core::liquidity_wall_v2::{LiquidityApiSnapshotV2, WallInterpretationV2};

const ABSORPTION_MIN_DIRECTIONAL_IMBALANCE: f64 = 0.25;
const ABSORPTION_WEAK_PRICE_IMPACT_BPS: f64 = 1.5;

pub fn confirm_alpha_liquidity(
    signal: &AlphaSignal,
    snapshot: &LiquidityApiSnapshotV1,
) -> AlphaLiquidityConfirmation {
    confirm_alpha_liquidity_with_wall_v2(signal, snapshot, None)
}

pub fn confirm_alpha_liquidity_with_wall_v2(
    signal: &AlphaSignal,
    snapshot: &LiquidityApiSnapshotV1,
    wall_v2: Option<&LiquidityApiSnapshotV2>,
) -> AlphaLiquidityConfirmation {
    let payload = &snapshot.snapshot;
    let monitor = payload
        .monitor
        .as_ref()
        .or(payload.liquidity_map.monitor.as_ref());
    let trade_flow = monitor.and_then(|monitor| monitor.trade_flow.as_ref());
    let cvd_trend = trade_flow.map(|flow| flow.cvd_trend);
    let depth_pressure = monitor.map(|monitor| monitor.depth_pressure);
    let supportive_side = match signal.direction {
        MarketDirection::Long => LiquiditySide::Below,
        MarketDirection::Short => LiquiditySide::Above,
        MarketDirection::Range => LiquiditySide::Below,
    };
    let supportive_wall_interpretation_v2 = wall_v2
        .filter(|snapshot| snapshot.ready_for_wall_consumers())
        .and_then(|snapshot| {
            snapshot
                .walls
                .iter()
                .filter(|wall| wall.side == supportive_side)
                .filter(|wall| {
                    wall.confirms_liquidity_for_downstream()
                        || wall.vetoes_liquidity_for_downstream()
                })
                .max_by(|left, right| {
                    left.current_notional_usdt
                        .total_cmp(&right.current_notional_usdt)
                })
                .map(|wall| wall.interpretation)
        });
    let mut blockers = Vec::new();
    let mut notes = Vec::new();
    let mut score: i32 = 50;
    let mut has_counter_cvd = false;
    let mut has_counter_depth = false;

    if payload.data_confidence != DataConfidence::High {
        blockers.push(format!(
            "liquidity confidence is {:?}, expected High",
            payload.data_confidence
        ));
    } else {
        score += 15;
    }
    if !payload.is_execution_grade || !payload.latency.is_execution_grade {
        blockers.push("liquidity snapshot is not execution grade".to_string());
    } else {
        score += 15;
    }
    if matches!(cvd_trend, None | Some(CvdTrend::Unavailable)) {
        blockers.push("CVD trade flow unavailable or stale".to_string());
    }
    if matches!(depth_pressure, None | Some(DepthPressure::Unavailable)) {
        blockers.push("depth pressure unavailable".to_string());
    }
    if signal.rule_id == AlphaRuleId::MsrRevLong {
        confirm_msr_reversal_context(
            payload,
            monitor,
            trade_flow,
            cvd_trend,
            depth_pressure,
            &mut score,
            &mut blockers,
            &mut notes,
        );
    } else {
        match signal.direction {
            MarketDirection::Long => {
                if cvd_trend == Some(CvdTrend::Down) {
                    has_counter_cvd = true;
                    blockers.push("CVD is counter to long alpha".to_string());
                    score -= 18;
                } else if cvd_trend == Some(CvdTrend::Up) {
                    score += 10;
                }
                if depth_pressure == Some(DepthPressure::SellStrengthening) {
                    has_counter_depth = true;
                    blockers.push("depth pressure is sell strengthening".to_string());
                    score -= 15;
                } else if depth_pressure == Some(DepthPressure::BuyStrengthening) {
                    score += 10;
                }
            }
            MarketDirection::Short => {
                if cvd_trend == Some(CvdTrend::Up) {
                    has_counter_cvd = true;
                    blockers.push("CVD is counter to short alpha".to_string());
                    score -= 18;
                } else if cvd_trend == Some(CvdTrend::Down) {
                    score += 10;
                }
                if depth_pressure == Some(DepthPressure::BuyStrengthening) {
                    has_counter_depth = true;
                    blockers.push("depth pressure is buy strengthening".to_string());
                    score -= 15;
                } else if depth_pressure == Some(DepthPressure::SellStrengthening) {
                    score += 10;
                }
            }
            MarketDirection::Range => blockers.push("range alpha is not executable".to_string()),
        }
    }
    if let Some(blocker) =
        directional_flow_absorption_blocker(signal.direction, trade_flow, cvd_trend, depth_pressure)
    {
        score -= 18;
        blockers.push(blocker);
    }
    let regional_support = regional_liquidity_support_score(signal.direction, payload);
    if regional_support > 0 {
        score += regional_support;
        notes.push(format!(
            "regional liquidity supports alpha +{regional_support}"
        ));
    } else if regional_support < 0 {
        score += regional_support;
        notes.push(format!(
            "regional liquidity counters alpha {regional_support}"
        ));
    } else {
        notes.push("regional liquidity neutral".to_string());
    }
    let liquidation_score = liquidation_flow_support_score(
        signal.direction,
        monitor.and_then(|m| m.liquidation_flow.as_ref()),
    );
    if liquidation_score > 0 {
        score += liquidation_score;
        notes.push(format!(
            "long liquidation supports short alpha +{liquidation_score}"
        ));
    } else if liquidation_score < 0 {
        score += liquidation_score;
        blockers.push("short liquidation flow counters short alpha".to_string());
    }
    let volume_profile_confirmation =
        volume_profile_alpha_confirmation(signal.direction, effective_volume_profiles(monitor));
    score += volume_profile_confirmation.score;
    blockers.extend(volume_profile_confirmation.blockers);
    notes.extend(volume_profile_confirmation.notes);
    if signal.rule_id == AlphaRuleId::R2sStFar {
        let has_sell_pressure = depth_pressure == Some(DepthPressure::SellStrengthening);
        let secondary_short_flow_confirmations = r2s_st_far_secondary_short_flow_confirmations(
            effective_volume_profiles(monitor),
            liquidation_score,
        );
        if !has_sell_pressure {
            blockers.push("R2S-ST-FAR requires sell strengthening depth pressure".to_string());
        }
        if secondary_short_flow_confirmations == 0 {
            blockers.push(
                "R2S-ST-FAR needs liquidation or volume profile short confirmation".to_string(),
            );
        } else {
            notes.push(format!(
                "R2S-ST-FAR secondary short flow confirmations={secondary_short_flow_confirmations}"
            ));
        }
    }
    if supportive_wall_interpretation_v2 == Some(WallInterpretationV2::SuspectedSpoof) {
        score -= 20;
        if regional_support > 0 && !has_counter_cvd && !has_counter_depth {
            notes.push(
                "supportive wall is suspect spoof; downgraded but regional liquidity still valid"
                    .to_string(),
            );
        } else {
            blockers.push("supportive wall is suspect spoof".to_string());
        }
    } else if matches!(
        supportive_wall_interpretation_v2,
        Some(
            WallInterpretationV2::ConfirmedLiquidity
                | WallInterpretationV2::AbsorbingLiquidity
                | WallInterpretationV2::PossibleIceberg
        )
    ) {
        score += 8;
    }
    if supportive_wall_interpretation_v2.is_none() {
        notes.push(
            "V2 supportive wall unavailable or neutral; using regional liquidity".to_string(),
        );
    }
    let score = score.clamp(0, 100) as u32;

    AlphaLiquidityConfirmation {
        confirmed: blockers.is_empty() && score >= signal.min_liquidity_score,
        score,
        data_confidence: payload.data_confidence,
        execution_grade: payload.is_execution_grade && payload.latency.is_execution_grade,
        cvd_trend,
        depth_pressure,
        supportive_wall_interpretation_v2,
        supportive_wall_quality: None,
        blockers,
        notes,
    }
}

#[allow(clippy::too_many_arguments)]
fn confirm_msr_reversal_context(
    payload: &LiquiditySnapshotPayloadV1,
    monitor: Option<&MonitorSnapshot>,
    trade_flow: Option<&TradeFlowSummary>,
    cvd_trend: Option<CvdTrend>,
    depth_pressure: Option<DepthPressure>,
    score: &mut i32,
    blockers: &mut Vec<String>,
    notes: &mut Vec<String>,
) {
    if cvd_trend == Some(CvdTrend::Down) {
        *score += 10;
        notes.push("MSR reversal premise: sell CVD is down".to_string());
    } else {
        blockers.push("MSR-REV-LONG requires down CVD".to_string());
    }
    if depth_pressure == Some(DepthPressure::Mixed) {
        *score += 10;
        notes.push("MSR reversal premise: depth is mixed".to_string());
    } else {
        blockers.push("MSR-REV-LONG requires mixed depth pressure".to_string());
    }
    if trade_flow.map(|flow| flow.multi_window_flow_state)
        != Some(MultiWindowFlowState::EffectiveImpulse)
    {
        blockers.push("MSR-REV-LONG requires EffectiveImpulse flow".to_string());
    }
    if !trade_flow
        .and_then(|flow| flow.price_change_60s_bps)
        .is_some_and(|change| change.is_finite() && change.abs() >= 5.0)
    {
        blockers.push("MSR-REV-LONG requires 60s high volatility >= 5bps".to_string());
    }
    let vp_position = monitor
        .and_then(|monitor| {
            monitor
                .volume_profiles
                .iter()
                .find(|profile| profile.window_secs == 600)
                .or(monitor.tick_volume_profile.as_ref())
        })
        .map(|profile| profile.current_position);
    if vp_position != Some(VolumeProfilePosition::BelowValueArea) {
        blockers.push("MSR-REV-LONG requires price below 10m value area".to_string());
    }
    if !payload
        .latency
        .max_total_latency_ms
        .is_some_and(|latency| (0..=500).contains(&latency))
    {
        blockers.push("MSR-REV-LONG requires fast liquidity latency <= 500ms".to_string());
    }
}

fn r2s_st_far_secondary_short_flow_confirmations(
    profiles: Vec<&TickVolumeProfileSnapshot>,
    liquidation_score: i32,
) -> u32 {
    let mut confirmations = 0;
    if profiles
        .iter()
        .any(|profile| short_volume_profile_supports_continuation(profile))
    {
        confirmations += 1;
    }
    if liquidation_score > 0 {
        confirmations += 1;
    }
    confirmations
}

fn directional_flow_absorption_blocker(
    direction: MarketDirection,
    trade_flow: Option<&TradeFlowSummary>,
    cvd_trend: Option<CvdTrend>,
    depth_pressure: Option<DepthPressure>,
) -> Option<String> {
    let trade_flow = trade_flow?;
    let price_change_60s_bps = trade_flow.price_change_60s_bps?;
    let flow = &trade_flow.window_60s;
    let total_qty = flow.aggressive_buy_qty + flow.aggressive_sell_qty;
    if !total_qty.is_finite() || total_qty < 1.0 {
        return None;
    }

    let directional_imbalance = match direction {
        MarketDirection::Short => {
            if cvd_trend != Some(CvdTrend::Down)
                || depth_pressure != Some(DepthPressure::SellStrengthening)
            {
                return None;
            }
            (flow.aggressive_sell_qty - flow.aggressive_buy_qty) / total_qty
        }
        MarketDirection::Long => {
            if cvd_trend != Some(CvdTrend::Up)
                || depth_pressure != Some(DepthPressure::BuyStrengthening)
            {
                return None;
            }
            (flow.aggressive_buy_qty - flow.aggressive_sell_qty) / total_qty
        }
        MarketDirection::Range => return None,
    };
    if directional_imbalance < ABSORPTION_MIN_DIRECTIONAL_IMBALANCE {
        return None;
    }

    let weak_price_impact = match direction {
        MarketDirection::Short => price_change_60s_bps > -ABSORPTION_WEAK_PRICE_IMPACT_BPS,
        MarketDirection::Long => price_change_60s_bps < ABSORPTION_WEAK_PRICE_IMPACT_BPS,
        MarketDirection::Range => false,
    };
    if !weak_price_impact {
        return None;
    }

    let label = match direction {
        MarketDirection::Short => "sell pressure absorbed; weak price impact",
        MarketDirection::Long => "buy pressure absorbed; weak price impact",
        MarketDirection::Range => return None,
    };
    Some(format!(
        "{label} (imbalance={:.0}%, price_60s={:+.1}bps)",
        directional_imbalance * 100.0,
        price_change_60s_bps
    ))
}

fn short_volume_profile_supports_continuation(profile: &TickVolumeProfileSnapshot) -> bool {
    if !profile.ready || profile.total_volume <= 0.0 {
        return false;
    }
    volume_profile_supports_short(profile)
}

#[derive(Default)]
struct VolumeProfileAlphaConfirmation {
    score: i32,
    blockers: Vec<String>,
    notes: Vec<String>,
}

fn effective_volume_profiles(monitor: Option<&MonitorSnapshot>) -> Vec<&TickVolumeProfileSnapshot> {
    let Some(monitor) = monitor else {
        return Vec::new();
    };
    if !monitor.volume_profiles.is_empty() {
        return monitor.volume_profiles.iter().collect();
    }
    monitor.tick_volume_profile.as_ref().into_iter().collect()
}

fn volume_profile_alpha_confirmation(
    direction: MarketDirection,
    profiles: Vec<&TickVolumeProfileSnapshot>,
) -> VolumeProfileAlphaConfirmation {
    if profiles.is_empty() || direction == MarketDirection::Range {
        return VolumeProfileAlphaConfirmation::default();
    }

    let mut support_count = 0;
    let mut counter_count = 0;
    for profile in profiles
        .into_iter()
        .filter(|profile| volume_profile_usable_for_alpha(profile))
        .filter(|profile| matches!(profile.window_secs, 600 | 3_600))
    {
        match direction {
            MarketDirection::Short => {
                if volume_profile_supports_short(profile) {
                    support_count += 1;
                }
                if volume_profile_counters_short(profile) {
                    counter_count += 1;
                }
            }
            MarketDirection::Long => {
                if volume_profile_supports_long(profile) {
                    support_count += 1;
                }
                if volume_profile_counters_long(profile) {
                    counter_count += 1;
                }
            }
            MarketDirection::Range => {}
        }
    }

    let mut confirmation = VolumeProfileAlphaConfirmation::default();
    if counter_count > 0 && support_count == 0 {
        confirmation.score -= 18;
        confirmation.blockers.push(format!(
            "volume profile counters {} alpha",
            direction_label(direction)
        ));
        return confirmation;
    }
    if support_count > 0 {
        let score = if support_count >= 2 { 12 } else { 8 };
        confirmation.score += score;
        confirmation.notes.push(format!(
            "volume profile supports {} alpha +{score}",
            direction_label(direction)
        ));
    }
    confirmation
}

fn volume_profile_usable_for_alpha(profile: &TickVolumeProfileSnapshot) -> bool {
    profile.ready
        && profile.total_volume > 0.0
        && profile.trade_count >= 100
        && profile.coverage_secs.saturating_add(60) >= profile.window_secs
}

fn volume_profile_supports_short(profile: &TickVolumeProfileSnapshot) -> bool {
    let sell_delta = profile.delta_volume <= -(profile.total_volume * 0.03);
    let has_lower_lvn_space = profile.nearest_lower_lvn.is_some();
    let value_area_setup = matches!(
        profile.current_position,
        VolumeProfilePosition::AboveValueArea | VolumeProfilePosition::InsideValueArea
    );
    sell_delta && has_lower_lvn_space && value_area_setup
}

fn volume_profile_counters_short(profile: &TickVolumeProfileSnapshot) -> bool {
    let buy_delta = profile.delta_volume >= profile.total_volume * 0.03;
    buy_delta && profile.current_position == VolumeProfilePosition::BelowValueArea
}

fn volume_profile_supports_long(profile: &TickVolumeProfileSnapshot) -> bool {
    let buy_delta = profile.delta_volume >= profile.total_volume * 0.03;
    let has_upper_lvn_space = profile.nearest_upper_lvn.is_some();
    let value_area_setup = matches!(
        profile.current_position,
        VolumeProfilePosition::BelowValueArea | VolumeProfilePosition::InsideValueArea
    );
    buy_delta && has_upper_lvn_space && value_area_setup
}

fn volume_profile_counters_long(profile: &TickVolumeProfileSnapshot) -> bool {
    let sell_delta = profile.delta_volume <= -(profile.total_volume * 0.03);
    sell_delta && profile.current_position == VolumeProfilePosition::AboveValueArea
}

fn direction_label(direction: MarketDirection) -> &'static str {
    match direction {
        MarketDirection::Long => "long",
        MarketDirection::Short => "short",
        MarketDirection::Range => "range",
    }
}

fn liquidation_flow_support_score(
    direction: MarketDirection,
    flow: Option<&crate::liquidity::domain::types::LiquidationFlowSummary>,
) -> i32 {
    if direction != MarketDirection::Short {
        return 0;
    }
    let Some(flow) = flow else {
        return 0;
    };
    let one_minute_short_squeeze = flow.window_1m.short_liq_usdt >= 75_000.0
        && flow.window_1m.net_long_minus_short_usdt <= -35_000.0;
    let five_minute_short_squeeze = flow.window_5m.short_liq_usdt >= 350_000.0
        && flow.window_5m.net_long_minus_short_usdt <= -75_000.0;
    let ten_minute_short_squeeze = flow.window_10m.short_liq_usdt >= 650_000.0
        && flow.window_10m.net_long_minus_short_usdt <= -150_000.0;
    if one_minute_short_squeeze || five_minute_short_squeeze || ten_minute_short_squeeze {
        return -25;
    }

    let mut score = 0;
    if flow.window_10m.long_liq_usdt >= 750_000.0
        && flow.window_10m.net_long_minus_short_usdt >= 200_000.0
    {
        score += 10;
    } else if flow.window_10m.long_liq_usdt >= 250_000.0
        && flow.window_10m.net_long_minus_short_usdt >= 75_000.0
    {
        score += 6;
    }
    if flow.window_1m.long_liq_usdt >= 100_000.0
        && flow.window_1m.net_long_minus_short_usdt >= 50_000.0
    {
        score += 8;
    } else if flow.window_1m.long_liq_usdt >= 25_000.0
        && flow.window_1m.net_long_minus_short_usdt >= 15_000.0
    {
        score += 4;
    }
    if flow.window_5m.long_liq_usdt >= 500_000.0
        && flow.window_5m.net_long_minus_short_usdt >= 100_000.0
    {
        score += 7;
    } else if flow.window_5m.long_liq_usdt >= 120_000.0
        && flow.window_5m.net_long_minus_short_usdt >= 50_000.0
    {
        score += 5;
    }
    score
}

fn regional_liquidity_support_score(
    direction: MarketDirection,
    payload: &LiquiditySnapshotPayloadV1,
) -> i32 {
    let supportive_side = match direction {
        MarketDirection::Long => LiquiditySide::Below,
        MarketDirection::Short => LiquiditySide::Above,
        MarketDirection::Range => return 0,
    };
    let mut best_score = 0;
    for profile in payload
        .liquidity_map
        .structure_profiles
        .iter()
        .filter(|profile| profile.level_side == supportive_side)
    {
        let Some(band) = profile
            .bands
            .iter()
            .find(|band| (band.band_bps - 5.0).abs() < 0.001)
            .or_else(|| profile.bands.first())
        else {
            continue;
        };
        let same_side = match direction {
            MarketDirection::Long => band.visible_bid_notional_usdt,
            MarketDirection::Short => band.visible_ask_notional_usdt,
            MarketDirection::Range => 0.0,
        };
        let opposite_side = match direction {
            MarketDirection::Long => band.visible_ask_notional_usdt,
            MarketDirection::Short => band.visible_bid_notional_usdt,
            MarketDirection::Range => 0.0,
        };
        let score = regional_liquidity_band_score(same_side, opposite_side);
        best_score = best_score.max(score);
    }
    best_score
}

fn regional_liquidity_band_score(same_side: f64, opposite_side: f64) -> i32 {
    if same_side <= 0.0 {
        return 0;
    }
    let ratio = same_side / opposite_side.max(1.0);
    if same_side >= 15_000_000.0 && ratio >= 2.0 {
        15
    } else if same_side >= 8_000_000.0 && ratio >= 1.5 {
        10
    } else if same_side >= 4_000_000.0 && ratio >= 1.2 {
        5
    } else if opposite_side >= 8_000_000.0 && opposite_side >= same_side * 1.5 {
        -8
    } else {
        0
    }
}
