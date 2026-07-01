use crate::{
    liquidation_map::{
        EntryPriceAnchor, LiquidationMapInput, estimate_liquidation_map, stabilize_liquidation_map,
    },
    liquidity::{
        domain::types::{CvdTrend, DepthPressure, TickVolumeProfileSnapshot},
        service::contracts::LiquidityApiSnapshotV1,
    },
    observation::retail_crowding::RetailCrowdingPlugin,
    types::FeatureSnapshot,
};
use chrono::{DateTime, Utc};

use super::App;

#[derive(Debug, Clone, Default)]
pub(super) struct LiquidationZoneTracker {
    incumbent_price_low: Option<f64>,
    challenger_price_low: Option<f64>,
    challenger_since: Option<DateTime<Utc>>,
}

impl App {
    pub(super) fn attach_estimated_liquidation_map(
        &mut self,
        features: &FeatureSnapshot,
        snapshot: &mut LiquidityApiSnapshotV1,
    ) {
        self.refresh_estimated_liquidation_map(features, snapshot);
    }

    pub(super) fn refresh_estimated_liquidation_map(
        &mut self,
        features: &FeatureSnapshot,
        snapshot: &mut LiquidityApiSnapshotV1,
    ) {
        let generated_at_ms = snapshot.generated_at.timestamp_millis();
        let current_price = snapshot.snapshot.liquidity_map.current_price;
        let monitor = snapshot
            .snapshot
            .liquidity_map
            .monitor
            .as_ref()
            .or(snapshot.snapshot.monitor.as_ref());
        let cvd_trend = monitor
            .and_then(|monitor| monitor.trade_flow.as_ref())
            .map(|flow| flow.cvd_trend)
            .filter(|trend| *trend != CvdTrend::Unavailable);
        let depth_pressure = monitor
            .map(|monitor| monitor.depth_pressure)
            .filter(|pressure| *pressure != DepthPressure::Unavailable);
        let anchors = build_entry_price_anchors(features, monitor);
        let retail_profiles = monitor.map_or_else(Vec::new, |monitor| {
            if monitor.volume_profiles.is_empty() {
                monitor
                    .tick_volume_profile
                    .iter()
                    .cloned()
                    .collect::<Vec<_>>()
            } else {
                monitor.volume_profiles.clone()
            }
        });
        let oi = self.oi_points.last();
        let funding_rate = self
            .funding_points
            .last()
            .map(|point| point.funding_rate)
            .filter(|value| value.is_finite());
        let raw_map = estimate_liquidation_map(&LiquidationMapInput {
            generated_at_ms,
            current_price,
            open_interest_base: oi.map(|point| point.open_interest).unwrap_or_default(),
            oi_age_ms: oi.map(|point| (generated_at_ms - point.ts).max(0)),
            funding_rate,
            basis_rate: features.futures_spot_spread,
            oi_change: features.oi_change_5m,
            window_return: features.window_ret,
            cvd_trend,
            depth_pressure,
            anchors,
            band_size_bps: 10.0,
        });
        let elapsed_ms = self
            .latest_estimated_liquidation_map
            .as_ref()
            .map_or(500, |previous| {
                (raw_map.generated_at_ms - previous.generated_at_ms).max(1)
            });
        let mut estimated_map = stabilize_liquidation_map(
            self.latest_estimated_liquidation_map.as_ref(),
            &raw_map,
            elapsed_ms,
            30_000,
        );
        self.apply_liquidation_zone_hysteresis(&mut estimated_map, snapshot.generated_at);
        let retail_crowding = RetailCrowdingPlugin::evaluate(&estimated_map, &retail_profiles);

        if let Some(monitor) = snapshot.snapshot.monitor.as_mut() {
            monitor.estimated_liquidation_map = Some(estimated_map.clone());
            monitor.retail_crowding = Some(retail_crowding.clone());
        }
        if let Some(monitor) = snapshot.snapshot.liquidity_map.monitor.as_mut() {
            monitor.estimated_liquidation_map = Some(estimated_map.clone());
            monitor.retail_crowding = Some(retail_crowding.clone());
        }
        self.latest_estimated_liquidation_map = Some(estimated_map);
        self.latest_retail_crowding = Some(retail_crowding);
    }

    pub(super) fn apply_liquidation_zone_hysteresis(
        &mut self,
        map: &mut crate::liquidation_map::EstimatedLiquidationMap,
        now: DateTime<Utc>,
    ) {
        map.selected_long_price_low = self.long_liquidation_zone_tracker.select(map, true, now);
        map.selected_short_price_low = self.short_liquidation_zone_tracker.select(map, false, now);
    }
}

impl LiquidationZoneTracker {
    fn select(
        &mut self,
        map: &crate::liquidation_map::EstimatedLiquidationMap,
        long_side: bool,
        now: DateTime<Utc>,
    ) -> Option<f64> {
        let candidate = dominant_band(map, long_side)?;
        let candidate_price = candidate.price_low;
        if self.incumbent_price_low.is_none() {
            self.incumbent_price_low = Some(candidate_price);
            return self.incumbent_price_low;
        }
        let incumbent_price = self.incumbent_price_low?;
        if same_price(incumbent_price, candidate_price) {
            self.clear_challenger();
            return self.incumbent_price_low;
        }
        let incumbent_band = band_at_price(map, incumbent_price);
        let incumbent_is_valid = incumbent_band.is_some_and(|band| {
            if long_side {
                band.price_high <= map.current_price
            } else {
                band.price_low >= map.current_price
            }
        });
        if !incumbent_is_valid {
            self.incumbent_price_low = Some(candidate_price);
            self.clear_challenger();
            return self.incumbent_price_low;
        }
        let incumbent_amount = incumbent_band
            .map(|band| side_amount(band, long_side))
            .unwrap_or_default();
        let candidate_amount = side_amount(candidate, long_side);
        if incumbent_amount > 0.0 && candidate_amount < incumbent_amount * 1.15 {
            self.clear_challenger();
            return self.incumbent_price_low;
        }
        if self
            .challenger_price_low
            .is_some_and(|price| same_price(price, candidate_price))
        {
            if self.challenger_since.is_some_and(|since| {
                now.signed_duration_since(since) >= chrono::Duration::seconds(10)
            }) {
                self.incumbent_price_low = Some(candidate_price);
                self.clear_challenger();
            }
        } else {
            self.challenger_price_low = Some(candidate_price);
            self.challenger_since = Some(now);
        }
        self.incumbent_price_low
    }

    fn clear_challenger(&mut self) {
        self.challenger_price_low = None;
        self.challenger_since = None;
    }
}

fn side_amount(band: &crate::liquidation_map::EstimatedLiquidationBand, long_side: bool) -> f64 {
    if long_side {
        band.long_liquidation_usdt
    } else {
        band.short_liquidation_usdt
    }
}

fn band_at_price(
    map: &crate::liquidation_map::EstimatedLiquidationMap,
    price_low: f64,
) -> Option<&crate::liquidation_map::EstimatedLiquidationBand> {
    map.bands
        .iter()
        .find(|band| same_price(band.price_low, price_low))
}

fn same_price(left: f64, right: f64) -> bool {
    (left - right).abs() < 0.001
}

fn dominant_band(
    map: &crate::liquidation_map::EstimatedLiquidationMap,
    long_side: bool,
) -> Option<&crate::liquidation_map::EstimatedLiquidationBand> {
    map.bands
        .iter()
        .filter(|band| {
            if long_side {
                band.price_high <= map.current_price && band.long_liquidation_usdt > 0.0
            } else {
                band.price_low >= map.current_price && band.short_liquidation_usdt > 0.0
            }
        })
        .max_by(|left, right| {
            let left_amount = if long_side {
                left.long_liquidation_usdt
            } else {
                left.short_liquidation_usdt
            };
            let right_amount = if long_side {
                right.long_liquidation_usdt
            } else {
                right.short_liquidation_usdt
            };
            left_amount.total_cmp(&right_amount)
        })
}

fn build_entry_price_anchors(
    features: &FeatureSnapshot,
    monitor: Option<&crate::liquidity::domain::types::MonitorSnapshot>,
) -> Vec<EntryPriceAnchor> {
    let mut anchors = Vec::new();
    if let Some(monitor) = monitor {
        for profile in &monitor.volume_profiles {
            append_volume_profile_anchors(&mut anchors, profile);
        }
        if monitor.volume_profiles.is_empty()
            && let Some(profile) = monitor.tick_volume_profile.as_ref()
        {
            append_volume_profile_anchors(&mut anchors, profile);
        }
    }
    append_optional_anchor(
        &mut anchors,
        features.kline_structure.range_low_35,
        0.35,
        "35k_range_low",
    );
    append_optional_anchor(
        &mut anchors,
        features.kline_structure.mid_35,
        0.50,
        "35k_mid",
    );
    append_optional_anchor(
        &mut anchors,
        features.kline_structure.range_high_35,
        0.35,
        "35k_range_high",
    );
    anchors
}

fn append_volume_profile_anchors(
    anchors: &mut Vec<EntryPriceAnchor>,
    profile: &TickVolumeProfileSnapshot,
) {
    if !profile.ready {
        return;
    }
    append_optional_anchor(anchors, profile.poc_price, 1.0, "volume_profile_poc");
    append_optional_anchor(
        anchors,
        profile.value_area_low,
        0.45,
        "volume_profile_value_area_low",
    );
    append_optional_anchor(
        anchors,
        profile.value_area_high,
        0.45,
        "volume_profile_value_area_high",
    );
    append_optional_anchor(
        anchors,
        profile.nearest_lower_hvn.as_ref().map(|node| node.price),
        0.35,
        "volume_profile_lower_hvn",
    );
    append_optional_anchor(
        anchors,
        profile.nearest_upper_hvn.as_ref().map(|node| node.price),
        0.35,
        "volume_profile_upper_hvn",
    );
    append_optional_anchor(
        anchors,
        profile.buy_poc_price,
        0.30,
        "volume_profile_buy_poc",
    );
    append_optional_anchor(
        anchors,
        profile.sell_poc_price,
        0.30,
        "volume_profile_sell_poc",
    );
}

fn append_optional_anchor(
    anchors: &mut Vec<EntryPriceAnchor>,
    price: Option<f64>,
    weight: f64,
    source: &'static str,
) {
    if let Some(price) = price.filter(|price| price.is_finite() && *price > 0.0) {
        anchors.push(EntryPriceAnchor::new(price, weight, source));
    }
}
