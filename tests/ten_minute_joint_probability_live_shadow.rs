use std::{fs, path::PathBuf};

use trading_research::{
    ten_minute_joint_probability::{
        JOINT_PROBABILITY_SCHEMA_V1, JointProbabilityArtifactV1, JointProbabilitySourceTierV1,
        JointProbabilityTerminalRenderer, joint_probability_oos_records,
        render_joint_probability_oos, update_joint_probability_oos,
    },
    ten_minute_joint_shadow::{
        InputStatusV1, JointEvaluationV1, JointInterpretationV1, JointSettlementV1,
        JointShadowPolicyV1, JointWindowInputV1, PathGeometryV1, PathPhaseInputV1,
        PricingPhaseInputV1, PricingRelationV1, StrikeSurvivalV1, attach_joint_settlement,
        initialize_joint_shadow_state, persist_joint_shadow_state, upsert_joint_evaluation,
    },
    ten_minute_m2::{M2LiveOutcome, M2Phase},
    ten_minute_path_risk_v2::{PathRiskV2Phase, VolatilityRegimeV1},
};

fn temp_dir(label: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "joint-probability-oos-{label}-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap()
    ));
    fs::create_dir_all(&path).unwrap();
    path
}

#[test]
fn tty_renderer_overwrites_transient_countdown_but_keeps_events_as_lines() {
    let mut renderer = JointProbabilityTerminalRenderer::default();
    let first = renderer.render(
        vec![
            ("prediction:event-1".into(), "[联合预测] UP 60.0%".into()),
            (
                "waiting-window:event-1:1".into(),
                "[窗口等待] 倒计时=06:52".into(),
            ),
            ("quality:1".into(), "[累计质量] 预测=1".into()),
        ],
        true,
    );
    assert!(first.contains("[联合预测] UP 60.0%\n"));
    assert!(first.contains("[累计质量] 预测=1\n"));
    assert!(first.ends_with("\r\x1b[2K[窗口等待] 倒计时=06:52"));

    let second = renderer.render(
        vec![(
            "waiting-window:event-1:1".into(),
            "[窗口等待] 倒计时=06:51".into(),
        )],
        true,
    );
    assert_eq!(second, "\r\x1b[2K[窗口等待] 倒计时=06:51");

    let settled = renderer.render(
        vec![("settlement:event-1".into(), "[结果结算] HIT".into())],
        true,
    );
    assert_eq!(settled, "\r\x1b[2K[结果结算] HIT\n");
}

#[test]
fn redirected_renderer_keeps_plain_deduplicated_lines_without_ansi() {
    let mut renderer = JointProbabilityTerminalRenderer::default();
    let records = vec![(
        "waiting-window:event-1:1".into(),
        "[窗口等待] 倒计时=06:52".into(),
    )];
    let first = renderer.render(records.clone(), false);
    let repeated = renderer.render(records, false);

    assert_eq!(first, "[窗口等待] 倒计时=06:52\n");
    assert!(repeated.is_empty());
    assert!(!first.contains('\r'));
    assert!(!first.contains("\x1b"));
}

fn artifact() -> JointProbabilityArtifactV1 {
    JointProbabilityArtifactV1 {
        schema_version: JOINT_PROBABILITY_SCHEMA_V1.into(),
        model_version: "joint-test-v1".into(),
        protocol_hash: "test-protocol".into(),
        trained_through_ms: 500_000,
        feature_names: JointProbabilityArtifactV1::FEATURE_NAMES
            .iter()
            .map(|v| (*v).into())
            .collect(),
        feature_means: vec![0.0; 9],
        feature_scales: vec![1.0; 9],
        coefficients: vec![0.0; 10],
        source_tier: JointProbabilitySourceTierV1::HistoricalReconstructed,
        blockers: vec!["historical_reconstructed_not_future_oos".into()],
        actionable: false,
    }
}

fn complete_evaluation(window_start_ms: i64) -> JointEvaluationV1 {
    let target = window_start_ms + 600_000;
    let pricing = |phase, observation_time_ms, probability| PricingPhaseInputV1 {
        phase,
        model_version: format!("{phase:?}-test"),
        observation_time_ms,
        target_settlement_ms: target,
        up_probability: probability,
        signed_distance_to_strike_bps: 2.0,
        actionable: false,
    };
    let path = |phase, observation_time_ms| PathPhaseInputV1 {
        phase,
        source_identity_sha256: "sha256:path-test".into(),
        observation_time_ms,
        target_settlement_ms: target,
        predicted_scale_bps: 4.0,
        regime: VolatilityRegimeV1::Medium,
        upper_bps: [4.0, 8.0, 12.0],
        lower_bps: [5.0, 9.0, 13.0],
        actionable: false,
    };
    JointEvaluationV1 {
        input: JointWindowInputV1 {
            schema_version: "ten_minute_pricing_path_joint_shadow.v1".into(),
            window_start_ms,
            target_settlement_ms: target,
            m2: Some(pricing(M2Phase::M2, window_start_ms + 120_000, 0.6)),
            m3: Some(pricing(M2Phase::M3, window_start_ms + 180_000, 0.65)),
            path_m2: Some(path(PathRiskV2Phase::M2, window_start_ms + 120_000)),
            path_m3: Some(path(PathRiskV2Phase::M3, window_start_ms + 180_000)),
            actionable: false,
        },
        status: InputStatusV1::Complete,
        reasons: vec![],
        pricing_relation: PricingRelationV1::AlignedUp,
        path_geometry: PathGeometryV1::Symmetric,
        m2_survival: StrikeSurvivalV1::ProtectedP80,
        m3_survival: StrikeSurvivalV1::ProtectedP80,
        interpretation: JointInterpretationV1::DirectionalAndProtected,
        adjusted_up_probability: None,
        actionable: false,
    }
}

#[test]
fn future_timestamps_cannot_admit_joint_predictions() {
    for case in ["source", "first_seen", "last_updated", "features", "equal"] {
        let root = temp_dir("future-time");
        let joint_dir = root.join("joint");
        let now = if case == "features" { 779_999 } else { 780_000 };
        let mut state = initialize_joint_shadow_state(
            "sha256:m2-test",
            "sha256:path-test",
            &JointShadowPolicyV1::default(),
            600_000,
        )
        .unwrap();
        upsert_joint_evaluation(&mut state, complete_evaluation(600_000), now).unwrap();
        match case {
            "source" => state.updated_at_ms = now + 1,
            "first_seen" => state.events[0].first_observed_at_ms = now + 1,
            "last_updated" => state.events[0].last_updated_at_ms = now + 1,
            _ => {}
        }
        persist_joint_shadow_state(&joint_dir, &state).unwrap();
        let result =
            update_joint_probability_oos(&artifact(), &joint_dir, &root.join("oos"), now).unwrap();
        assert_eq!(
            result.new_predictions,
            usize::from(case == "equal"),
            "case={case}"
        );
        let recovered =
            update_joint_probability_oos(&artifact(), &joint_dir, &root.join("oos"), now + 2)
                .unwrap();
        assert_eq!(
            recovered.state.predictions.len(),
            1,
            "recovered case={case}"
        );
        assert_eq!(recovered.new_predictions, usize::from(case != "equal"));
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn new_predictions_must_be_before_deadline_and_without_known_settlement() {
    for (now, settled, expected_predictions) in [
        (1_199_999, false, 1),
        (1_200_000, false, 0),
        (1_200_010, false, 0),
        (1_200_011, true, 0),
        (800_020, true, 0),
    ] {
        let root = temp_dir("late-admission");
        let joint_dir = root.join("joint");
        let output_dir = root.join("oos");
        let mut state = initialize_joint_shadow_state(
            "sha256:m2-test",
            "sha256:path-test",
            &JointShadowPolicyV1::default(),
            600_000,
        )
        .unwrap();
        persist_joint_shadow_state(&joint_dir, &state).unwrap();
        update_joint_probability_oos(&artifact(), &joint_dir, &output_dir, 790_000).unwrap();
        // Event is first seen after OOS started. This must not override the deadline.
        upsert_joint_evaluation(&mut state, complete_evaluation(600_000), 800_000).unwrap();
        if settled {
            attach_joint_settlement(
                &mut state,
                600_000,
                JointSettlementV1 {
                    target_settlement_ms: 1_200_000,
                    settlement_time_ms: 1_200_010,
                    outcome: M2LiveOutcome::Up,
                    m2_max_up_bps: 10.0,
                    m2_max_down_bps: 5.0,
                    m3_max_up_bps: 8.0,
                    m3_max_down_bps: 4.0,
                    actionable: false,
                },
                1_200_010,
            )
            .unwrap();
        }
        state.updated_at_ms = now;
        persist_joint_shadow_state(&joint_dir, &state).unwrap();
        let result =
            update_joint_probability_oos(&artifact(), &joint_dir, &output_dir, now).unwrap();
        assert_eq!(
            result.new_predictions, expected_predictions,
            "now={now}, settled={settled}"
        );
        assert_eq!(result.new_settlements, 0);
        assert_eq!(result.state.predictions.len(), expected_predictions);
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn future_oos_predicts_only_complete_post_cutoff_events_and_later_scores_them() {
    let root = temp_dir("lifecycle");
    let joint_dir = root.join("joint");
    let output_dir = root.join("oos");
    let mut state = initialize_joint_shadow_state(
        "sha256:m2-test",
        "sha256:path-test",
        &JointShadowPolicyV1::default(),
        600_000,
    )
    .unwrap();
    upsert_joint_evaluation(&mut state, complete_evaluation(600_000), 800_000).unwrap();
    persist_joint_shadow_state(&joint_dir, &state).unwrap();

    let first =
        update_joint_probability_oos(&artifact(), &joint_dir, &output_dir, 800_001).unwrap();
    assert_eq!(first.new_predictions, 1);
    assert_eq!(first.report.pending, 1);
    assert_eq!(first.state.predictions[0].up_probability, 0.5);
    assert!(!first.state.actionable);

    attach_joint_settlement(
        &mut state,
        600_000,
        JointSettlementV1 {
            target_settlement_ms: 1_200_000,
            settlement_time_ms: 1_200_010,
            outcome: M2LiveOutcome::Up,
            m2_max_up_bps: 10.0,
            m2_max_down_bps: 5.0,
            m3_max_up_bps: 8.0,
            m3_max_down_bps: 4.0,
            actionable: false,
        },
        1_200_010,
    )
    .unwrap();
    persist_joint_shadow_state(&joint_dir, &state).unwrap();
    let settled =
        update_joint_probability_oos(&artifact(), &joint_dir, &output_dir, 1_200_011).unwrap();
    assert_eq!(settled.new_settlements, 1);
    assert_eq!(settled.report.settled, 1);
    assert_eq!(settled.report.brier, Some(0.25));
    assert_eq!(settled.state.predictions[0].hit, Some(true));

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn unchanged_poll_does_not_rewrite_oos_state() {
    let root = temp_dir("unchanged-poll");
    let joint_dir = root.join("joint");
    let output_dir = root.join("oos");
    let mut state = initialize_joint_shadow_state(
        "sha256:m2-test",
        "sha256:path-test",
        &JointShadowPolicyV1::default(),
        600_000,
    )
    .unwrap();
    upsert_joint_evaluation(&mut state, complete_evaluation(600_000), 800_000).unwrap();
    persist_joint_shadow_state(&joint_dir, &state).unwrap();
    let first =
        update_joint_probability_oos(&artifact(), &joint_dir, &output_dir, 800_001).unwrap();
    let state_path = output_dir.join("joint_probability_oos_state_v1.json");
    let before = fs::read(&state_path).unwrap();

    let repeated =
        update_joint_probability_oos(&artifact(), &joint_dir, &output_dir, 800_002).unwrap();
    let after = fs::read(&state_path).unwrap();

    assert_eq!(repeated.new_predictions, 0);
    assert_eq!(repeated.new_settlements, 0);
    assert_eq!(repeated.state.updated_at_ms, first.state.updated_at_ms);
    assert_eq!(after, before);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn pre_cutoff_and_incomplete_events_never_receive_a_probability() {
    let root = temp_dir("admission");
    let joint_dir = root.join("joint");
    let output_dir = root.join("oos");
    let mut state = initialize_joint_shadow_state(
        "sha256:m2-test",
        "sha256:path-test",
        &JointShadowPolicyV1::default(),
        0,
    )
    .unwrap();
    let mut incomplete = complete_evaluation(0);
    incomplete.status = InputStatusV1::Partial;
    incomplete.input.m3 = None;
    incomplete.input.path_m3 = None;
    upsert_joint_evaluation(&mut state, incomplete, 200_000).unwrap();
    persist_joint_shadow_state(&joint_dir, &state).unwrap();
    let update =
        update_joint_probability_oos(&artifact(), &joint_dir, &output_dir, 200_001).unwrap();
    assert!(update.state.predictions.is_empty());
    let rendered = render_joint_probability_oos(&update);
    assert!(rendered.contains("[窗口等待]"));
    assert!(rendered.contains("缺少=M3,路径M3"));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn preexisting_active_or_legacy_timestamp_events_are_not_admitted_to_future_oos() {
    let root = temp_dir("strict-start");
    let joint_dir = root.join("joint");
    let output_dir = root.join("oos");
    let mut state = initialize_joint_shadow_state(
        "sha256:m2-test",
        "sha256:path-test",
        &JointShadowPolicyV1::default(),
        600_000,
    )
    .unwrap();
    persist_joint_shadow_state(&joint_dir, &state).unwrap();
    update_joint_probability_oos(&artifact(), &joint_dir, &output_dir, 800_000).unwrap();

    let mut legacy = complete_evaluation(600_000);
    legacy.input.m2.as_mut().unwrap().observation_time_ms = 719_999;
    upsert_joint_evaluation(&mut state, legacy, 799_999).unwrap();
    state.updated_at_ms = 800_001;
    persist_joint_shadow_state(&joint_dir, &state).unwrap();

    let update = update_joint_probability_oos(&artifact(), &joint_dir, &output_dir, 800_002)
        .expect("legacy event must be skipped, not crash OOS");
    assert_eq!(update.new_predictions, 0);
    assert!(update.state.predictions.is_empty());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn stale_or_identity_changed_sources_never_mix_into_oos() {
    let root = temp_dir("identity");
    let joint_a = root.join("joint-a");
    let joint_b = root.join("joint-b");
    let output = root.join("oos");
    let policy = JointShadowPolicyV1::default();
    let mut state_a =
        initialize_joint_shadow_state("sha256:m2-a", "sha256:path-a", &policy, 600_000).unwrap();
    upsert_joint_evaluation(&mut state_a, complete_evaluation(600_000), 800_000).unwrap();
    persist_joint_shadow_state(&joint_a, &state_a).unwrap();

    let stale = update_joint_probability_oos(&artifact(), &joint_a, &output, 900_001).unwrap();
    assert!(stale.state.predictions.is_empty());
    assert!(stale.source_age_ms > stale.source_stale_after_ms);

    let fresh_output = root.join("fresh-oos");
    update_joint_probability_oos(&artifact(), &joint_a, &fresh_output, 800_001).unwrap();
    let mut state_b =
        initialize_joint_shadow_state("sha256:m2-b", "sha256:path-b", &policy, 600_000).unwrap();
    upsert_joint_evaluation(&mut state_b, complete_evaluation(600_000), 800_000).unwrap();
    persist_joint_shadow_state(&joint_b, &state_b).unwrap();
    let error = update_joint_probability_oos(&artifact(), &joint_b, &fresh_output, 800_002)
        .unwrap_err()
        .to_string();
    assert!(error.contains("identity changed"));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn probability_only_renderer_hides_upstream_component_details() {
    let root = temp_dir("renderer");
    let joint_dir = root.join("joint");
    let output_dir = root.join("oos");
    let mut state = initialize_joint_shadow_state(
        "sha256:m2-test",
        "sha256:path-test",
        &JointShadowPolicyV1::default(),
        600_000,
    )
    .unwrap();
    upsert_joint_evaluation(&mut state, complete_evaluation(600_000), 800_000).unwrap();
    persist_joint_shadow_state(&joint_dir, &state).unwrap();
    update_joint_probability_oos(&artifact(), &joint_dir, &output_dir, 800_001).unwrap();

    attach_joint_settlement(
        &mut state,
        600_000,
        JointSettlementV1 {
            target_settlement_ms: 1_200_000,
            settlement_time_ms: 1_200_010,
            outcome: M2LiveOutcome::Up,
            m2_max_up_bps: 10.0,
            m2_max_down_bps: 5.0,
            m3_max_up_bps: 8.0,
            m3_max_down_bps: 4.0,
            actionable: false,
        },
        1_200_010,
    )
    .unwrap();
    persist_joint_shadow_state(&joint_dir, &state).unwrap();
    let update =
        update_joint_probability_oos(&artifact(), &joint_dir, &output_dir, 1_200_011).unwrap();
    let rendered = render_joint_probability_oos(&update);

    assert!(rendered.contains("[联合预测]"));
    assert!(rendered.contains("[结果结算]"));
    assert!(rendered.contains("[累计质量]"));
    assert!(!rendered.contains("M2 UP"));
    assert!(!rendered.contains("M3 UP"));
    assert!(!rendered.contains("PathRisk"));
    assert!(!rendered.contains("P80"));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn settled_prediction_does_not_render_an_expired_window_countdown() {
    let root = temp_dir("settled-renderer");
    let joint_dir = root.join("joint");
    let output_dir = root.join("oos");
    let mut state = initialize_joint_shadow_state(
        "sha256:m2-test",
        "sha256:path-test",
        &JointShadowPolicyV1::default(),
        600_000,
    )
    .unwrap();
    upsert_joint_evaluation(&mut state, complete_evaluation(600_000), 800_000).unwrap();
    persist_joint_shadow_state(&joint_dir, &state).unwrap();
    update_joint_probability_oos(&artifact(), &joint_dir, &output_dir, 800_001).unwrap();

    attach_joint_settlement(
        &mut state,
        600_000,
        JointSettlementV1 {
            target_settlement_ms: 1_200_000,
            settlement_time_ms: 1_200_010,
            outcome: M2LiveOutcome::Up,
            m2_max_up_bps: 10.0,
            m2_max_down_bps: 5.0,
            m3_max_up_bps: 8.0,
            m3_max_down_bps: 4.0,
            actionable: false,
        },
        1_200_010,
    )
    .unwrap();
    persist_joint_shadow_state(&joint_dir, &state).unwrap();
    let update =
        update_joint_probability_oos(&artifact(), &joint_dir, &output_dir, 1_200_011).unwrap();

    let rendered = joint_probability_oos_records(&update, 1_265_000)
        .into_iter()
        .map(|(_, line)| line)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(rendered.contains("[结果结算]"));
    assert!(!rendered.contains("结算倒计时"));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn probability_only_lifecycle_emits_prediction_and_minute_heartbeat_without_upstream_details() {
    let root = temp_dir("records");
    let joint_dir = root.join("joint");
    let output_dir = root.join("oos");
    let mut state = initialize_joint_shadow_state(
        "sha256:m2-test",
        "sha256:path-test",
        &JointShadowPolicyV1::default(),
        600_000,
    )
    .unwrap();
    upsert_joint_evaluation(&mut state, complete_evaluation(600_000), 800_000).unwrap();
    persist_joint_shadow_state(&joint_dir, &state).unwrap();
    let update =
        update_joint_probability_oos(&artifact(), &joint_dir, &output_dir, 800_001).unwrap();

    let records = joint_probability_oos_records(&update, 800_001);
    let text = records
        .iter()
        .map(|(_, line)| line.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("[窗口]"));
    assert!(text.contains("[联合预测]"));
    assert!(text.contains("[累计质量]"));
    assert!(!text.contains("M2"));
    assert!(!text.contains("M3"));
    assert!(!text.contains("P80"));
    let first_heartbeat = records
        .iter()
        .find(|(key, _)| key.starts_with("heartbeat:"))
        .unwrap()
        .0
        .clone();
    let later = joint_probability_oos_records(&update, 820_000);
    let same_heartbeat = later
        .iter()
        .find(|(key, _)| key.starts_with("heartbeat:"))
        .unwrap()
        .0
        .clone();
    let next = joint_probability_oos_records(&update, 860_001);
    let next_heartbeat = next
        .iter()
        .find(|(key, _)| key.starts_with("heartbeat:"))
        .unwrap()
        .0
        .clone();
    assert_eq!(first_heartbeat, same_heartbeat);
    assert_ne!(first_heartbeat, next_heartbeat);
    fs::remove_dir_all(root).unwrap();
}
