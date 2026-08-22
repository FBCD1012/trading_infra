use crate::types::MarketDirection;

use super::super::{
    metadata::default_rule_config,
    rule::{
        AlphaContext, AlphaRule, AlphaRuleConfig, alpha_candidate, confirmed_pullback,
        deep_pullback_reclaim, high_quality, long_bias, matches_confirmed_deep_pullback_long,
        unmatched_blockers,
    },
    types::{AlphaCandidate, AlphaRuleId},
};

pub struct R2lHqPbDeepConfirmRule {
    config: AlphaRuleConfig,
}

impl R2lHqPbDeepConfirmRule {
    pub fn new(config: AlphaRuleConfig) -> Self {
        Self { config }
    }
}

impl Default for R2lHqPbDeepConfirmRule {
    fn default() -> Self {
        Self::new(default_rule_config(AlphaRuleId::R2lHqPbDeepConfirm))
    }
}

impl AlphaRule for R2lHqPbDeepConfirmRule {
    fn id(&self) -> AlphaRuleId {
        AlphaRuleId::R2lHqPbDeepConfirm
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
            matches_confirmed_deep_pullback_long(features),
            vec![
                "realtime confirmed long alpha".into(),
                "high-quality deep EMA/Supertrend pullback with confirmed reclaim".into(),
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
                    (
                        "pullback confirmation bars >=1",
                        confirmed_pullback(&features.pullback),
                    ),
                ],
            ),
        )
    }
}
