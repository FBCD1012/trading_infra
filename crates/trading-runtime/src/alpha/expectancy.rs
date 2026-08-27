use crate::types::{CvdTrend, DepthPressure, FeatureSnapshot, MarketDirection};
use trading_core::liquidity_wall_v2::WallInterpretationV2;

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
        let (win_rate, expectancy_r) = baseline_expectancy(rule_id);
        (
            win_rate,
            expectancy_r,
            realtime_ranking_score(rule_id, features),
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
        min_liquidity_score: config.min_liquidity_score,
        reasons,
        blockers: if matched { Vec::new() } else { blockers },
    }
}

pub(crate) fn apply_liquidity_ranking(
    candidate: &AlphaCandidate,
    confirmation: &AlphaLiquidityConfirmation,
) -> AlphaCandidate {
    let mut adjusted = candidate.clone();
    let mut score = candidate.score as f64;

    if confirmation.confirmed {
        score += ranking_score_delta(0.035, 0.018);
    } else {
        let blocker_count = confirmation.blockers.len().min(4) as f64;
        score += ranking_score_delta(-0.02 * blocker_count, -0.01 * blocker_count);
    }

    if candidate.rule_id != AlphaRuleId::MsrRevLong {
        match (candidate.direction, confirmation.cvd_trend) {
            (MarketDirection::Long, Some(CvdTrend::Up))
            | (MarketDirection::Short, Some(CvdTrend::Down)) => {
                score += ranking_score_delta(0.018, 0.01);
            }
            (MarketDirection::Long, Some(CvdTrend::Down))
            | (MarketDirection::Short, Some(CvdTrend::Up)) => {
                score += ranking_score_delta(-0.04, -0.02);
            }
            _ => {}
        }
    }

    if candidate.rule_id != AlphaRuleId::MsrRevLong {
        match (candidate.direction, confirmation.depth_pressure) {
            (MarketDirection::Long, Some(DepthPressure::BuyStrengthening))
            | (MarketDirection::Short, Some(DepthPressure::SellStrengthening)) => {
                score += ranking_score_delta(0.018, 0.01);
            }
            (MarketDirection::Long, Some(DepthPressure::SellStrengthening))
            | (MarketDirection::Short, Some(DepthPressure::BuyStrengthening)) => {
                score += ranking_score_delta(-0.035, -0.018);
            }
            _ => {}
        }
    }

    if matches!(
        confirmation.supportive_wall_interpretation_v2,
        Some(
            WallInterpretationV2::ConfirmedLiquidity
                | WallInterpretationV2::AbsorbingLiquidity
                | WallInterpretationV2::PossibleIceberg
        )
    ) {
        score += ranking_score_delta(0.012, 0.006);
    }
    if confirmation.supportive_wall_interpretation_v2 == Some(WallInterpretationV2::SuspectedSpoof)
    {
        score += ranking_score_delta(-0.05, -0.025);
    }

    adjusted.score = clamp(score.round(), 0.0, 100.0) as u32;
    adjusted
}

fn realtime_ranking_score(rule_id: AlphaRuleId, features: &FeatureSnapshot) -> u32 {
    let (mut win_rate, mut expectancy_r) = baseline_expectancy(rule_id);

    if rule_id == AlphaRuleId::MsrRevLong {
        return expectancy_score(expectancy_r, win_rate);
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

    expectancy_score(
        clamp(expectancy_r, -0.25, 0.45),
        clamp(win_rate, 0.35, 0.82),
    )
}

fn expectancy_score(expectancy_r: f64, win_rate: f64) -> u32 {
    let raw =
        50.0 + expectancy_r * EXPECTANCY_SCORE_WEIGHT + (win_rate - 0.65) * WIN_RATE_SCORE_WEIGHT;
    clamp(raw.round(), 0.0, 100.0) as u32
}

const EXPECTANCY_SCORE_WEIGHT: f64 = 120.0;
const WIN_RATE_SCORE_WEIGHT: f64 = 100.0;

fn ranking_score_delta(expectancy_delta: f64, win_rate_delta: f64) -> f64 {
    expectancy_delta * EXPECTANCY_SCORE_WEIGHT + win_rate_delta * WIN_RATE_SCORE_WEIGHT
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::DataConfidence;

    #[test]
    fn liquidity_context_changes_rank_but_not_reference_expectancy() {
        let candidate = AlphaCandidate {
            rule_id: AlphaRuleId::R2sHq,
            rule_label: AlphaRuleId::R2sHq.label().to_string(),
            direction: MarketDirection::Short,
            matched: true,
            score: 60,
            expectancy_grade: AlphaExpectancyGrade::C,
            win_rate: 0.65,
            expectancy_r: 0.17,
            min_liquidity_score: 60,
            reasons: Vec::new(),
            blockers: Vec::new(),
        };
        let confirmation = AlphaLiquidityConfirmation {
            confirmed: true,
            score: 85,
            data_confidence: DataConfidence::High,
            execution_grade: true,
            cvd_trend: Some(CvdTrend::Down),
            depth_pressure: Some(DepthPressure::SellStrengthening),
            supportive_wall_interpretation_v2: None,
            supportive_wall_quality: None,
            blockers: Vec::new(),
            notes: Vec::new(),
        };

        let adjusted = apply_liquidity_ranking(&candidate, &confirmation);

        assert_eq!(adjusted.win_rate, candidate.win_rate);
        assert_eq!(adjusted.expectancy_r, candidate.expectancy_r);
        assert_eq!(adjusted.expectancy_grade, candidate.expectancy_grade);
        assert!(adjusted.score > candidate.score);
    }
}
