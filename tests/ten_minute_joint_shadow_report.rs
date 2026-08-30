use trading_research::ten_minute_joint_shadow::{
    InputReasonV1, InputStatusV1, JointInterpretationV1, JointSettlementV1, JointShadowPolicyV1,
    attach_joint_settlement, build_joint_shadow_audit_summary, build_joint_shadow_report,
    initialize_joint_shadow_state, upsert_joint_evaluation,
};
use trading_research::ten_minute_m2::M2LiveOutcome;

#[path = "ten_minute_joint_shadow_lifecycle_support.rs"]
mod support;

#[test]
fn report_scores_only_raw_m2_m3_probabilities_and_joint_state_counts() {
    let policy = JointShadowPolicyV1::default();
    let mut state = initialize_joint_shadow_state("m2", "path", &policy, 0).unwrap();
    for (index, actual_up) in [true, false, true, false].into_iter().enumerate() {
        let window = 600_000 * (index as i64 + 1);
        let mut evaluation = support::evaluation_for(window);
        let p = if actual_up { 0.8 } else { 0.2 };
        evaluation.input.m2.as_mut().unwrap().up_probability = p;
        evaluation.input.m3.as_mut().unwrap().up_probability = p;
        let update_time = index as i64 * 20 + 1;
        upsert_joint_evaluation(&mut state, evaluation, update_time).unwrap();
        attach_joint_settlement(
            &mut state,
            window,
            JointSettlementV1 {
                target_settlement_ms: window + 600_000,
                settlement_time_ms: window + 600_000,
                outcome: if actual_up {
                    M2LiveOutcome::Up
                } else {
                    M2LiveOutcome::Down
                },
                m2_max_up_bps: 8.0,
                m2_max_down_bps: 5.0,
                m3_max_up_bps: 6.0,
                m3_max_down_bps: 4.0,
                actionable: false,
            },
            update_time + 10,
        )
        .unwrap();
    }
    let report = build_joint_shadow_report(&state).unwrap();
    assert_eq!(report.complete_windows, 4);
    assert_eq!(report.settled_windows, 4);
    assert!(report.m2_metrics.as_ref().unwrap().brier < 0.05);
    assert!(report.m3_metrics.as_ref().unwrap().log_loss < 0.3);
    assert_eq!(
        report.joint_interpretation_counts.values().sum::<usize>(),
        4
    );
    assert!(!report.release_ready);
    assert!(!report.actionable);
    let json = serde_json::to_value(report).unwrap();
    assert!(json.get("joint_brier").is_none());
    assert!(json.get("joint_log_loss").is_none());
}

#[test]
fn stale_invalid_audit_windows_are_not_presented_as_admitted_samples() {
    let policy = JointShadowPolicyV1::default();
    let mut state = initialize_joint_shadow_state("m2", "path", &policy, 0).unwrap();

    let mut stale = support::evaluation_for(600_000);
    stale.status = InputStatusV1::Invalid;
    stale.reasons = vec![InputReasonV1::StaleInput, InputReasonV1::MissingM2];
    stale.interpretation = JointInterpretationV1::InvalidJoin;
    upsert_joint_evaluation(&mut state, stale, 1).unwrap();

    let mut awaiting = support::evaluation_for(1_200_000);
    awaiting.status = InputStatusV1::Awaiting;
    awaiting.reasons = vec![InputReasonV1::AwaitingM3];
    awaiting.interpretation = JointInterpretationV1::InsufficientEvidence;
    upsert_joint_evaluation(&mut state, awaiting, 2).unwrap();

    upsert_joint_evaluation(&mut state, support::evaluation_for(1_800_000), 3).unwrap();

    let summary = build_joint_shadow_audit_summary(&state).unwrap();
    assert_eq!(summary.audit_windows, 3);
    assert_eq!(summary.stale_invalid_windows, 1);
    assert_eq!(summary.admitted_windows, 2);
    assert_eq!(summary.complete_windows, 1);

    let report_json = serde_json::to_value(build_joint_shadow_report(&state).unwrap()).unwrap();
    assert!(report_json.get("stale_invalid_windows").is_none());
    assert_eq!(report_json["total_windows"], 3);
}
