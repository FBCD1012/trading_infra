use trading_research::ten_minute_joint_shadow::{
    JointSettlementV1, JointShadowEventV1, JointShadowPolicyV1, build_joint_shadow_report,
    initialize_joint_shadow_state, render_joint_event_lines, render_joint_snapshot,
    upsert_joint_evaluation,
};
use trading_research::ten_minute_m2::M2LiveOutcome;

#[path = "ten_minute_joint_shadow_lifecycle_support.rs"]
mod support;

#[test]
fn compact_renderer_preserves_inputs_and_shows_settlement_comparison() {
    let mut event = JointShadowEventV1 {
        record_id: "joint:600000:1200000".into(),
        first_observed_at_ms: 1,
        last_updated_at_ms: 2,
        evaluation: support::evaluation_for(600_000),
        settlement: Some(JointSettlementV1 {
            target_settlement_ms: 1_200_000,
            settlement_time_ms: 1_200_100,
            outcome: M2LiveOutcome::Up,
            m2_max_up_bps: 9.0,
            m2_max_down_bps: 4.0,
            m3_max_up_bps: 7.0,
            m3_max_down_bps: 3.0,
            actionable: false,
        }),
        actionable: false,
    };
    event.evaluation.input.m2.as_mut().unwrap().up_probability = 0.582;
    event.evaluation.input.m3.as_mut().unwrap().up_probability = 0.647;
    let text = render_joint_event_lines(&event).join("\n");
    assert!(text.contains("[联合 M2]"));
    assert!(text.contains("UP 58.2%"));
    assert!(text.contains("[联合 M3] M3=UP 64.7%"));
    assert!(text.contains("[结算对比] 实际=Up"));
    assert!(text.contains("M2=HIT"));
    assert!(text.contains("M3=HIT"));
    assert!(!text.contains("调整概率"));
}

#[test]
fn snapshot_renderer_shows_existing_complete_joint_event_after_restart() {
    let policy = JointShadowPolicyV1::default();
    let mut state = initialize_joint_shadow_state("m2", "path", &policy, 1).unwrap();
    upsert_joint_evaluation(&mut state, support::evaluation_for(600_000), 2).unwrap();
    let report = build_joint_shadow_report(&state).unwrap();

    let text = render_joint_snapshot(&state, &report).unwrap();

    assert!(text.contains("[联合 M2]"));
    assert!(text.contains("[联合 M3]"));
    assert!(text.contains("[累计] 审计窗口=1"));
    assert!(text.contains("联合概率=未训练"));
}
