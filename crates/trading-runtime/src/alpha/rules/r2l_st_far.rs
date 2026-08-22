use crate::types::MarketDirection;

use super::super::{
    metadata::default_rule_config,
    rule::{
        AlphaContext, AlphaRule, AlphaRuleConfig, alpha_candidate, long_bias,
        matches_supertrend_far_long, min_supertrend_distance_bps, unmatched_blockers,
    },
    types::{AlphaCandidate, AlphaRuleId},
};

pub struct R2lStFarRule {
    config: AlphaRuleConfig,
}

impl R2lStFarRule {
    pub fn new(config: AlphaRuleConfig) -> Self {
        Self { config }
    }
}

impl Default for R2lStFarRule {
    fn default() -> Self {
        Self::new(default_rule_config(AlphaRuleId::R2lStFar))
    }
}

impl AlphaRule for R2lStFarRule {
    fn id(&self) -> AlphaRuleId {
        AlphaRuleId::R2lStFar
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
            matches_supertrend_far_long(features),
            vec![
                "realtime long alpha".into(),
                "1m/5m Supertrend aligned with far distance".into(),
            ],
            unmatched_blockers(
                features,
                &[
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
                        "Supertrend distance >25bps",
                        min_supertrend_distance_bps(features)
                            .is_some_and(|distance| distance > 25.0),
                    ),
                ],
            ),
        )
    }
}
