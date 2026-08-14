use trading_system::research::ten_minute_path_risk::{
    PATH_RISK_FEATURE_NAMES, PathRiskFeatureRecipe, PathRiskPhase, PathRiskVariantKind,
    transform_path_risk_features,
};

#[test]
fn feature_recipe_declares_three_distinct_causal_representations() {
    assert_eq!(
        PathRiskVariantKind::Stable
            .transformed_feature_names()
            .len(),
        8
    );
    assert!(
        PathRiskVariantKind::Shape
            .transformed_feature_names()
            .contains(&"abs_price_change_60s_bps".to_string())
    );
    assert!(
        PathRiskVariantKind::Pooled
            .transformed_feature_names()
            .contains(&"phase_seconds180".to_string())
    );
}

#[test]
fn feature_recipe_propagates_missingness_only_to_dependent_terms() {
    let recipe = PathRiskFeatureRecipe::for_kind(PathRiskVariantKind::Shape);
    let raw_names = PATH_RISK_FEATURE_NAMES
        .iter()
        .map(|name| (*name).to_string())
        .collect::<Vec<_>>();
    let mut raw_values = vec![Some(1.0); raw_names.len()];
    let price_60 = raw_names
        .iter()
        .position(|name| name == "price_change_60s_bps")
        .unwrap();
    raw_values[price_60] = None;

    let transformed =
        transform_path_risk_features(&recipe, PathRiskPhase::Seconds120, &raw_names, &raw_values)
            .unwrap();
    let value = |name: &str| {
        transformed[recipe
            .transformed_feature_names
            .iter()
            .position(|candidate| candidate == name)
            .unwrap()]
    };

    assert_eq!(value("price_change_60s_bps"), None);
    assert_eq!(value("abs_price_change_60s_bps"), None);
    assert_eq!(value("momentum_acceleration_10s_60s_bps"), None);
    assert_eq!(value("price_change_10s_bps"), Some(1.0));
    assert_eq!(value("abs_price_change_10s_bps"), Some(1.0));
    assert_eq!(value("cvd_acceleration_10s_60s"), Some(0.0));
}
