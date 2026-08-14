use trading_system::research::ten_minute_m2::{
    M2Candidate, M2DatasetRow, M2LiveAnchor, M2LiveLifecycle, M2LiveSnapshot, M2Phase,
    freeze_m2_model, initialize_m2_live_event, update_m2_live_event,
};

#[test]
fn live_event_waits_then_freezes_m2_and_m3_predictions() {
    let models = frozen_models();
    let mut event = initialize_m2_live_event(anchor(), &models).expect("initialize live event");

    update_m2_live_event(&mut event, 1_119_999, &[], &models).expect("wait before M2");
    assert_eq!(
        event.candidates["m2_z_only.v2"].lifecycle,
        M2LiveLifecycle::WaitingForObservation
    );
    assert_eq!(
        event.candidates["m3_distance_shadow.v2"].lifecycle,
        M2LiveLifecycle::WaitingForObservation
    );

    update_m2_live_event(
        &mut event,
        1_120_500,
        &[snapshot("m2", 1_119_900, 100.2, Some(2.0))],
        &models,
    )
    .expect("score M2");
    let frozen_m2 = event.candidates["m2_z_only.v2"]
        .prediction
        .clone()
        .expect("M2 prediction");
    assert_eq!(
        event.candidates["m2_z_only.v2"].lifecycle,
        M2LiveLifecycle::Predicted
    );
    assert_eq!(frozen_m2.scheduled_observation_ms, 1_120_000);
    assert_eq!(frozen_m2.predicted_at_ms, 1_120_500);
    assert_eq!(frozen_m2.snapshot_age_ms, 100);
    assert!(!frozen_m2.actionable);

    update_m2_live_event(
        &mut event,
        1_179_000,
        &[snapshot("newer-m2", 1_121_000, 101.0, Some(10.0))],
        &models,
    )
    .expect("preserve M2");
    assert_eq!(
        event.candidates["m2_z_only.v2"].prediction.as_ref(),
        Some(&frozen_m2),
        "later market data must not rewrite a frozen prediction"
    );

    update_m2_live_event(
        &mut event,
        1_180_400,
        &[snapshot("m3", 1_179_500, 100.5, Some(5.0))],
        &models,
    )
    .expect("score M3");
    assert!(
        event.candidates["m3_distance_shadow.v2"]
            .prediction
            .is_some()
    );
    assert!(!event.actionable);
}

#[test]
fn stale_phase_snapshot_fails_closed_after_observation_grace() {
    let models = frozen_models();
    let mut event = initialize_m2_live_event(anchor(), &models).expect("initialize live event");

    update_m2_live_event(
        &mut event,
        1_125_001,
        &[snapshot("stale", 1_117_999, 100.1, Some(1.0))],
        &models,
    )
    .expect("reject stale M2");

    for candidate in ["m2_z_only.v2", "m2_z_momentum.v2"] {
        let state = &event.candidates[candidate];
        assert_eq!(state.lifecycle, M2LiveLifecycle::NotEvaluable);
        assert_eq!(state.reason.as_deref(), Some("stale_snapshot"));
        assert!(state.prediction.is_none());
    }
}

#[test]
fn missing_momentum_rejects_only_the_momentum_candidate() {
    let models = frozen_models();
    let mut event = initialize_m2_live_event(anchor(), &models).expect("initialize live event");

    update_m2_live_event(
        &mut event,
        1_125_001,
        &[snapshot("m2", 1_119_900, 100.2, None)],
        &models,
    )
    .expect("score candidates independently");

    assert!(event.candidates["m2_z_only.v2"].prediction.is_some());
    assert_eq!(
        event.candidates["m2_z_momentum.v2"].lifecycle,
        M2LiveLifecycle::NotEvaluable
    );
    assert_eq!(
        event.candidates["m2_z_momentum.v2"].reason.as_deref(),
        Some("missing_momentum")
    );
}

fn anchor() -> M2LiveAnchor {
    M2LiveAnchor {
        event_cluster_id: "live-event".to_string(),
        anchor_sample_time_ms: 1_000_500,
        window_start_ms: 1_000_000,
        target_settlement_ms: 1_600_000,
        strike_price: 100.0,
        m0_remaining_volatility_bps: 10.0,
    }
}

fn snapshot(
    id: &str,
    sample_time_ms: i64,
    price: f64,
    price_change_60s_bps: Option<f64>,
) -> M2LiveSnapshot {
    M2LiveSnapshot {
        observation_id: id.to_string(),
        sample_time_ms,
        price,
        price_change_60s_bps,
        high_confidence: true,
        execution_grade: true,
    }
}

fn frozen_models() -> Vec<trading_system::research::ten_minute_m2::FrozenM2ProbabilityModel> {
    [
        (M2Candidate::M2ZOnly, vec![0.0, 1.0]),
        (M2Candidate::M2ZMomentum, vec![0.0, 1.0, 0.0]),
        (M2Candidate::M3DistanceShadow, vec![0.0, 1.0]),
    ]
    .into_iter()
    .map(|(candidate, coefficients)| {
        let phase = candidate.phase();
        freeze_m2_model(
            candidate,
            "corrected-protocol-v2",
            500_000,
            &[
                training_row("train-a", 100_000, 480_000, phase, -1.0),
                training_row("train-b", 200_000, 500_000, phase, 1.0),
            ],
            coefficients,
            0.03,
        )
        .expect("freeze model")
    })
    .collect()
}

fn training_row(
    event: &str,
    observation_time_ms: i64,
    target_settlement_ms: i64,
    phase: M2Phase,
    z_remaining: f64,
) -> M2DatasetRow {
    M2DatasetRow {
        event_cluster_id: event.to_string(),
        phase,
        window_start_ms: observation_time_ms
            - if phase == M2Phase::M2 {
                120_000
            } else {
                180_000
            },
        observation_time_ms,
        observation_id: format!("observation-{event}"),
        target_settlement_ms,
        strike_price: 100.0,
        current_price: 100.0 + z_remaining / 10.0,
        distance_to_strike_bps: z_remaining * 10.0,
        m0_remaining_volatility_bps: 10.0,
        remaining_secs: if phase == M2Phase::M2 { 480 } else { 420 },
        z_remaining,
        price_change_60s_bps: Some(z_remaining),
        actual_up: z_remaining >= 0.0,
    }
}
