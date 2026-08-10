use std::fs;

use trading_system::{
    config::{Config, SettlementLane},
    crowd_entry::{
        dual_shadow::{
            DualShadowCandidateV1, DualShadowEngine, DualShadowObservationV1,
            ShadowComparisonFreezeV1, ShadowModelEvaluationV1, ShadowModelKindV1,
            ShadowProbabilityFreezeV1,
        },
        dual_shadow_recorder::{DualShadowRecorder, DualShadowSettlementRecordV1},
        recorder::CrowdEntryOutputLayout,
        settlement::{
            CrowdEntryDualShadowSettlementPayloadV1, CrowdEntryDualShadowSettlementResultV1,
            CrowdEntryMonteCarloSettlementRuntime, DUAL_SHADOW_ADAPTER_VERSION,
            DUAL_SHADOW_PAYLOAD_VERSION, DUAL_SHADOW_RESULT_VERSION,
            dual_shadow_comparison_task_draft, dual_shadow_first_ready_task_draft,
        },
    },
    event_contract::SETTLEMENT_PRICE_PROTOCOL,
    settlement::{SettlementId, SettlementTrade},
};

#[test]
fn model_first_ready_and_same_frame_comparison_keep_exact_independent_targets() {
    let (v5, v6, comparison) = freezes_with_different_first_ready_times();

    let v5_task = dual_shadow_first_ready_task_draft(&v5, 5_000).unwrap();
    let v6_task = dual_shadow_first_ready_task_draft(&v6, 5_000).unwrap();
    let comparison_task = dual_shadow_comparison_task_draft(&comparison, 5_000).unwrap();

    assert_ne!(v5_task.settlement_id, v6_task.settlement_id);
    assert_eq!(v5_task.target_ts_ms, v5.signal_ts_ms + 600_000);
    assert_eq!(v6_task.target_ts_ms, v6.signal_ts_ms + 600_000);
    assert_eq!(
        comparison_task.target_ts_ms,
        comparison.signal_ts_ms + 600_000
    );
    assert_eq!(v5_task.adapter_version, DUAL_SHADOW_ADAPTER_VERSION);
    assert_eq!(comparison_task.payload_version, DUAL_SHADOW_PAYLOAD_VERSION);

    let payload: CrowdEntryDualShadowSettlementPayloadV1 =
        serde_json::from_value(comparison_task.payload_json).unwrap();
    let restored = payload.comparison().expect("paired payload");
    assert_eq!(restored.v5.signal_ts_ms, restored.v6.signal_ts_ms);
    assert_eq!(restored.v5.p_up, 0.55);
    assert_eq!(restored.v6.p_up, 0.65);
    assert_eq!(
        comparison_task.settlement_id,
        SettlementId::new(
            SettlementLane::CrowdEntryForecast,
            &comparison.settlement_id
        )
        .unwrap()
    );
}

#[test]
fn kernel_uses_first_post_boundary_trade_and_restart_delivery_is_idempotent() {
    let output = temp_dir("kernel");
    fs::create_dir_all(&output).unwrap();
    let config = Config::default();
    let layout = CrowdEntryOutputLayout::resolve(&output, &config).unwrap();
    let database = output.join("dual-shadow-settlement.sqlite3");
    let legacy = output.join("legacy.csv");
    let legacy_path = output.join("legacy-path.csv");
    let (v5, v6, comparison) = freezes_with_different_first_ready_times();

    let mut runtime = CrowdEntryMonteCarloSettlementRuntime::open_with_dual_shadow(
        &database,
        &legacy,
        &legacy_path,
        &layout,
        &config,
    )
    .unwrap();
    assert!(
        runtime
            .register_dual_shadow_first_ready(&v5, v5.signal_ts_ms, 5_000)
            .unwrap()
            .inserted
    );
    assert!(
        runtime
            .register_dual_shadow_first_ready(&v6, v6.signal_ts_ms, 5_000)
            .unwrap()
            .inserted
    );
    assert!(
        runtime
            .register_dual_shadow_comparison(&comparison, comparison.signal_ts_ms, 5_000,)
            .unwrap()
            .inserted
    );
    assert!(
        !runtime
            .register_dual_shadow_comparison(&comparison, comparison.signal_ts_ms + 1, 5_000,)
            .unwrap()
            .inserted
    );

    runtime
        .observe_trades([
            SettlementTrade {
                aggregate_trade_id: 8,
                event_ts_ms: v6.target_ts_ms + 2,
                price: 100.8,
                source: "binance_agg_trade".to_owned(),
                aggressive_buy: Some(true),
            },
            SettlementTrade {
                aggregate_trade_id: 7,
                event_ts_ms: v6.target_ts_ms + 1,
                price: 100.5,
                source: "binance_agg_trade".to_owned(),
                aggressive_buy: Some(true),
            },
            SettlementTrade {
                aggregate_trade_id: 9,
                event_ts_ms: v5.target_ts_ms + 1,
                price: 99.5,
                source: "binance_agg_trade".to_owned(),
                aggressive_buy: Some(false),
            },
        ])
        .unwrap();
    drop(runtime);

    // Simulate a crash after the sink write but before the dispatcher acknowledgement.
    let mut recorder = DualShadowRecorder::open(&layout).unwrap();
    assert!(
        recorder
            .append_settlement(&DualShadowSettlementRecordV1 {
                settlement_id: v6.settlement_id.clone(),
                opportunity_id: v6.opportunity_id.clone(),
                freeze_kind: "v6_first_ready".to_owned(),
                signal_ts_ms: v6.signal_ts_ms,
                target_ts_ms: v6.target_ts_ms,
                actual_ts_ms: v6.target_ts_ms + 1,
                lag_ms: 1,
                timely: true,
                trigger_price: v6.trigger_price,
                settlement_price: 100.5,
                actual_up: Some(true),
                v5_p_up: None,
                v6_p_up: Some(v6.p_up),
                v5_brier: None,
                v6_brier: Some((v6.p_up - 1.0).powi(2)),
                price_protocol: SETTLEMENT_PRICE_PROTOCOL.to_owned(),
            })
            .unwrap()
    );
    drop(recorder);

    let mut restarted = CrowdEntryMonteCarloSettlementRuntime::open_with_dual_shadow(
        &database,
        &legacy,
        &legacy_path,
        &layout,
        &config,
    )
    .unwrap();
    let report = restarted.dispatch_due(v5.target_ts_ms + 1).unwrap();
    assert_eq!(report.acknowledged_results.len(), 3);
    assert!(
        report
            .acknowledged_results
            .iter()
            .all(|result| result.result_version == DUAL_SHADOW_RESULT_VERSION)
    );
    let v6_result = report
        .acknowledged_results
        .iter()
        .map(|stored| {
            serde_json::from_value::<CrowdEntryDualShadowSettlementResultV1>(
                stored.result_json.clone(),
            )
            .unwrap()
        })
        .find(|result| result.record.settlement_id == v6.settlement_id)
        .unwrap();
    assert_eq!(v6_result.record.actual_ts_ms, v6.target_ts_ms + 1);
    assert_eq!(v6_result.record.settlement_price, 100.5);
    assert_eq!(v6_result.record.actual_up, Some(true));
    assert!((v6_result.record.v6_brier.unwrap() - 0.1225).abs() < 1e-12);

    drop(restarted);
    let mut replayed = CrowdEntryMonteCarloSettlementRuntime::open_with_dual_shadow(
        &database,
        &legacy,
        &legacy_path,
        &layout,
        &config,
    )
    .unwrap();
    assert!(
        replayed
            .dispatch_due(v5.target_ts_ms + 10_000)
            .unwrap()
            .acknowledged_results
            .is_empty()
    );
    assert_eq!(
        fs::read_to_string(&layout.dual_shadow_settlements_csv)
            .unwrap()
            .lines()
            .count(),
        4
    );
    fs::remove_dir_all(output).unwrap();
}

#[test]
fn late_and_flat_settlements_are_preserved_but_unscored() {
    let output = temp_dir("unscored");
    fs::create_dir_all(&output).unwrap();
    let config = Config::default();
    let layout = CrowdEntryOutputLayout::resolve(&output, &config).unwrap();
    let database = output.join("dual-shadow-settlement.sqlite3");
    let legacy = output.join("legacy.csv");
    let legacy_path = output.join("legacy-path.csv");
    let (v5, v6, _) = freezes_with_different_first_ready_times();
    let mut runtime = CrowdEntryMonteCarloSettlementRuntime::open_with_dual_shadow(
        &database,
        &legacy,
        &legacy_path,
        &layout,
        &config,
    )
    .unwrap();
    runtime
        .register_dual_shadow_first_ready(&v6, v6.signal_ts_ms, 5_000)
        .unwrap();
    runtime
        .register_dual_shadow_first_ready(&v5, v5.signal_ts_ms, 0)
        .unwrap();
    runtime
        .observe_trades([
            SettlementTrade {
                aggregate_trade_id: 1,
                event_ts_ms: v6.target_ts_ms,
                price: v6.trigger_price,
                source: "binance_agg_trade".to_owned(),
                aggressive_buy: None,
            },
            SettlementTrade {
                aggregate_trade_id: 2,
                event_ts_ms: v5.target_ts_ms + 1,
                price: v5.trigger_price + 1.0,
                source: "binance_agg_trade".to_owned(),
                aggressive_buy: Some(true),
            },
        ])
        .unwrap();
    let report = runtime.dispatch_due(v5.target_ts_ms + 1).unwrap();
    let rows = report
        .acknowledged_results
        .iter()
        .map(|stored| {
            serde_json::from_value::<CrowdEntryDualShadowSettlementResultV1>(
                stored.result_json.clone(),
            )
            .unwrap()
            .record
        })
        .collect::<Vec<_>>();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|row| row.actual_up.is_none()));
    assert!(
        rows.iter()
            .all(|row| row.v5_brier.is_none() && row.v6_brier.is_none())
    );
    assert!(rows.iter().any(|row| row.timely));
    assert!(rows.iter().any(|row| !row.timely));
    assert_eq!(
        fs::read_to_string(&layout.dual_shadow_settlements_csv)
            .unwrap()
            .lines()
            .count(),
        3
    );
    fs::remove_dir_all(output).unwrap();
}

fn freezes_with_different_first_ready_times() -> (
    ShadowProbabilityFreezeV1,
    ShadowProbabilityFreezeV1,
    ShadowComparisonFreezeV1,
) {
    let mut engine = DualShadowEngine::new();
    engine
        .observe(DualShadowObservationV1 {
            candidate: candidate(10_000),
            v5: ShadowModelEvaluationV1::not_ready(
                ShadowModelKindV1::V5,
                10_000,
                vec!["legacy_warmup".to_owned()],
            ),
            v6: ShadowModelEvaluationV1::ready(ShadowModelKindV1::V6, 10_000, 0.65),
        })
        .unwrap();
    engine
        .observe(DualShadowObservationV1 {
            candidate: candidate(20_000),
            v5: ShadowModelEvaluationV1::ready(ShadowModelKindV1::V5, 20_000, 0.55),
            v6: ShadowModelEvaluationV1::ready(ShadowModelKindV1::V6, 20_000, 0.65),
        })
        .unwrap();
    let state = engine.state();
    (
        state.v5_first_ready.clone().unwrap(),
        state.v6_first_ready.clone().unwrap(),
        state.comparison.clone().unwrap(),
    )
}

fn candidate(observed_at_ms: i64) -> DualShadowCandidateV1 {
    DualShadowCandidateV1 {
        episode_id: "episode-1".to_owned(),
        symbol: "BTCUSDT".to_owned(),
        observed_at_ms,
        expires_at_ms: 70_000,
        trigger_price: 100.0,
    }
}

fn temp_dir(label: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "crowd-entry-dual-shadow-settlement-{label}-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ))
}
