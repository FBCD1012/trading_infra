use trading_system::research::ten_minute_path_risk::{
    PATH_RISK_FEATURE_NAMES, PathRiskDatasetRow, PathRiskFeatureRecipe, PathRiskPathPoint,
    PathRiskPhase, PathRiskVariantKind, plan_path_risk_structural_folds,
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

#[test]
fn chronological_folds_keep_complete_windows_isolated_and_expand_forward() {
    let rows = synthetic_rows(40);
    let folds = plan_path_risk_structural_folds(&rows, 16, 3, 1).unwrap();

    assert_eq!(folds.len(), 3);
    assert!(folds.iter().all(|fold| !fold.validation_windows.is_empty()));
    assert!(folds.windows(2).all(|pair| {
        pair[0].training_windows.len() < pair[1].training_windows.len()
            && pair[0].validation_through_ms < pair[1].validation_from_ms
    }));
    for fold in &folds {
        assert!(fold.training_through_ms < fold.validation_from_ms);
        assert!(fold.training_windows.is_disjoint(&fold.embargoed_windows));
        assert!(fold.training_windows.is_disjoint(&fold.validation_windows));
        assert!(fold.embargoed_windows.is_disjoint(&fold.validation_windows));
        for window_id in &fold.validation_windows {
            assert_eq!(
                rows.iter()
                    .filter(|row| &row.window_id == window_id)
                    .map(|row| row.phase)
                    .collect::<std::collections::BTreeSet<_>>(),
                PathRiskPhase::ALL.into_iter().collect()
            );
        }
    }
    let validation_sets = folds
        .iter()
        .map(|fold| fold.validation_windows.clone())
        .collect::<Vec<_>>();
    assert!(validation_sets.iter().enumerate().all(|(index, windows)| {
        validation_sets[index + 1..]
            .iter()
            .all(|other| windows.is_disjoint(other))
    }));
}

fn synthetic_rows(windows: usize) -> Vec<PathRiskDatasetRow> {
    let feature_names = PATH_RISK_FEATURE_NAMES
        .iter()
        .map(|name| (*name).to_string())
        .collect::<Vec<_>>();
    let mut rows = Vec::new();
    for index in 0..windows {
        let window_start_ms = 1_700_000_000_000 + index as i64 * 600_000;
        for phase in PathRiskPhase::ALL {
            let observation_time_ms = window_start_ms + phase.elapsed_ms();
            rows.push(PathRiskDatasetRow {
                window_id: format!("window-{index:04}"),
                phase,
                window_start_ms,
                observation_time_ms,
                observation_id: format!("observation-{index:04}-{phase:?}"),
                target_settlement_ms: window_start_ms + 600_000,
                observation_price: 60_000.0,
                feature_names: feature_names.clone(),
                feature_values: (0..feature_names.len())
                    .map(|feature| Some(index as f64 * 0.1 + feature as f64))
                    .collect(),
                max_up_bps: 4.0 + index as f64 * 0.05,
                max_down_bps: 3.0 + index as f64 * 0.04,
                max_up_offset_ms: 120_000,
                max_down_offset_ms: 180_000,
                path_points: vec![PathRiskPathPoint {
                    offset_ms: 60_000,
                    return_bps: 1.0,
                }],
                actionable: false,
            });
        }
    }
    rows
}
