use std::path::PathBuf;

use trading_system::{
    config::SettlementLane,
    settlement::{
        AdapterRegistry, DeliveryReceipt, SettlementAdapter, SettlementAdapterContract,
        SettlementDispatcher, SettlementId, SettlementKernel, SettlementTaskDraft, SettlementTrade,
        SqliteSettlementStore, StoredSettlementResult, StoredSettlementTask, format_trace,
        load_health, load_trace,
    },
};

fn database_path(label: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "trading-system-settlement-trace-{label}-{}-{}.sqlite3",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ))
}

struct TraceAdapter;

impl SettlementAdapter for TraceAdapter {
    fn contract(&self) -> SettlementAdapterContract {
        SettlementAdapterContract::new(
            SettlementLane::AlphaPaper,
            "alpha-paper.v1",
            "alpha-paper-result.v1",
        )
    }

    fn resolve(
        &self,
        _task: &StoredSettlementTask,
        evidence: &trading_system::settlement::SettlementEvidence,
    ) -> anyhow::Result<serde_json::Value> {
        Ok(serde_json::json!({"price": evidence.price}))
    }

    fn deliver(&mut self, _result: &StoredSettlementResult) -> anyhow::Result<DeliveryReceipt> {
        Ok(DeliveryReceipt {
            already_present: false,
            notification: None,
        })
    }
}

fn completed_trace(label: &str) -> (PathBuf, SettlementId, String) {
    let path = database_path(label);
    let store = SqliteSettlementStore::open(&path, 5_000).unwrap();
    let mut kernel = SettlementKernel::new(store);
    let settlement_id = SettlementId::new(SettlementLane::AlphaPaper, label).unwrap();
    let trace_id = format!("trace-{label}");
    kernel
        .register(
            &SettlementTaskDraft {
                settlement_id: settlement_id.clone(),
                trace_id: trace_id.clone(),
                lane: SettlementLane::AlphaPaper,
                adapter_version: "alpha-paper.v1".into(),
                payload_version: "alpha-paper-payload.v1".into(),
                payload_json: serde_json::json!({"signal_id": label}),
                target_ts_ms: 600_000,
                max_lag_ms: 5_000,
                price_protocol: "first-post-boundary-agg-trade.v1".into(),
                track_extrema: true,
            },
            100,
        )
        .unwrap();
    kernel
        .observe_trades([SettlementTrade {
            aggregate_trade_id: 9,
            event_ts_ms: 600_001,
            price: 101.0,
            source: "AggTradeLast".into(),
            aggressive_buy: None,
        }])
        .unwrap();
    drop(kernel);

    let store = SqliteSettlementStore::open(&path, 5_000).unwrap();
    let mut registry = AdapterRegistry::new();
    registry.register(Box::new(TraceAdapter)).unwrap();
    let mut dispatcher = SettlementDispatcher::new(store, registry, 100, 30_000);
    dispatcher.dispatch_due(700_000).unwrap();
    drop(dispatcher);
    (path, settlement_id, trace_id)
}

#[test]
fn trace_query_accepts_settlement_or_trace_id() {
    let (path, settlement_id, trace_id) = completed_trace("both-ids");
    let store = SqliteSettlementStore::open(&path, 5_000).unwrap();

    let by_settlement = load_trace(&store, settlement_id.as_str()).unwrap();
    let by_trace = load_trace(&store, &trace_id).unwrap();

    assert_eq!(by_settlement, by_trace);
    assert_eq!(
        by_settlement.events.first().unwrap().event_type,
        "registered"
    );
    assert_eq!(
        by_settlement.events.last().unwrap().event_type,
        "acknowledged"
    );

    drop(store);
    let _ = std::fs::remove_file(path);
}

#[test]
fn trace_format_includes_price_lag_protocol_and_ack() {
    let (path, settlement_id, _) = completed_trace("format");
    let store = SqliteSettlementStore::open(&path, 5_000).unwrap();
    let trace = load_trace(&store, settlement_id.as_str()).unwrap();

    let text = format_trace(&trace);

    assert!(text.contains("first-post-boundary-agg-trade.v1"));
    assert!(text.contains("price=101"));
    assert!(text.contains("lag_ms=1"));
    assert!(text.contains("acknowledged"));

    drop(store);
    let _ = std::fs::remove_file(path);
}

#[test]
fn health_snapshot_counts_pending_and_overdue_tasks() {
    let path = database_path("health");
    let mut store = SqliteSettlementStore::open(&path, 5_000).unwrap();
    store
        .register(
            &SettlementTaskDraft {
                settlement_id: SettlementId::new(SettlementLane::AlphaPaper, "pending").unwrap(),
                trace_id: "trace-health-pending".into(),
                lane: SettlementLane::AlphaPaper,
                adapter_version: "alpha-paper.v1".into(),
                payload_version: "alpha-paper-payload.v1".into(),
                payload_json: serde_json::json!({}),
                target_ts_ms: 10,
                max_lag_ms: 5_000,
                price_protocol: "first-post-boundary-agg-trade.v1".into(),
                track_extrema: false,
            },
            0,
        )
        .unwrap();

    let health = load_health(&store, 11).unwrap();

    assert_eq!(health.pending, 1);
    assert_eq!(health.overdue, 1);
    assert_eq!(health.retryable_error, 0);
    assert_eq!(health.quarantined, 0);
    assert_eq!(health.unacknowledged, Some(0));
    assert_eq!(health.statistics_status, "indexed");
    assert!(health.degraded);

    drop(store);
    let _ = std::fs::remove_file(path);
}
