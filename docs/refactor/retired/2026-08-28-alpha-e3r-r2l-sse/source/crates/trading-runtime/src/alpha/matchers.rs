use chrono::{TimeZone, Timelike, Utc};

use crate::types::{
    DynamicStructureState, FeatureSnapshot, KlineStructureBias, KlineStructureSetup,
    MarketDirection, PullbackSnapshot, WavePattern,
};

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

pub(crate) fn long_bias(features: &FeatureSnapshot) -> bool {
    features.kline_structure.ready
        && features.kline_structure.bias == KlineStructureBias::Long
        && matches!(
            features.kline_structure.setup,
            KlineStructureSetup::LongContinuation | KlineStructureSetup::LongSweepReclaim
        )
}

pub(crate) fn short_bias(features: &FeatureSnapshot) -> bool {
    features.kline_structure.ready
        && features.kline_structure.bias == KlineStructureBias::Short
        && matches!(
            features.kline_structure.setup,
            KlineStructureSetup::ShortContinuation | KlineStructureSetup::ShortSweepRejection
        )
}

pub(crate) fn matches_primary_long(features: &FeatureSnapshot) -> bool {
    high_quality(features) && matches_deep_pullback_long(features)
}

pub(crate) fn matches_confirmed_deep_pullback_long(features: &FeatureSnapshot) -> bool {
    matches_primary_long(features) && confirmed_pullback(&features.pullback)
}

pub(crate) fn matches_high_quality_supertrend_upper_long(features: &FeatureSnapshot) -> bool {
    long_bias(features)
        && high_quality(features)
        && features.supertrend_1m.direction == MarketDirection::Long
        && features.supertrend_5m.direction == MarketDirection::Long
        && features
            .kline_structure
            .position_in_range
            .is_some_and(|position| position >= 0.75)
}

pub(crate) fn matches_deep_pullback_long(features: &FeatureSnapshot) -> bool {
    long_bias(features) && deep_pullback_reclaim(&features.pullback)
}

pub(crate) fn deep_pullback_reclaim(pullback: &PullbackSnapshot) -> bool {
    pullback.ready
        && pullback.ema_stack_direction == MarketDirection::Long
        && pullback.depth_bps.is_some_and(|depth| depth > 35.0)
        && pullback.touched_ema25
        && pullback.touched_supertrend
        && pullback.reclaimed_ema7
}

pub(crate) fn confirmed_pullback(pullback: &PullbackSnapshot) -> bool {
    pullback.confirmation_bars_after_touch >= 1
}

pub(crate) fn matches_e3r_long_pullback_confirm(features: &FeatureSnapshot) -> bool {
    features.wave_structure.pattern == WavePattern::ThreePushPullbackLong
        && features.wave_structure.sentiment_score >= 65
        && features_session_bucket(features) == "asia"
        && mid_atr(features)
        && mid_ema_pullback(features, MarketDirection::Long)
        && features.pullback.confirmation_bars_after_touch >= 3
}

pub(crate) fn matches_e3r_short_pullback_confirm(features: &FeatureSnapshot) -> bool {
    features.wave_structure.pattern == WavePattern::ThreePushPullbackShort
        && features.wave_structure.sentiment_score >= 65
        && features_session_bucket(features) == "us"
        && mid_atr(features)
        && mid_ema_pullback(features, MarketDirection::Short)
        && features.pullback.confirmation_bars_after_touch >= 3
}

fn mid_ema_pullback(features: &FeatureSnapshot, direction: MarketDirection) -> bool {
    features.pullback.ready
        && features.pullback.ema_stack_direction == direction
        && features
            .pullback
            .depth_bps
            .is_some_and(|depth| depth > 12.0 && depth <= 35.0)
        && features.pullback.touched_ema25
        && !features.pullback.touched_supertrend
        && features.pullback.reclaimed_ema7
}

fn mid_atr(features: &FeatureSnapshot) -> bool {
    let reference = features.ema7;
    if reference <= f64::EPSILON || !features.atr.is_finite() {
        return false;
    }
    let atr_bps = features.atr / reference * 10_000.0;
    (6.0..14.0).contains(&atr_bps)
}

pub(crate) fn features_session_bucket(features: &FeatureSnapshot) -> &'static str {
    let Some(ts) = Utc.timestamp_millis_opt(features.ts).single() else {
        return "unknown";
    };
    match ts.hour() {
        0..=7 => "asia",
        8..=12 => "europe",
        13..=20 => "us",
        21..=23 => "late_us",
        _ => "unknown",
    }
}

pub(crate) fn matches_supertrend_far_long(features: &FeatureSnapshot) -> bool {
    long_bias(features)
        && features.supertrend_1m.direction == MarketDirection::Long
        && features.supertrend_5m.direction == MarketDirection::Long
        && min_supertrend_distance_bps(features).is_some_and(|distance| distance > 25.0)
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

pub(crate) fn matches_supertrend_far_short(features: &FeatureSnapshot) -> bool {
    short_bias(features)
        && features.supertrend_1m.direction == MarketDirection::Short
        && features.supertrend_5m.direction == MarketDirection::Short
        && min_supertrend_distance_bps(features).is_some_and(|distance| distance > 25.0)
        && dynamic_short_continuation(features)
        && not_late_window_chase(features)
        && not_deep_35k_lower_edge_chase(features)
}

pub(crate) fn dynamic_short_continuation(features: &FeatureSnapshot) -> bool {
    features.dynamic_structure.ready
        && features.dynamic_structure.direction == MarketDirection::Short
        && features.dynamic_structure.state == DynamicStructureState::ShortAcceleration
}

pub(crate) fn not_late_window_chase(features: &FeatureSnapshot) -> bool {
    features.minute_in_window < 8
}

pub(crate) fn not_deep_35k_lower_edge_chase(features: &FeatureSnapshot) -> bool {
    let Some(position) = features.kline_structure.position_in_range else {
        return true;
    };
    let Some(distance) = features.supertrend_1m.distance_bps else {
        return true;
    };
    !(position < 0.08 && distance.abs() > 45.0)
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

pub(crate) fn min_supertrend_distance_bps(features: &FeatureSnapshot) -> Option<f64> {
    features
        .supertrend_1m
        .distance_bps
        .into_iter()
        .chain(features.supertrend_5m.distance_bps)
        .filter(|value| value.is_finite())
        .map(f64::abs)
        .fold(None, |acc: Option<f64>, value| {
            Some(acc.map_or(value, |current| current.min(value)))
        })
}
