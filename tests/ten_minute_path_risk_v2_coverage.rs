use trading_research::ten_minute_path_risk_v2::{
    PathQuantileObservationV1, audit_path_quantile_coverage,
};

#[test]
fn coverage_audit_matches_hand_calculated_metrics() {
    let observations = [
        observation(0, 1.0, 2.0),
        observation(600_000, 2.0, 2.0),
        observation(1_200_000, 4.0, 3.0),
        observation(1_800_000, 8.0, 10.0),
    ];

    let metrics = audit_path_quantile_coverage(&observations, 0.8, 200, 17)
        .expect("audit valid observations");

    assert_eq!(metrics.sample_count, 4);
    assert!((metrics.empirical_coverage - 0.75).abs() < 1e-12);
    assert!((metrics.coverage_error + 0.05).abs() < 1e-12);
    assert!((metrics.pinball_loss - 0.35).abs() < 1e-12);
    assert!((metrics.mean_prediction - 4.25).abs() < 1e-12);
    assert!((metrics.median_prediction - 2.5).abs() < 1e-12);
    assert!((metrics.exceedance_rate - 0.25).abs() < 1e-12);
    assert!((metrics.mean_exceedance_shortfall - 1.0).abs() < 1e-12);
    assert!((metrics.p90_exceedance_shortfall - 1.0).abs() < 1e-12);
    assert!((metrics.p95_exceedance_shortfall - 1.0).abs() < 1e-12);
    assert_eq!(metrics.coverage_interval.iterations, 200);
    assert_eq!(metrics.coverage_interval.block_count, 1);
}

#[test]
fn day_block_bootstrap_is_deterministic_and_keeps_cluster_uncertainty() {
    let day_ms = 86_400_000;
    let mut observations = Vec::new();
    for day in 0..6 {
        for sample in 0..10 {
            let covered = day % 2 == 0;
            observations.push(observation(
                day * day_ms + sample * 600_000,
                if covered { 1.0 } else { 3.0 },
                2.0,
            ));
        }
    }

    let first =
        audit_path_quantile_coverage(&observations, 0.8, 1_000, 0x5eed).expect("first audit");
    let second =
        audit_path_quantile_coverage(&observations, 0.8, 1_000, 0x5eed).expect("second audit");

    assert_eq!(first, second);
    assert_eq!(first.coverage_interval.block_count, 6);
    assert!(first.coverage_interval.lower < first.empirical_coverage);
    assert!(first.coverage_interval.upper > first.empirical_coverage);
}

#[test]
fn coverage_audit_rejects_invalid_contracts() {
    assert!(audit_path_quantile_coverage(&[], 0.8, 100, 1).is_err());
    assert!(audit_path_quantile_coverage(&[observation(0, 1.0, 2.0)], 1.0, 100, 1).is_err());
    assert!(audit_path_quantile_coverage(&[observation(0, 1.0, 2.0)], 0.8, 0, 1).is_err());
    assert!(audit_path_quantile_coverage(&[observation(0, f64::NAN, 2.0)], 0.8, 100, 1).is_err());
    assert!(audit_path_quantile_coverage(&[observation(0, 1.0, -0.1)], 0.8, 100, 1).is_err());
}

fn observation(window_start_ms: i64, actual: f64, prediction: f64) -> PathQuantileObservationV1 {
    PathQuantileObservationV1 {
        window_start_ms,
        actual,
        prediction,
    }
}
