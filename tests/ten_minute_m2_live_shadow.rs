use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

use trading_research::ten_minute_m2::{
    M2_LIVE_EVENTS_FILE, M2Candidate, M2DatasetRow, M2FutureConfig, M2LiveAnchor, M2LiveLifecycle,
    M2LiveOutcome, M2LiveResult, M2LiveSnapshot, M2Phase, build_m2_future_identity,
    freeze_m2_model, initialize_m2_future_oos, initialize_m2_live_event,
    load_latest_m2_live_anchor, load_m2_live_snapshots, load_m2_live_state,
    reconcile_m2_live_settlement, update_m2_live_event, update_m2_live_shadow_at,
};

static NEXT_ROOT: AtomicU64 = AtomicU64::new(0);

#[test]
fn live_shadow_loads_only_candidates_selected_by_future_identity() {
    let root = temp_root();
    let output_dir = root.join("oos");
    fs::create_dir_all(&root).expect("create fixture root");
    let samples = root.join("samples.csv");
    let microstructure = root.join("microstructure.csv");
    let markouts = root.join("markouts.csv");
    write_sample_fixture(&samples);
    write_microstructure_fixture(&microstructure, 100.2, 100.5);
    write_markout_fixture(&markouts, None);
    let models = frozen_models()
        .into_iter()
        .filter(|model| model.candidate != M2Candidate::M2ZMomentum)
        .collect::<Vec<_>>();
    let identity = build_m2_future_identity(
        markouts,
        microstructure,
        &models,
        &M2FutureConfig::default(),
    )
    .expect("build selected-candidate identity");
    initialize_m2_future_oos(&output_dir, &identity, &models)
        .expect("initialize selected-candidate future OOS");

    let update = update_m2_live_shadow_at(&output_dir, &samples, 1_180_500)
        .expect("update selected-candidate live shadow");
    let candidates = &update.state.events[0].candidates;
    assert_eq!(candidates.len(), 2);
    assert!(candidates.contains_key("m2_z_only.v2"));
    assert!(candidates.contains_key("m3_distance_shadow.v2"));
    assert!(!candidates.contains_key("m2_z_momentum.v2"));
    fs::remove_dir_all(root).expect("remove fixture root");
}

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
fn live_event_uses_latest_qualifying_causal_snapshot_within_gate() {
    let models = frozen_models();
    let mut event = initialize_m2_live_event(anchor(), &models).expect("initialize live event");
    let good = snapshot("good-causal", 1_118_500, 100.2, Some(2.0));
    let mut newer_degraded = snapshot("newer-degraded", 1_119_900, 100.3, Some(3.0));
    newer_degraded.execution_grade = false;

    update_m2_live_event(&mut event, 1_120_500, &[good, newer_degraded], &models)
        .expect("score from qualifying causal snapshot");

    for candidate in ["m2_z_only.v2", "m2_z_momentum.v2"] {
        let prediction = event.candidates[candidate]
            .prediction
            .as_ref()
            .expect("qualifying M2 prediction");
        assert_eq!(prediction.observation_id, "good-causal");
        assert_eq!(prediction.snapshot_age_ms, 1_500);
    }

    let mut post_boundary_event =
        initialize_m2_live_event(anchor(), &models).expect("initialize post-boundary event");
    update_m2_live_event(
        &mut post_boundary_event,
        1_120_500,
        &[snapshot("post-boundary", 1_120_001, 100.4, Some(4.0))],
        &models,
    )
    .expect("ignore post-boundary snapshot");
    assert!(
        post_boundary_event.candidates["m2_z_only.v2"]
            .prediction
            .is_none()
    );
}

#[test]
fn settlement_preserves_original_missing_prediction_reason() {
    let models = frozen_models();
    let mut event = initialize_m2_live_event(anchor(), &models).expect("initialize live event");
    let mut degraded = snapshot("degraded", 1_119_900, 100.2, Some(2.0));
    degraded.execution_grade = false;

    update_m2_live_event(&mut event, 1_125_001, &[degraded], &models)
        .expect("reject degraded M2 snapshot");
    for candidate in ["m2_z_only.v2", "m2_z_momentum.v2"] {
        assert_eq!(
            event.candidates[candidate].reason.as_deref(),
            Some("snapshot_not_high_quality")
        );
    }

    let root = temp_root();
    fs::create_dir_all(&root).expect("create fixture root");
    let markouts = root.join("markouts.csv");
    fs::write(
        &markouts,
        concat!(
            "schema_version,event_cluster_id,sample_time,target_markout_time,actual_markout_time,settlement_price_source,lag_ms,timely,strike_price,settlement_price,outcome\n",
            "ten_minute_pricing_markout.v4,live-event,1970-01-01T00:16:40.500Z,1970-01-01T00:26:40.000Z,1970-01-01T00:26:41.000Z,AggTradeLast,1000,true,100.0,101.0,WIN\n"
        ),
    )
    .expect("write markout fixture");

    reconcile_m2_live_settlement(&markouts, &mut event).expect("reconcile settlement");

    for candidate in ["m2_z_only.v2", "m2_z_momentum.v2"] {
        assert_eq!(
            event.candidates[candidate].reason.as_deref(),
            Some("snapshot_not_high_quality"),
            "settlement must retain the first causal rejection"
        );
    }
    assert_eq!(
        event.candidates["m3_distance_shadow.v2"].reason.as_deref(),
        Some("missing_prediction")
    );
    fs::remove_dir_all(root).expect("remove fixture root");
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

#[test]
fn production_sources_preserve_prediction_start_and_fixed_boundary_settlement() {
    let root = temp_root();
    fs::create_dir_all(&root).expect("create fixture root");
    let samples = root.join("samples.csv");
    let microstructure = root.join("microstructure.csv");
    let markouts = root.join("markouts.csv");
    fs::write(
        &samples,
        concat!(
            "schema_version,event_cluster_id,sample_time,window_start_time,target_settlement_time,strike_price,remaining_volatility_bps\n",
            "ten_minute_pricing_sample.v4,live-event,1970-01-01T00:16:40.500Z,1970-01-01T00:16:40.000Z,1970-01-01T00:26:40.000Z,100.0,10.0\n"
        ),
    )
    .expect("write sample fixture");
    fs::write(
        &microstructure,
        concat!(
            "schema_version,observation_id,sample_time,price,price_change_60s_bps,data_confidence,execution_grade\n",
            "microstructure.v3,m2-live,1970-01-01T00:18:39.900Z,100.2,2.0,High,true\n",
            "microstructure.v3,m3-live,1970-01-01T00:19:39.500Z,100.5,5.0,High,true\n"
        ),
    )
    .expect("write microstructure fixture");
    fs::write(
        &markouts,
        concat!(
            "schema_version,event_cluster_id,sample_time,target_markout_time,actual_markout_time,settlement_price_source,lag_ms,timely,strike_price,settlement_price,outcome\n",
            "ten_minute_pricing_markout.v4,live-event,1970-01-01T00:16:40.500Z,1970-01-01T00:26:40.000Z,1970-01-01T00:26:41.289Z,AggTradeLast,1289,true,100.0,101.0,WIN\n"
        ),
    )
    .expect("write markout fixture");

    let loaded_anchor = load_latest_m2_live_anchor(&samples, 1_200_000)
        .expect("load anchor")
        .expect("current event anchor");
    assert_eq!(loaded_anchor, anchor());
    let snapshots =
        load_m2_live_snapshots(&microstructure, 1_000_000, 1_600_000).expect("load live snapshots");
    assert_eq!(snapshots.len(), 2);

    let models = frozen_models();
    let mut event = initialize_m2_live_event(loaded_anchor, &models).expect("initialize event");
    update_m2_live_event(&mut event, 1_180_500, &snapshots, &models)
        .expect("score all live models");
    let m2_probability = event.candidates["m2_z_only.v2"]
        .prediction
        .as_ref()
        .expect("M2 prediction")
        .up_probability;

    reconcile_m2_live_settlement(&markouts, &mut event).expect("reconcile settlement");
    let settlement = event.settlement.as_ref().expect("settlement");
    assert_eq!(settlement.outcome, M2LiveOutcome::Up);
    assert_eq!(settlement.settlement_time_ms, 1_601_289);
    assert_eq!(settlement.lag_ms, 1_289);
    assert_eq!(settlement.settlement_price_source, "AggTradeLast");
    assert!((settlement.price_change_usdt - 1.0).abs() < 1e-12);
    assert!((settlement.price_change_bps - 100.0).abs() < 1e-12);
    assert_eq!(
        event.candidates["m2_z_only.v2"].result,
        Some(M2LiveResult::Hit)
    );
    assert!(
        (event.candidates["m2_z_only.v2"].brier.unwrap() - (m2_probability - 1.0).powi(2)).abs()
            < 1e-12
    );
    assert!(
        event
            .candidates
            .values()
            .all(|candidate| candidate.lifecycle == M2LiveLifecycle::Settled)
    );
    fs::remove_dir_all(root).expect("remove fixture root");
}

#[test]
fn late_or_flat_settlement_never_fabricates_a_binary_result() {
    for (outcome, lag_ms, timely, expected_reason) in [
        ("WIN", 5_001, "false", "late_settlement"),
        ("FLAT", 1_000, "true", "flat_settlement"),
    ] {
        let root = temp_root();
        fs::create_dir_all(&root).expect("create fixture root");
        let markouts = root.join("markouts.csv");
        fs::write(
            &markouts,
            format!(
                "schema_version,event_cluster_id,sample_time,target_markout_time,actual_markout_time,settlement_price_source,lag_ms,timely,strike_price,settlement_price,outcome\n\
                 ten_minute_pricing_markout.v4,live-event,1970-01-01T00:16:40.500Z,1970-01-01T00:26:40.000Z,1970-01-01T00:26:45.001Z,AggTradeLast,{lag_ms},{timely},100.0,100.0,{outcome}\n"
            ),
        )
        .expect("write markout fixture");
        let models = frozen_models();
        let mut event = initialize_m2_live_event(anchor(), &models).expect("initialize event");
        update_m2_live_event(
            &mut event,
            1_180_500,
            &[
                snapshot("m2", 1_119_900, 100.2, Some(2.0)),
                snapshot("m3", 1_179_500, 100.5, Some(5.0)),
            ],
            &models,
        )
        .expect("score models");

        reconcile_m2_live_settlement(&markouts, &mut event).expect("reject settlement safely");
        assert!(event.settlement.is_none());
        for candidate in event.candidates.values() {
            assert_eq!(candidate.lifecycle, M2LiveLifecycle::NotEvaluable);
            assert_eq!(candidate.reason.as_deref(), Some(expected_reason));
            assert!(candidate.result.is_none());
            assert!(candidate.brier.is_none());
        }
        fs::remove_dir_all(root).expect("remove fixture root");
    }
}

#[test]
fn persisted_live_shadow_survives_restart_and_appends_terminal_rows_once() {
    let root = temp_root();
    let output_dir = root.join("oos");
    fs::create_dir_all(&root).expect("create fixture root");
    let samples = root.join("samples.csv");
    let microstructure = root.join("microstructure.csv");
    let markouts = root.join("markouts.csv");
    write_sample_fixture(&samples);
    write_microstructure_fixture(&microstructure, 100.2, 100.5);
    write_markout_fixture(&markouts, None);
    let models = frozen_models();
    let identity = build_m2_future_identity(
        markouts.clone(),
        microstructure.clone(),
        &models,
        &M2FutureConfig::default(),
    )
    .expect("build future identity");
    initialize_m2_future_oos(&output_dir, &identity, &models).expect("initialize future OOS");

    let first =
        update_m2_live_shadow_at(&output_dir, &samples, 1_180_500).expect("first live update");
    let original = first.state.events[0].candidates["m2_z_only.v2"]
        .prediction
        .clone()
        .expect("persisted M2 prediction");
    write_microstructure_fixture(&microstructure, 110.0, 120.0);
    let second =
        update_m2_live_shadow_at(&output_dir, &samples, 1_181_000).expect("restart live update");
    assert_eq!(
        second.state.events[0].candidates["m2_z_only.v2"]
            .prediction
            .as_ref(),
        Some(&original),
        "restart must not rewrite a persisted probability"
    );
    assert_eq!(second.appended_rows, 0);

    write_markout_fixture(&markouts, Some(("WIN", 1_289, "true", 101.0)));
    let settled =
        update_m2_live_shadow_at(&output_dir, &samples, 1_601_289).expect("settlement update");
    assert_eq!(settled.appended_rows, 3);
    assert!(settled.state.events[0].settlement.is_some());
    let events_csv = fs::read_to_string(output_dir.join(M2_LIVE_EVENTS_FILE))
        .expect("read terminal lifecycle CSV");
    assert_eq!(events_csv.lines().count(), 4);

    let repeated = update_m2_live_shadow_at(&output_dir, &samples, 1_601_289)
        .expect("idempotent settlement update");
    assert_eq!(repeated.appended_rows, 0);
    assert_eq!(
        events_csv,
        fs::read_to_string(output_dir.join(M2_LIVE_EVENTS_FILE))
            .expect("read unchanged terminal CSV")
    );
    assert_eq!(
        repeated.state,
        load_m2_live_state(&output_dir).expect("reload live state")
    );
    assert!(!repeated.state.actionable);
    fs::remove_dir_all(root).expect("remove fixture root");
}

#[test]
fn abandoned_live_lock_is_recovered() {
    let root = temp_root();
    let output_dir = root.join("oos");
    fs::create_dir_all(&root).expect("create fixture root");
    let samples = root.join("samples.csv");
    let microstructure = root.join("microstructure.csv");
    let markouts = root.join("markouts.csv");
    write_sample_fixture(&samples);
    write_microstructure_fixture(&microstructure, 100.2, 100.5);
    write_markout_fixture(&markouts, None);
    let models = frozen_models();
    let identity = build_m2_future_identity(
        markouts,
        microstructure,
        &models,
        &M2FutureConfig::default(),
    )
    .expect("build future identity");
    initialize_m2_future_oos(&output_dir, &identity, &models).expect("initialize future OOS");
    let lock_path = output_dir.join("m2_live_shadow_state_v1.lock");
    fs::write(&lock_path, []).expect("write abandoned zero-byte lock");

    let update = update_m2_live_shadow_at(&output_dir, &samples, 1_180_500)
        .expect("recover abandoned lock and update");

    assert_eq!(update.state.events.len(), 1);
    assert!(
        !lock_path.exists(),
        "completed update must release recovered lock"
    );
    fs::remove_dir_all(root).expect("remove fixture root");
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

fn frozen_models() -> Vec<trading_research::ten_minute_m2::FrozenM2ProbabilityModel> {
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

fn temp_root() -> PathBuf {
    std::env::temp_dir().join(format!(
        "m2-live-shadow-{}-{}",
        std::process::id(),
        NEXT_ROOT.fetch_add(1, Ordering::Relaxed)
    ))
}

fn write_sample_fixture(path: &std::path::Path) {
    fs::write(
        path,
        concat!(
            "schema_version,event_cluster_id,sample_time,window_start_time,target_settlement_time,strike_price,remaining_volatility_bps\n",
            "ten_minute_pricing_sample.v4,live-event,1970-01-01T00:16:40.500Z,1970-01-01T00:16:40.000Z,1970-01-01T00:26:40.000Z,100.0,10.0\n"
        ),
    )
    .expect("write sample fixture");
}

fn write_microstructure_fixture(path: &std::path::Path, m2_price: f64, m3_price: f64) {
    fs::write(
        path,
        format!(
            "schema_version,observation_id,sample_time,price,price_change_60s_bps,data_confidence,execution_grade\n\
             microstructure.v3,m2-live,1970-01-01T00:18:39.900Z,{m2_price},2.0,High,true\n\
             microstructure.v3,m3-live,1970-01-01T00:19:39.500Z,{m3_price},5.0,High,true\n"
        ),
    )
    .expect("write microstructure fixture");
}

fn write_markout_fixture(path: &std::path::Path, settlement: Option<(&str, i64, &str, f64)>) {
    let mut contents = String::from(
        "schema_version,event_cluster_id,sample_time,target_markout_time,actual_markout_time,settlement_price_source,lag_ms,timely,strike_price,settlement_price,outcome\n",
    );
    if let Some((outcome, lag_ms, timely, settlement_price)) = settlement {
        contents.push_str(&format!(
            "ten_minute_pricing_markout.v4,live-event,1970-01-01T00:16:40.500Z,1970-01-01T00:26:40.000Z,1970-01-01T00:26:41.289Z,AggTradeLast,{lag_ms},{timely},100.0,{settlement_price},{outcome}\n"
        ));
    }
    fs::write(path, contents).expect("write markout fixture");
}
