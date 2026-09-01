use crate::types::{FeatureSnapshot, MarketDirection};

use super::{
    metadata::AlphaRuleMetadata,
    types::{AlphaCandidate, AlphaRuleId},
};

pub(crate) use super::expectancy::{alpha_candidate, apply_liquidity_ranking};
pub(crate) use super::matchers::{
    dynamic_short_continuation, five_minute_flow_not_long, high_quality,
    matches_high_quality_short, matches_supertrend_far_short, min_supertrend_distance_bps,
    not_deep_35k_lower_edge_chase, not_extended_35k_lower_edge_chase, not_late_window_chase,
    short_bias, short_pullback_confirmation_first, unmatched_blockers,
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AlphaRuleConfig {
    pub min_liquidity_score: u32,
}

impl AlphaRuleConfig {
    pub const fn new() -> Self {
        Self {
            min_liquidity_score: 60,
        }
    }

    pub fn with_override(mut self, min_liquidity_score: Option<u32>) -> Self {
        if let Some(value) = min_liquidity_score {
            self.min_liquidity_score = value;
        }
        self
    }
}

pub struct AlphaContext<'a> {
    pub features: &'a FeatureSnapshot,
}

pub trait AlphaRule: Send + Sync {
    fn id(&self) -> AlphaRuleId;
    fn direction(&self) -> MarketDirection {
        super::metadata::alpha_rule_metadata(self.id()).direction
    }
    fn config(&self) -> AlphaRuleConfig;
    fn evaluate(&self, context: &AlphaContext<'_>) -> AlphaCandidate;

    fn label(&self) -> &'static str {
        self.id().label()
    }

    fn metadata(&self) -> AlphaRuleMetadata {
        super::metadata::alpha_rule_metadata(self.id()).with_config(self.config())
    }
}
