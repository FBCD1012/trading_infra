use crate::{
    alpha::{AlphaCandidate, AlphaExpectancyGrade, AlphaRuleId, AlphaTriggerRelation},
    types::MarketDirection,
};
use chrono::{TimeZone, Utc};

use super::helpers::{
    App, b_grade_decision, high_confidence_liquidity_snapshot_with_entry_at, live_window_at,
    test_app_with_live_window,
};

fn candidate(rule_id: AlphaRuleId, direction: MarketDirection, matched: bool) -> AlphaCandidate {
    AlphaCandidate {
        rule_id,
        rule_label: rule_id.label().to_string(),
        direction,
        matched,
        score: 80,
        expectancy_grade: AlphaExpectancyGrade::B,
        win_rate: 0.55,
        expectancy_r: 0.1,
        min_liquidity_score: 70,
        reasons: vec!["runtime test".to_string()],
        blockers: if matched {
            Vec::new()
        } else {
            vec!["raw predicate missed".to_string()]
        },
    }
}

fn attach_snapshot(decision: &mut crate::types::MarketDecision, ts_ms: i64, price: f64) {
    let mut snapshot = high_confidence_liquidity_snapshot_with_entry_at(price);
    snapshot.generated_at = Utc.timestamp_millis_opt(ts_ms).single().unwrap();
    decision.liquidity_context = Some(snapshot);
}

fn enable_kernel_alpha_context(app: &mut App) {
    app.config.settlement.lanes.alpha_context = crate::config::SettlementLaneMode::Kernel;
    app.alpha_context_samples =
        super::super::alpha_context_samples::AlphaContextSampleCollector::new(&app.config);
}

#[test]
fn runtime_attaches_all_new_triggers_without_changing_raw_candidates() {
    let mut app = test_app_with_live_window(live_window_at(100.0));
    app.config.alpha.paper = vec![
        AlphaRuleId::MsrRevLong.label().to_string(),
        AlphaRuleId::S2cShortOiDepthCvd.label().to_string(),
    ];
    let mut decision = b_grade_decision();
    decision.ts = 399_000;
    decision.alpha_candidates = vec![
        candidate(AlphaRuleId::MsrRevLong, MarketDirection::Long, true),
        candidate(
            AlphaRuleId::S2cShortOiDepthCvd,
            MarketDirection::Short,
            true,
        ),
    ];

    app.observe_alpha_window_event(&mut decision);

    assert_eq!(decision.alpha_triggered_now.len(), 2);
    let event = decision
        .alpha_window_event
        .as_ref()
        .expect("runtime decision carries the active event");
    assert_eq!(event.triggers.len(), 2);
    assert_eq!(event.relation, AlphaTriggerRelation::Conflict);
    assert!(
        decision
            .alpha_candidates
            .iter()
            .all(|candidate| candidate.matched)
    );
}

#[test]
fn runtime_keeps_event_active_but_does_not_retrigger_after_raw_flapping() {
    let mut app = test_app_with_live_window(live_window_at(100.0));
    app.config.alpha.paper = vec![AlphaRuleId::MsrRevLong.label().to_string()];
    let mut first = b_grade_decision();
    first.ts = 399_000;
    first.alpha_candidates = vec![candidate(
        AlphaRuleId::MsrRevLong,
        MarketDirection::Long,
        true,
    )];
    app.observe_alpha_window_event(&mut first);

    let mut miss = b_grade_decision();
    miss.ts = 400_000;
    miss.alpha_candidates = vec![candidate(
        AlphaRuleId::MsrRevLong,
        MarketDirection::Long,
        false,
    )];
    app.observe_alpha_window_event(&mut miss);

    let mut rebound = b_grade_decision();
    rebound.ts = 401_000;
    rebound.alpha_candidates = vec![candidate(
        AlphaRuleId::MsrRevLong,
        MarketDirection::Long,
        true,
    )];
    app.observe_alpha_window_event(&mut rebound);

    assert!(miss.alpha_triggered_now.is_empty());
    assert!(rebound.alpha_triggered_now.is_empty());
    assert!(rebound.alpha_window_event.is_some());
}

#[test]
fn alpha_context_registers_once_when_s2c_raw_match_flaps_inside_one_window() {
    let mut app = test_app_with_live_window(live_window_at(100.0));
    enable_kernel_alpha_context(&mut app);
    app.config.alpha.paper = vec![AlphaRuleId::S2cShortOiDepthCvd.label().to_string()];

    let mut first = b_grade_decision();
    first.ts = 399_000;
    attach_snapshot(&mut first, 399_000, 100.0);
    first.alpha_candidates = vec![candidate(
        AlphaRuleId::S2cShortOiDepthCvd,
        MarketDirection::Short,
        true,
    )];
    app.observe_alpha_window_event(&mut first);
    let first_refs = app.alpha_context_samples.observe_decision_with_kernel(
        &first,
        None,
        &mut app.settlement_kernel,
    );
    let first_settlement_id = crate::settlement::SettlementId::new(
        crate::config::SettlementLane::AlphaContext,
        &first_refs[0].sample_id,
    )
    .unwrap();
    let first_task = app
        .settlement_kernel
        .task(&first_settlement_id)
        .unwrap()
        .expect("first S2C trigger registers one settlement task");

    let mut miss = b_grade_decision();
    miss.ts = 400_000;
    attach_snapshot(&mut miss, 400_000, 99.0);
    miss.alpha_candidates = vec![candidate(
        AlphaRuleId::S2cShortOiDepthCvd,
        MarketDirection::Short,
        false,
    )];
    app.observe_alpha_window_event(&mut miss);
    let miss_refs = app.alpha_context_samples.observe_decision_with_kernel(
        &miss,
        None,
        &mut app.settlement_kernel,
    );

    let mut rebound = b_grade_decision();
    rebound.ts = 401_000;
    attach_snapshot(&mut rebound, 401_000, 101.0);
    rebound.alpha_candidates = vec![candidate(
        AlphaRuleId::S2cShortOiDepthCvd,
        MarketDirection::Short,
        true,
    )];
    app.observe_alpha_window_event(&mut rebound);
    let rebound_refs = app.alpha_context_samples.observe_decision_with_kernel(
        &rebound,
        None,
        &mut app.settlement_kernel,
    );

    assert_eq!(first_refs.len(), 1);
    assert_eq!(
        first_task.target_ts_ms, 600_000,
        "the sample must settle at the aligned window end"
    );
    assert!(miss_refs.is_empty());
    assert!(
        rebound_refs.is_empty(),
        "raw rebound must update the active path without creating another sample"
    );
}

#[test]
fn alpha_context_allows_the_same_rule_once_again_in_the_next_window() {
    let mut app = test_app_with_live_window(live_window_at(100.0));
    enable_kernel_alpha_context(&mut app);
    app.config.alpha.paper = vec![AlphaRuleId::S2cShortOiDepthCvd.label().to_string()];

    let mut first = b_grade_decision();
    first.ts = 599_000;
    attach_snapshot(&mut first, 599_000, 100.0);
    first.alpha_candidates = vec![candidate(
        AlphaRuleId::S2cShortOiDepthCvd,
        MarketDirection::Short,
        true,
    )];
    app.observe_alpha_window_event(&mut first);
    let first_refs = app.alpha_context_samples.observe_decision_with_kernel(
        &first,
        None,
        &mut app.settlement_kernel,
    );

    let mut next = b_grade_decision();
    next.ts = 600_000;
    attach_snapshot(&mut next, 600_000, 101.0);
    next.alpha_candidates = vec![candidate(
        AlphaRuleId::S2cShortOiDepthCvd,
        MarketDirection::Short,
        true,
    )];
    app.observe_alpha_window_event(&mut next);
    let next_refs = app.alpha_context_samples.observe_decision_with_kernel(
        &next,
        None,
        &mut app.settlement_kernel,
    );

    assert_eq!(first_refs.len(), 1);
    assert_eq!(next_refs.len(), 1);
    assert_ne!(first_refs[0].sample_id, next_refs[0].sample_id);
}

#[test]
fn alpha_context_retains_all_distinct_rules_triggered_at_the_same_time() {
    let mut app = test_app_with_live_window(live_window_at(100.0));
    enable_kernel_alpha_context(&mut app);
    app.config.alpha.paper = vec![
        AlphaRuleId::S2cShortOiDepthCvd.label().to_string(),
        AlphaRuleId::R2lHqPbDeep.label().to_string(),
    ];

    let mut decision = b_grade_decision();
    decision.ts = 399_000;
    attach_snapshot(&mut decision, 399_000, 100.0);
    decision.alpha_candidates = vec![
        candidate(
            AlphaRuleId::S2cShortOiDepthCvd,
            MarketDirection::Short,
            true,
        ),
        candidate(AlphaRuleId::R2lHqPbDeep, MarketDirection::Long, true),
    ];
    app.observe_alpha_window_event(&mut decision);
    let refs = app.alpha_context_samples.observe_decision_with_kernel(
        &decision,
        None,
        &mut app.settlement_kernel,
    );

    assert_eq!(decision.alpha_triggered_now.len(), 2);
    assert_eq!(refs.len(), 2);
    assert_ne!(refs[0].sample_id, refs[1].sample_id);
}
