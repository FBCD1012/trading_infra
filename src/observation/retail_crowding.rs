use serde::{Deserialize, Serialize};

use crate::{
    liquidation_map::{
        EstimatedLiquidationBand, EstimatedLiquidationConfidence, EstimatedLiquidationMap,
    },
    liquidity::domain::types::TickVolumeProfileSnapshot,
};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum RetailCrowdingSide {
    Long,
    Short,
    Balanced,
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RetailPriceZone {
    pub price_low: f64,
    pub price_high: f64,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RetailDirectionalCrowding {
    pub score: u32,
    pub entry_zone: Option<RetailPriceZone>,
    pub liquidation_zone: Option<RetailPriceZone>,
    pub liquidation_amount_low_usdt: Option<f64>,
    pub liquidation_amount_high_usdt: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RetailCrowdingSnapshot {
    pub generated_at_ms: i64,
    pub confidence: EstimatedLiquidationConfidence,
    pub dominant_side: RetailCrowdingSide,
    pub long: RetailDirectionalCrowding,
    pub short: RetailDirectionalCrowding,
    pub reasons: Vec<String>,
}

pub struct RetailCrowdingPlugin;

impl RetailCrowdingPlugin {
    pub fn evaluate(
        map: &EstimatedLiquidationMap,
        profiles: &[TickVolumeProfileSnapshot],
    ) -> RetailCrowdingSnapshot {
        if !map.ready || map.bands.is_empty() {
            return RetailCrowdingSnapshot {
                generated_at_ms: map.generated_at_ms,
                confidence: EstimatedLiquidationConfidence::Unavailable,
                dominant_side: RetailCrowdingSide::Unknown,
                long: empty_direction(),
                short: empty_direction(),
                reasons: vec!["estimated liquidation map unavailable".to_string()],
            };
        }
        let long_band = selected_or_strongest_band(map, true);
        let short_band = selected_or_strongest_band(map, false);
        let total_exposure = map.total_long_liquidation_usdt + map.total_short_liquidation_usdt;
        let long = directional_snapshot(
            map,
            profiles,
            long_band,
            true,
            map.long_crowding_multiplier,
            exposure_share(map.total_long_liquidation_usdt, total_exposure),
        );
        let short = directional_snapshot(
            map,
            profiles,
            short_band,
            false,
            map.short_crowding_multiplier,
            exposure_share(map.total_short_liquidation_usdt, total_exposure),
        );
        let dominant_side = if long.score >= short.score + 12 {
            RetailCrowdingSide::Long
        } else if short.score >= long.score + 12 {
            RetailCrowdingSide::Short
        } else {
            RetailCrowdingSide::Balanced
        };
        RetailCrowdingSnapshot {
            generated_at_ms: map.generated_at_ms,
            confidence: map.confidence,
            dominant_side,
            reasons: vec![
                "entry zones are inferred from tick volume profile".to_string(),
                "liquidation zones are estimated, not exchange-reported positions".to_string(),
            ],
            long,
            short,
        }
    }
}

fn directional_snapshot(
    map: &EstimatedLiquidationMap,
    profiles: &[TickVolumeProfileSnapshot],
    band: Option<&EstimatedLiquidationBand>,
    long_side: bool,
    crowding_multiplier: f64,
    exposure_share: f64,
) -> RetailDirectionalCrowding {
    let zone_strength = band.map_or(0.0, |band| band.strength as f64);
    let multiplier_score = ((crowding_multiplier - 0.75) / 0.5 * 100.0).clamp(0.0, 100.0);
    let score = (zone_strength * 0.45 + multiplier_score * 0.35 + exposure_share * 0.20)
        .round()
        .clamp(0.0, 100.0) as u32;
    let (amount_low, amount_high) = band
        .map(|band| liquidation_amount_range(map, band, long_side))
        .map_or((None, None), |(low, high)| (Some(low), Some(high)));
    RetailDirectionalCrowding {
        score,
        entry_zone: infer_entry_zone(map.current_price, profiles, long_side),
        liquidation_zone: band.map(|band| RetailPriceZone {
            price_low: band.price_low,
            price_high: band.price_high,
            source: "estimated_liquidation_map".to_string(),
        }),
        liquidation_amount_low_usdt: amount_low,
        liquidation_amount_high_usdt: amount_high,
    }
}

fn infer_entry_zone(
    current_price: f64,
    profiles: &[TickVolumeProfileSnapshot],
    long_side: bool,
) -> Option<RetailPriceZone> {
    let mut candidates = Vec::<(f64, f64, String)>::new();
    for profile in profiles.iter().filter(|profile| profile.ready) {
        let width = profile.bucket_size.max(10.0);
        let values = if long_side {
            [
                (profile.buy_poc_price, "vp_buy_poc"),
                (
                    profile.nearest_lower_hvn.as_ref().map(|node| node.price),
                    "vp_lower_hvn",
                ),
                (profile.value_area_low, "vp_value_area_low"),
            ]
        } else {
            [
                (profile.sell_poc_price, "vp_sell_poc"),
                (
                    profile.nearest_upper_hvn.as_ref().map(|node| node.price),
                    "vp_upper_hvn",
                ),
                (profile.value_area_high, "vp_value_area_high"),
            ]
        };
        for (price, source) in values {
            if let Some(price) = price.filter(|price| *price > 0.0) {
                let directionally_valid = if long_side {
                    price <= current_price * 1.002
                } else {
                    price >= current_price * 0.998
                };
                if directionally_valid {
                    candidates.push((price, width, source.to_string()));
                }
            }
        }
    }
    candidates
        .into_iter()
        .min_by(|left, right| {
            (left.0 - current_price)
                .abs()
                .total_cmp(&(right.0 - current_price).abs())
        })
        .map(|(price, width, source)| RetailPriceZone {
            price_low: price - width * 0.5,
            price_high: price + width * 0.5,
            source,
        })
}

fn selected_or_strongest_band(
    map: &EstimatedLiquidationMap,
    long_side: bool,
) -> Option<&EstimatedLiquidationBand> {
    let selected = if long_side {
        map.selected_long_price_low
    } else {
        map.selected_short_price_low
    };
    selected
        .and_then(|price| {
            map.bands
                .iter()
                .find(|band| (band.price_low - price).abs() < 0.001)
        })
        .or_else(|| {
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
                    side_amount(left, long_side).total_cmp(&side_amount(right, long_side))
                })
        })
}

fn liquidation_amount_range(
    map: &EstimatedLiquidationMap,
    stable: &EstimatedLiquidationBand,
    long_side: bool,
) -> (f64, f64) {
    let stable_amount = side_amount(stable, long_side);
    let raw_amount = map
        .raw_bands
        .iter()
        .find(|band| (band.price_low - stable.price_low).abs() < 0.001)
        .map(|band| side_amount(band, long_side))
        .unwrap_or(stable_amount);
    (stable_amount.min(raw_amount), stable_amount.max(raw_amount))
}

fn side_amount(band: &EstimatedLiquidationBand, long_side: bool) -> f64 {
    if long_side {
        band.long_liquidation_usdt
    } else {
        band.short_liquidation_usdt
    }
}

fn exposure_share(side: f64, total: f64) -> f64 {
    if total <= f64::EPSILON {
        0.0
    } else {
        (side / total * 100.0).clamp(0.0, 100.0)
    }
}

fn empty_direction() -> RetailDirectionalCrowding {
    RetailDirectionalCrowding {
        score: 0,
        entry_zone: None,
        liquidation_zone: None,
        liquidation_amount_low_usdt: None,
        liquidation_amount_high_usdt: None,
    }
}
