use serde::{Deserialize, Serialize};

use crate::{
    liquidity::domain::types::{CvdTrend, DepthPressure},
    types::{MarketDecision, MarketDirection},
};

use super::{
    AlphaDecision, AlphaTimingAssessment, RetailTrapAssessment, RetailTrapSide,
    assess_alpha_timing, assess_retail_trap,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AlphaFinalAssessment {
    pub final_score: u32,
    pub final_grade: AlphaFinalGrade,
    pub conclusion: String,
    pub alpha_score: u32,
    pub position_score: u32,
    pub liquidity_score: u32,
    pub timing: AlphaTimingAssessment,
    pub retail_trap: RetailTrapAssessment,
    pub soft_adjustment: i32,
    pub soft_factors: Vec<String>,
    pub blockers: Vec<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
pub enum AlphaFinalGrade {
    S,
    A,
    AMinus,
    B,
    C,
    D,
}

impl AlphaFinalGrade {
    pub fn label(self) -> &'static str {
        match self {
            AlphaFinalGrade::S => "S",
            AlphaFinalGrade::A => "A",
            AlphaFinalGrade::AMinus => "A-",
            AlphaFinalGrade::B => "B",
            AlphaFinalGrade::C => "C",
            AlphaFinalGrade::D => "D",
        }
    }
}

pub fn assess_alpha_decision(
    decision: &MarketDecision,
    alpha: &AlphaDecision,
) -> AlphaFinalAssessment {
    let alpha_score = alpha.signal.score.min(100);
    let timing = assess_alpha_timing(decision, alpha);
    let position_score = timing.score;
    let liquidity_score = alpha
        .liquidity
        .as_ref()
        .map(|liquidity| liquidity.score.min(100))
        .unwrap_or(0);
    let (soft_adjustment, soft_factors) = alpha_soft_adjustment(decision, alpha);
    let retail_trap = assess_retail_trap(decision);
    let (retail_adjustment, retail_factors) = retail_trap_soft_adjustment(alpha, &retail_trap);
    let soft_adjustment = (soft_adjustment + retail_adjustment).clamp(-10, 10);
    let mut soft_factors = soft_factors;
    soft_factors.extend(retail_factors);
    let soft_factors = dedup_keep_order(soft_factors);
    let weighted_score = alpha_score as f64 * 0.55
        + position_score as f64 * 0.20
        + liquidity_score as f64 * 0.20
        + soft_adjustment as f64;
    let final_score = weighted_score.round().clamp(0.0, 100.0) as u32;
    let final_grade = final_grade(final_score);
    let mut blockers = alpha.blockers.clone();
    if timing.hard_block {
        blockers.push(format!(
            "时机={}: {}",
            timing.label,
            timing.reasons.join("；")
        ));
    }
    let liquidity_confirmed = alpha
        .liquidity
        .as_ref()
        .is_some_and(|liquidity| liquidity.confirmed);
    let conclusion = final_conclusion(final_grade, liquidity_confirmed, &blockers);

    AlphaFinalAssessment {
        final_score,
        final_grade,
        conclusion,
        alpha_score,
        position_score,
        liquidity_score,
        timing,
        retail_trap,
        soft_adjustment,
        soft_factors,
        blockers,
    }
}

fn final_grade(score: u32) -> AlphaFinalGrade {
    match score {
        90..=100 => AlphaFinalGrade::S,
        80..=89 => AlphaFinalGrade::A,
        70..=79 => AlphaFinalGrade::AMinus,
        60..=69 => AlphaFinalGrade::B,
        40..=59 => AlphaFinalGrade::C,
        _ => AlphaFinalGrade::D,
    }
}

fn final_conclusion(
    grade: AlphaFinalGrade,
    liquidity_confirmed: bool,
    blockers: &[String],
) -> String {
    if matches!(grade, AlphaFinalGrade::S | AlphaFinalGrade::A)
        && liquidity_confirmed
        && blockers.is_empty()
    {
        "可纸面登记；真实开仓观察".to_string()
    } else if matches!(
        grade,
        AlphaFinalGrade::S | AlphaFinalGrade::A | AlphaFinalGrade::AMinus
    ) {
        "观察优先；等待卡点解除".to_string()
    } else if grade == AlphaFinalGrade::B {
        "候选观察；不登记".to_string()
    } else {
        "过滤".to_string()
    }
}

fn alpha_soft_adjustment(decision: &MarketDecision, alpha: &AlphaDecision) -> (i32, Vec<String>) {
    let mut adjustment = 0_i32;
    let mut factors = Vec::new();
    if let Some(liquidity) = alpha.liquidity.as_ref() {
        match (alpha.signal.direction, liquidity.cvd_trend) {
            (MarketDirection::Long, Some(CvdTrend::Up))
            | (MarketDirection::Short, Some(CvdTrend::Down)) => {
                adjustment += 3;
                factors.push("CVD顺向 +3".to_string());
            }
            (MarketDirection::Long, Some(CvdTrend::Down))
            | (MarketDirection::Short, Some(CvdTrend::Up)) => {
                adjustment -= 6;
                factors.push("CVD反向 -6".to_string());
            }
            _ => {}
        }
        match (alpha.signal.direction, liquidity.depth_pressure) {
            (MarketDirection::Long, Some(DepthPressure::BuyStrengthening))
            | (MarketDirection::Short, Some(DepthPressure::SellStrengthening)) => {
                adjustment += 3;
                factors.push("深度压力顺向 +3".to_string());
            }
            (MarketDirection::Long, Some(DepthPressure::SellStrengthening))
            | (MarketDirection::Short, Some(DepthPressure::BuyStrengthening)) => {
                adjustment -= 6;
                factors.push("深度压力反向 -6".to_string());
            }
            _ => {}
        }
        for note in &liquidity.notes {
            if note.contains("long liquidation supports short alpha") {
                adjustment += 4;
                factors.push("10m清算支持偏空 +4".to_string());
            } else if note.contains("volume profile supports") {
                adjustment += 4;
                factors.push("VP支持 +4".to_string());
            } else if note.contains("regional liquidity supports") {
                adjustment += 3;
                factors.push("区域流动性支持 +3".to_string());
            }
        }
        for blocker in &liquidity.blockers {
            if blocker.contains("short liquidation flow counters short alpha") {
                adjustment -= 10;
                factors.push("10m清算反向挤压 -10".to_string());
            } else if blocker.contains("volume profile blocks") {
                adjustment -= 8;
                factors.push("VP反向 -8".to_string());
            }
        }
    }
    for reason in &decision.reasons {
        if reason.contains("OI辅助数据过期") || reason.contains("OI辅助数据未接入") {
            factors.push("OI缺失/过期 0".to_string());
        }
    }
    (adjustment.clamp(-10, 10), dedup_keep_order(factors))
}

fn retail_trap_soft_adjustment(
    alpha: &AlphaDecision,
    retail_trap: &RetailTrapAssessment,
) -> (i32, Vec<String>) {
    match (alpha.signal.direction, retail_trap.dominant_side) {
        (MarketDirection::Short, RetailTrapSide::LowerLongLiquidation) => {
            (3, vec!["下方多头磁吸支持偏空 +3".to_string()])
        }
        (MarketDirection::Short, RetailTrapSide::UpperShortLiquidation) => {
            (-5, vec!["上方空头磁吸反向风险 -5".to_string()])
        }
        (MarketDirection::Long, RetailTrapSide::UpperShortLiquidation) => {
            (3, vec!["上方空头磁吸支持偏多 +3".to_string()])
        }
        (MarketDirection::Long, RetailTrapSide::LowerLongLiquidation) => {
            (-5, vec!["下方多头磁吸反向风险 -5".to_string()])
        }
        _ => (0, Vec::new()),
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
    use crate::{
        alpha::{
            AlphaExpectancyGrade, AlphaLiquidityConfirmation, AlphaPositionPlan, AlphaRuleId,
            AlphaSignal,
        },
        liquidity::domain::types::{DataConfidence, WallQuality},
        types::{
            AlertSeverity, DataHealth, FeatureSnapshot, KlineStructureSnapshot, MarketAdvice,
            MarketGrade, MarketState, OiState,
        },
    };

    #[test]
    fn final_assessment_keeps_oi_stale_as_zero_soft_factor() {
        let mut decision = market_decision();
        decision
            .reasons
            .push("OI辅助数据过期：age=500s>120s，不参与Alpha硬确认".to_string());
        let alpha = alpha_decision_with_liquidity(88, 90, Vec::new(), Vec::new());

        let assessment = assess_alpha_decision(&decision, &alpha);

        assert!(assessment.final_score >= 80);
        assert!(matches!(
            assessment.final_grade,
            AlphaFinalGrade::S | AlphaFinalGrade::A
        ));
        assert!(
            assessment
                .soft_factors
                .contains(&"OI缺失/过期 0".to_string())
        );
    }

    #[test]
    fn final_assessment_penalizes_counter_liquidation_flow() {
        let decision = market_decision();
        let alpha = alpha_decision_with_liquidity(
            88,
            90,
            vec!["short liquidation flow counters short alpha".to_string()],
            Vec::new(),
        );

        let assessment = assess_alpha_decision(&decision, &alpha);

        assert!(assessment.soft_adjustment < 0);
        assert!(
            assessment
                .soft_factors
                .contains(&"10m清算反向挤压 -10".to_string())
        );
        assert!(assessment.final_score < 90);
    }

    fn market_decision() -> MarketDecision {
        MarketDecision {
            ts: 1_000,
            window_start: 0,
            scan_minute: 5,
            data_health: DataHealth::Ready,
            grade: MarketGrade::A,
            state: MarketState::TrendDown,
            direction: MarketDirection::Short,
            advice: MarketAdvice::NoTrade,
            severity: AlertSeverity::Info,
            score: 85,
            oi_state: OiState::Unknown,
            reasons: Vec::new(),
            alpha_decision: None,
            alpha_candidates: Vec::new(),
            alpha_window_event: None,
            alpha_triggered_now: Vec::new(),
            market_structure_context: None,
            liquidity_context: None,
            features: FeatureSnapshot {
                kline_structure: KlineStructureSnapshot {
                    position_in_range: Some(0.2),
                    ..KlineStructureSnapshot::default()
                },
                ..FeatureSnapshot::default()
            },
        }
    }

    fn alpha_decision_with_liquidity(
        signal_score: u32,
        liquidity_score: u32,
        liquidity_blockers: Vec<String>,
        liquidity_notes: Vec<String>,
    ) -> AlphaDecision {
        let signal = AlphaSignal {
            rule_id: AlphaRuleId::R2sHq,
            rule_label: AlphaRuleId::R2sHq.label().to_string(),
            direction: MarketDirection::Short,
            score: signal_score,
            expectancy_grade: AlphaExpectancyGrade::A,
            win_rate: 0.70,
            expectancy_r: 0.28,
            min_liquidity_score: 60,
            matched: true,
            reasons: vec!["test alpha".to_string()],
        };
        let liquidity = AlphaLiquidityConfirmation {
            confirmed: liquidity_blockers.is_empty(),
            score: liquidity_score,
            data_confidence: DataConfidence::High,
            execution_grade: true,
            cvd_trend: Some(CvdTrend::Down),
            depth_pressure: Some(DepthPressure::SellStrengthening),
            supportive_wall_interpretation_v2: Some(
                trading_core::liquidity_wall_v2::WallInterpretationV2::AbsorbingLiquidity,
            ),
            supportive_wall_quality: Some(WallQuality::Absorbing),
            blockers: liquidity_blockers,
            notes: liquidity_notes,
        };
        let plan = AlphaPositionPlan {
            entry_price: 100.0,
            entry_zone_low: 99.0,
            entry_zone_high: 101.0,
        };
        AlphaDecision {
            signal,
            liquidity: Some(liquidity.clone()),
            plan: Some(plan),
            shadow_only: true,
            execution_allowed: false,
            blockers: liquidity.blockers,
        }
    }
}
