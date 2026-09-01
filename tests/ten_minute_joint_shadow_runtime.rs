use trading_research::{
    ten_minute_joint_shadow::{
        InputReasonV1, InputStatusV1, JointInterpretationV1, JointShadowPolicyV1,
        JointShadowProgressV1, initialize_joint_shadow_state, render_joint_progress_line,
        update_joint_shadow_from_states, upsert_joint_evaluation,
    },
    ten_minute_m2::{M2_LIVE_SCHEMA_VERSION, M2LiveState},
    ten_minute_path_risk_v2::{PATH_RISK_V2_RAW_STATE_SCHEMA, PathRiskV2FutureOosStateV2},
};

#[path = "ten_minute_joint_shadow_lifecycle_support.rs"]
mod support;

const WINDOW: i64 = 1_900_000_200_000;

#[test]
fn stale_upstream_states_do_not_admit_a_joint_window() {
    let policy = JointShadowPolicyV1::default();
    let now = WINDOW + 100_000;
    let update = update_joint_shadow_from_states(
        &m2_state(now - 31_000),
        &path_state(now - 45_000),
        None,
        now,
        &policy,
    )
    .unwrap();

    assert_eq!(
        update.progress,
        JointShadowProgressV1::UpstreamStale {
            m2_age_ms: 31_000,
            path_age_ms: 45_000,
            stale_after_ms: 30_000,
        }
    );
    assert!(update.state.events.is_empty());
    assert_eq!(update.changed_windows, 0);
    assert_eq!(update.added_settlements, 0);
}

#[test]
fn renders_stale_source_ages_as_no_progress() {
    let line = render_joint_progress_line(&JointShadowProgressV1::UpstreamStale {
        m2_age_ms: 31_000,
        path_age_ms: 45_250,
        stale_after_ms: 30_000,
    })
    .unwrap();

    assert!(line.contains("[等待上游]"));
    assert!(line.contains("M2/M3 age=31.0s"));
    assert!(line.contains("PathRisk age=45.2s"));
    assert!(line.contains("limit=30.0s"));
    assert!(line.contains("未新增窗口"));
    assert!(render_joint_progress_line(&JointShadowProgressV1::NoChange).is_none());
}

#[test]
fn repeated_stale_polls_do_not_mutate_existing_joint_state() {
    let policy = JointShadowPolicyV1::default();
    let fresh_now = WINDOW + 100_000;
    let admitted = update_joint_shadow_from_states(
        &m2_state(fresh_now),
        &path_state(fresh_now),
        None,
        fresh_now,
        &policy,
    )
    .unwrap();
    assert_eq!(admitted.state.events.len(), 1);
    let before = admitted.state.clone();

    for now in [fresh_now + 31_000, fresh_now + 61_000] {
        let update = update_joint_shadow_from_states(
            &m2_state(fresh_now),
            &path_state(fresh_now),
            Some(before.clone()),
            now,
            &policy,
        )
        .unwrap();
        assert!(matches!(
            update.progress,
            JointShadowProgressV1::UpstreamStale { .. }
        ));
        assert_eq!(update.state, before);
        assert_eq!(update.changed_windows, 0);
    }
}

#[test]
fn fresh_unchanged_poll_advances_joint_state_heartbeat() {
    let policy = JointShadowPolicyV1::default();
    let first_now = WINDOW + 100_000;
    let first = update_joint_shadow_from_states(
        &m2_state(first_now),
        &path_state(first_now),
        None,
        first_now,
        &policy,
    )
    .unwrap();

    let second_now = first_now + 5_000;
    let second = update_joint_shadow_from_states(
        &m2_state(second_now),
        &path_state(second_now),
        Some(first.state),
        second_now,
        &policy,
    )
    .unwrap();

    assert_eq!(second.progress, JointShadowProgressV1::NoChange);
    assert_eq!(second.changed_windows, 0);
    assert_eq!(second.state.updated_at_ms, second_now);
}

#[test]
fn completed_prediction_is_not_recomputed_when_rolling_upstream_state_no_longer_has_it() {
    let policy = JointShadowPolicyV1::default();
    let now = WINDOW + 200_000;
    let mut existing = initialize_joint_shadow_state(
        "m2-runtime-fixture",
        "path-runtime-fixture",
        &policy,
        now - 1,
    )
    .unwrap();
    upsert_joint_evaluation(&mut existing, support::evaluation_for(WINDOW), now).unwrap();

    let update = update_joint_shadow_from_states(
        &m2_state(now),
        &path_state(now),
        Some(existing),
        now + 1,
        &policy,
    );

    assert!(update.is_ok(), "completed prediction must stay frozen");
}

#[test]
fn historical_partial_window_is_not_regressed_after_upstream_rolls_to_next_window() {
    let policy = JointShadowPolicyV1::default();
    let mut existing = initialize_joint_shadow_state(
        "m2-runtime-fixture",
        "path-runtime-fixture",
        &policy,
        WINDOW + 200_000,
    )
    .unwrap();
    let mut partial = support::evaluation_for(WINDOW);
    partial.status = InputStatusV1::Partial;
    partial.reasons = vec![InputReasonV1::MissingPathM2, InputReasonV1::MissingPathM3];
    partial.interpretation = JointInterpretationV1::InsufficientEvidence;
    upsert_joint_evaluation(&mut existing, partial.clone(), WINDOW + 200_001).unwrap();

    let next_window_now = WINDOW + 610_000;
    let update = update_joint_shadow_from_states(
        &m2_state(next_window_now),
        &path_state(next_window_now),
        Some(existing),
        next_window_now,
        &policy,
    )
    .expect("rolling upstream must not reinterpret a frozen historical partial window");

    let historical = update
        .state
        .events
        .iter()
        .find(|event| event.evaluation.input.window_start_ms == WINDOW)
        .unwrap();
    assert_eq!(historical.evaluation, partial);
}

fn m2_state(updated_at_ms: i64) -> M2LiveState {
    M2LiveState {
        schema_version: M2_LIVE_SCHEMA_VERSION.into(),
        identity_sha256: "m2-runtime-fixture".into(),
        updated_at_ms,
        events: Vec::new(),
        actionable: false,
    }
}

fn path_state(updated_at_ms: i64) -> PathRiskV2FutureOosStateV2 {
    PathRiskV2FutureOosStateV2 {
        schema_version: PATH_RISK_V2_RAW_STATE_SCHEMA.into(),
        identity_sha256: "path-runtime-fixture".into(),
        updated_at_ms,
        events: Vec::new(),
        actionable: false,
    }
}
