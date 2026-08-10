use std::fs;

use trading_system::{
    config::Config,
    crowd_entry::{
        dual_shadow::{
            DualShadowCandidateV1, DualShadowEngine, DualShadowObservationV1,
            ShadowModelEvaluationV1, ShadowModelKindV1,
        },
        dual_shadow_recorder::{
            DualShadowEvaluationRecordV1, DualShadowRecorder, DualShadowSettlementRecordV1,
        },
        joint_path_model::JointPathCalibrationStateV1,
        journal::DualShadowRuntimeStateStore,
        recorder::CrowdEntryOutputLayout,
    },
    liquidity::microstructure::{DepthBehaviorSnapshotV1, DepthBehaviorWindowRow},
};

#[test]
fn dual_shadow_recorders_are_isolated_and_restart_idempotent() {
    let output = temp_dir("records");
    let layout = CrowdEntryOutputLayout::resolve(&output, &Config::default()).unwrap();
    let state = complete_state();
    let opportunity = state.opportunity.as_ref().unwrap();
    let evaluation = DualShadowEvaluationRecordV1 {
        evaluation_id: "evaluation-1".to_owned(),
        opportunity_id: opportunity.opportunity_id.clone(),
        episode_id: opportunity.episode_id.clone(),
        model: ShadowModelKindV1::V6,
        observed_at_ms: 10_000,
        readiness: "ready".to_owned(),
        blockers: Vec::new(),
        artifact_id: Some("candidate-v6".to_owned()),
        artifact_state: Some(JointPathCalibrationStateV1::Rejected),
        raw_p_up: Some(0.61),
        calibrated_p_up: None,
        evaluation_latency_ms: 42,
        session: "asia".to_owned(),
        volatility_bucket: "low".to_owned(),
        data_quality: 0.93,
        depth_behavior: Some(depth_behavior()),
    };
    let settlement = DualShadowSettlementRecordV1 {
        settlement_id: "settlement-1".to_owned(),
        opportunity_id: opportunity.opportunity_id.clone(),
        freeze_kind: "comparison".to_owned(),
        signal_ts_ms: 10_000,
        target_ts_ms: 610_000,
        actual_ts_ms: 610_020,
        lag_ms: 20,
        timely: true,
        trigger_price: 100_000.0,
        settlement_price: 100_100.0,
        actual_up: Some(true),
        v5_p_up: Some(0.54),
        v6_p_up: Some(0.61),
        v5_brier: Some((0.54_f64 - 1.0).powi(2)),
        v6_brier: Some((0.61_f64 - 1.0).powi(2)),
        price_protocol: "first_post_boundary_agg_trade".to_owned(),
    };

    let mut recorder = DualShadowRecorder::open(&layout).unwrap();
    assert!(recorder.append_evaluation(&evaluation).unwrap());
    for freeze in [&state.v5_first_ready, &state.v6_first_ready] {
        assert!(
            recorder
                .append_first_ready(freeze.as_ref().unwrap())
                .unwrap()
        );
    }
    assert!(
        recorder
            .append_comparison(state.comparison.as_ref().unwrap())
            .unwrap()
    );
    assert!(recorder.append_settlement(&settlement).unwrap());
    drop(recorder);

    let mut reopened = DualShadowRecorder::open(&layout).unwrap();
    assert!(!reopened.append_evaluation(&evaluation).unwrap());
    assert!(
        !reopened
            .append_first_ready(state.v5_first_ready.as_ref().unwrap())
            .unwrap()
    );
    assert!(
        !reopened
            .append_comparison(state.comparison.as_ref().unwrap())
            .unwrap()
    );
    assert!(!reopened.append_settlement(&settlement).unwrap());

    assert_eq!(line_count(&layout.dual_shadow_evaluations_csv), 2);
    assert_eq!(line_count(&layout.dual_shadow_first_ready_csv), 3);
    assert_eq!(line_count(&layout.dual_shadow_comparisons_csv), 2);
    assert_eq!(line_count(&layout.dual_shadow_settlements_csv), 2);
    let evaluation_text = fs::read_to_string(&layout.dual_shadow_evaluations_csv).unwrap();
    assert!(evaluation_text.contains("rejected"));
    assert!(evaluation_text.contains("suspected_spoof_liquidity"));
    fs::remove_dir_all(output).unwrap();
}

#[test]
fn dual_shadow_runtime_state_round_trips_atomically() {
    let output = temp_dir("state");
    fs::create_dir_all(&output).unwrap();
    let path = output.join("dual_shadow_runtime_state_v1.json");
    let store = DualShadowRuntimeStateStore::new(&path).unwrap();
    let state = complete_state();

    store.save(&state).unwrap();

    assert_eq!(store.load().unwrap(), Some(state));
    assert!(
        !output
            .join("dual_shadow_runtime_state_v1.json.tmp")
            .exists()
    );
    fs::remove_dir_all(output).unwrap();
}

fn complete_state() -> trading_system::crowd_entry::dual_shadow::DualShadowStateV1 {
    let mut engine = DualShadowEngine::new();
    engine
        .observe(DualShadowObservationV1 {
            candidate: DualShadowCandidateV1 {
                episode_id: "episode-1".to_owned(),
                symbol: "BTCUSDT".to_owned(),
                observed_at_ms: 10_000,
                expires_at_ms: 70_000,
                trigger_price: 100_000.0,
            },
            v5: ShadowModelEvaluationV1::ready(ShadowModelKindV1::V5, 10_000, 0.54),
            v6: ShadowModelEvaluationV1::ready(ShadowModelKindV1::V6, 10_000, 0.61),
        })
        .unwrap();
    engine.state().clone()
}

fn depth_behavior() -> DepthBehaviorSnapshotV1 {
    DepthBehaviorSnapshotV1::from_window(&DepthBehaviorWindowRow {
        window_start_ms: 5_000,
        window_secs: 5,
        row_count: 4,
        bid_pulling_count: 1,
        ask_pulling_count: 0,
        bid_refill_count: 0,
        ask_refill_count: 1,
        execute_count: 1,
        cancel_qty_est: 4.0,
        add_qty: 1.5,
        execute_qty_est: 2.0,
        max_churn_score: 0.4,
        max_vacuum_score: 0.4,
        bid_add_then_cancel_qty: 4.0,
        ask_add_then_cancel_qty: 0.0,
        bid_cancel_then_refill_qty: 0.0,
        ask_cancel_then_refill_qty: 0.0,
        bid_add_then_cancel_share: 0.4,
        ask_add_then_cancel_share: 0.0,
        bid_cancel_then_refill_share: 0.0,
        ask_cancel_then_refill_share: 0.0,
    })
}

fn line_count(path: &std::path::Path) -> usize {
    fs::read_to_string(path).unwrap().lines().count()
}

fn temp_dir(label: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "crowd-entry-dual-shadow-{label}-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ))
}
