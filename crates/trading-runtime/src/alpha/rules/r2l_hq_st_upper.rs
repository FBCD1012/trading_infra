use crate::types::MarketDirection;

use super::super::{
    metadata::default_rule_config,
    rule::{
        AlphaContext, AlphaRule, AlphaRuleConfig, alpha_candidate, high_quality, long_bias,
        matches_high_quality_supertrend_upper_long, unmatched_blockers,
    },
    types::{AlphaCandidate, AlphaRuleId},
};

pub struct R2lHqStUpperRule {
    config: AlphaRuleConfig,
}

impl R2lHqStUpperRule {
    pub fn new(config: AlphaRuleConfig) -> Self {
        Self { config }
    }
}

impl Default for R2lHqStUpperRule {
    fn default() -> Self {
        Self::new(default_rule_config(AlphaRuleId::R2lHqStUpper))
    }
}

impl AlphaRule for R2lHqStUpperRule {
    fn id(&self) -> AlphaRuleId {
        AlphaRuleId::R2lHqStUpper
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
            matches_high_quality_supertrend_upper_long(features),
            vec![
                "research long alpha".into(),
                "high-quality continuation with 1m/5m Supertrend long in 35K upper range".into(),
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
                        "1m Supertrend long",
                        features.supertrend_1m.direction == MarketDirection::Long,
                    ),
                    (
                        "5m Supertrend long",
                        features.supertrend_5m.direction == MarketDirection::Long,
                    ),
                    (
                        "35K upper-quarter position",
                        features
                            .kline_structure
                            .position_in_range
                            .is_some_and(|position| position >= 0.75),
                    ),
                ],
            ),
        )
    }
}
