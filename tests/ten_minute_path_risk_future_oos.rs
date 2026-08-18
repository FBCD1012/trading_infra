use std::{
    fs,
    sync::atomic::{AtomicU64, Ordering},
};

use trading_system::research::ten_minute_path_risk::{
    FrozenPathRiskModel, LinearPathHead, PathQuantileModel, PathRiskDatasetRow,
    PathRiskFeatureRecipe, PathRiskFirstSideModel, PathRiskLiveAnchor, PathRiskLiveLifecycle,
    PathRiskLiveSnapshot, PathRiskModelState, PathRiskPathPoint, PathRiskPhase, PathRiskPhaseModel,
    PathRiskStructuralCandidateOutput, PathRiskVariantKind, PathTouchCurveModel,
    advance_path_risk_runtime_event, advance_path_risk_structural_runtime_event,
    initialize_path_risk_runtime_event, initialize_path_risk_structural_future_oos_at,
    load_path_risk_oos_report, load_path_risk_runtime_identity, load_path_risk_runtime_state,
    predict_path_risk_structural_candidate, settle_path_risk_runtime_event,
};

static NEXT_ROOT: AtomicU64 = AtomicU64::new(0);

#[test]
fn structural_candidate_initialization_freezes_only_passed_shape_at_next_window() {
    let root = temp_root();
    fs::create_dir_all(&root).unwrap();
    let candidate_path = root.join("candidate.json");
    let samples = root.join("samples.csv");
    let markouts = root.join("markouts.csv");
    let microstructure = root.join("microstructure.csv");
    let output = root.join("runtime");
    let candidate = structural_candidate(PathRiskVariantKind::Shape);
    fs::write(
        &candidate_path,
        serde_json::to_vec_pretty(&candidate).unwrap(),
    )
    .unwrap();
    for path in [&samples, &markouts, &microstructure] {
        fs::write(path, "schema_version\n").unwrap();
    }

    initialize_path_risk_structural_future_oos_at(
        &output,
        &candidate_path,
        &samples,
        &markouts,
        &microstructure,
        &Default::default(),
        2_000_000_000_000,
    )
    .unwrap();
    let identity = load_path_risk_runtime_identity(&output).unwrap();

    assert_eq!(
        fs::read(output.join("path_risk_identity_v1.json")).unwrap(),
        serde_json::to_vec_pretty(&identity).unwrap()
    );
    assert_eq!(
        fs::read_to_string(output.join("path_risk_predictions_v1.csv")).unwrap(),
        "window_id,phase,scheduled_observation_ms,predicted_at_ms,snapshot_time_ms,snapshot_age_ms,observation_id,observation_price,distribution_json,actionable\n"
    );
    assert_eq!(
        fs::read_to_string(output.join("path_risk_settlements_v1.csv")).unwrap(),
        "window_id,phase,settled_at_ms,max_up_bps,max_down_bps,max_up_offset_ms,max_down_offset_ms,first_material_side,coverage_json,actionable\n"
    );
    assert_eq!(
        fs::read_to_string(output.join("path_risk_coverage_settlements_v2.csv")).unwrap(),
        "schema_version,window_id,phase,model_version,scheduled_observation_ms,predicted_at_ms,snapshot_time_ms,snapshot_age_ms,observation_id,observation_price,settled_at_ms,upper_p50_bps,upper_p80_bps,upper_p95_bps,lower_p50_bps,lower_p80_bps,lower_p95_bps,max_up_bps,max_down_bps,max_up_offset_ms,max_down_offset_ms,first_material_side,p80_coverage_status,p80_breach_sides,upper_bucket,lower_bucket,interpretation,actionable\n"
    );
    let state = load_path_risk_runtime_state(&output).unwrap();
    let report = load_path_risk_oos_report(&output).unwrap();
    assert_eq!(
        fs::read(output.join("path_risk_runtime_state_v1.json")).unwrap(),
        serde_json::to_vec_pretty(&state).unwrap()
    );
    assert_eq!(
        fs::read(output.join("path_risk_oos_report_v1.json")).unwrap(),
        serde_json::to_vec_pretty(&report).unwrap()
    );

    assert_eq!(
        identity.structural_candidate_id.as_deref(),
        Some(candidate.candidate_id.as_str())
    );
    assert_eq!(identity.structural_kind, Some(PathRiskVariantKind::Shape));
    assert_eq!(identity.oos_start_window_ms, Some(2_000_000_400_000));
    assert!(!identity.actionable);
    assert!(
        initialize_path_risk_structural_future_oos_at(
            &output,
            &candidate_path,
            &samples,
            &markouts,
            &microstructure,
            &Default::default(),
            2_000_000_000_000,
        )
        .is_err()
    );

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn structural_candidate_initialization_rejects_non_shape_or_blocked_candidates() {
    let root = temp_root();
    fs::create_dir_all(&root).unwrap();
    let samples = root.join("samples.csv");
    let markouts = root.join("markouts.csv");
    let microstructure = root.join("microstructure.csv");
    for path in [&samples, &markouts, &microstructure] {
        fs::write(path, "schema_version\n").unwrap();
    }
    for (index, mut candidate) in [
        structural_candidate(PathRiskVariantKind::Stable),
        structural_candidate(PathRiskVariantKind::Pooled),
        structural_candidate(PathRiskVariantKind::Shape),
    ]
    .into_iter()
    .enumerate()
    {
        if candidate.kind == PathRiskVariantKind::Shape {
            candidate.blockers.push("rejected".into());
            candidate.model.blockers.push("rejected".into());
            candidate.model.state = PathRiskModelState::ResearchRejected;
        }
        let candidate_path = root.join(format!("candidate-{index}.json"));
        fs::write(
            &candidate_path,
            serde_json::to_vec_pretty(&candidate).unwrap(),
        )
        .unwrap();
        assert!(
            initialize_path_risk_structural_future_oos_at(
                &root.join(format!("runtime-{index}")),
                &candidate_path,
                &samples,
                &markouts,
                &microstructure,
                &Default::default(),
                2_000_000_000_000,
            )
            .is_err()
        );
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn structural_live_prediction_transforms_raw_features_for_both_phases() {
    let candidate = structural_candidate(PathRiskVariantKind::Shape);
    let mut event = initialize_path_risk_runtime_event(
        PathRiskLiveAnchor {
            window_id: "window-shape".into(),
            anchor_sample_time_ms: 2_000_000_400_500,
            window_start_ms: 2_000_000_400_000,
            target_settlement_ms: 2_000_001_000_000,
        },
        &candidate.model,
    )
    .unwrap();
    let raw_values = (0..12).map(|index| Some(index as f64)).collect::<Vec<_>>();
    let snapshots = vec![
        raw_snapshot(2_000_000_519_500, "shape-120", raw_values.clone()),
        raw_snapshot(2_000_000_579_500, "shape-180", raw_values.clone()),
    ];

    assert_eq!(
        advance_path_risk_structural_runtime_event(
            &mut event,
            2_000_000_580_100,
            &snapshots,
            &candidate,
            2_000,
            5_000,
        )
        .unwrap(),
        2
    );
    let raw_names = trading_system::research::ten_minute_path_risk::PATH_RISK_FEATURE_NAMES
        .iter()
        .map(|name| (*name).to_string())
        .collect::<Vec<_>>();
    for phase in PathRiskPhase::ALL {
        let expected =
            predict_path_risk_structural_candidate(&candidate, phase, &raw_names, &raw_values)
                .unwrap();
        assert_eq!(
            event.phases[&phase]
                .prediction
                .as_ref()
                .unwrap()
                .distribution,
            expected
        );
    }
}

#[test]
fn prediction_and_settlement_are_restart_idempotent() {
    let model = frozen_model();
    let mut event = initialize_path_risk_runtime_event(
        PathRiskLiveAnchor {
            window_id: "window-1".into(),
            anchor_sample_time_ms: 2_000_000_000_500,
            window_start_ms: 2_000_000_000_000,
            target_settlement_ms: 2_000_000_600_000,
        },
        &model,
    )
    .unwrap();
    let snapshots = vec![
        snapshot(2_000_000_119_500, "s120"),
        snapshot(2_000_000_179_500, "s180"),
    ];

    assert_eq!(
        advance_path_risk_runtime_event(
            &mut event,
            2_000_000_180_100,
            &snapshots,
            &model,
            2_000,
            5_000,
        )
        .unwrap(),
        2
    );
    assert_eq!(
        advance_path_risk_runtime_event(
            &mut event,
            2_000_000_181_000,
            &snapshots,
            &model,
            2_000,
            5_000,
        )
        .unwrap(),
        0
    );

    let rows = vec![
        settled_row(PathRiskPhase::Seconds120),
        settled_row(PathRiskPhase::Seconds180),
    ];
    assert_eq!(
        settle_path_risk_runtime_event(&mut event, &rows).unwrap(),
        2
    );
    assert_eq!(
        settle_path_risk_runtime_event(&mut event, &rows).unwrap(),
        0
    );
    assert!(event.phases.values().all(|phase| {
        phase.lifecycle == PathRiskLiveLifecycle::Settled
            && phase
                .prediction
                .as_ref()
                .is_some_and(|prediction| !prediction.actionable)
            && phase
                .settlement
                .as_ref()
                .is_some_and(|settlement| !settlement.actionable)
    }));
    assert!(!event.actionable);
}

#[test]
fn stale_or_low_quality_snapshot_fails_closed_after_grace() {
    let model = frozen_model();
    let mut event = initialize_path_risk_runtime_event(
        PathRiskLiveAnchor {
            window_id: "window-1".into(),
            anchor_sample_time_ms: 2_000_000_000_500,
            window_start_ms: 2_000_000_000_000,
            target_settlement_ms: 2_000_000_600_000,
        },
        &model,
    )
    .unwrap();
    let mut bad = snapshot(2_000_000_119_500, "bad");
    bad.high_confidence = false;

    advance_path_risk_runtime_event(&mut event, 2_000_000_126_000, &[bad], &model, 2_000, 5_000)
        .unwrap();
    let phase = &event.phases[&PathRiskPhase::Seconds120];
    assert_eq!(phase.lifecycle, PathRiskLiveLifecycle::NotEvaluable);
    assert_eq!(phase.reason.as_deref(), Some("snapshot_not_high_quality"));
    assert!(phase.prediction.is_none());
}

fn snapshot(sample_time_ms: i64, observation_id: &str) -> PathRiskLiveSnapshot {
    PathRiskLiveSnapshot {
        observation_id: observation_id.into(),
        sample_time_ms,
        price: 65_000.0,
        price_source: "AggTradeLast".into(),
        high_confidence: true,
        execution_grade: true,
        feature_values: vec![Some(0.5), None],
    }
}

fn raw_snapshot(
    sample_time_ms: i64,
    observation_id: &str,
    feature_values: Vec<Option<f64>>,
) -> PathRiskLiveSnapshot {
    PathRiskLiveSnapshot {
        observation_id: observation_id.into(),
        sample_time_ms,
        price: 65_000.0,
        price_source: "AggTradeLast".into(),
        high_confidence: true,
        execution_grade: true,
        feature_values,
    }
}

fn settled_row(phase: PathRiskPhase) -> PathRiskDatasetRow {
    PathRiskDatasetRow {
        window_id: "window-1".into(),
        phase,
        window_start_ms: 2_000_000_000_000,
        observation_time_ms: 2_000_000_000_000 + phase.elapsed_ms() - 500,
        observation_id: match phase {
            PathRiskPhase::Seconds120 => "s120".into(),
            PathRiskPhase::Seconds180 => "s180".into(),
        },
        target_settlement_ms: 2_000_000_600_000,
        observation_price: 65_000.0,
        feature_names: vec!["return_60s".into(), "flow_decay".into()],
        feature_values: vec![Some(0.5), None],
        max_up_bps: 12.0,
        max_down_bps: 7.0,
        max_up_offset_ms: 80_000,
        max_down_offset_ms: 160_000,
        path_points: vec![
            PathRiskPathPoint {
                offset_ms: 0,
                return_bps: 0.0,
            },
            PathRiskPathPoint {
                offset_ms: 80_000,
                return_bps: 12.0,
            },
            PathRiskPathPoint {
                offset_ms: 160_000,
                return_bps: -7.0,
            },
        ],
        actionable: false,
    }
}

fn frozen_model() -> FrozenPathRiskModel {
    FrozenPathRiskModel {
        schema_version: "ten-minute-path-risk-model.v1".into(),
        model_version: "path-risk-test.v1".into(),
        training_cutoff_ms: 1_900_000_000_000,
        source_identity_sha256: "sha256:test".into(),
        phase_models: PathRiskPhase::ALL
            .into_iter()
            .map(|phase| phase_model(phase, 600_000 - phase.elapsed_ms()))
            .collect(),
        state: PathRiskModelState::CollectingOos,
        blockers: vec!["future OOS not complete".into()],
        actionable: false,
    }
}

fn phase_model(phase: PathRiskPhase, horizon_ms: i64) -> PathRiskPhaseModel {
    PathRiskPhaseModel {
        phase,
        horizon_ms,
        feature_names: vec!["return_60s".into(), "flow_decay".into()],
        feature_means: vec![0.0, 0.0],
        feature_scales: vec![1.0, 2.0],
        material_move_bps: 4.5,
        upper_excursion: quantiles(8.0, 12.0, 20.0),
        lower_excursion: quantiles(6.0, 10.0, 15.0),
        upper_time: quantiles(100_000.0, 200_000.0, 300_000.0),
        lower_time: quantiles(120_000.0, 240_000.0, 360_000.0),
        upper_touch: touch(),
        lower_touch: touch(),
        first_side: PathRiskFirstSideModel {
            upper: constant_head(0.0),
            lower: constant_head(1.0),
            neither: constant_head(-1.0),
        },
        actionable: false,
    }
}

fn quantiles(p50: f64, p80: f64, p95: f64) -> PathQuantileModel {
    PathQuantileModel {
        p50: constant_head(p50),
        p80: constant_head(p80),
        p95: constant_head(p95),
    }
}

fn touch() -> PathTouchCurveModel {
    PathTouchCurveModel {
        barriers_bps: vec![4.0, 8.0, 14.0],
        logit_heads: vec![constant_head(1.4), constant_head(0.2), constant_head(-1.0)],
    }
}

fn constant_head(intercept: f64) -> LinearPathHead {
    LinearPathHead {
        intercept,
        coefficients: vec![0.0; 4],
    }
}

fn structural_candidate(kind: PathRiskVariantKind) -> PathRiskStructuralCandidateOutput {
    let recipe = PathRiskFeatureRecipe::for_kind(kind);
    let mut model = frozen_model();
    model.model_version = format!("path-{kind:?}-test.v1");
    model.blockers.clear();
    for phase in &mut model.phase_models {
        let feature_count = recipe.transformed_feature_names.len();
        phase.feature_names = recipe.transformed_feature_names.clone();
        phase.feature_means = vec![0.0; feature_count];
        phase.feature_scales = vec![1.0; feature_count];
        for head in [
            &mut phase.upper_excursion.p50,
            &mut phase.upper_excursion.p80,
            &mut phase.upper_excursion.p95,
            &mut phase.lower_excursion.p50,
            &mut phase.lower_excursion.p80,
            &mut phase.lower_excursion.p95,
            &mut phase.upper_time.p50,
            &mut phase.upper_time.p80,
            &mut phase.upper_time.p95,
            &mut phase.lower_time.p50,
            &mut phase.lower_time.p80,
            &mut phase.lower_time.p95,
            &mut phase.first_side.upper,
            &mut phase.first_side.lower,
            &mut phase.first_side.neither,
        ] {
            head.coefficients = vec![0.0; feature_count * 2];
        }
        for head in phase
            .upper_touch
            .logit_heads
            .iter_mut()
            .chain(&mut phase.lower_touch.logit_heads)
        {
            head.coefficients = vec![0.0; feature_count * 2];
        }
    }
    PathRiskStructuralCandidateOutput {
        candidate_id: format!("sha256:{kind:?}"),
        kind,
        recipe,
        l2: 0.1,
        source_identity_sha256: model.source_identity_sha256.clone(),
        training_cutoff_ms: model.training_cutoff_ms,
        model,
        fold_reports: Vec::new(),
        blockers: Vec::new(),
        actionable: false,
    }
}

fn temp_root() -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "path-shape-oos-{}-{}",
        std::process::id(),
        NEXT_ROOT.fetch_add(1, Ordering::Relaxed)
    ))
}
