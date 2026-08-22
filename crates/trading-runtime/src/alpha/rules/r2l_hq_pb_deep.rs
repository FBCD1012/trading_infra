use crate::types::MarketDirection;

use super::super::{
    metadata::default_rule_config,
    rule::{
        AlphaContext, AlphaRule, AlphaRuleConfig, alpha_candidate, deep_pullback_reclaim,
        high_quality, long_bias, matches_primary_long, unmatched_blockers,
    },
    types::{AlphaCandidate, AlphaRuleId},
};

pub struct R2lHqPbDeepRule {
    config: AlphaRuleConfig,
}

impl R2lHqPbDeepRule {
    pub fn new(config: AlphaRuleConfig) -> Self {
        Self { config }
    }
}

impl Default for R2lHqPbDeepRule {
    fn default() -> Self {
        Self::new(default_rule_config(AlphaRuleId::R2lHqPbDeep))
    }
}

impl AlphaRule for R2lHqPbDeepRule {
    fn id(&self) -> AlphaRuleId {
        AlphaRuleId::R2lHqPbDeep
    }

    fn direction(&self) -> MarketDirection {
        MarketDirection::Long
    }

    fn config(&self) -> AlphaRuleConfig {
        self.config
    }

    fn evaluate(&self, context: &AlphaContext<'_>) -> AlphaCandidate {
        let features = context.features;
        alpha_candidate(
            self.id(),
            self.direction(),
            self.config(),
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
        )
    }
}
