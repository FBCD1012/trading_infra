use crate::types::{MarketDirection, WavePattern};

use super::super::{
    metadata::default_rule_config,
    rule::{AlphaContext, AlphaRule, AlphaRuleConfig, alpha_candidate, unmatched_blockers},
    types::{AlphaCandidate, AlphaRuleId},
};

pub struct E3rLongRule {
    config: AlphaRuleConfig,
}

impl E3rLongRule {
    pub fn new(config: AlphaRuleConfig) -> Self {
        Self { config }
    }
}

impl Default for E3rLongRule {
    fn default() -> Self {
        Self::new(default_rule_config(AlphaRuleId::E3rLong))
    }
}

impl AlphaRule for E3rLongRule {
    fn id(&self) -> AlphaRuleId {
        AlphaRuleId::E3rLong
    }

    fn direction(&self) -> MarketDirection {
        MarketDirection::Long
    }

    fn config(&self) -> AlphaRuleConfig {
        self.config
    }

    fn evaluate(&self, context: &AlphaContext<'_>) -> AlphaCandidate {
        let features = context.features;
        let matched = features.wave_structure.pattern == WavePattern::ThreePushPullbackLong
            && features.wave_structure.sentiment_score >= 65;
        alpha_candidate(
            self.id(),
            self.direction(),
            self.config(),
            features,
            matched,
            vec![
                "three-push pullback long alpha".into(),
                "wave sentiment confirms long".into(),
            ],
            unmatched_blockers(
                features,
                &[
                    (
                        "three-push pullback long pattern",
                        features.wave_structure.pattern == WavePattern::ThreePushPullbackLong,
                    ),
                    (
                        "wave sentiment >=65",
                        features.wave_structure.sentiment_score >= 65,
                    ),
                ],
            ),
        )
    }
}
