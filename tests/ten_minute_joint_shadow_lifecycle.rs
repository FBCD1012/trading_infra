use std::{fs, path::PathBuf};
use trading_research::ten_minute_joint_shadow::{
    InputStatusV1, JointEvaluationV1, JointShadowPolicyV1, initialize_joint_shadow_state,
    load_joint_shadow_state, persist_joint_shadow_state, upsert_joint_evaluation,
};

#[test]
fn lifecycle_is_idempotent_monotonic_and_restart_safe() {
    let policy = JointShadowPolicyV1::default();
    let mut state = initialize_joint_shadow_state("m2-id", "path-id", &policy, 100).unwrap();
    let awaiting = evaluation(InputStatusV1::Awaiting, 1_000);
    assert!(upsert_joint_evaluation(&mut state, awaiting.clone(), 101).unwrap());
    assert!(!upsert_joint_evaluation(&mut state, awaiting, 102).unwrap());

    let complete = evaluation(InputStatusV1::Complete, 1_000);
    assert!(upsert_joint_evaluation(&mut state, complete.clone(), 103).unwrap());
    assert_eq!(state.events.len(), 1);
    assert_eq!(state.events[0].evaluation.status, InputStatusV1::Complete);

    let dir = temporary_directory();
    persist_joint_shadow_state(&dir, &state).unwrap();
    let loaded = load_joint_shadow_state(&dir).unwrap();
    assert_eq!(loaded, state);
    assert!(!loaded.actionable);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn lifecycle_rejects_regression_identity_drift_and_changed_complete_record() {
    let policy = JointShadowPolicyV1::default();
    let mut state = initialize_joint_shadow_state("m2-id", "path-id", &policy, 100).unwrap();
    upsert_joint_evaluation(&mut state, evaluation(InputStatusV1::Complete, 1_000), 101).unwrap();
    assert!(
        upsert_joint_evaluation(&mut state, evaluation(InputStatusV1::Awaiting, 1_000), 102)
            .is_err()
    );

    let mut changed = evaluation(InputStatusV1::Complete, 1_000);
    changed.input.m3.as_mut().unwrap().up_probability = 0.99;
    assert!(upsert_joint_evaluation(&mut state, changed, 103).is_err());

    let other = initialize_joint_shadow_state("other-m2", "path-id", &policy, 100).unwrap();
    assert_ne!(state.identity_sha256, other.identity_sha256);
}

fn evaluation(status: InputStatusV1, window: i64) -> JointEvaluationV1 {
    use trading_research::ten_minute_joint_shadow::{
        JOINT_SHADOW_SCHEMA, JointInterpretationV1, JointWindowInputV1, PathGeometryV1,
        PricingPhaseInputV1, PricingRelationV1, StrikeSurvivalV1,
    };
    use trading_research::ten_minute_m2::M2Phase;
    let phase = |phase, time, probability| PricingPhaseInputV1 {
        phase,
        model_version: "frozen".into(),
        observation_time_ms: time,
        target_settlement_ms: window + 600_000,
        up_probability: probability,
        signed_distance_to_strike_bps: 5.0,
        actionable: false,
    };
    JointEvaluationV1 {
        input: JointWindowInputV1 {
            schema_version: JOINT_SHADOW_SCHEMA.into(),
            window_start_ms: window,
            target_settlement_ms: window + 600_000,
            m2: Some(phase(M2Phase::M2, window + 120_000, 0.60)),
            m3: Some(phase(M2Phase::M3, window + 180_000, 0.65)),
            path_m2: None,
            path_m3: None,
            actionable: false,
        },
        status,
        reasons: vec![],
        pricing_relation: PricingRelationV1::StrengtheningUp,
        path_geometry: PathGeometryV1::Unavailable,
        m2_survival: StrikeSurvivalV1::PathUnavailable,
        m3_survival: StrikeSurvivalV1::PathUnavailable,
        interpretation: if status == InputStatusV1::Complete {
            JointInterpretationV1::DirectionalButFragile
        } else {
            JointInterpretationV1::InsufficientEvidence
        },
        adjusted_up_probability: None,
        actionable: false,
    }
}

fn temporary_directory() -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "ten-minute-joint-shadow-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&path).unwrap();
    path
}
