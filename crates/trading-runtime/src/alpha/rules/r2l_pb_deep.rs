use crate::types::MarketDirection;

use super::super::{
    metadata::default_rule_config,
    rule::{
        AlphaContext, AlphaRule, AlphaRuleConfig, alpha_candidate, deep_pullback_reclaim,
        long_bias, matches_deep_pullback_long, unmatched_blockers,
    },
    types::{AlphaCandidate, AlphaRuleId},
};

pub struct R2lPbDeepRule {
    config: AlphaRuleConfig,
}

impl R2lPbDeepRule {
    pub fn new(config: AlphaRuleConfig) -> Self {
        Self { config }
    }
}

impl Default for R2lPbDeepRule {
    fn default() -> Self {
        Self::new(default_rule_config(AlphaRuleId::R2lPbDeep))
    }
}

impl AlphaRule for R2lPbDeepRule {
    fn id(&self) -> AlphaRuleId {
        AlphaRuleId::R2lPbDeep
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
        )
    }
}
