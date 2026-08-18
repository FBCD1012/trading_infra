use std::{
    collections::BTreeMap,
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

use trading_system::research::ten_minute_m2::{
    M2Candidate, M2DatasetRow, M2FutureConfig, M2FutureEvent, M2FutureState, M2Phase,
    M3_V3_CANDIDATE_FILE, M3_V3_FUTURE_EVENTS_FILE, M3_V3_FUTURE_LOCK_FILE,
    M3_V3_TRAINING_REPORT_FILE, M3V3CalibrationArtifact, M3V3CalibrationParameters, M3V3FitConfig,
    M3V3FutureEvent, M3V3FutureGateEvidence, M3V3FutureReadiness, M3V3FutureRequirements,
    build_m2_future_identity, build_m3_v3_future_report, calibrate_m3_probability,
    fit_m3_v3_calibrator, fit_m3_v3_from_v2_source, freeze_m2_model,
    freeze_m3_v3_calibration_artifact, initialize_m2_future_oos, initialize_m3_v3_future_oos,
    load_m3_v3_future_report, load_m3_v3_future_state, m3_v3_future_release_blockers,
    update_m3_v3_future_oos, validate_m3_v3_calibration_artifact,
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

#[test]
fn future_oos_lifecycle_is_paired_strict_idempotent_and_fail_closed() {
    let source = temp_root("m3-v3-future-source");
    let candidate_dir = temp_root("m3-v3-candidate");
    let output = temp_root("m3-v3-future-output");
    let models = frozen_models();
    let identity = build_m2_future_identity(
        PathBuf::from("markouts.csv"),
        PathBuf::from("microstructure.csv"),
        &models,
        &M2FutureConfig::default(),
    )
    .unwrap();
    initialize_m2_future_oos(&source, &identity, &models).unwrap();
    let m3_model_version = identity
        .models
        .iter()
        .find(|model| model.candidate == M2Candidate::M3DistanceShadow)
        .unwrap()
        .model_version
        .clone();
    let cutoff = m3_event(49, 0.65, false).target_settlement_ms;
    let artifact = freeze_m3_v3_calibration_artifact(
        &identity.identity_sha256,
        &m3_model_version,
        cutoff,
        50,
        M3V3CalibrationParameters {
            intercept: -0.1,
            slope: 1.4,
            input_clip: 1e-6,
        },
    )
    .unwrap();
    fs::create_dir_all(&candidate_dir).unwrap();
    fs::write(
        candidate_dir.join(M3_V3_CANDIDATE_FILE),
        serde_json::to_vec_pretty(&artifact).unwrap(),
    )
    .unwrap();

    let initial = initialize_m3_v3_future_oos(
        &candidate_dir,
        &source,
        &output,
        &M3V3FutureRequirements::default(),
    )
    .expect("initialize v3 future OOS");
    assert_eq!(initial.state.identity.frozen_cutoff_ms, cutoff);
    assert_eq!(
        initial.state.identity.source_identity_sha256,
        identity.identity_sha256
    );
    assert_eq!(initial.state.events.len(), 0);
    assert!(!initial.state.actionable);
    assert_eq!(
        fs::read_to_string(output.join(M3_V3_FUTURE_EVENTS_FILE)).unwrap(),
        "event_cluster_id,model_version,observation_time_ms,target_settlement_ms,raw_up_probability,calibrated_up_probability,actual_up,session,volatility_regime,actionable\n"
    );
    assert!(
        fs::read(output.join("m3_calibration_v3_state.json"))
            .unwrap()
            .ends_with(b"\n")
    );
    assert!(
        fs::read(output.join("m3_calibration_v3_report.json"))
            .unwrap()
            .ends_with(b"\n")
    );

    let mut source_events = Vec::new();
    for (index, probability, actual_up) in [(49, 0.65, true), (50, 0.65, true), (51, 0.35, false)] {
        let mut event = m3_event(index, probability, actual_up);
        event.model_version.clone_from(&m3_model_version);
        source_events.push(event);
    }
    source_events.push(M2FutureEvent {
        candidate: M2Candidate::M2ZOnly,
        model_version: models[0].model_version.clone(),
        ..source_events[1].clone()
    });
    write_source_events(&source, &identity, source_events);

    let first = update_m3_v3_future_oos(&output).expect("first future update");
    assert_eq!(first.added_events, 2);
    assert_eq!(first.state.events.len(), 2);
    assert_eq!(first.report.events, 2);
    assert!(first.state.events.iter().all(|event| {
        event.target_settlement_ms > cutoff
            && event.raw_up_probability != event.calibrated_up_probability
            && !event.actionable
    }));
    let repeated = update_m3_v3_future_oos(&output).expect("idempotent update");
    assert_eq!(repeated.added_events, 0);
    assert_eq!(repeated.state.events.len(), 2);
    let csv = fs::read_to_string(output.join(M3_V3_FUTURE_EVENTS_FILE)).unwrap();
    let expected_rows = first
        .state
        .events
        .iter()
        .map(|event| {
            format!(
                "{},{},{},{},{:.12},{:.12},{},{},{},{}\n",
                event.event_cluster_id,
                event.model_version,
                event.observation_time_ms,
                event.target_settlement_ms,
                event.raw_up_probability,
                event.calibrated_up_probability,
                event.actual_up,
                event.session,
                event.volatility_regime,
                event.actionable,
            )
        })
        .collect::<String>();
    assert_eq!(
        csv,
        format!(
            "event_cluster_id,model_version,observation_time_ms,target_settlement_ms,raw_up_probability,calibrated_up_probability,actual_up,session,volatility_regime,actionable\n{expected_rows}"
        )
    );

    let state_before = fs::read(output.join("m3_calibration_v3_state.json")).unwrap();
    let report_before = fs::read(output.join("m3_calibration_v3_report.json")).unwrap();
    assert_eq!(load_m3_v3_future_state(&output).unwrap().events.len(), 2);
    assert_eq!(load_m3_v3_future_report(&output).unwrap().events, 2);
    assert_eq!(
        fs::read(output.join("m3_calibration_v3_state.json")).unwrap(),
        state_before
    );
    assert_eq!(
        fs::read(output.join("m3_calibration_v3_report.json")).unwrap(),
        report_before
    );

    fs::write(output.join(M3_V3_FUTURE_LOCK_FILE), b"held").unwrap();
    let lock_error = update_m3_v3_future_oos(&output).unwrap_err();
    assert!(
        lock_error
            .to_string()
            .contains("M3 v3 future update is already running")
    );
    fs::remove_file(output.join(M3_V3_FUTURE_LOCK_FILE)).unwrap();

    let report_path = output.join("m3_calibration_v3_report.json");
    fs::remove_file(&report_path).unwrap();
    fs::create_dir(&report_path).unwrap();
    let mut recoverable = m3_event(52, 0.72, true);
    recoverable.model_version.clone_from(&m3_model_version);
    write_source_events(&source, &identity, vec![recoverable]);
    assert!(update_m3_v3_future_oos(&output).is_err());
    assert_eq!(load_m3_v3_future_state(&output).unwrap().events.len(), 3);
    fs::remove_dir(&report_path).unwrap();
    let recovered = update_m3_v3_future_oos(&output).expect("recover after second JSON write");
    assert_eq!(recovered.added_events, 0);
    assert_eq!(recovered.report.events, 3);
    assert_eq!(
        fs::read_to_string(output.join(M3_V3_FUTURE_EVENTS_FILE))
            .unwrap()
            .lines()
            .count(),
        4
    );

    let mut mismatched = m3_event(52, 0.8, true);
    mismatched.model_version = "wrong-model".to_string();
    write_source_events(&source, &identity, vec![mismatched]);
    assert!(update_m3_v3_future_oos(&output).is_err());
    assert_eq!(load_m3_v3_future_state(&output).unwrap().events.len(), 3);

    for root in [source, candidate_dir, output] {
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn report_and_gates_require_paired_probability_quality_and_coverage() {
    let source = temp_root("m3-v3-report-source");
    let candidate_dir = temp_root("m3-v3-report-candidate");
    let output = temp_root("m3-v3-report-output");
    let models = frozen_models();
    let identity = build_m2_future_identity(
        PathBuf::from("markouts.csv"),
        PathBuf::from("microstructure.csv"),
        &models,
        &M2FutureConfig::default(),
    )
    .unwrap();
    initialize_m2_future_oos(&source, &identity, &models).unwrap();
    let source_model_version = identity
        .models
        .iter()
        .find(|model| model.candidate == M2Candidate::M3DistanceShadow)
        .unwrap()
        .model_version
        .clone();
    let artifact = freeze_m3_v3_calibration_artifact(
        &identity.identity_sha256,
        &source_model_version,
        900_000,
        100,
        M3V3CalibrationParameters {
            intercept: 0.0,
            slope: 1.0,
            input_clip: 1e-6,
        },
    )
    .unwrap();
    fs::create_dir_all(&candidate_dir).unwrap();
    fs::write(
        candidate_dir.join(M3_V3_CANDIDATE_FILE),
        serde_json::to_vec_pretty(&artifact).unwrap(),
    )
    .unwrap();
    let mut state = initialize_m3_v3_future_oos(
        &candidate_dir,
        &source,
        &output,
        &M3V3FutureRequirements::default(),
    )
    .unwrap()
    .state;
    state.events = (0..1_000)
        .map(|index| {
            let high = index % 10 < 5;
            let actual_up = if high { index % 5 < 4 } else { index % 5 == 0 };
            M3V3FutureEvent {
                event_cluster_id: format!("paired-{index:04}"),
                model_version: source_model_version.clone(),
                observation_time_ms: 1_000_000 + index * 600_000,
                target_settlement_ms: 1_480_000 + index * 600_000,
                raw_up_probability: if high { 0.7 } else { 0.3 },
                calibrated_up_probability: if high { 0.8 } else { 0.2 },
                actual_up,
                session: if index % 2 == 0 { "asia" } else { "us" }.to_string(),
                volatility_regime: if index % 3 == 0 { "low" } else { "medium" }.to_string(),
                actionable: false,
            }
        })
        .collect();

    let checkpoint =
        build_m3_v3_future_report(&trading_system::research::ten_minute_m2::M3V3FutureState {
            events: state.events[..200].to_vec(),
            ..state.clone()
        })
        .expect("initial checkpoint report");
    assert!(checkpoint.initial_checkpoint_reached);
    assert_eq!(checkpoint.readiness, M3V3FutureReadiness::InitialCheckpoint);
    assert!(
        checkpoint
            .blockers
            .contains(&"future_events<1000".to_string())
    );

    let report = build_m3_v3_future_report(&state).expect("formal report");
    assert_eq!(report.raw_metrics.as_ref().unwrap().events, 1_000);
    assert_eq!(report.calibrated_metrics.as_ref().unwrap().events, 1_000);
    assert!(report.brier_improvement.unwrap() > 0.0);
    assert!(report.log_loss_improvement.unwrap() > 0.0);
    assert!(report.brier_improvement_ci95.unwrap().lower > 0.0);
    assert!(report.log_loss_improvement_ci95.unwrap().lower > 0.0);
    assert_eq!(report.readiness, M3V3FutureReadiness::ResearchValidated);
    assert!(report.blockers.is_empty(), "{:?}", report.blockers);
    assert!(!report.actionable);
    assert_eq!(report.session_counts.len(), 2);
    assert_eq!(report.volatility_counts.len(), 2);

    let blockers = m3_v3_future_release_blockers(
        &M3V3FutureGateEvidence {
            events: 999,
            raw_brier: 0.20,
            calibrated_brier: 0.21,
            raw_log_loss: 0.60,
            calibrated_log_loss: 0.61,
            raw_ece: 0.03,
            calibrated_ece: 0.04,
            brier_improvement_ci95: (-0.01, 0.01),
            log_loss_improvement_ci95: (-0.01, 0.01),
            calibration_intercept: 0.2,
            calibration_slope: 0.7,
            high_confidence_events: 49,
            high_confidence_error_rate: Some(0.30),
            sessions: 1,
            volatility_regimes: 1,
            max_session_brier_regression: 0.02,
            max_volatility_brier_regression: 0.02,
        },
        &M3V3FutureRequirements::default(),
    );
    for blocker in [
        "future_events<1000",
        "brier_not_better_than_raw_m3_v2",
        "log_loss_not_better_than_raw_m3_v2",
        "brier_improvement_interval_crosses_zero",
        "log_loss_improvement_interval_crosses_zero",
        "ece_worse_than_raw_m3_v2",
        "calibration_intercept_out_of_range",
        "calibration_slope_out_of_range",
        "high_confidence_events<50",
        "high_confidence_error_rate_too_high",
        "session_coverage<2",
        "volatility_regime_coverage<2",
        "material_session_brier_regression",
        "material_volatility_brier_regression",
    ] {
        assert!(blockers.contains(&blocker.to_string()), "missing {blocker}");
    }

    for root in [source, candidate_dir, output] {
        fs::remove_dir_all(root).unwrap();
    }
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

fn write_source_events(
    source: &std::path::Path,
    identity: &trading_system::research::ten_minute_m2::M2FutureIdentity,
    events: Vec<M2FutureEvent>,
) {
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
}
