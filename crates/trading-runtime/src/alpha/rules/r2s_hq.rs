use crate::types::MarketDirection;

use super::super::{
    metadata::default_rule_config,
    rule::{
        AlphaContext, AlphaRule, AlphaRuleConfig, alpha_candidate, five_minute_flow_not_long,
        high_quality, matches_high_quality_short, not_extended_35k_lower_edge_chase, short_bias,
        short_pullback_confirmation_first, unmatched_blockers,
    },
    types::{AlphaCandidate, AlphaRuleId},
};

pub struct R2sHqRule {
    config: AlphaRuleConfig,
}

impl R2sHqRule {
    pub fn new(config: AlphaRuleConfig) -> Self {
        Self { config }
    }
}

impl Default for R2sHqRule {
    fn default() -> Self {
        Self::new(default_rule_config(AlphaRuleId::R2sHq))
    }
}

impl AlphaRule for R2sHqRule {
    fn id(&self) -> AlphaRuleId {
        AlphaRuleId::R2sHq
    }

    fn direction(&self) -> MarketDirection {
        MarketDirection::Short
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
            matches_high_quality_short(features),
            vec![
                "realtime high-quality short alpha".into(),
                "short pullback first confirmation".into(),
            ],
            unmatched_blockers(
                features,
                &[
                    (
                        "high quality: fakeout>=0.50 and wick<=0.45",
                        high_quality(features),
                    ),
                    ("short 35K bias", short_bias(features)),
                    (
                        "1m Supertrend short",
                        features.supertrend_1m.direction == MarketDirection::Short,
                    ),
                    (
                        "5m Supertrend short",
                        features.supertrend_5m.direction == MarketDirection::Short,
                    ),
                    (
                        "short pullback confirmation first",
                        short_pullback_confirmation_first(features),
                    ),
                    ("5m flow not long", five_minute_flow_not_long(features)),
                    (
                        "not extended 35K lower-edge chase",
                        not_extended_35k_lower_edge_chase(features),
                    ),
                ],
            ),
        )
    }
}
