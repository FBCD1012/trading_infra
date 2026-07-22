use trading_system::{
    config::{
        FrozenMicrostructureCandidateConfig, MicrostructureFreezeConfig,
        MicrostructureFreezeRejectionConfig, MicrostructureFreezeThresholdConfig,
    },
    research::microstructure_edge::{
        EdgeBaselineConfig, MarkoutSchema, MicrostructureMarkoutRecord, build_freeze_window_metrics,
    },
    research::microstructure_freeze::{
        CandidateSignature, FreezeBlockEvidence, FreezeWindowMetric, FreezeWindowUpdate,
        FrozenCandidateStatus, MicrostructureFreezeState, ProcessedFreezeWindow,
        acquire_freeze_state_lock, apply_freeze_window, load_freeze_state,
        persist_freeze_state_atomic,
    },
};

fn thresholds(min_windows: usize, min_samples: usize) -> MicrostructureFreezeThresholdConfig {
    MicrostructureFreezeThresholdConfig {
        min_windows,
        min_blocks: 1,
        min_samples,
        min_positive_ev_window_ratio: 0.5,
        min_positive_edge_window_ratio: 0.5,
        min_condition_ev_r: 0.0,
        min_edge_vs_baseline_r: 0.0,
        require_positive_ci_lower: false,
    }
}

fn candidate(id: &str, frozen_at: &str) -> FrozenMicrostructureCandidateConfig {
    FrozenMicrostructureCandidateConfig {
        id: id.to_string(),
        version: 1,
        schema_version: "microstructure.v3".to_string(),
        feature_version: "flow6w-depth-v1".to_string(),
        cluster_gap_sec: 15,
        flow_state: "ImpulseOnly".to_string(),
        cvd_trend: "Up".to_string(),
        depth_pressure: "SellStrengthening".to_string(),
        trade_side: "FollowCvd".to_string(),
        vp_10m_position: "InsideValueArea".to_string(),
        market_session: "US".to_string(),
        volatility_bucket: "Low".to_string(),
        horizon_sec: 600,
        payout_r: 0.8,
        frozen_at: Some(frozen_at.to_string()),
    }
}

fn config(candidates: Vec<FrozenMicrostructureCandidateConfig>) -> MicrostructureFreezeConfig {
    MicrostructureFreezeConfig {
        enabled: true,
        state_path: "unused-state.json".to_string(),
        report_template: "unused-report.json".to_string(),
        max_active_candidates: 20,
        max_active_contexts_per_family: 2,
        auto_register_paper: false,
        auto_register_live: false,
        nomination: thresholds(2, 4),
        review: thresholds(3, 6),
        rejection: MicrostructureFreezeRejectionConfig {
            enabled: true,
            min_observed_windows: 3,
            max_edge_ci_upper_r: 0.0,
            max_edge_vs_baseline_r: 0.0,
            max_positive_edge_window_ratio: 0.25,
        },
        candidates,
    }
}

fn signature() -> CandidateSignature {
    CandidateSignature {
        schema_version: "microstructure.v3".to_string(),
        feature_version: "flow6w-depth-v1".to_string(),
        cluster_gap_sec: 15,
        flow_state: "ImpulseOnly".to_string(),
        cvd_trend: "Up".to_string(),
        depth_pressure: "SellStrengthening".to_string(),
        trade_side: "FollowCvd".to_string(),
        vp_10m_position: "InsideValueArea".to_string(),
        market_session: "US".to_string(),
        volatility_bucket: "Low".to_string(),
        horizon_sec: 600,
        payout_r: 0.8,
    }
}

fn metric(samples: usize, wins: usize) -> FreezeWindowMetric {
    FreezeWindowMetric {
        signature: signature(),
        samples,
        wins,
        distinct_10m_blocks: 2,
        condition_ev_r: if wins * 2 >= samples { 0.2 } else { -0.2 },
        baseline_ev_r: -0.1,
        edge_vs_baseline_r: if wins * 2 >= samples { 0.3 } else { -0.1 },
        condition_ev_ci_lower_r: -0.1,
        edge_ci_lower_r: -0.1,
        blocks: vec![
            FreezeBlockEvidence {
                block_start_ms: 0,
                samples: samples.saturating_sub(1).max(1),
                wins: wins.saturating_sub(1),
                condition_payoff_sum_r: if wins * 2 >= samples { 0.2 } else { -0.2 }
                    * samples.saturating_sub(1).max(1) as f64,
                edge_sum_r: if wins * 2 >= samples { 0.3 } else { -0.1 }
                    * samples.saturating_sub(1).max(1) as f64,
            },
            FreezeBlockEvidence {
                block_start_ms: 600_000,
                samples: 1,
                wins: usize::from(wins > 0),
                condition_payoff_sum_r: if wins * 2 >= samples { 0.2 } else { -0.2 },
                edge_sum_r: if wins * 2 >= samples { 0.3 } else { -0.1 },
            },
        ],
    }
}

fn window(id: &str, start_ms: i64, metrics: Vec<FreezeWindowMetric>) -> FreezeWindowUpdate {
    let mut metrics = metrics;
    for metric in &mut metrics {
        for block in &mut metric.blocks {
            if block.block_start_ms < start_ms {
                block.block_start_ms += start_ms;
            }
        }
    }
    FreezeWindowUpdate {
        window_id: id.to_string(),
        window_start_ms: start_ms,
        window_end_ms: start_ms + 7_200_000,
        finalized_at_ms: start_ms + 7_800_000,
        metrics,
    }
}

fn markout(
    sample_time: &str,
    raw_markout_bps: f64,
    flow_state: &str,
    cvd_trend: &str,
    depth_pressure: &str,
    session: &str,
    volatility_bps: f64,
) -> MicrostructureMarkoutRecord {
    MicrostructureMarkoutRecord {
        schema: MarkoutSchema::V3,
        schema_version: "microstructure.v3".to_string(),
        feature_version: "flow6w-depth-v1".to_string(),
        run_id: "test-run".to_string(),
        observation_id: format!("obs:{sample_time}"),
        event_cluster_id: format!("cluster:{sample_time}"),
        sample_id: format!("sample:{sample_time}"),
        sample_time: sample_time.to_string(),
        target_markout_time: String::new(),
        actual_markout_time: String::new(),
        markout_lag_ms: Some(0),
        horizon_sec: 600,
        raw_markout_bps,
        sample_type: "periodic".to_string(),
        flow_state: flow_state.to_string(),
        cvd_trend: cvd_trend.to_string(),
        depth_pressure: depth_pressure.to_string(),
        research_action: "NO_TRADE".to_string(),
        research_direction: "None".to_string(),
        research_reason: "test".to_string(),
        data_confidence: "High".to_string(),
        execution_grade: true,
        vp_10m_poc: Some(100.0),
        vp_10m_position: "InsideValueArea".to_string(),
        vp_10m_delta: Some(1.0),
        market_session: session.to_string(),
        volatility_60s_bps: Some(volatility_bps),
        sample_latency_ms: Some(100),
        sample_orderbook_age_ms: Some(50),
    }
}

#[test]
fn window_metrics_split_frozen_signatures_by_session_and_volatility() {
    let records = vec![
        markout(
            "2026-07-21T00:00:00Z",
            10.0,
            "ImpulseOnly",
            "Up",
            "SellStrengthening",
            "Asia",
            2.0,
        ),
        markout(
            "2026-07-21T00:11:00Z",
            8.0,
            "ImpulseOnly",
            "Up",
            "SellStrengthening",
            "Europe",
            8.0,
        ),
        markout(
            "2026-07-21T00:20:00Z",
            -5.0,
            "EffectiveImpulse",
            "Down",
            "Mixed",
            "Europe",
            4.0,
        ),
    ];
    let metrics = build_freeze_window_metrics(
        &records,
        EdgeBaselineConfig {
            min_samples: 1,
            ..EdgeBaselineConfig::default()
        },
        1_784_592_000_000,
        1_784_599_200_000,
    );

    let asia_medium = metrics
        .iter()
        .find(|metric| {
            metric.signature.flow_state == "ImpulseOnly"
                && metric.signature.trade_side == "FollowCvd"
                && metric.signature.market_session == "Asia"
                && metric.signature.volatility_bucket == "Medium"
        })
        .expect("Asia medium frozen candidate metric");
    let europe_high = metrics
        .iter()
        .find(|metric| {
            metric.signature.flow_state == "ImpulseOnly"
                && metric.signature.trade_side == "FollowCvd"
                && metric.signature.market_session == "Europe"
                && metric.signature.volatility_bucket == "High"
        })
        .expect("Europe high frozen candidate metric");

    assert_eq!(asia_medium.samples, 1);
    assert_eq!(europe_high.samples, 1);
    assert_ne!(
        asia_medium.signature.condition_hash(),
        europe_high.signature.condition_hash()
    );
}

#[test]
fn frozen_edge_baseline_matches_candidate_session_and_volatility() {
    let records = vec![
        markout(
            "2026-07-21T00:00:00Z",
            10.0,
            "ImpulseOnly",
            "Up",
            "SellStrengthening",
            "US",
            1.0,
        ),
        markout(
            "2026-07-21T00:11:00Z",
            -10.0,
            "EffectiveImpulse",
            "Up",
            "Mixed",
            "US",
            8.0,
        ),
    ];
    let metrics = build_freeze_window_metrics(
        &records,
        EdgeBaselineConfig {
            min_samples: 1,
            ..EdgeBaselineConfig::default()
        },
        1_784_592_000_000,
        1_784_599_200_000,
    );

    let candidate = metrics
        .iter()
        .find(|metric| metric.signature == signature())
        .expect("US low candidate metric");
    assert!((candidate.condition_ev_r - 0.8).abs() < 1e-9);
    assert!((candidate.baseline_ev_r - 0.8).abs() < 1e-9);
    assert!(candidate.edge_vs_baseline_r.abs() < 1e-9);
}

#[test]
fn configured_candidate_ignores_pre_freeze_windows() {
    let freeze_at = "2026-07-21T04:00:00Z";
    let config = config(vec![candidate("MS-CANDIDATE-001", freeze_at)]);
    let mut state = MicrostructureFreezeState::default();

    apply_freeze_window(
        &mut state,
        &config,
        &window("before", 1_784_599_200_000, vec![metric(4, 3)]),
    )
    .unwrap();

    let frozen = state.candidates.get("MS-CANDIDATE-001").unwrap();
    assert_eq!(frozen.status, FrozenCandidateStatus::FrozenValidating);
    assert_eq!(frozen.validation.observed_windows, 0);
    assert_eq!(frozen.validation.samples, 0);
    assert!(!config.auto_register_paper);
    assert!(!config.auto_register_live);
}

#[test]
fn automatic_nomination_freezes_at_window_end_without_reusing_discovery_samples() {
    let config = config(Vec::new());
    let mut state = MicrostructureFreezeState::default();

    apply_freeze_window(
        &mut state,
        &config,
        &window("discovery-1", 1_784_620_800_000, vec![metric(2, 2)]),
    )
    .unwrap();
    let report = apply_freeze_window(
        &mut state,
        &config,
        &window("discovery-2", 1_784_628_000_000, vec![metric(2, 2)]),
    )
    .unwrap();

    assert_eq!(report.newly_frozen.len(), 1);
    let id = &report.newly_frozen[0];
    let frozen = state.candidates.get(id).unwrap();
    assert_eq!(frozen.frozen_at_ms, 1_784_635_200_000);
    assert_eq!(frozen.discovery_at_freeze.samples, 4);
    assert_eq!(frozen.validation.samples, 0);
    assert_eq!(frozen.validation.observed_windows, 0);
}

#[test]
fn first_complete_post_freeze_window_enters_validation() {
    let config = config(Vec::new());
    let mut state = MicrostructureFreezeState::default();
    apply_freeze_window(
        &mut state,
        &config,
        &window("discovery-1", 1_784_620_800_000, vec![metric(2, 2)]),
    )
    .unwrap();
    let frozen = apply_freeze_window(
        &mut state,
        &config,
        &window("discovery-2", 1_784_628_000_000, vec![metric(2, 2)]),
    )
    .unwrap()
    .newly_frozen[0]
        .clone();

    apply_freeze_window(
        &mut state,
        &config,
        &window("validation-1", 1_784_635_200_000, vec![metric(3, 2)]),
    )
    .unwrap();

    let candidate = state.candidates.get(&frozen).unwrap();
    assert_eq!(candidate.validation.observed_windows, 1);
    assert_eq!(candidate.validation.active_windows, 1);
    assert_eq!(candidate.validation.samples, 3);
    assert_eq!(candidate.validation.wins, 2);
}

#[test]
fn processing_the_same_window_twice_is_idempotent() {
    let config = config(vec![candidate("MS-CANDIDATE-001", "2026-07-21T04:00:00Z")]);
    let mut state = MicrostructureFreezeState::default();
    let update = window("validation", 1_784_635_200_000, vec![metric(3, 2)]);

    apply_freeze_window(&mut state, &config, &update).unwrap();
    let duplicate = apply_freeze_window(&mut state, &config, &update).unwrap();

    assert!(duplicate.duplicate_window);
    assert_eq!(
        state
            .candidates
            .get("MS-CANDIDATE-001")
            .unwrap()
            .validation
            .samples,
        3
    );
}

#[test]
fn reused_window_id_with_changed_boundaries_is_rejected() {
    let config = config(Vec::new());
    let mut state = MicrostructureFreezeState::default();
    apply_freeze_window(
        &mut state,
        &config,
        &window("same-id", 1_784_635_200_000, vec![metric(3, 2)]),
    )
    .unwrap();

    let error = apply_freeze_window(
        &mut state,
        &config,
        &window("same-id", 1_784_642_400_000, vec![metric(3, 2)]),
    )
    .unwrap_err();

    assert!(error.to_string().contains("changed boundaries"));
}

#[test]
fn configured_candidate_id_cannot_change_signature() {
    let mut state = MicrostructureFreezeState::default();
    let first = config(vec![candidate("MS-CANDIDATE-001", "2026-07-21T04:00:00Z")]);
    apply_freeze_window(
        &mut state,
        &first,
        &window("first", 1_784_606_400_000, Vec::new()),
    )
    .unwrap();

    let mut changed = candidate("MS-CANDIDATE-001", "2026-07-21T04:00:00Z");
    changed.depth_pressure = "Mixed".to_string();
    let error = apply_freeze_window(
        &mut state,
        &config(vec![changed]),
        &window("second", 1_784_635_200_000, Vec::new()),
    )
    .unwrap_err();

    assert!(error.to_string().contains("immutable candidate signature"));
}

#[test]
fn configured_candidate_context_is_canonicalized() {
    let mut configured = candidate("MS-CANDIDATE-001", "2026-07-21T04:00:00Z");
    configured.market_session = " us ".to_string();
    configured.volatility_bucket = "low ".to_string();
    let mut state = MicrostructureFreezeState::default();

    apply_freeze_window(
        &mut state,
        &config(vec![configured]),
        &window("canonical", 1_784_606_400_000, Vec::new()),
    )
    .unwrap();

    let signature = &state.candidates["MS-CANDIDATE-001"].signature;
    assert_eq!(signature.market_session, "US");
    assert_eq!(signature.volatility_bucket, "Low");
}

#[test]
fn configured_candidate_rejects_unknown_context_values() {
    let mut configured = candidate("MS-CANDIDATE-001", "2026-07-21T04:00:00Z");
    configured.market_session = "Weekend".to_string();
    let error = apply_freeze_window(
        &mut MicrostructureFreezeState::default(),
        &config(vec![configured]),
        &window("invalid-context", 1_784_606_400_000, Vec::new()),
    )
    .unwrap_err();

    assert!(error.to_string().contains("invalid market_session"));
}

#[test]
fn configured_candidate_version_is_immutable() {
    let mut state = MicrostructureFreezeState::default();
    let first = config(vec![candidate("MS-CANDIDATE-001", "2026-07-21T04:00:00Z")]);
    apply_freeze_window(
        &mut state,
        &first,
        &window("version-1", 1_784_606_400_000, Vec::new()),
    )
    .unwrap();

    let mut changed = candidate("MS-CANDIDATE-001", "2026-07-21T04:00:00Z");
    changed.version = 2;
    let error = apply_freeze_window(
        &mut state,
        &config(vec![changed]),
        &window("version-2", 1_784_613_600_000, Vec::new()),
    )
    .unwrap_err();

    assert!(error.to_string().contains("immutable candidate version"));
}

#[test]
fn freeze_state_round_trips_atomically_and_missing_state_is_empty() {
    let root = std::env::temp_dir().join(format!(
        "microstructure-freeze-state-{}-{}",
        std::process::id(),
        1_783_651_620_000_i64
    ));
    let _ = std::fs::remove_dir_all(&root);
    let path = root.join("nested/freeze-state.json");
    assert_eq!(
        load_freeze_state(&path).expect("missing state"),
        MicrostructureFreezeState::default()
    );

    let mut state = MicrostructureFreezeState {
        updated_at_ms: 1_783_651_620_000,
        ..MicrostructureFreezeState::default()
    };
    state.processed_windows.insert(
        "window-a".to_string(),
        ProcessedFreezeWindow {
            window_start_ms: 1_783_651_620_000,
            window_end_ms: 1_783_658_820_000,
            finalized_at_ms: 1_783_659_420_000,
        },
    );
    persist_freeze_state_atomic(&path, &state).expect("persist state");

    assert_eq!(load_freeze_state(&path).expect("load state"), state);
    assert!(
        root.join("nested")
            .read_dir()
            .expect("read dir")
            .all(|entry| {
                let name = entry.expect("entry").file_name();
                !name.to_string_lossy().contains(".tmp")
            })
    );
    std::fs::remove_dir_all(root).expect("remove temp state root");
}

#[test]
fn freeze_state_rejects_unknown_schema() {
    let root = std::env::temp_dir().join(format!(
        "microstructure-freeze-schema-{}-{}",
        std::process::id(),
        1_783_651_620_001_i64
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("create temp schema root");
    let path = root.join("freeze-state.json");
    std::fs::write(
        &path,
        r#"{"schema_version":"future.v9","updated_at_ms":0,"processed_windows":[],"discoveries":{},"candidates":{}}"#,
    )
    .expect("write invalid schema");

    let error = load_freeze_state(&path).expect_err("unknown schema must fail closed");
    assert!(
        error
            .to_string()
            .contains("unsupported freeze state schema")
    );
    std::fs::remove_dir_all(root).expect("remove temp schema root");
}

#[test]
fn freeze_state_rejects_pre_context_v2_schema() {
    let root = std::env::temp_dir().join(format!(
        "microstructure-freeze-v2-schema-{}-{}",
        std::process::id(),
        1_783_651_620_003_i64
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("create temp v2 schema root");
    let path = root.join("freeze-state.json");
    std::fs::write(
        &path,
        r#"{"schema_version":"microstructure-freeze.v2","updated_at_ms":0,"processed_windows":{},"discoveries":{},"candidates":{}}"#,
    )
    .expect("write v2 state");

    let error = load_freeze_state(&path).expect_err("v2 state must fail closed");
    assert!(
        error
            .to_string()
            .contains("unsupported freeze state schema")
    );
    std::fs::remove_dir_all(root).expect("remove temp v2 schema root");
}

#[test]
fn freeze_state_lock_serializes_state_updates() {
    let root = std::env::temp_dir().join(format!(
        "microstructure-freeze-lock-{}-{}",
        std::process::id(),
        1_783_651_620_002_i64
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("create lock root");
    let path = root.join("freeze-state.json");

    let first = acquire_freeze_state_lock(&path).expect("first lock");
    let error = acquire_freeze_state_lock(&path).expect_err("second lock must fail");
    assert!(error.to_string().contains("already locked"));
    drop(first);
    acquire_freeze_state_lock(&path).expect("lock released");

    std::fs::remove_dir_all(root).expect("remove lock root");
}

#[test]
fn candidate_hash_changes_when_feature_version_changes() {
    let current = signature();
    let mut upgraded = current.clone();
    upgraded.feature_version = "flow6w-depth-v2".to_string();

    assert_ne!(current.condition_hash(), upgraded.condition_hash());
}

#[test]
fn candidate_hash_changes_when_session_or_volatility_changes() {
    let current = signature();
    let mut other_session = current.clone();
    other_session.market_session = "Europe".to_string();
    let mut other_volatility = current.clone();
    other_volatility.volatility_bucket = "High".to_string();

    assert_ne!(current.condition_hash(), other_session.condition_hash());
    assert_ne!(current.condition_hash(), other_volatility.condition_hash());
}

#[test]
fn automatic_nomination_prefers_stronger_evidence_over_hash_order() {
    let mut config = config(Vec::new());
    config.max_active_candidates = 1;
    config.nomination = thresholds(1, 1);
    let first = signature();
    let mut second = signature();
    second.depth_pressure = "Mixed".to_string();
    let (weak_signature, strong_signature) = if first.condition_hash() < second.condition_hash() {
        (first, second)
    } else {
        (second, first)
    };
    let mut weak = metric(4, 3);
    weak.signature = weak_signature;
    weak.condition_ev_r = 0.05;
    weak.edge_vs_baseline_r = 0.06;
    weak.edge_ci_lower_r = -0.1;
    let mut strong = metric(4, 4);
    strong.signature = strong_signature.clone();
    strong.condition_ev_r = 0.8;
    strong.edge_vs_baseline_r = 0.6;
    strong.edge_ci_lower_r = 0.2;

    let mut state = MicrostructureFreezeState::default();
    let report = apply_freeze_window(
        &mut state,
        &config,
        &window("rank", 1_784_620_800_000, vec![weak, strong]),
    )
    .unwrap();

    assert_eq!(report.newly_frozen.len(), 1);
    assert_eq!(
        state
            .candidates
            .get(&report.newly_frozen[0])
            .unwrap()
            .signature,
        strong_signature
    );
}

#[test]
fn automatic_nomination_caps_context_variants_per_family() {
    let mut config = config(Vec::new());
    config.max_active_candidates = 3;
    config.max_active_contexts_per_family = 1;
    config.nomination = thresholds(1, 1);

    let strongest = signature();
    let mut same_family = signature();
    same_family.market_session = "Asia".to_string();
    same_family.volatility_bucket = "High".to_string();
    let mut other_family = signature();
    other_family.depth_pressure = "Mixed".to_string();

    let mut strongest_metric = metric(4, 4);
    strongest_metric.signature = strongest;
    strongest_metric.edge_ci_lower_r = 0.4;
    strongest_metric.edge_vs_baseline_r = 0.6;
    let mut same_family_metric = metric(4, 4);
    same_family_metric.signature = same_family;
    same_family_metric.edge_ci_lower_r = 0.3;
    same_family_metric.edge_vs_baseline_r = 0.5;
    let mut other_family_metric = metric(4, 4);
    other_family_metric.signature = other_family;
    other_family_metric.edge_ci_lower_r = 0.2;
    other_family_metric.edge_vs_baseline_r = 0.4;

    let mut state = MicrostructureFreezeState::default();
    let report = apply_freeze_window(
        &mut state,
        &config,
        &window(
            "family-cap",
            1_784_620_800_000,
            vec![strongest_metric, same_family_metric, other_family_metric],
        ),
    )
    .unwrap();

    assert_eq!(report.newly_frozen.len(), 2);
    let family_count = state
        .candidates
        .values()
        .filter(|candidate| candidate.signature.depth_pressure == "SellStrengthening")
        .count();
    assert_eq!(family_count, 1);
}

fn metric_with_blocks(values: &[f64]) -> FreezeWindowMetric {
    let samples = values.len();
    let wins = values.iter().filter(|value| **value > 0.0).count();
    let condition_ev_r = values.iter().sum::<f64>() / samples as f64;
    FreezeWindowMetric {
        signature: signature(),
        samples,
        wins,
        distinct_10m_blocks: samples,
        condition_ev_r,
        baseline_ev_r: 0.0,
        edge_vs_baseline_r: condition_ev_r,
        condition_ev_ci_lower_r: values.iter().copied().fold(f64::INFINITY, f64::min),
        edge_ci_lower_r: values.iter().copied().fold(f64::INFINITY, f64::min),
        blocks: values
            .iter()
            .enumerate()
            .map(|(index, value)| FreezeBlockEvidence {
                block_start_ms: index as i64 * 600_000,
                samples: 1,
                wins: usize::from(*value > 0.0),
                condition_payoff_sum_r: *value,
                edge_sum_r: *value,
            })
            .collect(),
    }
}

#[test]
fn aggregate_block_bootstrap_can_qualify_after_one_weak_window() {
    let mut config = config(vec![candidate("MS-CANDIDATE-001", "2026-07-21T04:00:00Z")]);
    config.review = MicrostructureFreezeThresholdConfig {
        min_windows: 3,
        min_blocks: 20,
        min_samples: 20,
        min_positive_ev_window_ratio: 0.5,
        min_positive_edge_window_ratio: 0.5,
        min_condition_ev_r: 0.0,
        min_edge_vs_baseline_r: 0.0,
        require_positive_ci_lower: true,
    };
    let mut state = MicrostructureFreezeState::default();
    let good = vec![0.8; 20];
    apply_freeze_window(
        &mut state,
        &config,
        &window("weak", 1_784_635_200_000, vec![metric_with_blocks(&[-1.0])]),
    )
    .unwrap();
    apply_freeze_window(
        &mut state,
        &config,
        &window("good-1", 1_784_642_400_000, vec![metric_with_blocks(&good)]),
    )
    .unwrap();
    apply_freeze_window(
        &mut state,
        &config,
        &window("good-2", 1_784_649_600_000, vec![metric_with_blocks(&good)]),
    )
    .unwrap();

    let candidate = state.candidates.get("MS-CANDIDATE-001").unwrap();
    assert_eq!(candidate.status, FrozenCandidateStatus::QualifiedForReview);
    assert!(candidate.validation.condition_ev_ci_lower_r.unwrap() > 0.0);
    assert!(candidate.validation.edge_ci_lower_r.unwrap() > 0.0);
}

#[test]
fn rejected_candidate_frees_slot_for_new_nomination() {
    let mut config = config(vec![candidate("MS-CANDIDATE-001", "2026-07-21T04:00:00Z")]);
    config.max_active_candidates = 1;
    config.nomination = thresholds(1, 1);
    config.rejection.min_observed_windows = 2;
    let mut replacement_signature = signature();
    replacement_signature.depth_pressure = "Mixed".to_string();
    let mut replacement = metric(4, 4);
    replacement.signature = replacement_signature;
    let mut state = MicrostructureFreezeState::default();
    apply_freeze_window(
        &mut state,
        &config,
        &window(
            "bad-1",
            1_784_635_200_000,
            vec![metric_with_blocks(&[-1.0])],
        ),
    )
    .unwrap();
    let report = apply_freeze_window(
        &mut state,
        &config,
        &window(
            "bad-2",
            1_784_642_400_000,
            vec![metric_with_blocks(&[-1.0]), replacement],
        ),
    )
    .unwrap();

    assert_eq!(
        state.candidates.get("MS-CANDIDATE-001").unwrap().status,
        FrozenCandidateStatus::RejectedByEvidence
    );
    assert_eq!(report.newly_frozen.len(), 1);
}
