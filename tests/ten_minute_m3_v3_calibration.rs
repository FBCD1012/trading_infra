use trading_system::research::ten_minute_m2::{
    M2Candidate, M2FutureEvent, M3V3CalibrationArtifact, M3V3CalibrationParameters,
    M3V3FitConfig, calibrate_m3_probability, fit_m3_v3_calibrator,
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

#[test]
fn chronological_oof_uses_only_prior_events_and_rejects_no_improvement() {
    let improving = (0..100)
        .map(|index| {
            let actual_up = index % 2 == 0;
            m3_event(
                index,
                if actual_up { 0.65 } else { 0.35 },
                actual_up,
            )
        })
        .collect::<Vec<_>>();
    let config = M3V3FitConfig {
        frozen_cutoff_ms: improving.last().unwrap().target_settlement_ms,
        min_events: 60,
        min_training_events: 40,
        fold_events: 20,
        ..M3V3FitConfig::default()
    };
    let output = fit_m3_v3_calibrator(&improving, "v2-identity", &config)
        .expect("fit improving calibration");
    assert!(output.report.accepted, "{:?}", output.report.blockers);
    assert!(output.artifact.is_some());
    assert!(output.report.calibrated_oof_metrics.brier < output.report.raw_oof_metrics.brier);
    assert!(
        output.report.calibrated_oof_metrics.log_loss < output.report.raw_oof_metrics.log_loss
    );
    assert!(output.report.folds.iter().all(|fold| {
        fold.train_through_ms < fold.validation_start_ms
            && fold.parameters.slope.is_finite()
            && fold.parameters.slope > 0.0
    }));
    let repeated = fit_m3_v3_calibrator(&improving, "v2-identity", &config)
        .expect("repeat deterministic fit");
    assert_eq!(output, repeated);

    let flat = (0..100)
        .map(|index| m3_event(index, 0.5, index % 2 == 0))
        .collect::<Vec<_>>();
    let rejected =
        fit_m3_v3_calibrator(&flat, "v2-identity", &config).expect("diagnostic rejection");
    assert!(!rejected.report.accepted);
    assert!(rejected.artifact.is_none());
    assert!(
        rejected
            .report
            .blockers
            .contains(&"oof_brier_not_improved".to_string())
    );
    assert!(
        rejected
            .report
            .blockers
            .contains(&"oof_log_loss_not_improved".to_string())
    );

    let mut unordered = improving.clone();
    unordered.swap(10, 11);
    assert!(fit_m3_v3_calibrator(&unordered, "v2-identity", &config).is_err());

    let mut duplicate = improving;
    duplicate.push(duplicate[10].clone());
    assert!(fit_m3_v3_calibrator(&duplicate, "v2-identity", &config).is_err());
}

fn m3_event(index: i64, probability: f64, actual_up: bool) -> M2FutureEvent {
    M2FutureEvent {
        candidate: M2Candidate::M3DistanceShadow,
        model_version: "m3-distance-v2-test".to_string(),
        event_cluster_id: format!("m3-{index:04}"),
        observation_time_ms: 1_000_000 + index * 600_000,
        target_settlement_ms: 1_480_000 + index * 600_000,
        up_probability: probability,
        actual_up,
        session: if index % 2 == 0 { "asia" } else { "us" }.to_string(),
        volatility_regime: if index % 3 == 0 { "low" } else { "medium" }.to_string(),
        actionable: false,
    }
}
