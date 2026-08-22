use crate::types::{MarketDirection, StaircasePhase};

use super::super::{
    metadata::default_rule_config,
    rule::{AlphaContext, AlphaRule, AlphaRuleConfig, alpha_candidate, unmatched_blockers},
    types::{AlphaCandidate, AlphaRuleId},
};

pub struct SseLongContRule {
    config: AlphaRuleConfig,
}

impl SseLongContRule {
    pub fn new(config: AlphaRuleConfig) -> Self {
        Self { config }
    }
}

impl Default for SseLongContRule {
    fn default() -> Self {
        Self::new(default_rule_config(AlphaRuleId::SseLongCont))
    }
}

impl AlphaRule for SseLongContRule {
    fn id(&self) -> AlphaRuleId {
        AlphaRuleId::SseLongCont
    }

    fn direction(&self) -> MarketDirection {
        MarketDirection::Long
    }

    fn config(&self) -> AlphaRuleConfig {
        self.config
    }

    fn evaluate(&self, context: &AlphaContext<'_>) -> AlphaCandidate {
        let staircase = &context.features.staircase;
        let controlled_pullback = staircase
            .pullback_retrace
            .is_some_and(|value| (0.02..=0.18).contains(&value));
        let compact_base = (1..=8).contains(&staircase.base_bars);
        let matched = staircase.ready
            && staircase.phase == StaircasePhase::Continuation
            && staircase.push_count >= 3
            && staircase.rising_low_count >= 2
            && controlled_pullback
            && compact_base
            && staircase.quality_score >= 60;
        alpha_candidate(
            self.id(),
            self.direction(),
            self.config(),
            context.features,
            matched,
            vec![
                "rising staircase continuation".into(),
                "controlled pullback holds last base".into(),
            ],
            unmatched_blockers(
                context.features,
                &[
                    ("staircase ready", staircase.ready),
                    (
                        "continuation phase",
                        staircase.phase == StaircasePhase::Continuation,
                    ),
                    ("at least three rising pushes", staircase.push_count >= 3),
                    ("at least two rising lows", staircase.rising_low_count >= 2),
                    ("controlled 2%-18% retrace", controlled_pullback),
                    ("compact 1-8 bar base", compact_base),
                    ("staircase quality >=60", staircase.quality_score >= 60),
                ],
            ),
        )
    }
}
