use serde::{Deserialize, Serialize};

use crate::types::{
    CvdTrend, DataConfidence, DepthPressure, FeatureSnapshot, KlineStructureBias,
    KlineStructureSetup, LiquidityApiSnapshotV1, LiquiditySide, MarketDirection, PullbackSnapshot,
    WallQuality,
};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum AlphaRuleId {
    R2lHqPbDeep,
    R2lPbDeep,
    R2lStFar,
    R2sHq,
}

impl AlphaRuleId {
    pub fn label(self) -> &'static str {
        match self {
            AlphaRuleId::R2lHqPbDeep => "R2L-HQ-PB-DEEP",
            AlphaRuleId::R2lPbDeep => "R2L-PB-DEEP",
            AlphaRuleId::R2lStFar => "R2L-ST-FAR",
            AlphaRuleId::R2sHq => "R2S-HQ",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
pub enum AlphaExpectancyGrade {
    S,
    A,
    B,
    C,
    D,
}

impl AlphaExpectancyGrade {
    pub fn label(self) -> &'static str {
        match self {
            AlphaExpectancyGrade::S => "S",
            AlphaExpectancyGrade::A => "A",
            AlphaExpectancyGrade::B => "B",
            AlphaExpectancyGrade::C => "C",
            AlphaExpectancyGrade::D => "D",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AlphaSignal {
    pub rule_id: AlphaRuleId,
    pub rule_label: String,
    pub direction: MarketDirection,
    pub score: u32,
    pub expectancy_grade: AlphaExpectancyGrade,
    pub win_rate: f64,
    pub expectancy_r: f64,
    pub risk_bps: f64,
    pub payout_r: f64,
    pub max_hold_minutes: usize,
    pub matched: bool,
    pub reasons: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AlphaCandidate {
    pub rule_id: AlphaRuleId,
    pub rule_label: String,
    pub direction: MarketDirection,
    pub matched: bool,
    pub score: u32,
    pub expectancy_grade: AlphaExpectancyGrade,
    pub win_rate: f64,
    pub expectancy_r: f64,
    pub risk_bps: f64,
    pub payout_r: f64,
    pub max_hold_minutes: usize,
    pub reasons: Vec<String>,
    pub blockers: Vec<String>,
}

impl AlphaCandidate {
    pub fn into_signal(self) -> Option<AlphaSignal> {
        if !self.matched {
            return None;
        }
        Some(AlphaSignal {
            rule_id: self.rule_id,
            rule_label: self.rule_label,
            direction: self.direction,
            score: self.score,
            expectancy_grade: self.expectancy_grade,
            win_rate: self.win_rate,
            expectancy_r: self.expectancy_r,
            risk_bps: self.risk_bps,
            payout_r: self.payout_r,
            max_hold_minutes: self.max_hold_minutes,
            matched: true,
            reasons: self.reasons,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AlphaLiquidityConfirmation {
    pub confirmed: bool,
    pub score: u32,
    pub data_confidence: DataConfidence,
    pub execution_grade: bool,
    pub cvd_trend: Option<CvdTrend>,
    pub depth_pressure: Option<DepthPressure>,
    pub supportive_wall_quality: Option<WallQuality>,
    pub blockers: Vec<String>,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AlphaPositionPlan {
    pub entry_price: f64,
    pub entry_zone_low: f64,
    pub entry_zone_high: f64,
    pub stop_loss: f64,
    pub take_profit: f64,
    pub max_hold_minutes: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AlphaDecision {
    pub signal: AlphaSignal,
    pub liquidity: Option<AlphaLiquidityConfirmation>,
    pub plan: Option<AlphaPositionPlan>,
    pub shadow_only: bool,
    pub execution_allowed: bool,
    pub blockers: Vec<String>,
}

impl AlphaDecision {
    pub fn from_signal(signal: AlphaSignal) -> Self {
        Self {
            signal,
            liquidity: None,
            plan: None,
            shadow_only: true,
            execution_allowed: false,
            blockers: vec!["waiting for alpha liquidity confirmation".to_string()],
        }
    }

    pub fn with_liquidity(
        mut self,
        liquidity: AlphaLiquidityConfirmation,
        current_price: f64,
    ) -> Self {
        self.plan = Some(build_alpha_position_plan(&self.signal, current_price));
        self.blockers = liquidity.blockers.clone();
        self.execution_allowed = false;
        self.shadow_only = true;
        self.liquidity = Some(liquidity);
        self
    }
}

pub fn build_alpha_position_plan(signal: &AlphaSignal, current_price: f64) -> AlphaPositionPlan {
    let risk = signal.risk_bps / 10_000.0;
    let reward = risk * signal.payout_r;
    let entry_band = current_price * 0.0003;
    match signal.direction {
        MarketDirection::Long => AlphaPositionPlan {
            entry_price: current_price,
            entry_zone_low: current_price - entry_band,
            entry_zone_high: current_price + entry_band,
            stop_loss: current_price * (1.0 - risk),
            take_profit: current_price * (1.0 + reward),
            max_hold_minutes: signal.max_hold_minutes,
        },
        MarketDirection::Short => AlphaPositionPlan {
            entry_price: current_price,
            entry_zone_low: current_price - entry_band,
            entry_zone_high: current_price + entry_band,
            stop_loss: current_price * (1.0 + risk),
            take_profit: current_price * (1.0 - reward),
            max_hold_minutes: signal.max_hold_minutes,
        },
        MarketDirection::Range => AlphaPositionPlan {
            entry_price: current_price,
            entry_zone_low: current_price,
            entry_zone_high: current_price,
            stop_loss: current_price,
            take_profit: current_price,
            max_hold_minutes: signal.max_hold_minutes,
        },
    }
}

pub fn evaluate_alpha_signal(features: &FeatureSnapshot) -> Option<AlphaSignal> {
    select_alpha_signal(evaluate_alpha_candidates(features))
}

pub fn evaluate_alpha_candidates(features: &FeatureSnapshot) -> Vec<AlphaCandidate> {
    vec![
        alpha_candidate(
            AlphaRuleId::R2lHqPbDeep,
            MarketDirection::Long,
            13.0,
            10,
            features,
            matches_primary_long(features),
            vec![
                "realtime long alpha".into(),
                "high-quality deep EMA/Supertrend pullback reclaimed EMA7".into(),
            ],
            unmatched_blockers(
                features,
                &[
                    (
                        "high quality: fakeout>=0.50 and wick<=0.45",
                        high_quality(features),
                    ),
                    ("long 35K bias", long_bias(features)),
                    (
                        "deep EMA/Supertrend pullback reclaimed EMA7",
                        deep_pullback_reclaim(&features.pullback),
                    ),
                ],
            ),
        ),
        alpha_candidate(
            AlphaRuleId::R2lPbDeep,
            MarketDirection::Long,
            12.0,
            10,
            features,
            matches_deep_pullback_long(features),
            vec![
                "realtime long alpha".into(),
                "deep EMA/Supertrend pullback reclaimed EMA7".into(),
            ],
            unmatched_blockers(
                features,
                &[
                    ("long 35K bias", long_bias(features)),
                    (
                        "deep EMA/Supertrend pullback reclaimed EMA7",
                        deep_pullback_reclaim(&features.pullback),
                    ),
                ],
            ),
        ),
        alpha_candidate(
            AlphaRuleId::R2lStFar,
            MarketDirection::Long,
            13.0,
            10,
            features,
            matches_supertrend_far_long(features),
            vec![
                "realtime long alpha".into(),
                "1m/5m Supertrend aligned with far distance".into(),
            ],
            unmatched_blockers(
                features,
                &[
                    ("long 35K bias", long_bias(features)),
                    (
                        "1m Supertrend long",
                        features.supertrend_1m.direction == MarketDirection::Long,
                    ),
                    (
                        "5m Supertrend long",
                        features.supertrend_5m.direction == MarketDirection::Long,
                    ),
                    (
                        "Supertrend distance >25bps",
                        min_supertrend_distance_bps(features)
                            .is_some_and(|distance| distance > 25.0),
                    ),
                ],
            ),
        ),
        alpha_candidate(
            AlphaRuleId::R2sHq,
            MarketDirection::Short,
            12.0,
            10,
            features,
            matches_high_quality_short(features),
            vec![
                "realtime high-quality short alpha".into(),
                "short pullback first confirmation".into(),
            ],
            unmatched_blockers(
                features,
                &[
                    (
                        "high quality: fakeout>=0.50 and wick<=0.45",
                        high_quality(features),
                    ),
                    ("short 35K bias", short_bias(features)),
                    (
                        "1m Supertrend short",
                        features.supertrend_1m.direction == MarketDirection::Short,
                    ),
                    (
                        "5m Supertrend short",
                        features.supertrend_5m.direction == MarketDirection::Short,
                    ),
                    (
                        "short pullback confirmation first",
                        short_pullback_confirmation_first(features),
                    ),
                ],
            ),
        ),
    ]
}

pub fn select_best_alpha_decision(
    candidates: &[AlphaCandidate],
    snapshot: &LiquidityApiSnapshotV1,
    current_price: f64,
    strategy_ready: bool,
) -> Option<AlphaDecision> {
    candidates
        .iter()
        .filter(|candidate| candidate.matched)
        .filter_map(|candidate| {
            let probe_signal = candidate.clone().into_signal()?;
            let confirmation = confirm_alpha_liquidity(&probe_signal, snapshot);
            let candidate = apply_liquidity_expectancy(candidate, &confirmation);
            let signal = candidate.clone().into_signal()?;
            let mut decision =
                AlphaDecision::from_signal(signal).with_liquidity(confirmation, current_price);
            if !strategy_ready {
                decision
                    .blockers
                    .push("strategy data health is not ready".to_string());
            }
            Some((alpha_decision_rank(candidate.score, &decision), decision))
        })
        .max_by_key(|(rank, _)| *rank)
        .map(|(_, decision)| decision)
}

fn alpha_decision_rank(base_score: u32, decision: &AlphaDecision) -> u32 {
    let liquidity_bonus = decision
        .liquidity
        .as_ref()
        .is_some_and(|liquidity| liquidity.confirmed) as u32
        * 1_000;
    liquidity_bonus + base_score
}

fn select_alpha_signal(candidates: Vec<AlphaCandidate>) -> Option<AlphaSignal> {
    candidates
        .into_iter()
        .filter(|candidate| candidate.matched)
        .max_by_key(|candidate| candidate.score)
        .and_then(AlphaCandidate::into_signal)
}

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
        confirmed: blockers.is_empty() && score >= 60,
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
    payload: &crate::liquidity::service::contracts::LiquiditySnapshotPayloadV1,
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

fn alpha_candidate(
    rule_id: AlphaRuleId,
    direction: MarketDirection,
    risk_bps: f64,
    max_hold_minutes: usize,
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
        risk_bps,
        payout_r: 0.8,
        max_hold_minutes,
        reasons,
        blockers: if matched { Vec::new() } else { blockers },
    }
}

fn apply_liquidity_expectancy(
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
            AlphaRuleId::R2sHq => {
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
    if matches!(rule_id, AlphaRuleId::R2lHqPbDeep | AlphaRuleId::R2lPbDeep) {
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
        AlphaRuleId::R2lPbDeep => (0.688, 0.239),
        AlphaRuleId::R2lStFar => (0.693, 0.248),
        AlphaRuleId::R2sHq => (0.760, 0.408),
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

fn unmatched_blockers(_features: &FeatureSnapshot, checks: &[(&str, bool)]) -> Vec<String> {
    checks
        .iter()
        .filter_map(|(label, passed)| (!*passed).then(|| format!("missing {label}")))
        .collect()
}

fn high_quality(features: &FeatureSnapshot) -> bool {
    features.fakeout_rate >= 0.5 && features.wick_noise <= 0.45
}

fn long_bias(features: &FeatureSnapshot) -> bool {
    features.kline_structure.ready
        && features.kline_structure.bias == KlineStructureBias::Long
        && matches!(
            features.kline_structure.setup,
            KlineStructureSetup::LongContinuation | KlineStructureSetup::LongSweepReclaim
        )
}

fn short_bias(features: &FeatureSnapshot) -> bool {
    features.kline_structure.ready
        && features.kline_structure.bias == KlineStructureBias::Short
        && matches!(
            features.kline_structure.setup,
            KlineStructureSetup::ShortContinuation | KlineStructureSetup::ShortSweepRejection
        )
}

fn matches_primary_long(features: &FeatureSnapshot) -> bool {
    high_quality(features) && matches_deep_pullback_long(features)
}

fn matches_deep_pullback_long(features: &FeatureSnapshot) -> bool {
    long_bias(features) && deep_pullback_reclaim(&features.pullback)
}

fn deep_pullback_reclaim(pullback: &PullbackSnapshot) -> bool {
    pullback.ready
        && pullback.ema_stack_direction == MarketDirection::Long
        && pullback.depth_bps.is_some_and(|depth| depth > 35.0)
        && pullback.touched_ema25
        && pullback.touched_supertrend
        && pullback.reclaimed_ema7
}

fn matches_supertrend_far_long(features: &FeatureSnapshot) -> bool {
    long_bias(features)
        && features.supertrend_1m.direction == MarketDirection::Long
        && features.supertrend_5m.direction == MarketDirection::Long
        && min_supertrend_distance_bps(features).is_some_and(|distance| distance > 25.0)
}

fn matches_high_quality_short(features: &FeatureSnapshot) -> bool {
    short_bias(features)
        && high_quality(features)
        && features.supertrend_1m.direction == MarketDirection::Short
        && features.supertrend_5m.direction == MarketDirection::Short
        && short_pullback_confirmation_first(features)
}

fn short_pullback_confirmation_first(features: &FeatureSnapshot) -> bool {
    features.pullback.ready
        && features.pullback.ema_stack_direction == MarketDirection::Short
        && features.pullback.confirmation_bars_after_touch == 1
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
