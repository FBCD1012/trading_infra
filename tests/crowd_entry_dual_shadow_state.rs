use trading_runtime::crowd_entry::dual_shadow::{
    DualShadowCandidateV1, DualShadowEngine, DualShadowObservationV1, ShadowModelEvaluationV1,
    ShadowModelKindV1,
};

fn candidate(episode_id: &str, observed_at_ms: i64) -> DualShadowCandidateV1 {
    DualShadowCandidateV1 {
        episode_id: episode_id.to_owned(),
        symbol: "BTCUSDT".to_owned(),
        observed_at_ms,
        expires_at_ms: observed_at_ms + 60_000,
        trigger_price: 100_000.0,
    }
}

fn observation(
    candidate: DualShadowCandidateV1,
    v5: ShadowModelEvaluationV1,
    v6: ShadowModelEvaluationV1,
) -> DualShadowObservationV1 {
    DualShadowObservationV1 { candidate, v5, v6 }
}

#[test]
fn first_ready_freezes_are_immutable_and_comparison_uses_one_fresh_frame() {
    let mut engine = DualShadowEngine::new();
    let first = observation(
        candidate("episode-1", 10_000),
        ShadowModelEvaluationV1::not_ready(
            ShadowModelKindV1::V5,
            10_000,
            vec!["trade_history_short".to_owned()],
        ),
        ShadowModelEvaluationV1::ready(ShadowModelKindV1::V6, 10_000, 0.62),
    );

    let first_update = engine.observe(first).unwrap();

    assert!(first_update.new_opportunity.is_some());
    assert_eq!(first_update.new_model_freezes.len(), 1);
    assert_eq!(
        first_update.new_model_freezes[0].model,
        ShadowModelKindV1::V6
    );
    assert!(first_update.new_comparison.is_none());
    assert_eq!(
        engine.state().v6_first_ready.as_ref().unwrap().signal_ts_ms,
        10_000
    );
    let opportunity_id = engine
        .state()
        .opportunity
        .as_ref()
        .unwrap()
        .opportunity_id
        .clone();
    let v6_freeze_id = engine
        .state()
        .v6_first_ready
        .as_ref()
        .unwrap()
        .freeze_id
        .clone();

    let aligned = observation(
        candidate("episode-1", 15_000),
        ShadowModelEvaluationV1::ready(ShadowModelKindV1::V5, 15_000, 0.55),
        ShadowModelEvaluationV1::ready(ShadowModelKindV1::V6, 15_000, 0.65),
    );
    let aligned_update = engine.observe(aligned.clone()).unwrap();
    let comparison = aligned_update
        .new_comparison
        .as_ref()
        .expect("same-frame ready evaluations create a comparison");

    assert_eq!(aligned_update.new_model_freezes.len(), 1);
    assert_eq!(
        aligned_update.new_model_freezes[0].model,
        ShadowModelKindV1::V5
    );
    assert_eq!(comparison.v5.signal_ts_ms, comparison.v6.signal_ts_ms);
    assert_eq!(comparison.signal_ts_ms, 15_000);
    assert_eq!(comparison.target_ts_ms, comparison.signal_ts_ms + 600_000);
    assert_eq!(comparison.v5.p_up, 0.55);
    assert_eq!(comparison.v6.p_up, 0.65);
    assert_eq!(
        engine.state().opportunity.as_ref().unwrap().opportunity_id,
        opportunity_id
    );
    assert_eq!(
        engine.state().v6_first_ready.as_ref().unwrap().freeze_id,
        v6_freeze_id
    );

    let comparison_id = comparison.comparison_id.clone();
    let repeated = engine.observe(aligned).unwrap();

    assert!(repeated.new_opportunity.is_none());
    assert!(repeated.new_model_freezes.is_empty());
    assert!(repeated.new_comparison.is_none());
    assert_eq!(
        engine.state().comparison.as_ref().unwrap().comparison_id,
        comparison_id
    );
}

#[test]
fn not_ready_evaluation_has_blockers_and_never_invents_probability() {
    let evaluation = ShadowModelEvaluationV1::not_ready(
        ShadowModelKindV1::V5,
        10_000,
        vec!["missing_sell_marks".to_owned()],
    );
    assert_eq!(evaluation.p_up, None);
    assert_eq!(evaluation.blockers, vec!["missing_sell_marks"]);

    let mut engine = DualShadowEngine::new();
    let update = engine
        .observe(observation(
            candidate("episode-not-ready", 10_000),
            evaluation,
            ShadowModelEvaluationV1::not_ready(
                ShadowModelKindV1::V6,
                10_000,
                vec!["artifact_rejected".to_owned()],
            ),
        ))
        .unwrap();

    assert!(update.new_model_freezes.is_empty());
    assert!(update.new_comparison.is_none());
}

#[test]
fn handoff_or_expiry_rearms_once_for_a_new_episode_only() {
    let mut engine = DualShadowEngine::new();
    let ready = |episode_id: &str, ts_ms: i64| {
        observation(
            candidate(episode_id, ts_ms),
            ShadowModelEvaluationV1::ready(ShadowModelKindV1::V5, ts_ms, 0.52),
            ShadowModelEvaluationV1::ready(ShadowModelKindV1::V6, ts_ms, 0.58),
        )
    };
    engine.observe(ready("episode-1", 10_000)).unwrap();
    let first_id = engine
        .state()
        .opportunity
        .as_ref()
        .unwrap()
        .opportunity_id
        .clone();

    assert!(engine.mark_handed_off(&first_id, 20_000).unwrap());
    assert!(!engine.mark_handed_off(&first_id, 20_001).unwrap());
    assert!(
        engine
            .observe(ready("episode-1", 25_000))
            .unwrap()
            .new_opportunity
            .is_none()
    );

    let next = engine.observe(ready("episode-2", 30_000)).unwrap();
    assert!(next.new_opportunity.is_some());
    assert_ne!(
        engine.state().opportunity.as_ref().unwrap().opportunity_id,
        first_id
    );

    let mut expiring = DualShadowEngine::new();
    let mut short = candidate("expiring-1", 100_000);
    short.expires_at_ms = 101_000;
    expiring
        .observe(observation(
            short,
            ShadowModelEvaluationV1::ready(ShadowModelKindV1::V5, 100_000, 0.52),
            ShadowModelEvaluationV1::ready(ShadowModelKindV1::V6, 100_000, 0.58),
        ))
        .unwrap();
    assert!(
        expiring
            .observe(ready("expiring-1", 102_000))
            .unwrap()
            .new_opportunity
            .is_none()
    );
    assert!(
        expiring
            .observe(ready("expiring-2", 103_000))
            .unwrap()
            .new_opportunity
            .is_some()
    );
}
