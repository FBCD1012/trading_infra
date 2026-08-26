use trading_core::path_risk_v2_features::{
    PathRiskV2CloseV1, PathRiskV2TradeV1, build_path_risk_v2_observation_features,
    estimate_m0_remaining_volatility_bps,
};

#[test]
fn rust_feature_math_matches_shared_python_golden_vector() {
    let fixture: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/path_risk_v2_trade_golden_v1.json"))
            .expect("parse golden fixture");
    let trades: Vec<PathRiskV2TradeV1> =
        serde_json::from_value(fixture["trades"].clone()).expect("parse golden trades");
    let actual = build_path_risk_v2_observation_features(
        &trades,
        fixture["scheduled_observation_ms"].as_i64().unwrap(),
        fixture["max_observation_age_ms"].as_i64().unwrap(),
    )
    .expect("build golden features");
    let actual = serde_json::to_value(actual).expect("serialize golden features");

    assert_json_close(&actual, &fixture["expected"], 1e-12, "expected");
}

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
fn feature_builder_rejects_missing_aggregate_trade_ids() {
    let trades = vec![
        trade(10, 20_000, 100.0, 1.0, true),
        trade(11, 100_000, 101.0, 1.0, false),
        trade(13, 200_000, 102.0, 1.0, true),
    ];

    let error = build_path_risk_v2_observation_features(&trades, 200_000, 2_000)
        .expect_err("missing aggregate trade ID must reject the feature row");

    assert!(error.to_string().contains("aggregate trade gap"));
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

#[test]
fn m0_remaining_volatility_matches_the_causal_historical_formula() {
    let anchor_ms = 1_000_000;
    let target_ms = anchor_ms + 600_000;
    let closes = vec![
        close(anchor_ms - 660_000, 90.0),
        close(anchor_ms - 600_000, 100.0),
        close(anchor_ms - 300_000, 101.0),
        close(anchor_ms, 99.0),
        close(anchor_ms + 60_000, 200.0),
    ];

    let actual = estimate_m0_remaining_volatility_bps(&closes, anchor_ms, target_ms)
        .expect("causal M0 volatility");
    let variance_sum = ((101.0_f64 / 100.0).ln() * 10_000.0).powi(2)
        + ((99.0_f64 / 101.0).ln() * 10_000.0).powi(2);

    assert!((actual - variance_sum.sqrt()).abs() < 1e-12);
}

#[test]
fn m0_remaining_volatility_rejects_missing_history_and_floors_zero_variance() {
    assert!(
        estimate_m0_remaining_volatility_bps(&[close(1_000_000, 100.0)], 1_000_000, 1_600_000)
            .is_err()
    );
    let flat = estimate_m0_remaining_volatility_bps(
        &[close(400_000, 100.0), close(1_000_000, 100.0)],
        1_000_000,
        1_600_000,
    )
    .expect("flat causal history");
    assert_eq!(flat, 0.01);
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

fn close(close_time_ms: i64, close: f64) -> PathRiskV2CloseV1 {
    PathRiskV2CloseV1 {
        close_time_ms,
        close,
    }
}

fn assert_json_close(
    actual: &serde_json::Value,
    expected: &serde_json::Value,
    tolerance: f64,
    path: &str,
) {
    match (actual, expected) {
        (serde_json::Value::Object(left), serde_json::Value::Object(right)) => {
            assert_eq!(left.len(), right.len(), "object width differs at {path}");
            for (key, expected_value) in right {
                assert_json_close(
                    &left[key],
                    expected_value,
                    tolerance,
                    &format!("{path}.{key}"),
                );
            }
        }
        (serde_json::Value::Array(left), serde_json::Value::Array(right)) => {
            assert_eq!(left.len(), right.len(), "array width differs at {path}");
            for (index, (actual, expected)) in left.iter().zip(right).enumerate() {
                assert_json_close(actual, expected, tolerance, &format!("{path}[{index}]"));
            }
        }
        (serde_json::Value::Number(left), serde_json::Value::Number(right)) => {
            let left = left.as_f64().unwrap();
            let right = right.as_f64().unwrap();
            assert!(
                (left - right).abs() <= tolerance,
                "number differs at {path}: {left} vs {right}"
            );
        }
        _ => assert_eq!(actual, expected, "value differs at {path}"),
    }
}
