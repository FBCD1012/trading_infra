use crate::{
    alpha::{AlphaCandidate, AlphaExpectancyGrade, AlphaRuleId, AlphaTriggerRelation},
    types::MarketDirection,
};

use super::helpers::{b_grade_decision, live_window_at, test_app_with_live_window};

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
