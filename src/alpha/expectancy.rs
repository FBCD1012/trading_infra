use crate::types::{CvdTrend, DepthPressure, FeatureSnapshot, MarketDirection, WallQuality};

use super::{
    metadata::baseline_expectancy,
    rule::AlphaRuleConfig,
    types::{AlphaCandidate, AlphaExpectancyGrade, AlphaLiquidityConfirmation, AlphaRuleId},
};

pub(crate) fn alpha_candidate(
    rule_id: AlphaRuleId,
    direction: MarketDirection,
    config: AlphaRuleConfig,
    features: &FeatureSnapshot,
    matched: bool,
    reasons: Vec<String>,
    blockers: Vec<String>,
) -> AlphaCandidate {
    let (win_rate, expectancy_r, score, expectancy_grade) = if matched {
        let (win_rate, expectancy_r) = realtime_expectancy(rule_id, features, None);
        (
            win_rate,
            expectancy_r,
            expectancy_score(expectancy_r, win_rate),
            expectancy_grade(expectancy_r, win_rate),
        )
    } else {
        (0.0, 0.0, 0, AlphaExpectancyGrade::D)
    };
    AlphaCandidate {
        rule_id,
        rule_label: rule_id.label().to_string(),
        direction,
        matched,
        score,
        expectancy_grade,
        win_rate,
        expectancy_r,
        risk_bps: config.risk_bps,
        payout_r: 0.8,
        max_hold_minutes: config.max_hold_minutes,
        min_liquidity_score: config.min_liquidity_score,
        reasons,
        blockers: if matched { Vec::new() } else { blockers },
    }
}

pub(crate) fn apply_liquidity_expectancy(
    candidate: &AlphaCandidate,
    confirmation: &AlphaLiquidityConfirmation,
) -> AlphaCandidate {
    let mut adjusted = candidate.clone();
    let mut expectancy_r = candidate.expectancy_r;
    let mut win_rate = candidate.win_rate;

    if confirmation.confirmed {
        expectancy_r += 0.035;
        win_rate += 0.018;
    } else {
        expectancy_r -= 0.02 * confirmation.blockers.len().min(4) as f64;
        win_rate -= 0.01 * confirmation.blockers.len().min(4) as f64;
    }

    if candidate.rule_id != AlphaRuleId::MsrRevLong {
        match (candidate.direction, confirmation.cvd_trend) {
            (MarketDirection::Long, Some(CvdTrend::Up))
            | (MarketDirection::Short, Some(CvdTrend::Down)) => {
                expectancy_r += 0.018;
                win_rate += 0.01;
            }
            (MarketDirection::Long, Some(CvdTrend::Down))
            | (MarketDirection::Short, Some(CvdTrend::Up)) => {
                expectancy_r -= 0.04;
                win_rate -= 0.02;
            }
            _ => {}
        }
    }

    if candidate.rule_id != AlphaRuleId::MsrRevLong {
        match (candidate.direction, confirmation.depth_pressure) {
            (MarketDirection::Long, Some(DepthPressure::BuyStrengthening))
            | (MarketDirection::Short, Some(DepthPressure::SellStrengthening)) => {
                expectancy_r += 0.018;
                win_rate += 0.01;
            }
            (MarketDirection::Long, Some(DepthPressure::SellStrengthening))
            | (MarketDirection::Short, Some(DepthPressure::BuyStrengthening)) => {
                expectancy_r -= 0.035;
                win_rate -= 0.018;
            }
            _ => {}
        }
    }

    if matches!(
        confirmation.supportive_wall_quality,
        Some(WallQuality::Confirmed | WallQuality::Absorbing | WallQuality::PossibleIceberg)
    ) {
        expectancy_r += 0.012;
        win_rate += 0.006;
    }
    if confirmation.supportive_wall_quality == Some(WallQuality::SuspectSpoof) {
        expectancy_r -= 0.05;
        win_rate -= 0.025;
    }

    adjusted.expectancy_r = clamp(expectancy_r, -0.25, 0.45);
    adjusted.win_rate = clamp(win_rate, 0.35, 0.82);
    adjusted.score = expectancy_score(adjusted.expectancy_r, adjusted.win_rate);
    adjusted.expectancy_grade = expectancy_grade(adjusted.expectancy_r, adjusted.win_rate);
    adjusted
}

fn realtime_expectancy(
    rule_id: AlphaRuleId,
    features: &FeatureSnapshot,
    liquidity_boost: Option<f64>,
) -> (f64, f64) {
    let (mut win_rate, mut expectancy_r) = baseline_expectancy(rule_id);

    if rule_id == AlphaRuleId::MsrRevLong {
        return (win_rate, expectancy_r);
    }

    let quality_delta = (features.kline_structure.quality_score as f64 - 70.0) / 100.0;
    expectancy_r += clamp(quality_delta * 0.10, -0.04, 0.04);
    win_rate += clamp(quality_delta * 0.05, -0.02, 0.02);

    if features.fakeout_rate >= 0.5 && features.wick_noise <= 0.45 {
        expectancy_r += 0.015;
        win_rate += 0.008;
    }
    if features.wick_noise > 0.55 {
        expectancy_r -= 0.05;
        win_rate -= 0.025;
    } else if features.wick_noise > 0.45 {
        expectancy_r -= 0.025;
        win_rate -= 0.012;
    }
    if features.atr_spike > 1.8 {
        expectancy_r -= 0.025;
        win_rate -= 0.01;
    }

    if let Some(position) = features.kline_structure.position_in_range {
        match rule_id {
            AlphaRuleId::E3rLong
            | AlphaRuleId::E3rLongPbConfirm
            | AlphaRuleId::R2lHqPbDeep
            | AlphaRuleId::R2lPbDeep
            | AlphaRuleId::R2lStFar
            | AlphaRuleId::MsrRevLong
            | AlphaRuleId::SseLongCont => {
                if position <= 0.35 {
                    expectancy_r += 0.018;
                    win_rate += 0.008;
                } else if position >= 0.75 {
                    expectancy_r -= 0.025;
                    win_rate -= 0.012;
                }
            }
            AlphaRuleId::R2lHqPbDeepConfirm => {
                if position <= 0.4 {
                    expectancy_r += 0.02;
                    win_rate += 0.01;
                } else if position >= 0.75 {
                    expectancy_r -= 0.025;
                    win_rate -= 0.012;
                }
            }
            AlphaRuleId::R2lHqStUpper => {
                if position >= 0.75 {
                    expectancy_r += 0.025;
                    win_rate += 0.012;
                } else if position <= 0.35 {
                    expectancy_r -= 0.025;
                    win_rate -= 0.012;
                }
            }
            AlphaRuleId::E3rShort
            | AlphaRuleId::E3rShortPbConfirm
            | AlphaRuleId::R2sHq
            | AlphaRuleId::R2sStFar
            | AlphaRuleId::S2cShortOiDepthCvd
            | AlphaRuleId::SseShortBreak => {
                if position >= 0.65 {
                    expectancy_r += 0.018;
                    win_rate += 0.008;
                } else if position <= 0.25 {
                    expectancy_r -= 0.025;
                    win_rate -= 0.012;
                }
            }
        }
    }

    if features.supertrend_1m.direction == features.supertrend_5m.direction
        && features.supertrend_1m.direction != MarketDirection::Range
    {
        expectancy_r += 0.01;
        win_rate += 0.005;
    }
    if let Some(distance) = min_supertrend_distance_bps(features) {
        if (25.0..=80.0).contains(&distance) {
            expectancy_r += 0.012;
            win_rate += 0.006;
        } else if distance > 120.0 {
            expectancy_r -= 0.03;
            win_rate -= 0.015;
        }
    }
    if matches!(
        rule_id,
        AlphaRuleId::R2lHqPbDeep | AlphaRuleId::R2lHqPbDeepConfirm | AlphaRuleId::R2lPbDeep
    ) {
        if let Some(depth) = features.pullback.depth_bps {
            if (35.0..=90.0).contains(&depth) {
                expectancy_r += 0.04;
                win_rate += 0.018;
            } else if depth > 140.0 {
                expectancy_r -= 0.025;
                win_rate -= 0.012;
            }
        }
        if features.pullback.reclaimed_ema7 && features.pullback.confirmation_bars_after_touch <= 3
        {
            expectancy_r += 0.012;
            win_rate += 0.006;
        }
    }

    if let Some(boost) = liquidity_boost {
        expectancy_r += boost;
        win_rate += boost * 0.4;
    }

    (
        clamp(win_rate, 0.35, 0.82),
        clamp(expectancy_r, -0.25, 0.45),
    )
}

fn expectancy_score(expectancy_r: f64, win_rate: f64) -> u32 {
    let raw = 50.0 + expectancy_r * 120.0 + (win_rate - 0.65) * 100.0;
    clamp(raw.round(), 0.0, 100.0) as u32
}

fn expectancy_grade(expectancy_r: f64, win_rate: f64) -> AlphaExpectancyGrade {
    if expectancy_r >= 0.28 && win_rate >= 0.70 {
        AlphaExpectancyGrade::S
    } else if expectancy_r >= 0.23 && win_rate >= 0.68 {
        AlphaExpectancyGrade::A
    } else if expectancy_r >= 0.18 && win_rate >= 0.65 {
        AlphaExpectancyGrade::B
    } else if expectancy_r > 0.0 {
        AlphaExpectancyGrade::C
    } else {
        AlphaExpectancyGrade::D
    }
}

fn min_supertrend_distance_bps(features: &FeatureSnapshot) -> Option<f64> {
    features
        .supertrend_1m
        .distance_bps
        .into_iter()
        .chain(features.supertrend_5m.distance_bps)
        .filter(|value| value.is_finite())
        .map(f64::abs)
        .fold(None, |acc: Option<f64>, value| {
            Some(acc.map_or(value, |current| current.min(value)))
        })
}

fn clamp(value: f64, min: f64, max: f64) -> f64 {
    value.max(min).min(max)
}
