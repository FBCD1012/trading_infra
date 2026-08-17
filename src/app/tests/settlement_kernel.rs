use super::helpers::*;

use crate::{
    config::{SettlementLane, SettlementLaneMode},
    liquidity::service::contracts::AggTradeSnapshot,
    settlement::{
        SettlementCompatibilityContract, SettlementId, SettlementTaskDraft, reconcile_shadow,
    },
};

fn agg_trade(id: u64, ts_ms: i64, price: f64) -> AggTradeSnapshot {
    let ts = Utc.timestamp_millis_opt(ts_ms).single().unwrap();
    AggTradeSnapshot {
        aggregate_trade_id: Some(id),
        ts,
        price,
        quantity: 1.0,
        aggressive_buy: true,
        exchange_event_time: Some(ts),
        transaction_time: Some(ts),
        local_received_at: ts,
    }
}

#[test]
fn one_liquidity_snapshot_is_submitted_to_kernel_once() {
    let mut app = test_app_with_live_window(live_window_at(100.0));
    app.config.settlement.lanes.ten_minute_pricing = SettlementLaneMode::Kernel;
    let settlement_id =
        SettlementId::new(SettlementLane::TenMinutePricing, "single-batch").unwrap();
    app.settlement_kernel
        .register(
            &SettlementTaskDraft {
                settlement_id: settlement_id.clone(),
                trace_id: "trace-single-batch".into(),
                lane: SettlementLane::TenMinutePricing,
                adapter_version: "test.v1".into(),
                payload_version: "test-payload.v1".into(),
                payload_json: serde_json::json!({}),
                target_ts_ms: 600_000,
                max_lag_ms: 5_000,
                price_protocol: "first-post-boundary-agg-trade.v1".into(),
                track_extrema: false,
            },
            0,
        )
        .unwrap();
    let mut snapshot = high_confidence_liquidity_snapshot_with_entry_at(101.0);
    snapshot.snapshot.recent_agg_trades =
        vec![agg_trade(3, 600_002, 103.0), agg_trade(2, 600_001, 102.0)];

    app.observe_liquidity_snapshot(&snapshot);

    assert_eq!(app.settlement_kernel.observed_trade_batches(), 1);
    assert_eq!(
        app.settlement_kernel
            .evidence(&settlement_id)
            .unwrap()
            .unwrap()
            .aggregate_trade_id,
        2
    );
}

#[test]
fn kernel_runtime_observes_market_data_without_inventing_settlement_work() {
    let mut app = test_app_with_live_window(live_window_at(100.0));
    app.config.settlement.lanes = Default::default();
    assert!(
        SettlementLane::ALL
            .into_iter()
            .all(|lane| app.config.settlement.mode(lane) == SettlementLaneMode::Kernel)
    );
    let official_path = std::path::PathBuf::from(&app.config.ten_minute_pricing.markouts_path);
    let mut snapshot = high_confidence_liquidity_snapshot_with_entry_at(101.0);
    snapshot.snapshot.recent_agg_trades = vec![agg_trade(1, 600_001, 101.0)];

    app.observe_liquidity_snapshot(&snapshot);

    assert_eq!(app.settlement_kernel.observed_trade_batches(), 1);
    assert!(
        app.settlement_kernel
            .store()
            .nonterminal_tasks()
            .unwrap()
            .is_empty()
    );
    assert!(!official_path.exists());
}

fn contract(
    settlement_id: &SettlementId,
    price: f64,
    outcome: &str,
) -> SettlementCompatibilityContract {
    SettlementCompatibilityContract {
        settlement_id: settlement_id.clone(),
        price,
        outcome: outcome.into(),
        lag_ms: 1,
        mfe_bps: Some(12.5),
        mae_bps: Some(-3.0),
    }
}

#[test]
fn shadow_mode_records_match_without_writing_official_csv() {
    let mut app = test_app_with_live_window(live_window_at(100.0));
    app.config.settlement.lanes.ten_minute_pricing = SettlementLaneMode::Shadow;
    let settlement_id =
        SettlementId::new(SettlementLane::TenMinutePricing, "shadow-match").unwrap();
    let legacy = contract(&settlement_id, 101.0, "win");
    let official_path = std::path::PathBuf::from(&app.config.ten_minute_pricing.markouts_path);

    let comparison = reconcile_shadow(
        app.settlement_kernel.store_mut(),
        SettlementLane::TenMinutePricing,
        700_000,
        &legacy,
        &legacy,
    )
    .unwrap();

    assert!(comparison.matched);
    assert_eq!(comparison.diff_json, serde_json::json!({}));
    assert!(!official_path.exists());
}

#[test]
fn shadow_mismatch_records_field_level_diff() {
    let mut app = test_app_with_live_window(live_window_at(100.0));
    let settlement_id = SettlementId::new(SettlementLane::TenMinutePricing, "shadow-diff").unwrap();
    let legacy = contract(&settlement_id, 101.0, "win");
    let mut kernel = contract(&settlement_id, 99.0, "loss");
    kernel.lag_ms = 4;
    kernel.mfe_bps = Some(8.0);
    kernel.mae_bps = Some(-7.0);

    let comparison = reconcile_shadow(
        app.settlement_kernel.store_mut(),
        SettlementLane::TenMinutePricing,
        700_000,
        &legacy,
        &kernel,
    )
    .unwrap();

    assert!(!comparison.matched);
    for field in ["price", "outcome", "lag_ms", "mfe_bps", "mae_bps"] {
        assert!(
            comparison.diff_json.get(field).is_some(),
            "missing field-level diff for {field}"
        );
    }
    let stored = app
        .settlement_kernel
        .store()
        .shadow_comparisons(settlement_id.as_str())
        .unwrap();
    assert_eq!(stored, vec![comparison]);
}

#[test]
fn startup_summary_exposes_settlement_modes_wal_health_and_trace_hint() {
    let mut app = test_app_with_live_window(live_window_at(100.0));
    app.config.settlement.lanes = Default::default();

    let summary = super::super::format_settlement_startup_summary(&app).unwrap();

    assert!(summary.contains("settlement_control_v1.sqlite3"));
    assert!(summary.contains("journal_mode=wal"));
    assert!(summary.contains("foreign_keys=true"));
    assert!(summary.contains("quick_check=deferred"));
    for lane in SettlementLane::ALL {
        assert!(summary.contains(&format!("{}=kernel", lane.as_str())));
    }
    assert!(summary.contains("pending=0"));
    assert!(summary.contains("retry=0"));
    assert!(summary.contains("quarantined=0"));
    assert!(summary.contains("unacked=0"));
    assert!(summary.contains("settlement-trace --id"));

    let quiet = super::super::format_quiet_settlement_startup_summary(&app).unwrap();
    assert!(quiet.starts_with("[SETTLEMENT] WAL/DEFERRED"));
    assert!(quiet.contains("pending 0"));
    assert!(quiet.contains("overdue 0"));
    assert!(quiet.contains("retry 0"));
    assert!(quiet.contains("lanes KERNEL"));
    assert!(!quiet.contains("settlement_control_v1.sqlite3"));
    assert!(!quiet.contains("settlement-trace --id"));
}
