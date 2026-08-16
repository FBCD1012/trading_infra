use trading_system::research::ten_minute_m2::{
    M3V3CalibrationParameters, M3V31BetaParameters, M3V31CalibrationArtifact,
    M3V31CalibrationMethod, M3V31PiecewiseParameters, calibrate_m3_v3_1_probability,
    freeze_m3_v3_1_calibration_artifact, validate_m3_v3_1_calibration_artifact,
};

#[test]
fn method_inference_is_monotone_stable_versioned_and_non_actionable() {
    let methods = [
        M3V31CalibrationMethod::Identity { input_clip: 1e-6 },
        M3V31CalibrationMethod::Platt(M3V3CalibrationParameters {
            intercept: -0.1,
            slope: 1.2,
            input_clip: 1e-6,
        }),
        M3V31CalibrationMethod::Beta(M3V31BetaParameters {
            intercept: -0.1,
            alpha: 1.2,
            beta: 0.8,
            input_clip: 1e-6,
            l2_penalty: 0.01,
        }),
        M3V31CalibrationMethod::MonotonePiecewise(M3V31PiecewiseParameters {
            knots: vec![0.0, 0.2, 0.4, 0.6, 0.8, 1.0],
            values: vec![0.02, 0.18, 0.35, 0.63, 0.84, 0.98],
            input_clip: 1e-6,
            prior_strength: 40.0,
        }),
    ];
    for method in methods {
        let predictions = [0.0, 0.1, 0.3, 0.5, 0.7, 0.9, 1.0]
            .into_iter()
            .map(|probability| {
                calibrate_m3_v3_1_probability(&method, probability).expect("calibrate")
            })
            .collect::<Vec<_>>();
        assert!(predictions.iter().all(|value| (0.0..1.0).contains(value)));
        assert!(predictions.windows(2).all(|pair| pair[0] <= pair[1]));
    }

    let identity = M3V31CalibrationMethod::Identity { input_clip: 1e-6 };
    assert!((calibrate_m3_v3_1_probability(&identity, 0.73).unwrap() - 0.73).abs() < 1e-12);

    let artifact: M3V31CalibrationArtifact = freeze_m3_v3_1_calibration_artifact(
        "v2-identity",
        "m3-v2-model",
        1_000,
        200,
        identity,
        "nested-config-hash",
    )
    .expect("freeze v3.1 artifact");
    validate_m3_v3_1_calibration_artifact(&artifact).expect("validate artifact");
    assert_eq!(artifact.schema_version, "ten-minute-m3-calibration.v3.1");
    assert!(!artifact.artifact_sha256.is_empty());
    assert!(!artifact.actionable);

    let mut actionable = artifact.clone();
    actionable.actionable = true;
    assert!(validate_m3_v3_1_calibration_artifact(&actionable).is_err());

    let invalid_beta = M3V31CalibrationMethod::Beta(M3V31BetaParameters {
        alpha: -0.1,
        ..match methods_beta_fixture() {
            M3V31CalibrationMethod::Beta(parameters) => parameters,
            _ => unreachable!(),
        }
    });
    assert!(calibrate_m3_v3_1_probability(&invalid_beta, 0.5).is_err());
}

fn methods_beta_fixture() -> M3V31CalibrationMethod {
    M3V31CalibrationMethod::Beta(M3V31BetaParameters {
        intercept: 0.0,
        alpha: 1.0,
        beta: 1.0,
        input_clip: 1e-6,
        l2_penalty: 0.01,
    })
}
