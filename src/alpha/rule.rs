use crate::types::{
    CvdTrend, DepthPressure, FeatureSnapshot, KlineStructureBias, KlineStructureSetup,
    MarketDirection, PullbackSnapshot, WallQuality,
};

use super::types::{AlphaCandidate, AlphaExpectancyGrade, AlphaLiquidityConfirmation, AlphaRuleId};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AlphaRuleConfig {
    pub risk_bps: f64,
    pub max_hold_minutes: usize,
    pub min_liquidity_score: u32,
}

impl AlphaRuleConfig {
    pub const fn new(risk_bps: f64, max_hold_minutes: usize) -> Self {
        Self {
            risk_bps,
            max_hold_minutes,
            min_liquidity_score: 60,
        }
    }

    pub fn with_overrides(
        mut self,
        risk_bps: Option<f64>,
        max_hold_minutes: Option<usize>,
        min_liquidity_score: Option<u32>,
    ) -> Self {
        if let Some(value) = risk_bps {
            self.risk_bps = value;
        }
        if let Some(value) = max_hold_minutes {
            self.max_hold_minutes = value;
        }
        if let Some(value) = min_liquidity_score {
            self.min_liquidity_score = value;
        }
        self
    }
}

pub struct AlphaContext<'a> {
    pub features: &'a FeatureSnapshot,
}

pub trait AlphaRule: Send + Sync {
    fn id(&self) -> AlphaRuleId;
    fn direction(&self) -> MarketDirection;
    fn config(&self) -> AlphaRuleConfig;
    fn evaluate(&self, context: &AlphaContext<'_>) -> AlphaCandidate;

    fn label(&self) -> &'static str {
        self.id().label()
    }
}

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
            AlphaRuleId::R2lHqPbDeep | AlphaRuleId::R2lPbDeep | AlphaRuleId::R2lStFar => {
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
            AlphaRuleId::R2sHq | AlphaRuleId::R2sStFar => {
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

fn baseline_expectancy(rule_id: AlphaRuleId) -> (f64, f64) {
    match rule_id {
        AlphaRuleId::R2lHqPbDeep => (0.714, 0.297),
        AlphaRuleId::R2lHqPbDeepConfirm => (0.667, 0.279),
        AlphaRuleId::R2lHqStUpper => (0.682, 0.288),
        AlphaRuleId::R2lPbDeep => (0.688, 0.239),
        AlphaRuleId::R2lStFar => (0.693, 0.248),
        AlphaRuleId::R2sHq => (0.760, 0.408),
        AlphaRuleId::R2sStFar => (0.673, 0.228),
    }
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

fn clamp(value: f64, min: f64, max: f64) -> f64 {
    value.max(min).min(max)
}

pub(crate) fn unmatched_blockers(
    _features: &FeatureSnapshot,
    checks: &[(&str, bool)],
) -> Vec<String> {
    checks
        .iter()
        .filter_map(|(label, passed)| (!*passed).then(|| format!("missing {label}")))
        .collect()
}

pub(crate) fn high_quality(features: &FeatureSnapshot) -> bool {
    features.fakeout_rate >= 0.5 && features.wick_noise <= 0.45
}

pub(crate) fn long_bias(features: &FeatureSnapshot) -> bool {
    features.kline_structure.ready
        && features.kline_structure.bias == KlineStructureBias::Long
        && matches!(
            features.kline_structure.setup,
            KlineStructureSetup::LongContinuation | KlineStructureSetup::LongSweepReclaim
        )
}

pub(crate) fn short_bias(features: &FeatureSnapshot) -> bool {
    features.kline_structure.ready
        && features.kline_structure.bias == KlineStructureBias::Short
        && matches!(
            features.kline_structure.setup,
            KlineStructureSetup::ShortContinuation | KlineStructureSetup::ShortSweepRejection
        )
}

pub(crate) fn matches_primary_long(features: &FeatureSnapshot) -> bool {
    high_quality(features) && matches_deep_pullback_long(features)
}

pub(crate) fn matches_confirmed_deep_pullback_long(features: &FeatureSnapshot) -> bool {
    matches_primary_long(features) && confirmed_pullback(&features.pullback)
}

pub(crate) fn matches_high_quality_supertrend_upper_long(features: &FeatureSnapshot) -> bool {
    long_bias(features)
        && high_quality(features)
        && features.supertrend_1m.direction == MarketDirection::Long
        && features.supertrend_5m.direction == MarketDirection::Long
        && features
            .kline_structure
            .position_in_range
            .is_some_and(|position| position >= 0.75)
}

pub(crate) fn matches_deep_pullback_long(features: &FeatureSnapshot) -> bool {
    long_bias(features) && deep_pullback_reclaim(&features.pullback)
}

pub(crate) fn deep_pullback_reclaim(pullback: &PullbackSnapshot) -> bool {
    pullback.ready
        && pullback.ema_stack_direction == MarketDirection::Long
        && pullback.depth_bps.is_some_and(|depth| depth > 35.0)
        && pullback.touched_ema25
        && pullback.touched_supertrend
        && pullback.reclaimed_ema7
}

pub(crate) fn confirmed_pullback(pullback: &PullbackSnapshot) -> bool {
    pullback.confirmation_bars_after_touch >= 1
}

pub(crate) fn matches_supertrend_far_long(features: &FeatureSnapshot) -> bool {
    long_bias(features)
        && features.supertrend_1m.direction == MarketDirection::Long
        && features.supertrend_5m.direction == MarketDirection::Long
        && min_supertrend_distance_bps(features).is_some_and(|distance| distance > 25.0)
}

pub(crate) fn matches_high_quality_short(features: &FeatureSnapshot) -> bool {
    short_bias(features)
        && high_quality(features)
        && features.supertrend_1m.direction == MarketDirection::Short
        && features.supertrend_5m.direction == MarketDirection::Short
        && short_pullback_confirmation_first(features)
}

pub(crate) fn matches_supertrend_far_short(features: &FeatureSnapshot) -> bool {
    short_bias(features)
        && features.supertrend_1m.direction == MarketDirection::Short
        && features.supertrend_5m.direction == MarketDirection::Short
        && min_supertrend_distance_bps(features).is_some_and(|distance| distance > 25.0)
}

pub(crate) fn short_pullback_confirmation_first(features: &FeatureSnapshot) -> bool {
    features.pullback.ready
        && features.pullback.ema_stack_direction == MarketDirection::Short
        && features.pullback.confirmation_bars_after_touch == 1
}

pub(crate) fn min_supertrend_distance_bps(features: &FeatureSnapshot) -> Option<f64> {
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
