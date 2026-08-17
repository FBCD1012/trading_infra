use trading_system::research::ten_minute_path_risk::{
    DynamicPathFeatureRecipe, DynamicPathPricePoint, PATH_RISK_FEATURE_NAMES, PathRiskPhase,
    derive_dynamic_path_features,
};

#[test]
fn causal_features_ignore_every_post_observation_price() {
    let observation_ms = 1_800_000_300_000_i64;
    let raw_names = PATH_RISK_FEATURE_NAMES
        .iter()
        .map(|name| (*name).to_string())
        .collect::<Vec<_>>();
    let raw_values = raw_values(&raw_names);
    let mut points = causal_price_points(observation_ms);
    points.extend([
        DynamicPathPricePoint {
            time_ms: observation_ms + 5_000,
            price: 500.0,
        },
        DynamicPathPricePoint {
            time_ms: observation_ms + 60_000,
            price: 25.0,
        },
    ]);
    let recipe = DynamicPathFeatureRecipe::v2();

    let with_future = derive_dynamic_path_features(
        &recipe,
        PathRiskPhase::Seconds120,
        observation_ms,
        &raw_names,
        &raw_values,
        &points,
    )
    .expect("derive with future points");
    let causal_only = derive_dynamic_path_features(
        &recipe,
        PathRiskPhase::Seconds120,
        observation_ms,
        &raw_names,
        &raw_values,
        &causal_price_points(observation_ms),
    )
    .expect("derive causal points");

    assert_eq!(with_future, causal_only);
    assert_eq!(with_future.names, recipe.transformed_feature_names);
    for required in [
        "abs_price_change_60s_bps",
        "momentum_acceleration_10s_60s_bps",
        "cvd_acceleration_10s_60s",
        "price_cvd_alignment_60s",
        "max_churn_score",
        "max_vacuum_score",
        "realized_rms_60s_bps",
        "realized_rms_180s_bps",
        "realized_rms_300s_bps",
        "high_low_range_60s_bps",
        "high_low_range_180s_bps",
        "high_low_range_300s_bps",
        "short_long_rms_ratio_60s_300s",
        "medium_long_rms_ratio_180s_300s",
    ] {
        assert!(value(&with_future.names, &with_future.values, required).is_some());
    }
}

#[test]
fn insufficient_backward_history_is_missing_instead_of_zero() {
    let observation_ms = 1_800_000_300_000_i64;
    let raw_names = PATH_RISK_FEATURE_NAMES
        .iter()
        .map(|name| (*name).to_string())
        .collect::<Vec<_>>();
    let raw_values = raw_values(&raw_names);
    let points = causal_price_points(observation_ms)
        .into_iter()
        .filter(|point| point.time_ms >= observation_ms - 120_000)
        .collect::<Vec<_>>();
    let recipe = DynamicPathFeatureRecipe::v2();

    let features = derive_dynamic_path_features(
        &recipe,
        PathRiskPhase::Seconds180,
        observation_ms,
        &raw_names,
        &raw_values,
        &points,
    )
    .expect("derive partial history");

    assert!(value(&features.names, &features.values, "realized_rms_60s_bps").is_some());
    assert_eq!(
        value(&features.names, &features.values, "realized_rms_180s_bps"),
        None
    );
    assert_eq!(
        value(&features.names, &features.values, "realized_rms_300s_bps"),
        None
    );
    assert_eq!(
        value(
            &features.names,
            &features.values,
            "short_long_rms_ratio_60s_300s"
        ),
        None
    );
}

#[test]
fn missing_raw_inputs_only_remove_their_dependent_dynamic_terms() {
    let observation_ms = 1_800_000_300_000_i64;
    let raw_names = PATH_RISK_FEATURE_NAMES
        .iter()
        .map(|name| (*name).to_string())
        .collect::<Vec<_>>();
    let mut raw_values = raw_values(&raw_names);
    let price_60 = raw_names
        .iter()
        .position(|name| name == "price_change_60s_bps")
        .unwrap();
    raw_values[price_60] = None;
    let recipe = DynamicPathFeatureRecipe::v2();

    let features = derive_dynamic_path_features(
        &recipe,
        PathRiskPhase::Seconds120,
        observation_ms,
        &raw_names,
        &raw_values,
        &causal_price_points(observation_ms),
    )
    .expect("derive missing raw feature");

    assert_eq!(
        value(
            &features.names,
            &features.values,
            "abs_price_change_60s_bps"
        ),
        None
    );
    assert_eq!(
        value(
            &features.names,
            &features.values,
            "momentum_acceleration_10s_60s_bps"
        ),
        None
    );
    assert!(
        value(
            &features.names,
            &features.values,
            "abs_price_change_10s_bps"
        )
        .is_some()
    );
    assert!(value(&features.names, &features.values, "realized_rms_60s_bps").is_some());
}

fn raw_values(names: &[String]) -> Vec<Option<f64>> {
    names
        .iter()
        .map(|name| {
            Some(match name.as_str() {
                "price_change_10s_bps" => 0.8,
                "price_change_30s_bps" => 1.2,
                "price_change_60s_bps" => 1.8,
                "price_change_180s_bps" => -0.6,
                "cvd_delta_10s" => 4.0,
                "cvd_delta_60s" => 9.0,
                "flow_decay_score" => 0.7,
                "max_latency_ms" => 30.0,
                "orderbook_age_ms" => 80.0,
                "max_churn_score" => 0.4,
                "max_vacuum_score" => 0.2,
                "vp_10m_delta" => -1.0,
                other => panic!("unexpected raw feature {other}"),
            })
        })
        .collect()
}

fn causal_price_points(observation_ms: i64) -> Vec<DynamicPathPricePoint> {
    [
        (-300_000, 100.00),
        (-240_000, 100.04),
        (-180_000, 99.98),
        (-120_000, 100.08),
        (-60_000, 100.02),
        (-30_000, 100.10),
        (0, 100.06),
    ]
    .into_iter()
    .map(|(offset_ms, price)| DynamicPathPricePoint {
        time_ms: observation_ms + offset_ms,
        price,
    })
    .collect()
}

fn value(names: &[String], values: &[Option<f64>], name: &str) -> Option<f64> {
    values[names
        .iter()
        .position(|candidate| candidate == name)
        .unwrap()]
}
