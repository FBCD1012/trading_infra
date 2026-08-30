use trading_research::ten_minute_joint_shadow::{
    JointSettlementV1, JointShadowPolicyV1, attach_joint_settlement, build_joint_shadow_report,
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
