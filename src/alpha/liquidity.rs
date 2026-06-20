use crate::{
    liquidity::service::contracts::LiquiditySnapshotPayloadV1,
    types::{
        CvdTrend, DataConfidence, DepthPressure, LiquidityApiSnapshotV1, LiquiditySide,
        MarketDirection, WallQuality,
    },
};

use super::types::{AlphaLiquidityConfirmation, AlphaSignal};

pub fn confirm_alpha_liquidity(
    signal: &AlphaSignal,
    snapshot: &LiquidityApiSnapshotV1,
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
    let supportive_wall = monitor.and_then(|monitor| {
        monitor
            .wall_events
            .iter()
            .filter(|event| event.side == supportive_side)
            .max_by(|a, b| a.notional_usdt.total_cmp(&b.notional_usdt))
    });
    let supportive_wall_quality = supportive_wall.map(|wall| wall.quality);
    let mut blockers = Vec::new();
    let mut notes = Vec::new();
    let mut score: i32 = 50;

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
    match signal.direction {
        MarketDirection::Long => {
            if cvd_trend == Some(CvdTrend::Down) {
                blockers.push("CVD is counter to long alpha".to_string());
                score -= 18;
            } else if cvd_trend == Some(CvdTrend::Up) {
                score += 10;
            }
            if depth_pressure == Some(DepthPressure::SellStrengthening) {
                blockers.push("depth pressure is sell strengthening".to_string());
                score -= 15;
            } else if depth_pressure == Some(DepthPressure::BuyStrengthening) {
                score += 10;
            }
        }
        MarketDirection::Short => {
            if cvd_trend == Some(CvdTrend::Up) {
                blockers.push("CVD is counter to short alpha".to_string());
                score -= 18;
            } else if cvd_trend == Some(CvdTrend::Down) {
                score += 10;
            }
            if depth_pressure == Some(DepthPressure::BuyStrengthening) {
                blockers.push("depth pressure is buy strengthening".to_string());
                score -= 15;
            } else if depth_pressure == Some(DepthPressure::SellStrengthening) {
                score += 10;
            }
        }
        MarketDirection::Range => blockers.push("range alpha is not executable".to_string()),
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
    if supportive_wall_quality == Some(WallQuality::SuspectSpoof) {
        blockers.push("supportive wall is suspect spoof".to_string());
        score -= 20;
    } else if matches!(
        supportive_wall_quality,
        Some(WallQuality::Confirmed | WallQuality::Absorbing | WallQuality::PossibleIceberg)
    ) {
        score += 8;
    }
    if supportive_wall.is_none() {
        notes.push("supportive wall missing; using regional liquidity".to_string());
    }
    let score = score.clamp(0, 100) as u32;

    AlphaLiquidityConfirmation {
        confirmed: blockers.is_empty() && score >= signal.min_liquidity_score,
        score,
        data_confidence: payload.data_confidence,
        execution_grade: payload.is_execution_grade && payload.latency.is_execution_grade,
        cvd_trend,
        depth_pressure,
        supportive_wall_quality,
        blockers,
        notes,
    }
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
