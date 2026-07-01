use trading_system::{
    liquidation_map::{EntryPriceAnchor, LiquidationMapInput, estimate_liquidation_map},
    liquidity::domain::types::{
        CvdTrend, DepthPressure, TickVolumeProfileSnapshot, VolumeProfileNode,
        VolumeProfilePosition,
    },
    observation::retail_crowding::{RetailCrowdingPlugin, RetailCrowdingSide},
};

fn map() -> trading_system::liquidation_map::EstimatedLiquidationMap {
    estimate_liquidation_map(&LiquidationMapInput {
        generated_at_ms: 1_000,
        current_price: 60_000.0,
        open_interest_base: 80_000.0,
        oi_age_ms: Some(100),
        funding_rate: Some(0.0),
        basis_rate: 0.0,
        oi_change: 0.0,
        window_return: 0.0,
        cvd_trend: Some(CvdTrend::Flat),
        depth_pressure: Some(DepthPressure::Mixed),
        anchors: vec![EntryPriceAnchor::new(60_000.0, 1.0, "test")],
        band_size_bps: 10.0,
    })
}

fn node(price: f64) -> VolumeProfileNode {
    VolumeProfileNode {
        price,
        volume: 100.0,
        buy_volume: 50.0,
        sell_volume: 50.0,
        delta_volume: 0.0,
        distance_bps: (price / 60_000.0 - 1.0) * 10_000.0,
    }
}

fn profile() -> TickVolumeProfileSnapshot {
    TickVolumeProfileSnapshot {
        ready: true,
        window_secs: 3_600,
        coverage_secs: 3_600,
        bucket_size: 50.0,
        trade_count: 1_000,
        total_volume: 1_000.0,
        buy_volume: 500.0,
        sell_volume: 500.0,
        delta_volume: 0.0,
        poc_price: Some(60_000.0),
        value_area_high: Some(60_200.0),
        value_area_low: Some(59_800.0),
        nearest_upper_hvn: Some(node(60_250.0)),
        nearest_lower_hvn: Some(node(59_750.0)),
        nearest_upper_lvn: None,
        nearest_lower_lvn: None,
        buy_poc_price: Some(59_850.0),
        sell_poc_price: Some(60_150.0),
        delta_poc_price: Some(60_000.0),
        current_position: VolumeProfilePosition::InsideValueArea,
    }
}

#[test]
fn detects_short_crowding_with_entry_and_upper_liquidation_zones() {
    let mut map = map();
    map.long_crowding_multiplier = 0.8;
    map.short_crowding_multiplier = 1.2;
    map.total_long_liquidation_usdt = 100.0;
    map.total_short_liquidation_usdt = 900.0;

    let snapshot = RetailCrowdingPlugin::evaluate(&map, &[profile()]);

    assert_eq!(snapshot.dominant_side, RetailCrowdingSide::Short);
    assert!(snapshot.short.score > snapshot.long.score);
    assert!(snapshot.short.entry_zone.is_some());
    assert!(snapshot.short.liquidation_zone.is_some());
}

#[test]
fn detects_long_crowding_with_entry_and_lower_liquidation_zones() {
    let mut map = map();
    map.long_crowding_multiplier = 1.2;
    map.short_crowding_multiplier = 0.8;
    map.total_long_liquidation_usdt = 900.0;
    map.total_short_liquidation_usdt = 100.0;

    let snapshot = RetailCrowdingPlugin::evaluate(&map, &[profile()]);

    assert_eq!(snapshot.dominant_side, RetailCrowdingSide::Long);
    assert!(snapshot.long.score > snapshot.short.score);
    assert!(snapshot.long.entry_zone.is_some());
    assert!(snapshot.long.liquidation_zone.is_some());
}

#[test]
fn balanced_exposure_stays_balanced() {
    let snapshot = RetailCrowdingPlugin::evaluate(&map(), &[profile()]);

    assert_eq!(snapshot.dominant_side, RetailCrowdingSide::Balanced);
}

#[test]
fn unavailable_liquidation_map_does_not_invent_retail_positions() {
    let mut unavailable = map();
    unavailable.ready = false;
    unavailable.bands.clear();

    let snapshot = RetailCrowdingPlugin::evaluate(&unavailable, &[profile()]);

    assert_eq!(snapshot.dominant_side, RetailCrowdingSide::Unknown);
    assert_eq!(snapshot.long.score, 0);
    assert_eq!(snapshot.short.score, 0);
}
