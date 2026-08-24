use trading_research::ten_minute_path_risk_v2::{
    QuantileBoostConfig, fit_linear_quantile, fit_quantile_boosted_stumps, pinball_loss_v2,
    project_non_crossing_quantiles,
};

#[test]
fn quantile_boosting_is_deterministic_finite_and_beats_linear_on_nonlinear_data() {
    let features = (-30..=30)
        .map(|value| vec![value as f64 / 10.0])
        .collect::<Vec<_>>();
    let targets = features
        .iter()
        .map(|row| row[0].powi(2) + if row[0] > 0.0 { 0.3 } else { 0.0 })
        .collect::<Vec<_>>();
    let config = QuantileBoostConfig {
        quantile: 0.5,
        iterations: 40,
        learning_rate: 0.2,
        minimum_leaf_rows: 4,
        l2_leaf_penalty: 0.1,
    };

    let first = fit_quantile_boosted_stumps(&features, &targets, &config).expect("fit boost");
    let second = fit_quantile_boosted_stumps(&features, &targets, &config).expect("refit boost");
    assert_eq!(first, second);
    assert_eq!(first.stumps.len(), config.iterations);
    assert!(first.stumps.iter().all(|stump| {
        stump.threshold.is_finite() && stump.left_value.is_finite() && stump.right_value.is_finite()
    }));

    let linear =
        fit_linear_quantile(&features, &targets, 0.5, 0.1, 3_000).expect("fit linear baseline");
    let boosted_predictions = features
        .iter()
        .map(|row| first.predict(row).expect("boost prediction"))
        .collect::<Vec<_>>();
    let linear_predictions = features
        .iter()
        .map(|row| linear.predict(row).expect("linear prediction"))
        .collect::<Vec<_>>();
    let boosted_loss = pinball_loss_v2(&targets, &boosted_predictions, 0.5).unwrap();
    let linear_loss = pinball_loss_v2(&targets, &linear_predictions, 0.5).unwrap();
    assert!(
        boosted_loss < linear_loss * 0.65,
        "{boosted_loss} vs {linear_loss}"
    );
}

#[test]
fn quantile_models_reject_bad_contracts_and_project_non_crossing_outputs() {
    let config = QuantileBoostConfig {
        quantile: 0.8,
        iterations: 5,
        learning_rate: 0.1,
        minimum_leaf_rows: 2,
        l2_leaf_penalty: 0.0,
    };
    assert!(fit_quantile_boosted_stumps(&[], &[], &config).is_err());
    assert!(fit_quantile_boosted_stumps(&[vec![1.0]], &[1.0, 2.0], &config).is_err());
    assert!(
        fit_quantile_boosted_stumps(&[vec![f64::NAN], vec![1.0]], &[1.0, 2.0], &config).is_err()
    );
    assert!(pinball_loss_v2(&[1.0], &[1.0], 1.0).is_err());

    assert_eq!(
        project_non_crossing_quantiles([9.0, 3.0, 7.0]),
        [3.0, 7.0, 9.0]
    );
}
