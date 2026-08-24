use trading_research::ten_minute_path_risk_v2::{
    PathCalibrationObservationV1, PathRiskV2Phase, PathSideV1, PhaseVolatilityRegimeBoundariesV1,
    VolatilityRegimeV1, calibrate_path_quantiles, fit_path_risk_v2_coverage_calibration,
};

#[test]
fn conformal_corrections_use_selection_residuals_and_shrink_to_phase_global() {
    let mut selection = Vec::new();
    for (regime, actuals) in [
        (VolatilityRegimeV1::Low, [1.0, 2.0]),
        (VolatilityRegimeV1::Medium, [3.0, 4.0]),
        (VolatilityRegimeV1::High, [5.0, 6.0]),
    ] {
        for actual_bps in actuals {
            selection.push(PathCalibrationObservationV1 {
                phase: PathRiskV2Phase::M2,
                side: PathSideV1::Upper,
                regime,
                actual_bps,
                raw_quantiles_bps: [0.0, 0.0, 0.0],
            });
        }
    }

    let artifact = fit_path_risk_v2_coverage_calibration(
        &selection,
        vec![boundaries(PathRiskV2Phase::M2)],
        200,
    )
    .expect("fit conformal corrections");
    let side = &artifact.phase_side_calibrations[0];
    let p50 = &side.quantile_corrections[0];
    let low = p50
        .regime_corrections
        .iter()
        .find(|correction| correction.regime == VolatilityRegimeV1::Low)
        .expect("low correction");

    assert_eq!(p50.global_correction_bps, 4.0);
    assert_eq!(low.sample_count, 2);
    assert_eq!(low.raw_correction_bps, 2.0);
    assert!((low.shrink_weight - 2.0 / 202.0).abs() < 1e-12);
    assert!(
        (low.correction_bps - (low.shrink_weight * 2.0 + (1.0 - low.shrink_weight) * 4.0)).abs()
            < 1e-12
    );
    assert!(!artifact.actionable);
}

#[test]
fn calibration_is_non_negative_non_crossing_and_phase_safe() {
    let selection = (0..10)
        .map(|index| PathCalibrationObservationV1 {
            phase: PathRiskV2Phase::M3,
            side: PathSideV1::Lower,
            regime: VolatilityRegimeV1::High,
            actual_bps: index as f64,
            raw_quantiles_bps: [10.0, 20.0, 30.0],
        })
        .collect::<Vec<_>>();
    let artifact = fit_path_risk_v2_coverage_calibration(
        &selection,
        vec![boundaries(PathRiskV2Phase::M3)],
        200,
    )
    .expect("fit negative residual corrections");
    let side = &artifact.phase_side_calibrations[0];
    let high_p80 = side.quantile_corrections[1]
        .regime_corrections
        .iter()
        .find(|correction| correction.regime == VolatilityRegimeV1::High)
        .unwrap();
    let high_p95 = side.quantile_corrections[2]
        .regime_corrections
        .iter()
        .find(|correction| correction.regime == VolatilityRegimeV1::High)
        .unwrap();
    assert!(high_p80.correction_bps < 0.0);
    assert_eq!(high_p95.correction_bps, 0.0);

    let calibrated = calibrate_path_quantiles(
        &artifact,
        PathRiskV2Phase::M3,
        PathSideV1::Lower,
        VolatilityRegimeV1::High,
        [1.0, 0.5, 0.1],
    )
    .expect("calibrate quantiles");
    assert!(calibrated[0] >= 0.0);
    assert!(calibrated[0] <= calibrated[1]);
    assert!(calibrated[1] <= calibrated[2]);
    assert!(
        calibrate_path_quantiles(
            &artifact,
            PathRiskV2Phase::M2,
            PathSideV1::Lower,
            VolatilityRegimeV1::High,
            [1.0, 2.0, 3.0],
        )
        .is_err()
    );
}

#[test]
fn calibration_rejects_invalid_or_empty_selection_contracts() {
    assert!(
        fit_path_risk_v2_coverage_calibration(&[], vec![boundaries(PathRiskV2Phase::M2)], 200)
            .is_err()
    );
    let invalid = PathCalibrationObservationV1 {
        phase: PathRiskV2Phase::M2,
        side: PathSideV1::Upper,
        regime: VolatilityRegimeV1::Low,
        actual_bps: f64::NAN,
        raw_quantiles_bps: [1.0, 2.0, 3.0],
    };
    assert!(
        fit_path_risk_v2_coverage_calibration(
            &[invalid],
            vec![boundaries(PathRiskV2Phase::M2)],
            200
        )
        .is_err()
    );
}

fn boundaries(phase: PathRiskV2Phase) -> PhaseVolatilityRegimeBoundariesV1 {
    PhaseVolatilityRegimeBoundariesV1 {
        phase,
        low_medium_bps: 10.0,
        medium_high_bps: 20.0,
        training_windows: 100,
        actionable: false,
    }
}
