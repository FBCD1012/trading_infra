use crate::types::MarketDirection;

use super::super::{
    metadata::default_rule_config,
    rule::{
        AlphaContext, AlphaRule, AlphaRuleConfig, alpha_candidate, dynamic_short_continuation,
        matches_supertrend_far_short, min_supertrend_distance_bps, not_deep_35k_lower_edge_chase,
        not_late_window_chase, short_bias, unmatched_blockers,
    },
    types::{AlphaCandidate, AlphaRuleId},
};

pub struct R2sStFarRule {
    config: AlphaRuleConfig,
}

impl R2sStFarRule {
    pub fn new(config: AlphaRuleConfig) -> Self {
        Self { config }
    }
}

impl Default for R2sStFarRule {
    fn default() -> Self {
        Self::new(default_rule_config(AlphaRuleId::R2sStFar))
    }
}

impl AlphaRule for R2sStFarRule {
    fn id(&self) -> AlphaRuleId {
        AlphaRuleId::R2sStFar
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
            matches_supertrend_far_short(features),
            vec![
                "realtime short continuation alpha".into(),
                "1m/5m Supertrend short with far distance".into(),
            ],
            unmatched_blockers(
                features,
                &[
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
                        "Supertrend distance >25bps",
                        min_supertrend_distance_bps(features)
                            .is_some_and(|distance| distance > 25.0),
                    ),
                    (
                        "dynamic short continuation",
                        dynamic_short_continuation(features),
                    ),
                    ("not late-window chase", not_late_window_chase(features)),
                    (
                        "not deep 35K lower-edge chase",
                        not_deep_35k_lower_edge_chase(features),
                    ),
                ],
            ),
        )
    }
}
