use trading_core::{
    liquidity_candidates_v3::{
        CandidateLevelV3, CandidatePolicyV3, detect_liquidity_candidates_v3,
    },
    liquidity_domain::LiquiditySide,
};

fn level(price: f64, notional: f64, peer: Option<f64>) -> CandidateLevelV3 {
    CandidateLevelV3 {
        price,
        quantity: notional / price,
        peer_median_notional: peer,
    }
}

#[test]
fn shared_peer_selection_excludes_self_and_breaks_price_ties_left_first() {
    use trading_core::liquidity_candidates_v3::nearest_price_peer_notionals_into;
    let levels = [(1., 10.), (2., 20.), (3., 999.), (4., 40.), (8., 80.)];
    let mut scratch = vec![9999.];
    nearest_price_peer_notionals_into(levels.len(), 2, 3, |i| levels[i], &mut scratch);
    assert_eq!(scratch, [20., 40., 10.]);
    nearest_price_peer_notionals_into(levels.len(), 0, 50, |i| levels[i], &mut scratch);
    assert_eq!(scratch, [20., 999., 40., 80.]);
    nearest_price_peer_notionals_into(levels.len(), 0, 0, |i| levels[i], &mut scratch);
    assert!(scratch.is_empty());
}

#[test]
fn shared_linear_quantile_preserves_even_median_and_small_inputs() {
    use trading_core::liquidity_candidates_v3::linear_peer_quantile;
    assert_eq!(linear_peer_quantile(&mut [40., 10., 30., 20.], 0.5), 25.);
    assert_eq!(linear_peer_quantile(&mut [40., 10., 30., 20.], 0.75), 32.5);
    assert_eq!(linear_peer_quantile(&mut [17.], 0.5), 17.);
    assert_eq!(linear_peer_quantile(&mut [], 0.5), 0.);
}

#[test]
fn absolute_level_is_not_vetoed_by_whole_side_share_or_missing_peers() {
    let levels = [level(99.99, 1_000_000.0, None)];
    let policy = CandidatePolicyV3::default();
    let small =
        detect_liquidity_candidates_v3(LiquiditySide::Below, 100.0, 2_000_000.0, &levels, &policy)
            .unwrap();
    let large = detect_liquidity_candidates_v3(
        LiquiditySide::Below,
        100.0,
        200_000_000.0,
        &levels,
        &policy,
    )
    .unwrap();
    assert_eq!(small.single_levels.len(), 1);
    assert_eq!(large.single_levels.len(), 1);
    assert_eq!(
        large.single_levels[0].notional_usdt,
        small.single_levels[0].notional_usdt
    );
    assert!((large.single_levels[0].side_notional_share - 0.005).abs() < 1e-12);
    assert_eq!(large.single_levels[0].local_median_multiple, None);
}

#[test]
fn local_prominence_can_admit_a_level_below_absolute_notional_floor() {
    let result = detect_liquidity_candidates_v3(
        LiquiditySide::Below,
        100.0,
        1_000_000.0,
        &[level(99.99, 50_000.0, Some(10_000.0))],
        &CandidatePolicyV3::default(),
    )
    .unwrap();
    assert_eq!(result.single_levels.len(), 1);
    assert_eq!(result.single_levels[0].admission.len(), 1);
    assert_eq!(
        serde_json::to_value(&result.single_levels[0].admission).unwrap(),
        serde_json::json!(["local_prominence"])
    );
}

#[test]
fn adjacent_band_can_qualify_without_any_individual_level_qualifying() {
    let levels = [
        level(99.99, 60_000.0, Some(40_000.0)),
        level(99.98, 60_000.0, Some(40_000.0)),
    ];
    let result = detect_liquidity_candidates_v3(
        LiquiditySide::Below,
        100.0,
        20_000_000.0,
        &levels,
        &CandidatePolicyV3::default(),
    )
    .unwrap();
    assert!(result.single_levels.is_empty());
    assert_eq!(result.adjacent_bands.len(), 1);
    assert_eq!(result.adjacent_bands[0].level_count, 2);
    assert!((result.adjacent_bands[0].notional_usdt - 120_000.0).abs() < 1e-8);
    assert!((result.adjacent_bands[0].local_median_multiple.unwrap() - 1.5).abs() < 1e-12);
}

#[test]
fn band_span_does_not_chain_the_entire_near_book_or_bridge_a_large_gap() {
    let mut levels = (1..=12)
        .map(|n| level(100.0 - n as f64 * 0.01, 60_000.0, Some(40_000.0)))
        .collect::<Vec<_>>();
    levels.extend([
        level(99.60, 60_000.0, Some(40_000.0)),
        level(99.59, 60_000.0, Some(40_000.0)),
    ]);
    let result = detect_liquidity_candidates_v3(
        LiquiditySide::Below,
        100.0,
        20_000_000.0,
        &levels,
        &CandidatePolicyV3::default(),
    )
    .unwrap();
    assert!(result.adjacent_bands.len() >= 3);
    assert!(
        result
            .adjacent_bands
            .iter()
            .all(|b| b.outer_distance_bps - b.inner_distance_bps <= 5.0 + 1e-9)
    );
    assert!(
        result
            .adjacent_bands
            .windows(2)
            .all(|b| b[0].outer_distance_bps < b[1].inner_distance_bps)
    );
}

#[test]
fn output_caps_are_explicit_and_do_not_change_total_candidate_counts() {
    let levels = (1..=12)
        .map(|n| level(100.0 + n as f64 * 0.01, 200_000.0, Some(10_000.0)))
        .collect::<Vec<_>>();
    let policy = CandidatePolicyV3 {
        max_single_levels: 2,
        max_adjacent_bands: 1,
        ..Default::default()
    };
    let result =
        detect_liquidity_candidates_v3(LiquiditySide::Above, 100.0, 20_000_000.0, &levels, &policy)
            .unwrap();
    assert_eq!(result.single_levels.len(), 2);
    assert_eq!(result.total_single_levels, 12);
    assert!(result.single_levels_truncated);
    assert_eq!(result.adjacent_bands.len(), 1);
    assert!(result.total_adjacent_bands > 1 && result.adjacent_bands_truncated);
}

#[test]
fn invalid_or_out_of_order_input_is_rejected_not_silently_omitted() {
    let policy = CandidatePolicyV3::default();
    for levels in [
        vec![level(99.99, f64::NAN, Some(100.0))],
        vec![level(99.98, 100_000.0, None), level(99.99, 100_000.0, None)],
        vec![level(100.01, 100_000.0, None)],
    ] {
        assert!(
            detect_liquidity_candidates_v3(
                LiquiditySide::Below,
                100.0,
                1_000_000.0,
                &levels,
                &policy
            )
            .is_err()
        );
    }
}

#[test]
fn derived_quantity_and_peer_ratios_must_not_overflow() {
    let levels = [
        CandidateLevelV3 {
            price: 0.9999e-100,
            quantity: 1e308,
            peer_median_notional: None,
        },
        CandidateLevelV3 {
            price: 0.9998e-100,
            quantity: 1e308,
            peer_median_notional: None,
        },
    ];
    assert!(
        detect_liquidity_candidates_v3(
            LiquiditySide::Below,
            1e-100,
            1e210,
            &levels,
            &CandidatePolicyV3::default()
        )
        .is_err()
    );
    let levels = [level(99.99, 100_000.0, Some(1e-308))];
    assert!(
        detect_liquidity_candidates_v3(
            LiquiditySide::Below,
            100.0,
            1_000_000.0,
            &levels,
            &CandidatePolicyV3::default()
        )
        .is_err()
    );
}

#[test]
fn positive_levels_require_consistent_nonzero_side_notional_even_at_tiny_scales() {
    let levels = [level(99.99, 1e-12, Some(1e-13))];
    for side_notional in [0.0, 1e-320, 1e-13] {
        assert!(
            detect_liquidity_candidates_v3(
                LiquiditySide::Below,
                100.0,
                side_notional,
                &levels,
                &CandidatePolicyV3::default()
            )
            .is_err(),
            "inconsistent denominator {side_notional}"
        );
    }
    let valid = detect_liquidity_candidates_v3(
        LiquiditySide::Below,
        100.0,
        1e-12,
        &levels,
        &CandidatePolicyV3::default(),
    )
    .unwrap();
    assert!(valid.single_levels[0].side_notional_share.is_finite());
    assert!(
        detect_liquidity_candidates_v3(
            LiquiditySide::Below,
            100.0,
            0.0,
            &[],
            &CandidatePolicyV3::default()
        )
        .unwrap()
        .single_levels
        .is_empty()
    );
}

#[test]
fn far_levels_and_small_ordinary_levels_are_not_single_candidates() {
    let levels = [
        level(99.99, 10_000.0, Some(10_000.0)),
        level(99.4, 1_000_000.0, Some(10_000.0)),
    ];
    let result = detect_liquidity_candidates_v3(
        LiquiditySide::Below,
        100.0,
        20_000_000.0,
        &levels,
        &CandidatePolicyV3::default(),
    )
    .unwrap();
    assert!(result.single_levels.is_empty() && result.adjacent_bands.is_empty());
}
