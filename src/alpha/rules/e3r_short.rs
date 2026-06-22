use crate::types::{MarketDirection, WavePattern};

use super::super::{
    metadata::default_rule_config,
    rule::{AlphaContext, AlphaRule, AlphaRuleConfig, alpha_candidate, unmatched_blockers},
    types::{AlphaCandidate, AlphaRuleId},
};

pub struct E3rShortRule {
    config: AlphaRuleConfig,
}

impl E3rShortRule {
    pub fn new(config: AlphaRuleConfig) -> Self {
        Self { config }
    }
}

impl Default for E3rShortRule {
    fn default() -> Self {
        Self::new(default_rule_config(AlphaRuleId::E3rShort))
    }
}

impl AlphaRule for E3rShortRule {
    fn id(&self) -> AlphaRuleId {
        AlphaRuleId::E3rShort
    }

    fn direction(&self) -> MarketDirection {
        MarketDirection::Short
    }

    fn config(&self) -> AlphaRuleConfig {
        self.config
    }

    fn evaluate(&self, context: &AlphaContext<'_>) -> AlphaCandidate {
        let features = context.features;
        let matched = features.wave_structure.pattern == WavePattern::ThreePushPullbackShort
            && features.wave_structure.sentiment_score >= 65;
        alpha_candidate(
            self.id(),
            self.direction(),
            self.config(),
            features,
            matched,
            vec![
                "three-push pullback short alpha".into(),
                "wave sentiment confirms short".into(),
            ],
            unmatched_blockers(
                features,
                &[
                    (
                        "three-push pullback short pattern",
                        features.wave_structure.pattern == WavePattern::ThreePushPullbackShort,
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
