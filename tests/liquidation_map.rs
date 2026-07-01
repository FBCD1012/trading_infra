use trading_system::{
    liquidation_map::{
        EntryPriceAnchor, EstimatedLiquidationConfidence, LiquidationMapInput,
        estimate_liquidation_map, stabilize_liquidation_map,
    },
    types::{CvdTrend, DepthPressure},
};

fn base_input() -> LiquidationMapInput {
    LiquidationMapInput {
        generated_at_ms: 1_000,
        current_price: 60_000.0,
        open_interest_base: 80_000.0,
        oi_age_ms: Some(500),
        funding_rate: Some(0.0001),
        basis_rate: 0.0002,
        oi_change: 0.002,
        window_return: -0.001,
        cvd_trend: Some(CvdTrend::Down),
        depth_pressure: Some(DepthPressure::SellStrengthening),
        anchors: vec![
            EntryPriceAnchor::new(59_900.0, 0.6, "vp_poc"),
            EntryPriceAnchor::new(60_200.0, 0.4, "35k_mid"),
        ],
        band_size_bps: 10.0,
    }
}

#[test]
fn estimates_long_liquidations_below_and_short_liquidations_above_market() {
    let map = estimate_liquidation_map(&base_input());

    assert!(map.ready);
    assert!(
        map.bands.iter().any(|band| {
            band.long_liquidation_usdt > 0.0 && band.price_high < map.current_price
        })
    );
    assert!(
        map.bands.iter().any(|band| {
            band.short_liquidation_usdt > 0.0 && band.price_low > map.current_price
        })
    );
    assert!(map.total_long_liquidation_usdt > 0.0);
    assert!(map.total_short_liquidation_usdt > 0.0);
}

#[test]
fn aggregates_projection_into_deterministic_fifty_dollar_bands() {
    let map = estimate_liquidation_map(&base_input());

    for band in &map.bands {
        assert!((band.price_high - band.price_low - 50.0).abs() < 0.01);
        assert!((band.price_low % 50.0).abs() < 0.01);
    }
    assert!(
        map.bands
            .windows(2)
            .all(|pair| pair[0].price_low <= pair[1].price_low)
    );
}

#[test]
fn missing_open_interest_never_fabricates_liquidation_amounts() {
    let mut input = base_input();
    input.open_interest_base = 0.0;

    let map = estimate_liquidation_map(&input);

    assert!(!map.ready);
    assert_eq!(map.confidence, EstimatedLiquidationConfidence::Unavailable);
    assert!(map.bands.is_empty());
    assert!(
        map.reasons
            .iter()
            .any(|reason| reason.contains("open interest"))
    );
}

#[test]
fn crowding_adjustment_is_bounded_and_explained() {
    let baseline = estimate_liquidation_map(&base_input());
    let mut crowded_long = base_input();
    crowded_long.funding_rate = Some(0.001);
    crowded_long.basis_rate = 0.004;
    crowded_long.window_return = 0.005;
    crowded_long.cvd_trend = Some(CvdTrend::Up);
    crowded_long.depth_pressure = Some(DepthPressure::BuyStrengthening);

    let crowded = estimate_liquidation_map(&crowded_long);

    assert!(crowded.long_crowding_multiplier > baseline.long_crowding_multiplier);
    assert!((0.75..=1.25).contains(&crowded.long_crowding_multiplier));
    assert!((0.75..=1.25).contains(&crowded.short_crowding_multiplier));
    assert!(
        crowded
            .reasons
            .iter()
            .any(|reason| reason.contains("funding"))
    );
}

#[test]
fn neutral_map_does_not_double_count_total_open_interest() {
    let mut input = base_input();
    input.funding_rate = Some(0.0);
    input.basis_rate = 0.0;
    input.oi_change = 0.0;
    input.window_return = 0.0;
    input.cvd_trend = Some(CvdTrend::Flat);
    input.depth_pressure = Some(DepthPressure::Mixed);
    let expected_notional = input.open_interest_base * input.current_price;

    let map = estimate_liquidation_map(&input);
    let modeled_total = map.total_long_liquidation_usdt + map.total_short_liquidation_usdt;

    assert!((modeled_total - expected_notional).abs() < 0.01);
}

#[test]
fn absolute_price_buckets_do_not_drift_with_current_price() {
    let first = estimate_liquidation_map(&base_input());
    let mut moved_input = base_input();
    moved_input.current_price = 60_020.0;
    let moved = estimate_liquidation_map(&moved_input);

    assert_eq!(first.band_size_usdt, 50.0);
    assert_eq!(moved.band_size_usdt, 50.0);
    let first_prices = first
        .bands
        .iter()
        .map(|band| (band.price_low, band.price_high))
        .collect::<Vec<_>>();
    let moved_prices = moved
        .bands
        .iter()
        .map(|band| (band.price_low, band.price_high))
        .collect::<Vec<_>>();
    assert_eq!(first_prices, moved_prices);
}

#[test]
fn first_stable_snapshot_passes_through_and_keeps_raw_bands() {
    let raw = estimate_liquidation_map(&base_input());

    let stable = stabilize_liquidation_map(None, &raw, 500, 30_000);

    assert!(stable.stabilized);
    assert_eq!(stable.bands, raw.bands);
    assert_eq!(stable.raw_bands, raw.bands);
}

#[test]
fn stable_map_ema_smooths_same_bucket_amount_changes() {
    let previous = estimate_liquidation_map(&base_input());
    let mut larger_input = base_input();
    larger_input.open_interest_base *= 2.0;
    larger_input.generated_at_ms += 500;
    let raw = estimate_liquidation_map(&larger_input);
    let target = raw
        .bands
        .iter()
        .max_by(|left, right| {
            left.total_liquidation_usdt
                .total_cmp(&right.total_liquidation_usdt)
        })
        .expect("raw dominant band");
    let previous_amount = previous
        .bands
        .iter()
        .find(|band| band.price_low == target.price_low)
        .expect("matching previous band")
        .total_liquidation_usdt;

    let stable = stabilize_liquidation_map(Some(&previous), &raw, 500, 30_000);
    let stable_amount = stable
        .bands
        .iter()
        .find(|band| band.price_low == target.price_low)
        .expect("matching stable band")
        .total_liquidation_usdt;

    assert!(stable_amount > previous_amount);
    assert!(stable_amount < target.total_liquidation_usdt);
}

#[test]
fn stable_map_decays_a_temporarily_missing_bucket() {
    let previous = estimate_liquidation_map(&base_input());
    let removed = previous.bands[0].clone();
    let mut raw = previous.clone();
    raw.generated_at_ms += 500;
    raw.bands.remove(0);

    let stable = stabilize_liquidation_map(Some(&previous), &raw, 500, 30_000);
    let decayed = stable
        .bands
        .iter()
        .find(|band| band.price_low == removed.price_low)
        .expect("missing band should decay instead of disappear");

    assert!(decayed.total_liquidation_usdt > 0.0);
    assert!(decayed.total_liquidation_usdt < removed.total_liquidation_usdt);
}

#[test]
fn stable_map_prunes_a_long_absent_negligible_bucket() {
    let previous = estimate_liquidation_map(&base_input());
    let removed = previous.bands[0].clone();
    let mut raw = previous.clone();
    raw.generated_at_ms += 300_000;
    raw.bands.remove(0);

    let stable = stabilize_liquidation_map(Some(&previous), &raw, 300_000, 30_000);

    assert!(
        stable
            .bands
            .iter()
            .all(|band| band.price_low != removed.price_low)
    );
}
