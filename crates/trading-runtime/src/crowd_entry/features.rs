use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

use crate::{crowd_entry::forecast::ZoneBand, liquidity::domain::types::DepthPressure};

pub const FEATURE_VERSION: &str = "crowd_entry_features.v1";

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct OpenInterestObservation {
    pub value: f64,
    pub observed_at_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct FlowObservationsV1 {
    pub aggressive_buy_qty_10s: f64,
    pub aggressive_sell_qty_10s: f64,
    pub aggressive_buy_qty_60s: f64,
    pub aggressive_sell_qty_60s: f64,
    pub cvd_delta_60s: f64,
    pub price_change_60s_bps: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DepthObservationsV1 {
    pub bid_change_pct_30s: Option<f64>,
    pub ask_change_pct_30s: Option<f64>,
    pub pressure: DepthPressure,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FeatureObservationsV1 {
    pub observed_at_ms: i64,
    pub snapshot_generated_at_ms: i64,
    pub target_ts_ms: i64,
    pub current_price: f64,
    pub trade_flow: Option<FlowObservationsV1>,
    pub depth: Option<DepthObservationsV1>,
    pub previous_oi: Option<OpenInterestObservation>,
    pub latest_oi: Option<OpenInterestObservation>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ZoneFeaturesV1 {
    pub observed_at_ms: i64,
    pub snapshot_age_ms: i64,
    pub max_snapshot_age_ms: i64,
    pub remaining_window_ms: i64,
    pub current_price: f64,
    pub zone_distance_bps: f64,
    pub inside_zone: bool,
    pub trade_flow_available: bool,
    pub aggressive_buy_acceleration: Option<f64>,
    pub aggressive_sell_acceleration: Option<f64>,
    pub cvd_delta_60s: Option<f64>,
    pub price_change_60s_bps: Option<f64>,
    pub oi_change_pct: Option<f64>,
    pub oi_age_ms: Option<i64>,
    pub oi_is_stale: bool,
    pub bid_change_pct_30s: Option<f64>,
    pub ask_change_pct_30s: Option<f64>,
    pub depth_pressure: DepthPressure,
}

pub fn extract_zone_features(
    input: &FeatureObservationsV1,
    zone: &ZoneBand,
    oi_stale_after_ms: i64,
    max_snapshot_age_ms: i64,
) -> Result<ZoneFeaturesV1> {
    ensure!(
        input.observed_at_ms >= 0,
        "observation timestamp must be nonnegative"
    );
    ensure!(
        input.snapshot_generated_at_ms >= 0,
        "snapshot timestamp must be nonnegative"
    );
    ensure!(
        oi_stale_after_ms >= 0,
        "OI stale threshold must be nonnegative"
    );
    ensure!(
        max_snapshot_age_ms >= 0,
        "snapshot stale threshold must be nonnegative"
    );

    let snapshot_age_ms = input
        .observed_at_ms
        .saturating_sub(input.snapshot_generated_at_ms)
        .max(0);
    let remaining_window_ms = input.target_ts_ms.saturating_sub(input.observed_at_ms);
    let valid_price = input.current_price.is_finite() && input.current_price > 0.0;
    let zone_distance_bps = if valid_price {
        (input.current_price / zone.center - 1.0) * 10_000.0
    } else {
        f64::NAN
    };
    let inside_zone =
        valid_price && input.current_price >= zone.lower && input.current_price <= zone.upper;

    let (buy_acceleration, sell_acceleration, cvd_delta_60s, price_change_60s_bps) =
        input.trade_flow.map_or((None, None, None, None), |flow| {
            (
                acceleration(flow.aggressive_buy_qty_10s, flow.aggressive_buy_qty_60s),
                acceleration(flow.aggressive_sell_qty_10s, flow.aggressive_sell_qty_60s),
                finite(flow.cvd_delta_60s),
                flow.price_change_60s_bps.and_then(finite),
            )
        });

    let oi_age_ms = input.latest_oi.map(|latest| {
        input
            .observed_at_ms
            .saturating_sub(latest.observed_at_ms)
            .max(0)
    });
    let oi_is_stale = oi_age_ms.is_some_and(|age| age > oi_stale_after_ms);
    let oi_change_pct = if oi_is_stale {
        None
    } else {
        open_interest_change_pct(input.previous_oi, input.latest_oi)
    };

    let (bid_change_pct_30s, ask_change_pct_30s, depth_pressure) =
        input
            .depth
            .map_or((None, None, DepthPressure::Unavailable), |depth| {
                (
                    depth.bid_change_pct_30s.and_then(finite),
                    depth.ask_change_pct_30s.and_then(finite),
                    depth.pressure,
                )
            });

    Ok(ZoneFeaturesV1 {
        observed_at_ms: input.observed_at_ms,
        snapshot_age_ms,
        max_snapshot_age_ms,
        remaining_window_ms,
        current_price: input.current_price,
        zone_distance_bps,
        inside_zone,
        trade_flow_available: input.trade_flow.is_some(),
        aggressive_buy_acceleration: buy_acceleration,
        aggressive_sell_acceleration: sell_acceleration,
        cvd_delta_60s,
        price_change_60s_bps,
        oi_change_pct,
        oi_age_ms,
        oi_is_stale,
        bid_change_pct_30s,
        ask_change_pct_30s,
        depth_pressure,
    })
}

fn acceleration(short_qty: f64, long_qty: f64) -> Option<f64> {
    if !short_qty.is_finite() || !long_qty.is_finite() || short_qty < 0.0 || long_qty <= 0.0 {
        return None;
    }
    Some((short_qty / (long_qty / 6.0)).min(10.0))
}

fn open_interest_change_pct(
    previous: Option<OpenInterestObservation>,
    latest: Option<OpenInterestObservation>,
) -> Option<f64> {
    let (previous, latest) = (previous?, latest?);
    if !previous.value.is_finite()
        || !latest.value.is_finite()
        || previous.value <= 0.0
        || latest.value <= 0.0
        || latest.observed_at_ms < previous.observed_at_ms
    {
        return None;
    }
    Some((latest.value / previous.value - 1.0) * 100.0)
}

fn finite(value: f64) -> Option<f64> {
    value.is_finite().then_some(value)
}

#[cfg(test)]
mod tests {
    use crate::{
        crowd_entry::{
            features::{OpenInterestObservation, extract_zone_features},
            forecast::ZoneBand,
        },
        liquidity::domain::types::DepthPressure,
    };

    use super::{DepthObservationsV1, FeatureObservationsV1, FlowObservationsV1};

    fn observations() -> FeatureObservationsV1 {
        FeatureObservationsV1 {
            observed_at_ms: 1_650_000,
            snapshot_generated_at_ms: 1_649_500,
            target_ts_ms: 1_800_000,
            current_price: 100_000.0,
            trade_flow: Some(FlowObservationsV1 {
                aggressive_buy_qty_10s: 30.0,
                aggressive_sell_qty_10s: 10.0,
                aggressive_buy_qty_60s: 90.0,
                aggressive_sell_qty_60s: 60.0,
                cvd_delta_60s: 30.0,
                price_change_60s_bps: Some(4.0),
            }),
            depth: Some(DepthObservationsV1 {
                bid_change_pct_30s: Some(2.0),
                ask_change_pct_30s: Some(-12.0),
                pressure: DepthPressure::BuyStrengthening,
            }),
            previous_oi: Some(OpenInterestObservation {
                value: 10_000.0,
                observed_at_ms: 1_640_000,
            }),
            latest_oi: Some(OpenInterestObservation {
                value: 10_020.0,
                observed_at_ms: 1_649_000,
            }),
        }
    }

    #[test]
    fn extracts_flow_oi_and_depth_without_turning_them_into_probabilities() {
        let zone = ZoneBand::normalized(100_000.0, 5.0).unwrap();
        let features = extract_zone_features(&observations(), &zone, 120_000, 2_000).unwrap();

        assert!(features.inside_zone);
        assert_eq!(features.snapshot_age_ms, 500);
        assert_eq!(features.remaining_window_ms, 150_000);
        assert_eq!(features.aggressive_buy_acceleration, Some(2.0));
        assert_eq!(features.aggressive_sell_acceleration, Some(1.0));
        assert!((features.oi_change_pct.unwrap() - 0.2).abs() < 1e-9);
        assert_eq!(features.ask_change_pct_30s, Some(-12.0));
    }

    #[test]
    fn stale_oi_contributes_no_directional_feature() {
        let mut input = observations();
        input.latest_oi.as_mut().unwrap().observed_at_ms = 1_500_000;
        let zone = ZoneBand::normalized(100_000.0, 5.0).unwrap();
        let features = extract_zone_features(&input, &zone, 120_000, 2_000).unwrap();

        assert!(features.oi_is_stale);
        assert_eq!(features.oi_change_pct, None);
    }
}
