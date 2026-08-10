use trading_system::{
    config::CrowdEntryJointPathMode,
    crowd_entry::{
        advice::EventContractDirection,
        forecast::{ForecastDirection, ZoneBand},
        joint_path::{
            JOINT_FRAME_SCHEMA_VERSION, JOINT_PATH_PROTOCOL_VERSION, JointPathBlockV1,
            JointPathFeatureSpecV1, JointPathStepV1,
        },
        joint_path_model::{
            CrowdEntryJointPathArtifactV1, JOINT_PATH_ARTIFACT_VERSION,
            JointPathCalibrationStateV1, JointPathCalibrationV1, JointPathValidationMetricsV1,
        },
        joint_path_monte_carlo::{JointPathEstimateV1, JointPathReadinessV1},
        path_monte_carlo::{CrowdPathCounts, CrowdPathOutcome},
        runtime_probability::{
            JointPathLegacyGateSnapshotV1, JointPathRuntimeControllerV1, JointPathRuntimeInputV1,
            JointPathRuntimeUpdateV1, joint_path_runtime_seed,
        },
    },
};

#[test]
fn shadow_estimate_never_releases_a_formal_signal() {
    let now_ms = 1_800_000_000_000;
    let artifact = accepted_artifact(now_ms);
    let mut controller =
        JointPathRuntimeControllerV1::new(CrowdEntryJointPathMode::Shadow, Some(artifact), now_ms)
            .unwrap();

    let update = controller
        .observe(runtime_input(now_ms, estimate(0.64, 7)))
        .unwrap();

    assert!(matches!(update, JointPathRuntimeUpdateV1::Shadow(_)));
    assert!(controller.frozen_signal().is_none());
}

#[test]
fn accepted_v6_freezes_on_first_ready_evaluation_without_legacy_gates() {
    let now_ms = 1_800_000_000_000;
    let artifact = accepted_artifact(now_ms);
    let mut controller =
        JointPathRuntimeControllerV1::new(CrowdEntryJointPathMode::Formal, Some(artifact), now_ms)
            .unwrap();
    let mut input = runtime_input(now_ms, estimate(0.58, 11));
    input.legacy_gates = JointPathLegacyGateSnapshotV1 {
        market_transmission: false,
        probability_gap: 0.01,
        conservative_probability: 0.51,
        batch_direction_agreement: 0.60,
    };

    let update = controller.observe(input).unwrap();

    let JointPathRuntimeUpdateV1::FormalFrozen(signal) = update else {
        panic!("first ready formal v6 estimate should freeze");
    };
    assert_eq!(signal.recommended_direction, EventContractDirection::Up);
    assert_eq!(signal.signal_ts_ms, now_ms);
    assert_eq!(signal.target_ts_ms, now_ms + 600_000);
    assert_eq!(signal.raw_p_up, 0.58);
    assert_eq!(signal.seed, 11);
    assert!(signal.crowd_path.is_some());
}

#[test]
fn exact_half_probability_is_a_frozen_t0_result_not_a_delayed_direction_search() {
    let now_ms = 1_800_000_000_000;
    let mut controller = JointPathRuntimeControllerV1::new(
        CrowdEntryJointPathMode::Formal,
        Some(accepted_artifact(now_ms)),
        now_ms,
    )
    .unwrap();

    let first = controller
        .observe(runtime_input(now_ms, estimate(0.5, 13)))
        .unwrap();
    assert!(matches!(&first, JointPathRuntimeUpdateV1::PendingTie(_)));
    assert!(controller.frozen_signal().is_none());

    let second = controller
        .observe(runtime_input(now_ms + 5_000, estimate(0.52, 17)))
        .unwrap();
    let (JointPathRuntimeUpdateV1::PendingTie(first), JointPathRuntimeUpdateV1::PendingTie(second)) =
        (first, second)
    else {
        panic!("a T0 tie must remain the immutable result for that horizon");
    };
    assert_eq!(second, first);
    assert!(controller.formal_evaluation_complete());
    assert!(!controller.release_pending_tie_if_due(now_ms + 599_999));
    assert!(controller.release_pending_tie_if_due(now_ms + 600_000));
    assert!(!controller.formal_evaluation_complete());

    let next_horizon = controller
        .observe(runtime_input(now_ms + 600_000, estimate(0.52, 17)))
        .unwrap();
    assert!(matches!(
        next_horizon,
        JointPathRuntimeUpdateV1::FormalFrozen(_)
    ));
}

#[test]
fn formal_v6_refuses_a_terminal_probability_without_the_full_path_partition() {
    let now_ms = 1_800_000_000_000;
    let mut controller = JointPathRuntimeControllerV1::new(
        CrowdEntryJointPathMode::Formal,
        Some(accepted_artifact(now_ms)),
        now_ms,
    )
    .unwrap();
    let mut incomplete = estimate(0.58, 41);
    incomplete.crowd_path = None;

    let update = controller
        .observe(runtime_input(now_ms, incomplete))
        .unwrap();

    let JointPathRuntimeUpdateV1::NotReady(blockers) = update else {
        panic!("formal v6 must not freeze without a complete path partition");
    };
    assert!(
        blockers
            .iter()
            .any(|blocker| blocker.contains("crowd path"))
    );
    assert!(!controller.formal_evaluation_complete());
}

#[test]
fn formal_v6_rejects_a_path_partition_that_disagrees_with_up_down_probability() {
    let now_ms = 1_800_000_000_000;
    let mut controller = JointPathRuntimeControllerV1::new(
        CrowdEntryJointPathMode::Formal,
        Some(accepted_artifact(now_ms)),
        now_ms,
    )
    .unwrap();
    let mut inconsistent = estimate(0.58, 43);
    inconsistent.crowd_path = Some(crowd_path(0.70));

    let update = controller
        .observe(runtime_input(now_ms, inconsistent))
        .unwrap();

    let JointPathRuntimeUpdateV1::NotReady(blockers) = update else {
        panic!("formal v6 must reject contradictory terminal probabilities");
    };
    assert!(blockers.iter().any(|blocker| blocker.contains("reconcile")));
}

#[test]
fn missing_or_rejected_artifact_fails_closed_without_v5_fallback() {
    let now_ms = 1_800_000_000_000;
    let missing = JointPathRuntimeControllerV1::new(CrowdEntryJointPathMode::Formal, None, now_ms)
        .unwrap_err();
    assert!(missing.to_string().contains("artifact"));

    let mut rejected = accepted_artifact(now_ms);
    rejected.calibration.state = JointPathCalibrationStateV1::Rejected;
    rejected.calibration.accepted_reason = None;
    rejected.calibration.blockers = vec!["OOS calibration rejected".to_owned()];
    let error =
        JointPathRuntimeControllerV1::new(CrowdEntryJointPathMode::Formal, Some(rejected), now_ms)
            .unwrap_err();
    assert!(error.to_string().contains("calibration"));
}

#[test]
fn frozen_payload_keeps_original_probability_seed_artifact_and_t_plus_600() {
    let now_ms = 1_800_000_000_000;
    let artifact = accepted_artifact(now_ms);
    let artifact_id = artifact.artifact_id.clone();
    let mut controller =
        JointPathRuntimeControllerV1::new(CrowdEntryJointPathMode::Formal, Some(artifact), now_ms)
            .unwrap();
    let JointPathRuntimeUpdateV1::FormalFrozen(first) = controller
        .observe(runtime_input(now_ms, estimate(0.61, 19)))
        .unwrap()
    else {
        panic!("first estimate should freeze");
    };

    let later = controller
        .observe(runtime_input(now_ms + 5_000, estimate(0.20, 23)))
        .unwrap();
    let JointPathRuntimeUpdateV1::AlreadyFrozen(restored) = later else {
        panic!("later tick should preserve frozen payload");
    };

    assert_eq!(restored, first);
    assert_eq!(restored.artifact_id, artifact_id);
    assert_eq!(restored.raw_p_up, 0.61);
    assert_eq!(restored.seed, 19);
    assert_eq!(restored.target_ts_ms, restored.signal_ts_ms + 600_000);
}

#[test]
fn runtime_seed_changes_with_artifact_candidate_or_evaluation_time() {
    let original = joint_path_runtime_seed("protocol", "artifact-a", "candidate-a", 1_000);

    assert_ne!(
        original,
        joint_path_runtime_seed("protocol", "artifact-b", "candidate-a", 1_000)
    );
    assert_ne!(
        original,
        joint_path_runtime_seed("protocol", "artifact-a", "candidate-b", 1_000)
    );
    assert_ne!(
        original,
        joint_path_runtime_seed("protocol", "artifact-a", "candidate-a", 6_000)
    );
}

#[test]
fn restored_formal_v6_freeze_is_immutable_until_its_settlement_is_acknowledged() {
    let now_ms = 1_800_000_000_000;
    let artifact = accepted_artifact(now_ms);
    let mut source = JointPathRuntimeControllerV1::new(
        CrowdEntryJointPathMode::Formal,
        Some(artifact.clone()),
        now_ms,
    )
    .unwrap();
    let JointPathRuntimeUpdateV1::FormalFrozen(frozen) = source
        .observe(runtime_input(now_ms, estimate(0.58, 29)))
        .unwrap()
    else {
        panic!("expected a formal freeze");
    };
    let mut restored =
        JointPathRuntimeControllerV1::new(CrowdEntryJointPathMode::Formal, Some(artifact), now_ms)
            .unwrap();

    restored.restore_frozen(frozen.clone()).unwrap();
    let update = restored
        .observe(runtime_input(now_ms + 5_000, estimate(0.91, 31)))
        .unwrap();
    assert_eq!(
        update,
        JointPathRuntimeUpdateV1::AlreadyFrozen(frozen.clone())
    );
    assert!(restored.acknowledge_settlement("wrong-signal").is_err());
    restored.acknowledge_settlement(&frozen.signal_id).unwrap();
    assert!(restored.frozen_signal().is_none());
}

fn runtime_input(observed_at_ms: i64, estimate: JointPathEstimateV1) -> JointPathRuntimeInputV1 {
    JointPathRuntimeInputV1 {
        candidate_id: format!("candidate-{observed_at_ms}"),
        observed_at_ms,
        entry_price: 65_000.0,
        estimate,
        input_fresh: true,
        frame_valid: true,
        legacy_gates: JointPathLegacyGateSnapshotV1 {
            market_transmission: true,
            probability_gap: 0.20,
            conservative_probability: 0.58,
            batch_direction_agreement: 0.90,
        },
    }
}

fn estimate(p_up: f64, seed: u64) -> JointPathEstimateV1 {
    let crowd_path = crowd_path(p_up);
    JointPathEstimateV1 {
        readiness: JointPathReadinessV1::Ready,
        seed,
        requested_paths: 20_000,
        valid_paths: 20_000,
        invalid_paths: 0,
        up_paths: (p_up * 20_000.0) as usize,
        down_paths: ((1.0 - p_up) * 20_000.0) as usize,
        tie_paths: 0,
        raw_p_up: Some(p_up),
        raw_p_down: Some(1.0 - p_up),
        crowd_path: Some(crowd_path),
        effective_neighbor_count: 20.0,
        unique_neighbor_count: 32,
        block_selection_counts: Default::default(),
        first_path_block_ids: vec!["block-1".to_owned()],
        first_path_source_frame_indices: vec![1],
        elapsed_ms: 8,
    }
}

fn crowd_path(p_up: f64) -> trading_system::crowd_entry::path_monte_carlo::CrowdPathEstimateV1 {
    let path_count = 20_000;
    let up_paths = (p_up * path_count as f64).round() as usize;
    let mut path_counts = CrowdPathCounts::default();
    for _ in 0..up_paths {
        path_counts.record(CrowdPathOutcome::Follow, true, true, false);
    }
    for _ in up_paths..path_count {
        path_counts.record(CrowdPathOutcome::DirectOpposite, true, true, false);
    }
    path_counts
        .into_estimate(
            ForecastDirection::Long,
            ZoneBand::normalized(65_000.0, 5.0).unwrap(),
            ZoneBand::normalized(64_900.0, 5.0).unwrap(),
        )
        .unwrap()
}

fn accepted_artifact(now_ms: i64) -> CrowdEntryJointPathArtifactV1 {
    CrowdEntryJointPathArtifactV1 {
        artifact_version: JOINT_PATH_ARTIFACT_VERSION.to_owned(),
        artifact_id: "artifact-formal-v6".to_owned(),
        protocol_version: JOINT_PATH_PROTOCOL_VERSION.to_owned(),
        protocol_hash: "sha256:formal-v6".to_owned(),
        frame_schema_version: JOINT_FRAME_SCHEMA_VERSION.to_owned(),
        built_at_ms: now_ms - 10_000,
        training_start_ms: now_ms - 10_000_000,
        training_cutoff_ms: now_ms - 20_000,
        valid_until_ms: now_ms + 86_400_000,
        feature_spec: JointPathFeatureSpecV1 {
            names: vec!["flow_decay_score".to_owned()],
            centers: vec![0.0],
            scales: vec![1.0],
            weights: vec![1.0],
        },
        blocks: vec![JointPathBlockV1 {
            block_id: "block-1".to_owned(),
            sequence_id: "sequence-1".to_owned(),
            anchor_features: vec![0.0],
            steps: vec![JointPathStepV1 {
                source_frame_index: 1,
                source_end_ts_ms: now_ms - 30_000,
                log_return_5s: 0.001,
                next_state_features: vec![0.1],
            }],
        }],
        min_effective_neighbors: 8.0,
        min_valid_paths: 18_000,
        calibration: JointPathCalibrationV1 {
            state: JointPathCalibrationStateV1::Accepted,
            method: Default::default(),
            intercept: 0.0,
            slope: 1.0,
            beta_log_one_minus_slope: 0.0,
            fitted_sample_count: 500,
            accepted_reason: Some("purged OOS accepted".to_owned()),
            blockers: Vec::new(),
        },
        validation: JointPathValidationMetricsV1 {
            fold_count: 4,
            scored_sample_count: 500,
            raw_brier: Some(0.22),
            calibrated_brier: Some(0.20),
            raw_log_loss: Some(0.64),
            calibrated_log_loss: Some(0.60),
            v5_brier: Some(0.25),
            v5_log_loss: Some(0.69),
            baseline_brier: 0.25,
        },
    }
}
