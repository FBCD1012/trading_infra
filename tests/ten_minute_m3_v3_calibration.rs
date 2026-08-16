use trading_system::research::ten_minute_m2::{
    M3V3CalibrationArtifact, M3V3CalibrationParameters, calibrate_m3_probability,
    freeze_m3_v3_calibration_artifact, validate_m3_v3_calibration_artifact,
};

#[test]
fn calibrator_math_is_stable_validated_and_non_actionable() {
    let identity = M3V3CalibrationParameters {
        intercept: 0.0,
        slope: 1.0,
        input_clip: 1e-6,
    };
    let probability = calibrate_m3_probability(&identity, 0.73).expect("identity calibration");
    assert!((probability - 0.73).abs() < 1e-12);

    let at_zero = calibrate_m3_probability(&identity, 0.0).expect("clip zero");
    let at_one = calibrate_m3_probability(&identity, 1.0).expect("clip one");
    assert!(at_zero > 0.0 && at_zero < 1e-5);
    assert!(at_one < 1.0 && at_one > 1.0 - 1e-5);

    for invalid in [
        M3V3CalibrationParameters {
            slope: 0.0,
            ..identity
        },
        M3V3CalibrationParameters {
            slope: -1.0,
            ..identity
        },
        M3V3CalibrationParameters {
            intercept: f64::NAN,
            ..identity
        },
    ] {
        assert!(calibrate_m3_probability(&invalid, 0.5).is_err());
    }

    let artifact: M3V3CalibrationArtifact = freeze_m3_v3_calibration_artifact(
        "m3-distance-v2-test",
        1_000,
        120,
        identity,
    )
    .expect("artifact");
    validate_m3_v3_calibration_artifact(&artifact).expect("valid artifact");
    assert!(!artifact.actionable);
    assert!(!artifact.artifact_sha256.is_empty());

    let encoded = serde_json::to_string(&artifact).expect("serialize artifact");
    assert!(encoded.contains("\"actionable\":false"));

    let mut actionable = artifact;
    actionable.actionable = true;
    assert!(validate_m3_v3_calibration_artifact(&actionable).is_err());
}
