use trading_core::path_risk_v2_features::{
    PathRiskV2TradeV1, build_path_risk_v2_observation_features,
};

#[test]
fn aggregate_trade_features_match_hand_calculated_horizons_and_variation() {
    let trades = vec![
        trade(1, 20_000, 101.0, 1.0, true),
        trade(2, 140_000, 102.0, 2.0, false),
        trade(3, 195_000, 103.0, 1.0, true),
        trade(4, 199_000, 104.0, 3.0, false),
        trade(5, 200_000, 105.0, 2.0, true),
    ];

    let features = build_path_risk_v2_observation_features(&trades, 200_000, 2_000)
        .expect("build observation features");

    assert_eq!(features.observation_time_ms, 200_000);
    assert_eq!(features.current_price, 105.0);
    assert_eq!(features.source_first_trade_id, 1);
    assert_eq!(features.source_last_trade_id, 5);
    assert_eq!(features.source_trade_count, 5);
    assert!((features.price_change_bps[&10] - (105.0 / 103.0 - 1.0) * 10_000.0).abs() < 1e-12);
    assert!((features.price_change_bps[&60] - (105.0 / 102.0 - 1.0) * 10_000.0).abs() < 1e-12);
    assert!((features.price_change_bps[&180] - (105.0 / 101.0 - 1.0) * 10_000.0).abs() < 1e-12);

    let ten = features.variation_by_horizon_secs[&10]
        .as_ref()
        .expect("10-second variation");
    let r1 = (104.0_f64 / 103.0).ln();
    let r2 = (105.0_f64 / 104.0).ln();
    assert!((ten.realized_variance - (r1 * r1 + r2 * r2)).abs() < 1e-16);
    assert!((ten.positive_semivariance - ten.realized_variance).abs() < 1e-16);
    assert_eq!(ten.negative_semivariance, 0.0);
    assert!((ten.bipower_variation - std::f64::consts::FRAC_PI_2 * r1 * r2).abs() < 1e-16);
    assert_eq!(ten.trade_count, 3);
    assert!((ten.high_low_range_bps - (105.0 / 103.0 - 1.0) * 10_000.0).abs() < 1e-12);
    let expected_imbalance =
        (103.0 + 105.0 * 2.0 - 104.0 * 3.0) / (103.0 + 105.0 * 2.0 + 104.0 * 3.0);
    assert!((ten.aggressive_trade_imbalance - expected_imbalance).abs() < 1e-12);
    assert!((features.trade_arrival_intensity_180s - 5.0 / 180.0).abs() < 1e-12);
    assert!(features.volatility_of_volatility.is_finite());
    assert!(!features.actionable);
}

#[test]
fn feature_builder_rejects_stale_incomplete_duplicate_and_noncausal_trades() {
    let complete = vec![
        trade(1, 20_000, 100.0, 1.0, true),
        trade(2, 199_000, 101.0, 1.0, false),
        trade(3, 200_000, 102.0, 1.0, true),
    ];
    assert!(build_path_risk_v2_observation_features(&complete, 203_000, 2_000).is_err());
    assert!(build_path_risk_v2_observation_features(&complete[1..], 200_000, 2_000).is_err());

    let mut duplicate = complete.clone();
    duplicate[2].aggregate_trade_id = 2;
    assert!(build_path_risk_v2_observation_features(&duplicate, 200_000, 2_000).is_err());

    let mut reversed = complete;
    reversed.swap(0, 1);
    assert!(build_path_risk_v2_observation_features(&reversed, 200_000, 2_000).is_err());
}

#[test]
fn shorter_horizon_variation_can_be_missing_without_fabricating_zero() {
    let trades = vec![
        trade(1, 20_000, 100.0, 1.0, true),
        trade(2, 100_000, 101.0, 1.0, false),
        trade(3, 200_000, 102.0, 1.0, true),
    ];
    let features = build_path_risk_v2_observation_features(&trades, 200_000, 2_000)
        .expect("build sparse observation");
    assert_eq!(features.variation_by_horizon_secs[&10], None);
    assert_eq!(features.variation_by_horizon_secs[&30], None);
    assert!(features.variation_by_horizon_secs[&180].is_some());
}

fn trade(
    aggregate_trade_id: u64,
    timestamp_ms: i64,
    price: f64,
    quantity: f64,
    aggressive_buy: bool,
) -> PathRiskV2TradeV1 {
    PathRiskV2TradeV1 {
        aggregate_trade_id,
        timestamp_ms,
        price,
        quantity,
        aggressive_buy,
    }
}
