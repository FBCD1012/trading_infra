use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

use anyhow::bail;
use trading_system::{
    config::SettlementLane,
    settlement::{
        AdapterRegistry, DeliveryReceipt, SettlementAdapter, SettlementDispatcher, SettlementId,
        SettlementKernel, SettlementTaskDraft, SettlementTrade, SqliteSettlementStore,
        StoredSettlementResult, StoredSettlementTask,
    },
};

fn database_path(label: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "trading-system-settlement-dispatcher-{label}-{}-{}.sqlite3",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ))
}

fn task(external_key: &str, adapter_version: &str) -> SettlementTaskDraft {
    SettlementTaskDraft {
        settlement_id: SettlementId::new(SettlementLane::AlphaPaper, external_key).unwrap(),
        trace_id: format!("trace-{external_key}"),
        lane: SettlementLane::AlphaPaper,
        adapter_version: adapter_version.into(),
        payload_version: "alpha-paper-payload.v1".into(),
        payload_json: serde_json::json!({"signal_id": external_key}),
        target_ts_ms: 600_000,
        max_lag_ms: 5_000,
        price_protocol: "first-post-boundary-agg-trade.v1".into(),
        track_extrema: false,
    }
}

fn resolved_database(label: &str, adapter_version: &str) -> (PathBuf, SettlementId) {
    let path = database_path(label);
    let store = SqliteSettlementStore::open(&path, 5_000).unwrap();
    let mut kernel = SettlementKernel::new(store);
    let draft = task(label, adapter_version);
    let settlement_id = draft.settlement_id.clone();
    kernel.register(&draft, 100).unwrap();
    kernel
        .observe_trades([SettlementTrade {
            aggregate_trade_id: 7,
            event_ts_ms: 600_001,
            price: 101.0,
            source: "AggTradeLast".into(),
            aggressive_buy: None,
        }])
        .unwrap();
    drop(kernel);
    (path, settlement_id)
}

#[derive(Clone, Copy)]
enum DeliveryBehavior {
    Succeed,
    Fail,
    WriteThenFailOnce,
}

struct FakeAdapter {
    behavior: DeliveryBehavior,
    resolve_calls: Arc<Mutex<usize>>,
    delivered_ids: Arc<Mutex<Vec<String>>>,
}

impl SettlementAdapter for FakeAdapter {
    fn lane(&self) -> SettlementLane {
        SettlementLane::AlphaPaper
    }

    fn adapter_version(&self) -> &'static str {
        "alpha-paper.v1"
    }

    fn result_version(&self) -> &'static str {
        "alpha-paper-result.v1"
    }

    fn resolve(
        &self,
        task: &StoredSettlementTask,
        evidence: &trading_system::settlement::SettlementEvidence,
    ) -> anyhow::Result<serde_json::Value> {
        *self.resolve_calls.lock().unwrap() += 1;
        Ok(serde_json::json!({
            "settlement_id": task.settlement_id,
            "price": evidence.price,
        }))
    }

    fn deliver(&mut self, result: &StoredSettlementResult) -> anyhow::Result<DeliveryReceipt> {
        let mut delivered = self.delivered_ids.lock().unwrap();
        let already_present = delivered
            .iter()
            .any(|value| value == result.settlement_id.as_str());
        if !already_present {
            delivered.push(result.settlement_id.to_string());
        }
        match self.behavior {
            DeliveryBehavior::Succeed => Ok(DeliveryReceipt {
                already_present,
                notification: Some(result.settlement_id.to_string()),
            }),
            DeliveryBehavior::Fail => bail!("sink unavailable"),
            DeliveryBehavior::WriteThenFailOnce if !already_present => bail!("ack interrupted"),
            DeliveryBehavior::WriteThenFailOnce => Ok(DeliveryReceipt {
                already_present: true,
                notification: None,
            }),
        }
    }
}

fn registry(
    behavior: DeliveryBehavior,
) -> (AdapterRegistry, Arc<Mutex<usize>>, Arc<Mutex<Vec<String>>>) {
    let resolve_calls = Arc::new(Mutex::new(0));
    let delivered_ids = Arc::new(Mutex::new(Vec::new()));
    let mut registry = AdapterRegistry::new();
    registry
        .register(Box::new(FakeAdapter {
            behavior,
            resolve_calls: resolve_calls.clone(),
            delivered_ids: delivered_ids.clone(),
        }))
        .unwrap();
    (registry, resolve_calls, delivered_ids)
}

#[test]
fn resolver_output_is_persisted_before_delivery() {
    let (path, settlement_id) = resolved_database("persist-first", "alpha-paper.v1");
    let (registry, _, _) = registry(DeliveryBehavior::Fail);
    let store = SqliteSettlementStore::open(&path, 5_000).unwrap();
    let mut dispatcher = SettlementDispatcher::new(store, registry, 100, 30_000);

    dispatcher.dispatch_due(700_000).unwrap();

    let stored = dispatcher
        .store()
        .result(&settlement_id)
        .unwrap()
        .expect("resolver output must survive failed delivery");
    assert_eq!(stored.result_json["price"], serde_json::json!(101.0));
    assert!(stored.acknowledged_at_ms.is_none());

    drop(dispatcher);
    let _ = std::fs::remove_file(path);
}

#[test]
fn failed_delivery_remains_unacknowledged_and_is_retried_after_backoff() {
    let (path, settlement_id) = resolved_database("retry", "alpha-paper.v1");
    let (registry, _, delivered_ids) = registry(DeliveryBehavior::Fail);
    let store = SqliteSettlementStore::open(&path, 5_000).unwrap();
    let mut dispatcher = SettlementDispatcher::new(store, registry, 100, 30_000);

    dispatcher.dispatch_due(700_000).unwrap();
    dispatcher.dispatch_due(700_099).unwrap();
    assert_eq!(delivered_ids.lock().unwrap().len(), 1);

    dispatcher.dispatch_due(700_100).unwrap();
    assert_eq!(
        dispatcher
            .store()
            .delivery_attempt_count(&settlement_id)
            .unwrap(),
        2
    );
    assert!(
        dispatcher
            .store()
            .result(&settlement_id)
            .unwrap()
            .unwrap()
            .acknowledged_at_ms
            .is_none()
    );

    drop(dispatcher);
    let _ = std::fs::remove_file(path);
}

#[test]
fn crash_after_sink_write_redelivers_without_duplicate_output() {
    let (path, settlement_id) = resolved_database("redeliver", "alpha-paper.v1");
    let (registry, resolve_calls, delivered_ids) = registry(DeliveryBehavior::WriteThenFailOnce);
    let store = SqliteSettlementStore::open(&path, 5_000).unwrap();
    let mut dispatcher = SettlementDispatcher::new(store, registry, 100, 30_000);

    dispatcher.dispatch_due(700_000).unwrap();
    dispatcher.dispatch_due(700_100).unwrap();

    assert_eq!(*resolve_calls.lock().unwrap(), 1);
    assert_eq!(
        delivered_ids.lock().unwrap().as_slice(),
        [settlement_id.as_str()]
    );
    assert!(
        dispatcher
            .store()
            .result(&settlement_id)
            .unwrap()
            .unwrap()
            .acknowledged_at_ms
            .is_some()
    );

    drop(dispatcher);
    let _ = std::fs::remove_file(path);
}

#[test]
fn missing_adapter_version_quarantines_task() {
    let (path, settlement_id) = resolved_database("missing-adapter", "alpha-paper.v0");
    let (registry, _, _) = registry(DeliveryBehavior::Succeed);
    let store = SqliteSettlementStore::open(&path, 5_000).unwrap();
    let mut dispatcher = SettlementDispatcher::new(store, registry, 100, 30_000);

    dispatcher.dispatch_due(700_000).unwrap();

    let task = dispatcher.store().task(&settlement_id).unwrap().unwrap();
    assert_eq!(
        task.state,
        trading_system::settlement::SettlementState::Quarantined
    );
    assert!(task.last_error.unwrap().contains("adapter"));
    assert_eq!(
        dispatcher
            .store()
            .trace(settlement_id.as_str())
            .unwrap()
            .last()
            .unwrap()
            .event_type,
        "quarantined"
    );

    drop(dispatcher);
    let _ = std::fs::remove_file(path);
}

#[test]
fn restart_redelivers_stored_result_without_re_resolving_payload() {
    let (path, settlement_id) = resolved_database("restart", "alpha-paper.v1");
    let (first_registry, first_resolve_calls, _) = registry(DeliveryBehavior::Fail);
    let store = SqliteSettlementStore::open(&path, 5_000).unwrap();
    let mut first = SettlementDispatcher::new(store, first_registry, 100, 30_000);
    first.dispatch_due(700_000).unwrap();
    assert_eq!(*first_resolve_calls.lock().unwrap(), 1);
    drop(first);

    let (second_registry, second_resolve_calls, _) = registry(DeliveryBehavior::Succeed);
    let store = SqliteSettlementStore::open(&path, 5_000).unwrap();
    let mut restarted = SettlementDispatcher::new(store, second_registry, 100, 30_000);
    restarted.dispatch_due(700_100).unwrap();

    assert_eq!(*second_resolve_calls.lock().unwrap(), 0);
    assert!(
        restarted
            .store()
            .result(&settlement_id)
            .unwrap()
            .unwrap()
            .acknowledged_at_ms
            .is_some()
    );

    drop(restarted);
    let _ = std::fs::remove_file(path);
}

#[test]
fn dispatch_report_returns_each_newly_acknowledged_result_once() {
    let (path, settlement_id) = resolved_database("ack-report", "alpha-paper.v1");
    let (registry, _, _) = registry(DeliveryBehavior::Succeed);
    let store = SqliteSettlementStore::open(&path, 5_000).unwrap();
    let mut dispatcher = SettlementDispatcher::new(store, registry, 100, 30_000);

    let first = dispatcher.dispatch_due_report(700_000).unwrap();
    let second = dispatcher.dispatch_due_report(700_001).unwrap();

    assert_eq!(first.acknowledged_results.len(), 1);
    assert_eq!(first.acknowledged_results[0].settlement_id, settlement_id);
    assert!(second.acknowledged_results.is_empty());

    drop(dispatcher);
    let _ = std::fs::remove_file(path);
}
