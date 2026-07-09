use serde::{Deserialize, Serialize};

use std::collections::BTreeMap;

use crate::{
    config::{AlphaConfig, AlphaRuleStage},
    risk_report::{StrategyOutcome, StrategyRiskMetrics, calculate_strategy_risk_metrics},
};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum AlphaStage {
    Research,
    Paper,
    Live,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AlphaGovernanceState {
    pub rule_id: String,
    pub stage: AlphaStage,
    pub consecutive_failures: usize,
}

impl AlphaGovernanceState {
    pub fn live(rule_id: impl Into<String>) -> Self {
        Self {
            rule_id: rule_id.into(),
            stage: AlphaStage::Live,
            consecutive_failures: 0,
        }
    }

    pub fn with_consecutive_failures(mut self, failures: usize) -> Self {
        self.consecutive_failures = failures;
        self
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GovernanceThresholds {
    pub min_samples: usize,
    pub min_win_rate: f64,
    pub min_expectancy_r: f64,
    pub max_losing_streak: usize,
    pub demote_after_failures: usize,
}

impl GovernanceThresholds {
    pub fn strict() -> Self {
        Self {
            min_samples: 80,
            min_win_rate: 0.65,
            min_expectancy_r: 0.12,
            max_losing_streak: 5,
            demote_after_failures: 2,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum AlphaGovernanceDecision {
    Keep,
    Watch,
    DemoteToPaper,
    DemoteToResearch,
    InsufficientSamples,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AlphaGovernanceAssessment {
    pub rule_id: String,
    pub stage: AlphaStage,
    pub decision: AlphaGovernanceDecision,
    pub consecutive_failures: usize,
    pub reasons: Vec<String>,
}

pub fn assess_rule_governance(
    state: &AlphaGovernanceState,
    metrics: &StrategyRiskMetrics,
    thresholds: &GovernanceThresholds,
) -> AlphaGovernanceAssessment {
    let mut reasons = Vec::new();
    if metrics.samples < thresholds.min_samples {
        reasons.push(format!(
            "samples {} < {}",
            metrics.samples, thresholds.min_samples
        ));
        return AlphaGovernanceAssessment {
            rule_id: state.rule_id.clone(),
            stage: state.stage,
            decision: AlphaGovernanceDecision::InsufficientSamples,
            consecutive_failures: state.consecutive_failures,
            reasons,
        };
    }

    if metrics.win_rate < thresholds.min_win_rate {
        reasons.push(format!(
            "win rate {:.1}% < {:.1}%",
            metrics.win_rate * 100.0,
            thresholds.min_win_rate * 100.0
        ));
    }
    if metrics.expectancy_r < thresholds.min_expectancy_r {
        reasons.push(format!(
            "expectancy {:+.3}R < {:+.3}R",
            metrics.expectancy_r, thresholds.min_expectancy_r
        ));
    }
    if metrics.max_losing_streak > thresholds.max_losing_streak {
        reasons.push(format!(
            "max losing streak {} > {}",
            metrics.max_losing_streak, thresholds.max_losing_streak
        ));
    }

    let failed = !reasons.is_empty();
    let consecutive_failures = if failed {
        state.consecutive_failures + 1
    } else {
        0
    };
    let decision = if !failed {
        AlphaGovernanceDecision::Keep
    } else if consecutive_failures >= thresholds.demote_after_failures {
        match state.stage {
            AlphaStage::Live => AlphaGovernanceDecision::DemoteToPaper,
            AlphaStage::Paper => AlphaGovernanceDecision::DemoteToResearch,
            AlphaStage::Research => AlphaGovernanceDecision::Watch,
        }
    } else {
        AlphaGovernanceDecision::Watch
    };

    AlphaGovernanceAssessment {
        rule_id: state.rule_id.clone(),
        stage: state.stage,
        decision,
        consecutive_failures,
        reasons,
    }
}

pub fn format_governance_evaluation(
    alpha_config: &AlphaConfig,
    outcomes: &[StrategyOutcome],
    thresholds: &GovernanceThresholds,
) -> String {
    let mut by_rule = BTreeMap::<String, Vec<StrategyOutcome>>::new();
    for outcome in outcomes {
        by_rule
            .entry(outcome.rule_id.clone())
            .or_default()
            .push(outcome.clone());
    }

    let mut labels = alpha_config.active_rule_labels();
    labels.extend(alpha_config.research_rule_labels());
    for label in by_rule.keys() {
        if !labels.iter().any(|existing| existing == label) {
            labels.push(label.clone());
        }
    }
    labels.dedup();

    let mut output = String::new();
    output.push_str("Alpha治理评估\n");
    if labels.is_empty() {
        output.push_str("  无 Alpha 规则或纸面样本\n");
        return output;
    }

    for label in labels {
        let stage = alpha_config
            .stage_for_label(&label)
            .map(AlphaStage::from)
            .unwrap_or(AlphaStage::Research);
        let rule_outcomes = by_rule.remove(&label).unwrap_or_default();
        let metrics = calculate_strategy_risk_metrics(&label, &rule_outcomes);
        let state = AlphaGovernanceState {
            rule_id: label.clone(),
            stage,
            consecutive_failures: 0,
        };
        let assessment = assess_rule_governance(&state, &metrics, thresholds);
        output.push_str(&format!(
            "  {} | stage={:?} n={} win={:.1}% exp={:+.3}R streak={} => {:?}",
            label,
            stage,
            metrics.samples,
            metrics.win_rate * 100.0,
            metrics.expectancy_r,
            metrics.max_losing_streak,
            assessment.decision
        ));
        if !assessment.reasons.is_empty() {
            output.push_str(&format!(" | {}", assessment.reasons.join("; ")));
        }
        output.push('\n');
    }
    output
}

impl From<AlphaRuleStage> for AlphaStage {
    fn from(value: AlphaRuleStage) -> Self {
        match value {
            AlphaRuleStage::Live => AlphaStage::Live,
            AlphaRuleStage::Paper => AlphaStage::Paper,
            AlphaRuleStage::Research => AlphaStage::Research,
        }
    }
}
