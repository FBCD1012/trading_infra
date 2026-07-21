use std::{fmt, str::FromStr};

use serde::{Deserialize, Serialize};

use crate::types::{CvdTrend, DataConfidence, DepthPressure, MarketDirection, WallQuality};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum AlphaRuleId {
    E3rLong,
    E3rLongPbConfirm,
    E3rShort,
    E3rShortPbConfirm,
    R2lHqPbDeep,
    R2lHqPbDeepConfirm,
    R2lHqStUpper,
    R2lPbDeep,
    R2lStFar,
    MsrRevLong,
    R2sHq,
    R2sStFar,
    S2cShortOiDepthCvd,
    SseLongCont,
    SseShortBreak,
}

impl AlphaRuleId {
    pub fn label(self) -> &'static str {
        match self {
            AlphaRuleId::E3rLong => "E3R-LONG",
            AlphaRuleId::E3rLongPbConfirm => "E3R-LONG-PB-CONFIRM",
            AlphaRuleId::E3rShort => "E3R-SHORT",
            AlphaRuleId::E3rShortPbConfirm => "E3R-SHORT-PB-CONFIRM",
            AlphaRuleId::R2lHqPbDeep => "R2L-HQ-PB-DEEP",
            AlphaRuleId::R2lHqPbDeepConfirm => "R2L-HQ-PB-DEEP-CONFIRM",
            AlphaRuleId::R2lHqStUpper => "R2L-HQ-ST-UPPER",
            AlphaRuleId::R2lPbDeep => "R2L-PB-DEEP",
            AlphaRuleId::R2lStFar => "R2L-ST-FAR",
            AlphaRuleId::MsrRevLong => "MSR-REV-LONG",
            AlphaRuleId::R2sHq => "R2S-HQ",
            AlphaRuleId::R2sStFar => "R2S-ST-FAR",
            AlphaRuleId::S2cShortOiDepthCvd => "S2C-SHORT-OI-DEPTH-CVD",
            AlphaRuleId::SseLongCont => "SSE-LONG-CONT",
            AlphaRuleId::SseShortBreak => "SSE-SHORT-BREAK",
        }
    }

    pub fn default_order() -> [Self; 15] {
        [
            AlphaRuleId::E3rLong,
            AlphaRuleId::E3rLongPbConfirm,
            AlphaRuleId::E3rShort,
            AlphaRuleId::E3rShortPbConfirm,
            AlphaRuleId::R2lHqPbDeep,
            AlphaRuleId::R2lHqPbDeepConfirm,
            AlphaRuleId::R2lHqStUpper,
            AlphaRuleId::R2lPbDeep,
            AlphaRuleId::R2lStFar,
            AlphaRuleId::MsrRevLong,
            AlphaRuleId::R2sHq,
            AlphaRuleId::R2sStFar,
            AlphaRuleId::S2cShortOiDepthCvd,
            AlphaRuleId::SseLongCont,
            AlphaRuleId::SseShortBreak,
        ]
    }
}

impl fmt::Display for AlphaRuleId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

impl FromStr for AlphaRuleId {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let normalized = value.trim().to_ascii_uppercase();
        match normalized.as_str() {
            "E3R-LONG" | "E3R_LONG" => Ok(AlphaRuleId::E3rLong),
            "E3R-LONG-PB-CONFIRM" | "E3R_LONG_PB_CONFIRM" => Ok(AlphaRuleId::E3rLongPbConfirm),
            "E3R-SHORT" | "E3R_SHORT" => Ok(AlphaRuleId::E3rShort),
            "E3R-SHORT-PB-CONFIRM" | "E3R_SHORT_PB_CONFIRM" => Ok(AlphaRuleId::E3rShortPbConfirm),
            "R2L-HQ-PB-DEEP" | "R2L_HQ_PB_DEEP" => Ok(AlphaRuleId::R2lHqPbDeep),
            "R2L-HQ-PB-DEEP-CONFIRM" | "R2L_HQ_PB_DEEP_CONFIRM" => {
                Ok(AlphaRuleId::R2lHqPbDeepConfirm)
            }
            "R2L-HQ-ST-UPPER" | "R2L_HQ_ST_UPPER" => Ok(AlphaRuleId::R2lHqStUpper),
            "R2L-PB-DEEP" | "R2L_PB_DEEP" => Ok(AlphaRuleId::R2lPbDeep),
            "R2L-ST-FAR" | "R2L_ST_FAR" => Ok(AlphaRuleId::R2lStFar),
            "MSR-REV-LONG" | "MSR_REV_LONG" => Ok(AlphaRuleId::MsrRevLong),
            "R2S-HQ" | "R2S_HQ" => Ok(AlphaRuleId::R2sHq),
            "R2S-ST-FAR" | "R2S_ST_FAR" => Ok(AlphaRuleId::R2sStFar),
            "S2C-SHORT-OI-DEPTH-CVD" | "S2C_SHORT_OI_DEPTH_CVD" => {
                Ok(AlphaRuleId::S2cShortOiDepthCvd)
            }
            "SSE-LONG-CONT" | "SSE_LONG_CONT" => Ok(AlphaRuleId::SseLongCont),
            "SSE-SHORT-BREAK" | "SSE_SHORT_BREAK" => Ok(AlphaRuleId::SseShortBreak),
            _ => Err(format!("unknown alpha rule id: {value}")),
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
    pub risk_bps: f64,
    pub payout_r: f64,
    pub max_hold_minutes: usize,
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
            risk_bps: self.risk_bps,
            payout_r: self.payout_r,
            max_hold_minutes: self.max_hold_minutes,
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
