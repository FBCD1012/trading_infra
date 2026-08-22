use serde::{Deserialize, Serialize};

use crate::strategy_risk::StrategyRiskMetrics;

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
