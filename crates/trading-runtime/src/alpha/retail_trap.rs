use serde::{Deserialize, Serialize};

use crate::{
    liquidity::domain::types::VolumeProfilePosition,
    types::{MarketDecision, MarketDirection, OiState},
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RetailTrapAssessment {
    pub lower_long_trap_score: u32,
    pub upper_short_trap_score: u32,
    pub dominant_side: RetailTrapSide,
    pub label: String,
    pub reasons: Vec<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum RetailTrapSide {
    LowerLongLiquidation,
    UpperShortLiquidation,
    Balanced,
    Unknown,
}

impl RetailTrapSide {
    pub fn label(self) -> &'static str {
        match self {
            RetailTrapSide::LowerLongLiquidation => "下方多头清算/止损磁吸",
            RetailTrapSide::UpperShortLiquidation => "上方空头清算/止损磁吸",
            RetailTrapSide::Balanced => "上下方磁吸均衡",
            RetailTrapSide::Unknown => "散户拥挤未知",
        }
    }
}

pub fn assess_retail_trap(decision: &MarketDecision) -> RetailTrapAssessment {
    let mut lower_score = 0_i32;
    let mut upper_score = 0_i32;
    let mut reasons = Vec::new();
    let current_price = decision
        .liquidity_context
        .as_ref()
        .map(|snapshot| snapshot.snapshot.liquidity_map.current_price)
        .filter(|price| *price > 0.0);

    if let (Some(price), Some(range_low), Some(range_high)) = (
        current_price,
        decision.features.kline_structure.range_low_35,
        decision.features.kline_structure.range_high_35,
    ) {
        let low_distance_bps = ((price - range_low) / price * 10_000.0).abs();
        let high_distance_bps = ((range_high - price) / price * 10_000.0).abs();
        if low_distance_bps <= 18.0 {
            lower_score += 18;
            reasons.push(format!("价格靠近35K下沿({low_distance_bps:.1}bps)"));
        }
        if high_distance_bps <= 18.0 {
            upper_score += 18;
            reasons.push(format!("价格靠近35K上沿({high_distance_bps:.1}bps)"));
        }
        if decision
            .features
            .kline_structure
            .position_in_range
            .is_some_and(|p| p < 0.12)
        {
            lower_score += 12;
            reasons.push("价格处于35K下沿拥挤区".to_string());
        }
        if decision
            .features
            .kline_structure
            .position_in_range
            .is_some_and(|p| p > 0.88)
        {
            upper_score += 12;
            reasons.push("价格处于35K上沿拥挤区".to_string());
        }
    }

    match decision.oi_state {
        OiState::CrowdedLong => {
            lower_score += 16;
            reasons.push("OI显示多头拥挤".to_string());
        }
        OiState::CrowdedShort => {
            upper_score += 16;
            reasons.push("OI显示空头拥挤".to_string());
        }
        OiState::LongUnwind => {
            lower_score += 8;
            reasons.push("OI显示多头去杠杆".to_string());
        }
        OiState::ShortCovering => {
            upper_score += 8;
            reasons.push("OI显示空头回补".to_string());
        }
        OiState::Healthy | OiState::Unknown => {}
    }

    if decision.features.oi_change_5m > 0.0 {
        match decision.direction {
            MarketDirection::Short => {
                lower_score += 6;
                reasons.push("价格偏空且OI增加，疑似追空/多头风险共振".to_string());
            }
            MarketDirection::Long => {
                upper_score += 6;
                reasons.push("价格偏多且OI增加，疑似追多/空头风险共振".to_string());
            }
            MarketDirection::Range => {}
        }
    }

    if decision.features.fakeout_rate >= 0.5 {
        lower_score += 4;
        upper_score += 4;
        reasons.push("fakeout偏高，双向扫流动性概率上升".to_string());
    }

    if let Some(monitor) = decision.liquidity_context.as_ref().and_then(|snapshot| {
        snapshot
            .snapshot
            .monitor
            .as_ref()
            .or(snapshot.snapshot.liquidity_map.monitor.as_ref())
    }) {
        if let Some(flow) = monitor.liquidation_flow.as_ref() {
            if flow.window_10m.long_liq_usdt >= 250_000.0
                && flow.window_10m.net_long_minus_short_usdt > 0.0
            {
                lower_score += 10;
                reasons.push(format!(
                    "10m已发生多头清算({:.1}K)，下方流动性被触发",
                    flow.window_10m.long_liq_usdt / 1_000.0
                ));
            }
            if flow.window_10m.short_liq_usdt >= 250_000.0
                && flow.window_10m.net_long_minus_short_usdt < 0.0
            {
                upper_score += 10;
                reasons.push(format!(
                    "10m已发生空头清算({:.1}K)，上方流动性被触发",
                    flow.window_10m.short_liq_usdt / 1_000.0
                ));
            }
        }
        for profile in monitor
            .volume_profiles
            .iter()
            .filter(|profile| profile.ready)
        {
            match profile.current_position {
                VolumeProfilePosition::BelowValueArea => {
                    lower_score += 8;
                    reasons.push(format!(
                        "{}s VP在价值区下方，长多止损区风险上升",
                        profile.window_secs
                    ));
                }
                VolumeProfilePosition::AboveValueArea => {
                    upper_score += 8;
                    reasons.push(format!(
                        "{}s VP在价值区上方，空头止损区风险上升",
                        profile.window_secs
                    ));
                }
                VolumeProfilePosition::InsideValueArea | VolumeProfilePosition::Unknown => {}
            }
        }
    }

    let lower = lower_score.clamp(0, 100) as u32;
    let upper = upper_score.clamp(0, 100) as u32;
    let dominant_side = if lower == 0 && upper == 0 {
        RetailTrapSide::Unknown
    } else if lower >= upper + 12 {
        RetailTrapSide::LowerLongLiquidation
    } else if upper >= lower + 12 {
        RetailTrapSide::UpperShortLiquidation
    } else {
        RetailTrapSide::Balanced
    };
    RetailTrapAssessment {
        lower_long_trap_score: lower,
        upper_short_trap_score: upper,
        dominant_side,
        label: dominant_side.label().to_string(),
        reasons: dedup_keep_order(reasons),
    }
}

fn dedup_keep_order(values: Vec<String>) -> Vec<String> {
    let mut deduped = Vec::new();
    for value in values {
        if !deduped.contains(&value) {
            deduped.push(value);
        }
    }
    deduped
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{
        AlertSeverity, DataHealth, FeatureSnapshot, KlineStructureBias, KlineStructureSnapshot,
        MarketAdvice, MarketGrade, MarketState,
    };

    #[test]
    fn detects_lower_long_liquidation_magnet_from_range_and_crowded_long() {
        let decision = market_decision(0.05, OiState::CrowdedLong, MarketDirection::Short);

        let trap = assess_retail_trap(&decision);

        assert_eq!(trap.dominant_side, RetailTrapSide::LowerLongLiquidation);
        assert!(trap.lower_long_trap_score > trap.upper_short_trap_score);
    }

    #[test]
    fn detects_upper_short_liquidation_magnet_from_range_and_crowded_short() {
        let decision = market_decision(0.95, OiState::CrowdedShort, MarketDirection::Long);

        let trap = assess_retail_trap(&decision);

        assert_eq!(trap.dominant_side, RetailTrapSide::UpperShortLiquidation);
        assert!(trap.upper_short_trap_score > trap.lower_long_trap_score);
    }

    fn market_decision(
        position: f64,
        oi_state: OiState,
        direction: MarketDirection,
    ) -> MarketDecision {
        MarketDecision {
            ts: 1_000,
            window_start: 0,
            scan_minute: 5,
            data_health: DataHealth::Ready,
            grade: MarketGrade::A,
            state: MarketState::TrendDown,
            direction,
            advice: MarketAdvice::NoTrade,
            severity: AlertSeverity::Info,
            score: 85,
            oi_state,
            reasons: Vec::new(),
            alpha_decision: None,
            alpha_candidates: Vec::new(),
            alpha_window_event: None,
            alpha_triggered_now: Vec::new(),
            market_structure_context: None,
            liquidity_context: None,
            features: FeatureSnapshot {
                fakeout_rate: 0.6,
                oi_change_5m: 1.0,
                kline_structure: KlineStructureSnapshot {
                    ready: true,
                    bias: KlineStructureBias::Short,
                    range_low_35: Some(99.0),
                    range_high_35: Some(101.0),
                    position_in_range: Some(position),
                    ..KlineStructureSnapshot::default()
                },
                ..FeatureSnapshot::default()
            },
        }
    }
}
