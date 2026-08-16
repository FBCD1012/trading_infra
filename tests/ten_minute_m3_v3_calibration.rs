use std::{
    collections::BTreeMap,
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

use trading_system::research::ten_minute_m2::{
    M2Candidate, M2DatasetRow, M2FutureConfig, M2FutureEvent, M2FutureState, M2Phase,
    M3_V3_CANDIDATE_FILE, M3_V3_TRAINING_REPORT_FILE, M3V3CalibrationArtifact,
    M3V3CalibrationParameters, M3V3FitConfig, build_m2_future_identity, calibrate_m3_probability,
    fit_m3_v3_calibrator, fit_m3_v3_from_v2_source, freeze_m2_model,
    freeze_m3_v3_calibration_artifact, initialize_m2_future_oos,
    validate_m3_v3_calibration_artifact,
};

static NEXT_ROOT: AtomicU64 = AtomicU64::new(0);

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
        "v2-identity-test",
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
fn fit_workflow_isolated_filters_source_and_persists_rejections() {
    let source = temp_root("m3-v3-source");
    let output = temp_root("m3-v3-output");
    let models = frozen_models();
    let m3_model_version = models
        .iter()
        .find(|model| model.candidate == M2Candidate::M3DistanceShadow)
        .unwrap()
        .model_version
        .clone();
    let identity = build_m2_future_identity(
        PathBuf::from("markouts.csv"),
        PathBuf::from("microstructure.csv"),
        &models,
        &M2FutureConfig::default(),
    )
    .expect("source identity");
    initialize_m2_future_oos(&source, &identity, &models).expect("initialize source");
    let mut events = (0..100)
        .map(|index| {
            let actual_up = index % 2 == 0;
            let mut event = m3_event(index, if actual_up { 0.65 } else { 0.35 }, actual_up);
            event.model_version.clone_from(&m3_model_version);
            event
        })
        .collect::<Vec<_>>();
    events.push(events[10].clone());
    events.push(M2FutureEvent {
        candidate: M2Candidate::M2ZOnly,
        model_version: models[0].model_version.clone(),
        ..events[0].clone()
    });
    let state = M2FutureState {
        schema_version: identity.schema_version.clone(),
        identity: identity.clone(),
        events,
        last_dataset_rejections: BTreeMap::new(),
        actionable: false,
    };
    fs::write(
        source.join("m2_future_oos_state_v2.json"),
        serde_json::to_vec_pretty(&state).unwrap(),
    )
    .unwrap();
    let config = M3V3FitConfig {
        frozen_cutoff_ms: m3_event(99, 0.65, false).target_settlement_ms,
        min_events: 60,
        min_training_events: 40,
        fold_events: 20,
        ..M3V3FitConfig::default()
    };
    let fitted = fit_m3_v3_from_v2_source(&source, &output, &config).expect("fit workflow");
    assert!(fitted.report.accepted);
    assert_eq!(fitted.report.development_events, 100);
    assert_eq!(
        fitted.report.source_identity_sha256,
        identity.identity_sha256
    );
    assert!(output.join(M3_V3_CANDIDATE_FILE).is_file());
    assert!(output.join(M3_V3_TRAINING_REPORT_FILE).is_file());
    assert!(!fitted.artifact.unwrap().actionable);
    assert!(fit_m3_v3_from_v2_source(&source, &output, &config).is_err());

    let rejected_source = temp_root("m3-v3-rejected-source");
    let rejected_output = temp_root("m3-v3-rejected-output");
    initialize_m2_future_oos(&rejected_source, &identity, &models).expect("rejected source");
    let flat_events = (0..100)
        .map(|index| {
            let mut event = m3_event(index, 0.5, index % 2 == 0);
            event.model_version.clone_from(&m3_model_version);
            event
        })
        .collect();
    let rejected_state = M2FutureState {
        schema_version: identity.schema_version.clone(),
        identity,
        events: flat_events,
        last_dataset_rejections: BTreeMap::new(),
        actionable: false,
    };
    fs::write(
        rejected_source.join("m2_future_oos_state_v2.json"),
        serde_json::to_vec_pretty(&rejected_state).unwrap(),
    )
    .unwrap();
    let rejected = fit_m3_v3_from_v2_source(&rejected_source, &rejected_output, &config)
        .expect("persist rejection");
    assert!(!rejected.report.accepted);
    assert!(rejected_output.join(M3_V3_TRAINING_REPORT_FILE).is_file());
    assert!(!rejected_output.join(M3_V3_CANDIDATE_FILE).exists());

    let conflict_source = temp_root("m3-v3-conflict-source");
    let conflict_output = temp_root("m3-v3-conflict-output");
    initialize_m2_future_oos(&conflict_source, &rejected_state.identity, &models)
        .expect("conflict source");
    let mut conflict_state = rejected_state;
    let mut conflicting = conflict_state.events[10].clone();
    conflicting.up_probability = 0.9;
    conflict_state.events.push(conflicting);
    fs::write(
        conflict_source.join("m2_future_oos_state_v2.json"),
        serde_json::to_vec_pretty(&conflict_state).unwrap(),
    )
    .unwrap();
    assert!(fit_m3_v3_from_v2_source(&conflict_source, &conflict_output, &config).is_err());

    for root in [
        source,
        output,
        rejected_source,
        rejected_output,
        conflict_source,
    ] {
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn chronological_oof_uses_only_prior_events_and_rejects_no_improvement() {
    let improving = (0..100)
        .map(|index| {
            let actual_up = index % 2 == 0;
            m3_event(index, if actual_up { 0.65 } else { 0.35 }, actual_up)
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
    assert!(output.report.calibrated_oof_metrics.log_loss < output.report.raw_oof_metrics.log_loss);
    assert!(output.report.folds.iter().all(|fold| {
        fold.train_through_ms < fold.validation_start_ms
            && fold.parameters.slope.is_finite()
            && fold.parameters.slope > 0.0
    }));
    let repeated =
        fit_m3_v3_calibrator(&improving, "v2-identity", &config).expect("repeat deterministic fit");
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

fn frozen_models() -> Vec<trading_system::research::ten_minute_m2::FrozenM2ProbabilityModel> {
    [
        (M2Candidate::M2ZOnly, vec![0.0, 1.0]),
        (M2Candidate::M2ZMomentum, vec![0.0, 1.0, 0.0]),
        (M2Candidate::M3DistanceShadow, vec![0.0, 1.0]),
    ]
    .into_iter()
    .map(|(candidate, coefficients)| {
        let phase = candidate.phase();
        freeze_m2_model(
            candidate,
            "m3-v3-source-protocol",
            500_000,
            &[
                dataset_row("train-a", 1_000, 480_000, phase, -1.0),
                dataset_row("train-b", 2_000, 500_000, phase, 1.0),
            ],
            coefficients,
            0.03,
        )
        .unwrap()
    })
    .collect()
}

fn dataset_row(
    event: &str,
    observation_time_ms: i64,
    target_settlement_ms: i64,
    phase: M2Phase,
    z_remaining: f64,
) -> M2DatasetRow {
    M2DatasetRow {
        event_cluster_id: event.to_string(),
        phase,
        window_start_ms: observation_time_ms - 120_000,
        observation_time_ms,
        observation_id: format!("observation-{event}"),
        target_settlement_ms,
        strike_price: 100.0,
        current_price: 100.0 + z_remaining / 10.0,
        distance_to_strike_bps: z_remaining * 10.0,
        m0_remaining_volatility_bps: 10.0,
        remaining_secs: if phase == M2Phase::M2 { 480 } else { 420 },
        z_remaining,
        price_change_60s_bps: Some(z_remaining),
        actual_up: z_remaining >= 0.0,
    }
}

fn temp_root(prefix: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "{prefix}-{}-{}",
        std::process::id(),
        NEXT_ROOT.fetch_add(1, Ordering::Relaxed)
    ))
}
