use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

use trading_research::ten_minute_m2::{
    M2_FUTURE_EVENTS_FILE, M2_FUTURE_FEATURE_LEDGER_FILE, M2_FUTURE_REPORT_FILE,
    M2_FUTURE_STATE_FILE, M2Candidate, M2Dataset, M2DatasetConfig, M2DatasetManifest, M2DatasetRow,
    M2FutureConfig, M2FutureEvent, M2FutureGateEvidence, M2Phase, M2SourceProvenance,
    build_m2_future_identity, build_m2_future_report, freeze_m2_model, initialize_m2_future_oos,
    load_m2_future_report, load_m2_future_state, m2_future_release_blockers, score_m2_future_rows,
    update_m2_future_oos_with_dataset,
};

static NEXT_ROOT: AtomicU64 = AtomicU64::new(0);

#[test]
fn future_identity_and_scoring_support_selected_m2_z_and_m3_candidates() {
    let root = temp_root();
    let models = frozen_models()
        .into_iter()
        .filter(|model| model.candidate != M2Candidate::M2ZMomentum)
        .collect::<Vec<_>>();
    let identity = build_m2_future_identity(
        PathBuf::from("markouts.csv"),
        PathBuf::from("microstructure.csv"),
        &models,
        &M2FutureConfig::default(),
    )
    .expect("build selected-candidate identity");

    assert_eq!(
        identity
            .models
            .iter()
            .map(|model| model.candidate)
            .collect::<Vec<_>>(),
        vec![M2Candidate::M2ZOnly, M2Candidate::M3DistanceShadow]
    );
    initialize_m2_future_oos(&root, &identity, &models).expect("initialize selected candidates");
    assert!(root.join("models/m2_z_only.v2.json").is_file());
    assert!(root.join("models/m3_distance_shadow.v2.json").is_file());
    assert!(!root.join("models/m2_z_momentum.v2.json").exists());

    let events = score_m2_future_rows(
        &identity,
        &models,
        &[
            row("selected-m2", 500_001, 980_001, M2Phase::M2, 1.0),
            row("selected-m3", 500_002, 980_002, M2Phase::M3, -1.0),
        ],
        &BTreeSet::new(),
    )
    .expect("score selected candidates");
    assert_eq!(events.len(), 2);
    assert!(
        events
            .iter()
            .all(|event| event.candidate != M2Candidate::M2ZMomentum)
    );
    fs::remove_dir_all(root).expect("remove fixture");
}

#[test]
fn future_identity_binds_corrected_protocol_and_frozen_models() {
    let models = frozen_models();
    let identity = build_m2_future_identity(
        PathBuf::from("markouts.csv"),
        PathBuf::from("microstructure.csv"),
        &models,
        &M2FutureConfig::default(),
    )
    .expect("build future identity");

    assert_eq!(identity.dataset_schema_version, "ten-minute-m2-dataset.v2");
    assert_eq!(identity.frozen_cutoff_ms, 500_000);
    assert_eq!(identity.models.len(), 3);
    assert_eq!(identity.dataset_config, M2DatasetConfig::default());
    assert!(!identity.identity_sha256.is_empty());
    assert!(!identity.actionable);
    assert_eq!(identity.requirements.min_events, 1_000);
    assert_eq!(identity.requirements.min_high_confidence_events, 50);
}

#[test]
fn strict_future_scoring_rejects_cutoff_rows_and_is_idempotent() {
    let models = frozen_models();
    let identity = build_m2_future_identity(
        PathBuf::from("markouts.csv"),
        PathBuf::from("microstructure.csv"),
        &models,
        &M2FutureConfig::default(),
    )
    .expect("build identity");
    let rows = vec![
        row("at-cutoff", 500_000, 500_000, M2Phase::M2, 1.0),
        row("future-m2", 500_001, 980_001, M2Phase::M2, 1.0),
        row("future-m3", 500_002, 980_002, M2Phase::M3, -1.0),
    ];

    let first = score_m2_future_rows(&identity, &models, &rows, &BTreeSet::new())
        .expect("score future rows");
    assert_eq!(first.len(), 3);
    assert!(
        first
            .iter()
            .all(|event| event.observation_time_ms > 500_000)
    );
    assert!(
        first
            .iter()
            .all(|event| event.target_settlement_ms > 500_000)
    );
    assert!(first.iter().all(|event| !event.actionable));
    assert_eq!(
        first
            .iter()
            .filter(|event| event.event_cluster_id == "future-m2")
            .count(),
        2
    );
    assert_eq!(
        first
            .iter()
            .filter(|event| event.event_cluster_id == "future-m3")
            .count(),
        1
    );

    let existing = first
        .iter()
        .map(|event| event.dedup_key())
        .collect::<BTreeSet<_>>();
    let second =
        score_m2_future_rows(&identity, &models, &rows, &existing).expect("repeat scoring");
    assert!(second.is_empty());
}

#[test]
fn persisted_future_state_survives_restart_without_duplicate_events() {
    let root = temp_root();
    let models = frozen_models();
    let identity = build_m2_future_identity(
        PathBuf::from("markouts.csv"),
        PathBuf::from("microstructure.csv"),
        &models,
        &M2FutureConfig::default(),
    )
    .expect("build identity");
    initialize_m2_future_oos(&root, &identity, &models).expect("initialize future OOS");
    assert_eq!(
        fs::read_to_string(root.join(M2_FUTURE_EVENTS_FILE)).unwrap(),
        "candidate,model_version,event_cluster_id,observation_time_ms,target_settlement_ms,up_probability,actual_up,session,volatility_regime,actionable\n"
    );
    assert_eq!(
        fs::read_to_string(root.join(M2_FUTURE_FEATURE_LEDGER_FILE)).unwrap(),
        "schema_version,event_cluster_id,phase,observation_time_ms,scheduled_phase_time_ms,target_settlement_ms,strike_price,current_price,distance_to_strike_bps,remaining_volatility_bps,remaining_secs,z_remaining,price_change_60s_bps,actual_up,snapshot_age_ms,source_model_versions,actionable\n"
    );
    for candidate in M2Candidate::ALL {
        assert!(
            root.join("models")
                .join(format!("{}.json", candidate.name()))
                .is_file()
        );
    }
    assert!(
        fs::read(root.join(M2_FUTURE_STATE_FILE))
            .unwrap()
            .ends_with(b"\n")
    );
    assert!(
        fs::read(root.join(M2_FUTURE_REPORT_FILE))
            .unwrap()
            .ends_with(b"\n")
    );

    let fixture_dataset = dataset(vec![
        row("future-m2", 500_001, 980_001, M2Phase::M2, 1.0),
        row("future-m3", 500_002, 980_002, M2Phase::M3, -1.0),
    ]);
    let first = update_m2_future_oos_with_dataset(&root, &fixture_dataset).expect("first update");
    assert_eq!(first.added_events, 3);
    assert_eq!(first.state.events.len(), 3);

    let restored = load_m2_future_state(&root).expect("restore state");
    assert_eq!(restored.events.len(), 3);
    let second = update_m2_future_oos_with_dataset(&root, &fixture_dataset).expect("repeat update");
    assert_eq!(second.added_events, 0);
    assert_eq!(second.state.events.len(), 3);

    let events = fs::read_to_string(root.join(M2_FUTURE_EVENTS_FILE)).expect("read event CSV");
    let expected_rows = first
        .state
        .events
        .iter()
        .map(|event| {
            format!(
                "{},{},{},{},{},{:.12},{},{},{},{}\n",
                event.candidate.name(),
                event.model_version,
                event.event_cluster_id,
                event.observation_time_ms,
                event.target_settlement_ms,
                event.up_probability,
                event.actual_up,
                event.session,
                event.volatility_regime,
                event.actionable,
            )
        })
        .collect::<String>();
    assert_eq!(
        events,
        format!(
            "candidate,model_version,event_cluster_id,observation_time_ms,target_settlement_ms,up_probability,actual_up,session,volatility_regime,actionable\n{expected_rows}"
        )
    );

    let lock_path = root.join("m2_future_oos_state_v2.lock");
    fs::write(&lock_path, b"held").unwrap();
    let lock_error = update_m2_future_oos_with_dataset(&root, &fixture_dataset).unwrap_err();
    assert!(
        lock_error
            .to_string()
            .contains("M2 future OOS update is already running")
    );
    fs::remove_file(lock_path).unwrap();

    let report_path = root.join(M2_FUTURE_REPORT_FILE);
    fs::remove_file(&report_path).unwrap();
    fs::create_dir(&report_path).unwrap();
    let recovery_dataset = dataset(vec![row("recovery", 500_003, 980_003, M2Phase::M3, 1.0)]);
    assert!(update_m2_future_oos_with_dataset(&root, &recovery_dataset).is_err());
    assert_eq!(load_m2_future_state(&root).unwrap().events.len(), 4);
    fs::remove_dir(&report_path).unwrap();
    let recovered = update_m2_future_oos_with_dataset(&root, &recovery_dataset).unwrap();
    assert_eq!(recovered.added_events, 0);
    assert_eq!(load_m2_future_report(&root).unwrap().total_events, 4);
    assert!(initialize_m2_future_oos(&root, &identity, &models).is_err());
    fs::remove_dir_all(root).expect("remove fixture");
}

#[test]
fn feature_ledger_appends_complete_rows_idempotently_and_rotates_incompatible_schema() {
    let root = temp_root();
    let models = frozen_models();
    let identity = build_m2_future_identity(
        PathBuf::from("markouts.csv"),
        PathBuf::from("microstructure.csv"),
        &models,
        &M2FutureConfig::default(),
    )
    .unwrap();
    initialize_m2_future_oos(&root, &identity, &models).unwrap();
    let feature_path = root.join(M2_FUTURE_FEATURE_LEDGER_FILE);
    let legacy_bytes = b"old,incompatible,header\nlegacy,row\n";
    fs::write(&feature_path, legacy_bytes).unwrap();
    let dataset = dataset(vec![
        row("future-event", 500_001, 980_001, M2Phase::M2, 1.25),
        row("future-event", 500_002, 980_001, M2Phase::M3, 1.50),
    ]);

    update_m2_future_oos_with_dataset(&root, &dataset).unwrap();
    let first = fs::read_to_string(&feature_path).unwrap();
    assert_eq!(first.lines().count(), 3);
    assert!(
        first
            .lines()
            .next()
            .unwrap()
            .starts_with("schema_version,event_cluster_id,phase")
    );
    assert!(first.contains("ten-minute-m2-feature-ledger.v3,future-event,m2"));
    assert!(first.contains(",1.25,1.25,true,"));
    assert!(first.contains(",1.5,1.5,true,"));
    let legacy_path = fs::read_dir(&root)
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .find(|path| {
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("m2_future_feature_ledger_v3.csv.legacy.")
        })
        .expect("rotated legacy ledger");
    assert_eq!(fs::read(legacy_path).unwrap(), legacy_bytes);

    update_m2_future_oos_with_dataset(&root, &dataset).unwrap();
    assert_eq!(fs::read_to_string(&feature_path).unwrap(), first);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn report_measures_probability_quality_against_both_baselines() {
    let models = frozen_models();
    let identity = build_m2_future_identity(
        PathBuf::from("markouts.csv"),
        PathBuf::from("microstructure.csv"),
        &models,
        &M2FutureConfig::default(),
    )
    .expect("build identity");
    let model_version = identity
        .models
        .iter()
        .find(|model| model.candidate == M2Candidate::M2ZOnly)
        .expect("M2 model")
        .model_version
        .clone();
    let mut state = trading_research::ten_minute_m2::M2FutureState {
        schema_version: "ten-minute-m2-future-oos.v2".to_string(),
        identity,
        events: Vec::new(),
        last_dataset_rejections: BTreeMap::new(),
        actionable: false,
    };
    for (index, probability, actual_up, session, regime) in [
        (0, 0.9, true, "asia", "low"),
        (1, 0.1, false, "asia", "medium"),
        (2, 0.8, true, "us", "low"),
        (3, 0.2, false, "us", "medium"),
    ] {
        state.events.push(M2FutureEvent {
            candidate: M2Candidate::M2ZOnly,
            model_version: model_version.clone(),
            event_cluster_id: format!("report-{index}"),
            observation_time_ms: 600_000 + index,
            target_settlement_ms: 1_080_000 + index,
            up_probability: probability,
            actual_up,
            session: session.to_string(),
            volatility_regime: regime.to_string(),
            actionable: false,
        });
    }

    let report = build_m2_future_report(&state).expect("build report");
    let candidate = report
        .candidates
        .get("m2_z_only.v2")
        .expect("M2 candidate report");
    let metrics = candidate.metrics.as_ref().expect("candidate metrics");
    assert_eq!(candidate.events, 4);
    assert!((metrics.brier - 0.025).abs() < 1e-12);
    assert!((metrics.log_loss - 0.164_252_033_486_018).abs() < 1e-12);
    assert!((metrics.auc - 1.0).abs() < 1e-12);
    assert_eq!(metrics.high_confidence_events, 4);
    assert_eq!(metrics.high_confidence_error_rate, Some(0.0));
    assert_eq!(candidate.session_counts["asia"], 2);
    assert_eq!(candidate.session_counts["us"], 2);
    assert_eq!(candidate.volatility_counts["low"], 2);
    assert_eq!(candidate.volatility_counts["medium"], 2);
    assert!((candidate.fixed_half.as_ref().unwrap().brier - 0.25).abs() < 1e-12);
    assert!((candidate.frozen_training_rate.as_ref().unwrap().probability - 0.5).abs() < 1e-12);
    assert!(candidate.brier_improvement_ci95.is_some());
    assert!(
        candidate
            .blockers
            .contains(&"future_events<1000".to_string())
    );
    assert!(!candidate.actionable);
    assert!(!report.actionable);
}

#[test]
fn release_gate_exposes_every_probability_quality_failure() {
    let evidence = M2FutureGateEvidence {
        events: 999,
        brier: 0.26,
        log_loss: 0.70,
        frozen_baseline_brier: 0.24,
        frozen_baseline_log_loss: 0.68,
        brier_improvement_ci95: (-0.01, 0.02),
        calibration_intercept: 0.2,
        calibration_slope: 0.7,
        high_confidence_events: 49,
        high_confidence_error_rate: Some(0.30),
        sessions: 1,
        volatility_regimes: 1,
    };
    let blockers = m2_future_release_blockers(&evidence, &Default::default());
    for blocker in [
        "future_events<1000",
        "brier_not_better_than_half",
        "log_loss_not_better_than_half",
        "brier_not_better_than_frozen_rate",
        "log_loss_not_better_than_frozen_rate",
        "brier_improvement_interval_crosses_zero",
        "calibration_intercept_out_of_range",
        "calibration_slope_out_of_range",
        "high_confidence_events<50",
        "high_confidence_error_rate_too_high",
        "session_coverage<2",
        "volatility_regime_coverage<2",
    ] {
        assert!(blockers.contains(&blocker.to_string()), "missing {blocker}");
    }
}

fn frozen_models() -> Vec<trading_research::ten_minute_m2::FrozenM2ProbabilityModel> {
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
            "corrected-protocol-v2",
            500_000,
            &[
                row("train-a", 1_000, 480_000, phase, -1.0),
                row("train-b", 2_000, 500_000, phase, 1.0),
            ],
            coefficients,
            0.03,
        )
        .expect("freeze model")
    })
    .collect()
}

fn row(
    event: &str,
    observation_time_ms: i64,
    target_settlement_ms: i64,
    phase: M2Phase,
    z_remaining: f64,
) -> M2DatasetRow {
    M2DatasetRow {
        event_cluster_id: event.to_string(),
        phase,
        window_start_ms: observation_time_ms
            - if phase == M2Phase::M2 {
                120_000
            } else {
                180_000
            },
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

fn dataset(rows: Vec<M2DatasetRow>) -> M2Dataset {
    let source = M2SourceProvenance {
        path: PathBuf::from("source.csv"),
        sha256: "sha256".to_string(),
        rows: rows.len(),
        first_time_ms: rows.first().map(|row| row.observation_time_ms),
        last_time_ms: rows.last().map(|row| row.observation_time_ms),
    };
    M2Dataset {
        manifest: M2DatasetManifest {
            schema_version: "ten-minute-m2-dataset.v2".to_string(),
            cohort: "future_oos_v2".to_string(),
            max_markout_lag_ms: 5_000,
            max_snapshot_age_ms: 2_000,
            max_m0_anchor_delay_ms: 10_000,
            input_markout_rows: rows.len(),
            input_microstructure_rows: rows.len(),
            independent_events: rows
                .iter()
                .map(|row| row.event_cluster_id.as_str())
                .collect::<BTreeSet<_>>()
                .len(),
            scored_events: rows
                .iter()
                .map(|row| row.event_cluster_id.as_str())
                .collect::<BTreeSet<_>>()
                .len(),
            duplicate_markout_rows: 0,
            dataset_cutoff_ms: rows.iter().map(|row| row.target_settlement_ms).max(),
            rejection_counts: BTreeMap::new(),
            markout_source: source.clone(),
            microstructure_source: source,
        },
        rows,
    }
}

fn temp_root() -> PathBuf {
    std::env::temp_dir().join(format!(
        "m2-future-oos-{}-{}",
        std::process::id(),
        NEXT_ROOT.fetch_add(1, Ordering::Relaxed)
    ))
}
