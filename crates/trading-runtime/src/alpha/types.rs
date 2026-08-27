use serde::{Deserialize, Serialize};
pub use trading_core::alpha_rule::AlphaRuleId;

use crate::types::{CvdTrend, DataConfidence, DepthPressure, MarketDirection, WallQuality};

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
    pub min_liquidity_score: u32,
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
    pub min_liquidity_score: u32,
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
            min_liquidity_score: self.min_liquidity_score,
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
    #[serde(default)]
    pub supportive_wall_interpretation_v2:
        Option<trading_core::liquidity_wall_v2::WallInterpretationV2>,
    /// Historical compatibility only. New runtime decisions do not populate it.
    #[serde(default)]
    pub supportive_wall_quality: Option<WallQuality>,
    pub blockers: Vec<String>,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AlphaPositionPlan {
    pub entry_price: f64,
    pub entry_zone_low: f64,
    pub entry_zone_high: f64,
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
        self.plan = Some(crate::alpha::build_alpha_position_plan(
            &self.signal,
            current_price,
        ));
        self.blockers = liquidity.blockers.clone();
        if liquidity.score < self.signal.min_liquidity_score {
            self.blockers.push(format!(
                "liquidity score {} below rule threshold {}",
                liquidity.score, self.signal.min_liquidity_score
            ));
        }
        self.execution_allowed = false;
        self.shadow_only = true;
        self.liquidity = Some(liquidity);
        self
    }
}
