use crate::types::{FeatureSnapshot, KlineStructureBias, KlineStructureSetup, MarketDirection};

pub(crate) fn unmatched_blockers(
    _features: &FeatureSnapshot,
    checks: &[(&str, bool)],
) -> Vec<String> {
    checks
        .iter()
        .filter_map(|(label, passed)| (!*passed).then(|| format!("missing {label}")))
        .collect()
}

pub(crate) fn high_quality(features: &FeatureSnapshot) -> bool {
    features.fakeout_rate >= 0.5 && features.wick_noise <= 0.45
}

pub(crate) fn short_bias(features: &FeatureSnapshot) -> bool {
    features.kline_structure.ready
        && features.kline_structure.bias == KlineStructureBias::Short
        && matches!(
            features.kline_structure.setup,
            KlineStructureSetup::ShortContinuation | KlineStructureSetup::ShortSweepRejection
        )
}

pub(crate) fn matches_high_quality_short(features: &FeatureSnapshot) -> bool {
    short_bias(features)
        && high_quality(features)
        && features.supertrend_1m.direction == MarketDirection::Short
        && features.supertrend_5m.direction == MarketDirection::Short
        && short_pullback_confirmation_first(features)
        && five_minute_flow_not_long(features)
        && not_extended_35k_lower_edge_chase(features)
}

pub(crate) fn five_minute_flow_not_long(features: &FeatureSnapshot) -> bool {
    let spread_ok = features.futures_spot_spread.abs() <= 0.0015;
    let explicit_long_flow =
        features.futures_ret_5m >= 0.001 && features.spot_ret_5m >= 0.0005 && spread_ok;
    !explicit_long_flow
}

pub(crate) fn not_extended_35k_lower_edge_chase(features: &FeatureSnapshot) -> bool {
    let Some(position) = features.kline_structure.position_in_range else {
        return true;
    };
    let Some(distance) = features.supertrend_1m.distance_bps else {
        return true;
    };
    !(position < 0.12 && distance.abs() > 18.0)
}

pub(crate) fn short_pullback_confirmation_first(features: &FeatureSnapshot) -> bool {
    features.pullback.ready
        && features.pullback.ema_stack_direction == MarketDirection::Short
        && features.pullback.confirmation_bars_after_touch == 1
}
