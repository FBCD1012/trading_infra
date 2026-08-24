use trading_research::ten_minute_path_risk_v2::realized_variation;

#[test]
fn realized_variation_matches_hand_calculation() {
    let variation = realized_variation(&[0.01, -0.02, 0.03]).expect("valid returns");

    assert!((variation.realized_variance - 0.0014).abs() < 1e-15);
    assert!((variation.positive_semivariance - 0.001).abs() < 1e-15);
    assert!((variation.negative_semivariance - 0.0004).abs() < 1e-15);

    let expected_bipower = std::f64::consts::FRAC_PI_2 * 0.0008;
    assert!((variation.bipower_variation - expected_bipower).abs() < 1e-15);
    assert!((variation.jump_variation - (0.0014 - expected_bipower)).abs() < 1e-15);
    assert!((variation.jump_ratio - (0.0014 - expected_bipower) / 0.0014).abs() < 1e-15);
    assert!((variation.realized_quarticity - 0.00000098).abs() < 1e-18);
}

#[test]
fn realized_variation_clamps_negative_jump_estimate_to_zero() {
    let variation = realized_variation(&[0.01, 0.01, 0.01]).expect("valid returns");

    assert!((variation.realized_variance - 0.0003).abs() < 1e-15);
    assert!((variation.positive_semivariance - 0.0003).abs() < 1e-15);
    assert_eq!(variation.negative_semivariance, 0.0);
    assert!(variation.bipower_variation > variation.realized_variance);
    assert_eq!(variation.jump_variation, 0.0);
    assert_eq!(variation.jump_ratio, 0.0);
}

#[test]
fn realized_variation_rejects_insufficient_or_non_finite_returns() {
    assert!(realized_variation(&[]).is_err());
    assert!(realized_variation(&[0.01]).is_err());
    assert!(realized_variation(&[0.01, f64::NAN]).is_err());
    assert!(realized_variation(&[f64::INFINITY, 0.01]).is_err());
}
