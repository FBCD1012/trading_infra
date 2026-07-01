use crate::types::{FeatureSnapshot, MarketDirection};

use super::{
    metadata::AlphaRuleMetadata,
    types::{AlphaCandidate, AlphaRuleId},
};

pub(crate) use super::expectancy::{alpha_candidate, apply_liquidity_expectancy};
pub(crate) use super::matchers::{
    confirmed_pullback, deep_pullback_reclaim, dynamic_short_continuation, features_session_bucket,
    five_minute_flow_not_long, high_quality, long_bias, matches_confirmed_deep_pullback_long,
    matches_deep_pullback_long, matches_e3r_long_pullback_confirm,
    matches_e3r_short_pullback_confirm, matches_high_quality_short,
    matches_high_quality_supertrend_upper_long, matches_primary_long, matches_supertrend_far_long,
    matches_supertrend_far_short, min_supertrend_distance_bps, not_deep_35k_lower_edge_chase,
    not_extended_35k_lower_edge_chase, not_late_window_chase, short_bias,
    short_pullback_confirmation_first, unmatched_blockers,
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AlphaRuleConfig {
    pub risk_bps: f64,
    pub max_hold_minutes: usize,
    pub min_liquidity_score: u32,
}

impl AlphaRuleConfig {
    pub const fn new(risk_bps: f64, max_hold_minutes: usize) -> Self {
        Self {
            risk_bps,
            max_hold_minutes,
            min_liquidity_score: 60,
        }
    }

    pub fn with_overrides(
        mut self,
        risk_bps: Option<f64>,
        max_hold_minutes: Option<usize>,
        min_liquidity_score: Option<u32>,
    ) -> Self {
        if let Some(value) = risk_bps {
            self.risk_bps = value;
        }
        if let Some(value) = max_hold_minutes {
            self.max_hold_minutes = value;
        }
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
    fn direction(&self) -> MarketDirection;
    fn config(&self) -> AlphaRuleConfig;
    fn evaluate(&self, context: &AlphaContext<'_>) -> AlphaCandidate;

    fn label(&self) -> &'static str {
        self.id().label()
    }

    fn metadata(&self) -> AlphaRuleMetadata {
        super::metadata::alpha_rule_metadata(self.id()).with_config(self.config())
    }
}
