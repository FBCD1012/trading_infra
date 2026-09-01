use std::collections::BTreeMap;

use trading_research::{
    ten_minute_joint_shadow::{
        InputReasonV1, InputStatusV1, JointInterpretationV1, JointShadowPolicyV1,
        join_upstream_states,
    },
    ten_minute_m2::{
        M2_LIVE_SCHEMA_VERSION, M2Candidate, M2LiveCandidateState, M2LiveEvent, M2LiveLifecycle,
        M2LivePrediction, M2LiveState,
    },
    ten_minute_path_risk_v2::{
        PATH_RISK_V2_RAW_PREDICTION_SCHEMA, PATH_RISK_V2_RAW_STATE_SCHEMA,
        PathRiskV2FutureOosEventV2, PathRiskV2FutureOosStateV2, PathRiskV2LivePredictionV2,
        PathRiskV2Phase, VolatilityRegimeV1,
    },
};

const START: i64 = 1_788_000_000_000;
const TARGET: i64 = START + 600_000;

#[test]
fn all_sixteen_presence_combinations_are_explicit_and_never_imputed() {
    let policy = JointShadowPolicyV1::default();
    for mask in 0_u8..16 {
        let m2 = m2_state(mask & 1 != 0, mask & 2 != 0);
        let path = path_state(mask & 4 != 0, mask & 8 != 0);
        let joined = join_upstream_states(&m2, &path, START, TARGET - 1, &policy);

        assert_eq!(joined.input.m2.is_some(), mask & 1 != 0, "mask={mask}");
        assert_eq!(joined.input.m3.is_some(), mask & 2 != 0, "mask={mask}");
        assert_eq!(joined.input.path_m2.is_some(), mask & 4 != 0, "mask={mask}");
        assert_eq!(joined.input.path_m3.is_some(), mask & 8 != 0, "mask={mask}");
        assert_eq!(
            joined.status == InputStatusV1::Complete,
            mask == 15,
            "mask={mask}"
        );
        if mask == 0 {
            assert_eq!(joined.status, InputStatusV1::Unavailable);
        } else if mask != 15 {
            assert_eq!(joined.status, InputStatusV1::Partial);
            assert_eq!(
                joined.interpretation,
                JointInterpretationV1::InsufficientEvidence
            );
        }
        assert!(!joined.input.actionable);
    }
}

#[test]
fn missing_before_phase_is_awaiting_and_after_grace_is_missing() {
    let policy = JointShadowPolicyV1::default();
    let empty_m2 = m2_state(false, false);
    let empty_path = path_state(false, false);
    let early = join_upstream_states(&empty_m2, &empty_path, START, START + 100_000, &policy);
    assert_eq!(early.status, InputStatusV1::Awaiting);
    assert!(early.reasons.contains(&InputReasonV1::AwaitingM2));
    assert!(early.reasons.contains(&InputReasonV1::AwaitingM3));

    let late = join_upstream_states(&empty_m2, &empty_path, START, START + 190_000, &policy);
    assert_eq!(late.status, InputStatusV1::Unavailable);
    assert!(late.reasons.contains(&InputReasonV1::MissingM2));
    assert!(late.reasons.contains(&InputReasonV1::MissingPathM3));
}

#[test]
fn exact_window_identity_is_required_and_conflicting_duplicates_are_invalid() {
    let policy = JointShadowPolicyV1::default();
    let mut m2 = m2_state(true, true);
    let mut duplicate = m2.events[0].clone();
    duplicate
        .candidates
        .get_mut(M2Candidate::M2ZOnly.name())
        .unwrap()
        .prediction
        .as_mut()
        .unwrap()
        .up_probability = 0.9;
    m2.events.push(duplicate);
    let joined = join_upstream_states(&m2, &path_state(true, true), START, TARGET - 1, &policy);
    assert_eq!(joined.status, InputStatusV1::Invalid);
    assert!(joined.reasons.contains(&InputReasonV1::DuplicateConflict));
    assert_eq!(joined.interpretation, JointInterpretationV1::InvalidJoin);

    let wrong_window = join_upstream_states(
        &m2_state(true, true),
        &path_state(true, true),
        START + 600_000,
        TARGET + 600_000 - 1,
        &policy,
    );
    assert!(wrong_window.input.m2.is_none());
    assert!(wrong_window.input.path_m2.is_none());
}

#[test]
fn malformed_actionable_phase_and_settlement_inputs_fail_closed() {
    let policy = JointShadowPolicyV1::default();

    let mut probability = m2_state(true, true);
    probability.events[0]
        .candidates
        .get_mut(M2Candidate::M2ZOnly.name())
        .unwrap()
        .prediction
        .as_mut()
        .unwrap()
        .up_probability = f64::NAN;
    assert_invalid_with(
        probability,
        path_state(true, true),
        InputReasonV1::InvalidProbability,
        &policy,
    );

    let mut quantiles = path_state(true, true);
    quantiles.events[0].prediction.upper_bps = [5.0, 4.0, 20.0];
    assert_invalid_with(
        m2_state(true, true),
        quantiles,
        InputReasonV1::InvalidPathQuantiles,
        &policy,
    );

    let mut actionable = path_state(true, true);
    actionable.events[0].actionable = true;
    assert_invalid_with(
        m2_state(true, true),
        actionable,
        InputReasonV1::ActionableUpstream,
        &policy,
    );

    let mut settlement = path_state(true, true);
    settlement.events[0].prediction.target_settlement_ms += 1;
    assert_invalid_with(
        m2_state(true, true),
        settlement,
        InputReasonV1::SettlementMismatch,
        &policy,
    );

    let mut identity = path_state(true, true);
    identity.identity_sha256.clear();
    assert_invalid_with(
        m2_state(true, true),
        identity,
        InputReasonV1::IdentityMismatch,
        &policy,
    );
}

#[test]
fn complete_inputs_preserve_raw_values_and_produce_no_probability() {
    let joined = join_upstream_states(
        &m2_state(true, true),
        &path_state(true, true),
        START,
        TARGET - 1,
        &JointShadowPolicyV1::default(),
    );
    assert_eq!(joined.status, InputStatusV1::Complete);
    assert_eq!(joined.input.m2.as_ref().unwrap().up_probability, 0.62);
    assert_eq!(joined.input.m3.as_ref().unwrap().up_probability, 0.68);
    assert_eq!(
        joined.input.path_m3.as_ref().unwrap().lower_bps,
        [5.0, 10.0, 20.0]
    );
    assert!(joined.adjusted_up_probability.is_none());
    assert_eq!(
        joined.interpretation,
        JointInterpretationV1::DirectionalButExposed
    );
}

#[test]
fn joint_uses_scheduled_phase_boundary_not_pre_boundary_snapshot_time() {
    let mut m2 = m2_state(true, true);
    for candidate in m2.events[0].candidates.values_mut() {
        candidate.prediction.as_mut().unwrap().snapshot_time_ms =
            candidate.scheduled_observation_ms - 750;
    }

    let joined = join_upstream_states(
        &m2,
        &path_state(true, true),
        START,
        TARGET - 1,
        &JointShadowPolicyV1::default(),
    );

    assert_eq!(
        joined.input.m2.as_ref().unwrap().observation_time_ms,
        START + 120_000
    );
    assert_eq!(
        joined.input.m3.as_ref().unwrap().observation_time_ms,
        START + 180_000
    );
}

fn m2_state(has_m2: bool, has_m3: bool) -> M2LiveState {
    let mut candidates = BTreeMap::new();
    if has_m2 {
        candidates.insert(
            M2Candidate::M2ZOnly.name().into(),
            candidate(M2Candidate::M2ZOnly, 0.62, vec![0.5]),
        );
    }
    if has_m3 {
        candidates.insert(
            M2Candidate::M3DistanceShadow.name().into(),
            candidate(M2Candidate::M3DistanceShadow, 0.68, vec![4.0]),
        );
    }
    M2LiveState {
        schema_version: M2_LIVE_SCHEMA_VERSION.into(),
        identity_sha256: "m2-identity".into(),
        updated_at_ms: TARGET - 1,
        events: if candidates.is_empty() {
            vec![]
        } else {
            vec![M2LiveEvent {
                event_cluster_id: "m2:event".into(),
                anchor_sample_time_ms: START,
                window_start_ms: START,
                target_settlement_ms: TARGET,
                strike_price: 80_000.0,
                m0_remaining_volatility_bps: 10.0,
                candidates,
                settlement: None,
                actionable: false,
            }]
        },
        actionable: false,
    }
}

fn candidate(candidate: M2Candidate, up: f64, features: Vec<f64>) -> M2LiveCandidateState {
    let scheduled = START + candidate.phase().elapsed_ms();
    M2LiveCandidateState {
        candidate,
        lifecycle: M2LiveLifecycle::Predicted,
        scheduled_observation_ms: scheduled,
        prediction: Some(M2LivePrediction {
            candidate,
            model_version: format!("{}-frozen", candidate.name()),
            scheduled_observation_ms: scheduled,
            predicted_at_ms: scheduled + 100,
            snapshot_time_ms: scheduled,
            snapshot_age_ms: 100,
            observation_id: format!("obs:{scheduled}"),
            up_probability: up,
            down_probability: 1.0 - up,
            feature_values: features,
            actionable: false,
        }),
        reason: None,
        result: None,
        brier: None,
        actionable: false,
    }
}

fn path_state(has_m2: bool, has_m3: bool) -> PathRiskV2FutureOosStateV2 {
    let mut events = Vec::new();
    if has_m2 {
        events.push(path_event(PathRiskV2Phase::M2));
    }
    if has_m3 {
        events.push(path_event(PathRiskV2Phase::M3));
    }
    PathRiskV2FutureOosStateV2 {
        schema_version: PATH_RISK_V2_RAW_STATE_SCHEMA.into(),
        identity_sha256: "path-identity".into(),
        updated_at_ms: TARGET - 1,
        events,
        actionable: false,
    }
}

fn path_event(phase: PathRiskV2Phase) -> PathRiskV2FutureOosEventV2 {
    let observation = START
        + match phase {
            PathRiskV2Phase::M2 => 120_000,
            PathRiskV2Phase::M3 => 180_000,
        };
    PathRiskV2FutureOosEventV2 {
        record_id: format!("path:{phase:?}"),
        predicted_at_ms: observation + 100,
        prediction: PathRiskV2LivePredictionV2 {
            schema_version: PATH_RISK_V2_RAW_PREDICTION_SCHEMA.into(),
            event_cluster_id: "path:event".into(),
            phase,
            window_start_ms: START,
            observation_time_ms: observation,
            target_settlement_ms: TARGET,
            predicted_scale_bps: 8.0,
            regime: VolatilityRegimeV1::Low,
            upper_bps: [5.0, 10.0, 20.0],
            lower_bps: [5.0, 10.0, 20.0],
            actionable: false,
        },
        settlement: None,
        actionable: false,
    }
}

fn assert_invalid_with(
    m2: M2LiveState,
    path: PathRiskV2FutureOosStateV2,
    reason: InputReasonV1,
    policy: &JointShadowPolicyV1,
) {
    let joined = join_upstream_states(&m2, &path, START, TARGET - 1, policy);
    assert_eq!(joined.status, InputStatusV1::Invalid);
    assert!(
        joined.reasons.contains(&reason),
        "reasons={:?}",
        joined.reasons
    );
    assert_eq!(joined.interpretation, JointInterpretationV1::InvalidJoin);
    assert!(joined.adjusted_up_probability.is_none());
}
