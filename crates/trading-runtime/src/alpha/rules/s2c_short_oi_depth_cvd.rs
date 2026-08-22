use crate::types::{DepthPressure, DynamicStructureState, FeatureSnapshot, MarketDirection};

use super::super::{
    metadata::default_rule_config,
    rule::{
        AlphaContext, AlphaRule, AlphaRuleConfig, alpha_candidate, short_bias, unmatched_blockers,
    },
    types::{AlphaCandidate, AlphaRuleId},
};

pub struct S2cShortOiDepthCvdRule {
    config: AlphaRuleConfig,
}

impl S2cShortOiDepthCvdRule {
    pub fn new(config: AlphaRuleConfig) -> Self {
        Self { config }
    }
}

impl Default for S2cShortOiDepthCvdRule {
    fn default() -> Self {
        Self::new(default_rule_config(AlphaRuleId::S2cShortOiDepthCvd))
    }
}

impl AlphaRule for S2cShortOiDepthCvdRule {
    fn id(&self) -> AlphaRuleId {
        AlphaRuleId::S2cShortOiDepthCvd
    }

    fn direction(&self) -> MarketDirection {
        MarketDirection::Short
    }

    fn config(&self) -> AlphaRuleConfig {
        self.config
    }

    fn evaluate(&self, context: &AlphaContext<'_>) -> AlphaCandidate {
        let features = context.features;
        let matched = short_bias(features)
            && one_and_five_minute_short(features)
            && realtime_microstructure_ready(features)
            && realtime_oi_positive(features)
            && realtime_price_cvd_divergence(features)
            && realtime_depth_pressure_supports_short(features)
            && structure_pressure_worsening(features)
            && price_not_fully_released(features)
            && second_confirmation_proxy(features);

        alpha_candidate(
            self.id(),
            self.direction(),
            self.config(),
            features,
            matched,
            vec![
                "second-confirmation short realtime microstructure".into(),
                "realtime OI + price/CVD divergence + depth pressure".into(),
                "paper-only validation before live promotion".into(),
            ],
            unmatched_blockers(
                features,
                &[
                    ("short 35K bias", short_bias(features)),
                    (
                        "1m/5m Supertrend short",
                        one_and_five_minute_short(features),
                    ),
                    (
                        "realtime microstructure ready",
                        realtime_microstructure_ready(features),
                    ),
                    ("realtime OI slope positive", realtime_oi_positive(features)),
                    (
                        "price-CVD divergence",
                        realtime_price_cvd_divergence(features),
                    ),
                    (
                        "sell strengthening depth pressure",
                        realtime_depth_pressure_supports_short(features),
                    ),
                    (
                        "structure pressure worsening proxy",
                        structure_pressure_worsening(features),
                    ),
                    (
                        "price not fully released from 35K lower edge",
                        price_not_fully_released(features),
                    ),
                    (
                        "second confirmation proxy",
                        second_confirmation_proxy(features),
                    ),
                ],
            ),
        )
    }
}

fn one_and_five_minute_short(features: &FeatureSnapshot) -> bool {
    features.supertrend_1m.direction == MarketDirection::Short
        && features.supertrend_5m.direction == MarketDirection::Short
}

fn realtime_microstructure_ready(features: &FeatureSnapshot) -> bool {
    features.microstructure.ready
}

fn realtime_oi_positive(features: &FeatureSnapshot) -> bool {
    features
        .microstructure
        .oi_change_bps_per_min
        .is_some_and(|value| value > 0.0)
}

fn realtime_price_cvd_divergence(features: &FeatureSnapshot) -> bool {
    features
        .microstructure
        .price_cvd_divergence
        .is_some_and(|value| value >= 0.5)
}

fn realtime_depth_pressure_supports_short(features: &FeatureSnapshot) -> bool {
    features.microstructure.depth_pressure == Some(DepthPressure::SellStrengthening)
        || features
            .microstructure
            .depth_support_per_min
            .is_some_and(|value| value < 0.0)
}

fn structure_pressure_worsening(features: &FeatureSnapshot) -> bool {
    features.dynamic_structure.ready
        && features.dynamic_structure.direction == MarketDirection::Short
        && features.dynamic_structure.state == DynamicStructureState::ShortAcceleration
        && features
            .dynamic_structure
            .supertrend_distance_delta_3m_bps
            .is_some_and(|delta| delta >= 0.0)
}

fn price_not_fully_released(features: &FeatureSnapshot) -> bool {
    let in_middle_range = features
        .kline_structure
        .position_in_range
        .is_some_and(|position| (0.12..=0.68).contains(&position));
    let not_far_from_supertrend = features
        .supertrend_1m
        .distance_bps
        .is_none_or(|distance| distance.abs() <= 80.0);
    let five_minute_drop_controlled = features.futures_ret_5m >= -0.0045;
    in_middle_range && not_far_from_supertrend && five_minute_drop_controlled
}

fn second_confirmation_proxy(features: &FeatureSnapshot) -> bool {
    let pullback_confirms = features.pullback.ready
        && features.pullback.ema_stack_direction == MarketDirection::Short
        && features.pullback.confirmation_bars_after_touch >= 1
        && features.pullback.confirmation_bars_after_touch <= 3;
    let structure_confirms = features.dynamic_structure.lower_low_count_5 >= 2
        && features.minute_in_window <= 6
        && features.window_ret <= 0.001;
    pullback_confirms && structure_confirms
}
