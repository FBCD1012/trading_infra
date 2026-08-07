use std::{
    collections::HashSet,
    path::PathBuf,
    sync::{Arc, Mutex},
};

use anyhow::bail;
use serde::{Deserialize, Serialize};
use trading_system::{
    config::SettlementLane,
    event_contract::SETTLEMENT_PRICE_PROTOCOL,
    settlement::{
        AdapterRegistry, DeliveryReceipt, SettlementAdapter, SettlementCompatibilityContract,
        SettlementDispatcher, SettlementId, SettlementKernel, SettlementTaskDraft, SettlementTrade,
        SqliteSettlementStore, StoredSettlementResult, StoredSettlementTask, load_health,
        load_trace, reconcile_shadow,
    },
};

const ADAPTER_VERSION: &str = "acceptance-adapter.v1";
const RESULT_VERSION: &str = "acceptance-result.v1";
const TARGET_MS: i64 = 600_000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct AcceptanceRow {
    lane: SettlementLane,
    compatibility: SettlementCompatibilityContract,
    alpha_decision: serde_json::Value,
}

#[derive(Clone, Copy)]
enum DeliveryMode {
    Succeed,
    Fail,
}

struct AcceptanceAdapter {
    lane: SettlementLane,
    mode: DeliveryMode,
    sink: Arc<Mutex<Vec<AcceptanceRow>>>,
}

impl SettlementAdapter for AcceptanceAdapter {
    fn lane(&self) -> SettlementLane {
        self.lane
    }

    fn adapter_version(&self) -> &'static str {
        ADAPTER_VERSION
    }

    fn result_version(&self) -> &'static str {
        RESULT_VERSION
    }

    fn resolve(
        &self,
        task: &StoredSettlementTask,
        evidence: &trading_system::settlement::SettlementEvidence,
    ) -> anyhow::Result<serde_json::Value> {
        let row = AcceptanceRow {
            lane: task.lane,
            compatibility: SettlementCompatibilityContract {
                settlement_id: task.settlement_id.clone(),
                price: evidence.price,
                outcome: if evidence.timely {
                    "WIN".into()
                } else {
                    "INVALID_LATE".into()
                },
                lag_ms: evidence.lag_ms,
                mfe_bps: None,
                mae_bps: None,
            },
            alpha_decision: task
                .payload_json
                .get("alpha_decision")
                .cloned()
                .unwrap_or(serde_json::Value::Null),
        };
        Ok(serde_json::to_value(row)?)
    }

    fn deliver(&mut self, result: &StoredSettlementResult) -> anyhow::Result<DeliveryReceipt> {
        if matches!(self.mode, DeliveryMode::Fail) {
            bail!("injected pre-ack delivery failure");
        }
        let row: AcceptanceRow = serde_json::from_value(result.result_json.clone())?;
        let mut sink = self.sink.lock().unwrap();
        let already_present = sink
            .iter()
            .any(|existing| existing.compatibility.settlement_id == result.settlement_id);
        if !already_present {
            sink.push(row);
        }
        Ok(DeliveryReceipt {
            already_present,
            notification: None,
        })
    }
}

fn database_path(label: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "settlement-e2e-{label}-{}-{}.sqlite3",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ))
}

fn settlement_id(lane: SettlementLane) -> SettlementId {
    SettlementId::new(lane, format!("e2e-{}", lane.as_str())).unwrap()
}

fn alpha_decision_fixture() -> serde_json::Value {
    serde_json::json!({
        "direction": "short",
        "score": 87,
        "execution_allowed": false,
        "blockers": ["paper_only"]
    })
}

fn task(lane: SettlementLane) -> SettlementTaskDraft {
    SettlementTaskDraft {
        settlement_id: settlement_id(lane),
        trace_id: format!("e2e:{}", lane.as_str()),
        lane,
        adapter_version: ADAPTER_VERSION.into(),
        payload_version: "acceptance-payload.v1".into(),
        payload_json: serde_json::json!({
            "lane": lane,
            "alpha_decision": alpha_decision_fixture(),
        }),
        target_ts_ms: TARGET_MS,
        max_lag_ms: 5_000,
        price_protocol: SETTLEMENT_PRICE_PROTOCOL.into(),
        track_extrema: false,
    }
}

fn trades() -> Vec<SettlementTrade> {
    vec![
        SettlementTrade {
            aggregate_trade_id: 12,
            event_ts_ms: TARGET_MS + 3,
            price: 103.0,
            source: "AggTradeLast".into(),
            aggressive_buy: None,
        },
        SettlementTrade {
            aggregate_trade_id: 10,
            event_ts_ms: TARGET_MS + 1,
            price: 101.0,
            source: "AggTradeLast".into(),
            aggressive_buy: None,
        },
        SettlementTrade {
            aggregate_trade_id: 10,
            event_ts_ms: TARGET_MS + 1,
            price: 101.0,
            source: "AggTradeLast".into(),
            aggressive_buy: None,
        },
        SettlementTrade {
            aggregate_trade_id: 9,
            event_ts_ms: TARGET_MS + 1,
            price: 100.5,
            source: "AggTradeLast".into(),
            aggressive_buy: None,
        },
    ]
}

fn registry(mode: DeliveryMode, sink: Arc<Mutex<Vec<AcceptanceRow>>>) -> AdapterRegistry {
    let mut registry = AdapterRegistry::new();
    for lane in SettlementLane::ALL {
        registry
            .register(Box::new(AcceptanceAdapter {
                lane,
                mode,
                sink: Arc::clone(&sink),
            }))
            .unwrap();
    }
    registry
}

fn register_all(path: &PathBuf) {
    let store = SqliteSettlementStore::open(path, 5_000).unwrap();
    let mut kernel = SettlementKernel::new(store);
    for lane in SettlementLane::ALL {
        kernel.register(&task(lane), 100).unwrap();
    }
}

fn observe_after_restart(path: &PathBuf) {
    let store = SqliteSettlementStore::open(path, 5_000).unwrap();
    let mut restarted = SettlementKernel::new(store);
    let resolved = restarted.observe_trades(trades()).unwrap();
    assert_eq!(resolved.len(), SettlementLane::ALL.len());
    for evidence in resolved {
        assert_eq!(evidence.aggregate_trade_id, 9);
        assert_eq!(evidence.actual_ts_ms, TARGET_MS + 1);
        assert_eq!(evidence.price, 100.5);
        assert!(evidence.timely);
    }
}

fn expected_rows() -> Vec<AcceptanceRow> {
    SettlementLane::ALL
        .into_iter()
        .map(|lane| AcceptanceRow {
            lane,
            compatibility: SettlementCompatibilityContract {
                settlement_id: settlement_id(lane),
                price: 100.5,
                outcome: "WIN".into(),
                lag_ms: 1,
                mfe_bps: None,
                mae_bps: None,
            },
            alpha_decision: alpha_decision_fixture(),
        })
        .collect()
}

#[test]
fn all_lanes_preserve_compatibility_across_shadow_kernel_restarts_and_replays() {
    let expected = expected_rows();

    let shadow_path = database_path("shadow");
    register_all(&shadow_path);
    observe_after_restart(&shadow_path);
    let shadow_sink = Arc::new(Mutex::new(Vec::new()));
    let mut shadow_dispatcher = SettlementDispatcher::new(
        SqliteSettlementStore::open(&shadow_path, 5_000).unwrap(),
        registry(DeliveryMode::Succeed, Arc::clone(&shadow_sink)),
        1,
        10,
    );
    let shadow_report = shadow_dispatcher
        .dispatch_due_report(TARGET_MS + 10)
        .unwrap();
    assert_eq!(
        shadow_report.acknowledged_results.len(),
        SettlementLane::ALL.len()
    );
    for legacy in &expected {
        let stored = shadow_report
            .acknowledged_results
            .iter()
            .find(|result| result.settlement_id == legacy.compatibility.settlement_id)
            .unwrap();
        let kernel: AcceptanceRow = serde_json::from_value(stored.result_json.clone()).unwrap();
        let comparison = reconcile_shadow(
            shadow_dispatcher.store_mut(),
            legacy.lane,
            TARGET_MS + 10,
            &legacy.compatibility,
            &kernel.compatibility,
        )
        .unwrap();
        assert!(comparison.matched);
    }
    assert!(SettlementLane::ALL.into_iter().all(|lane| {
        shadow_dispatcher
            .store()
            .shadow_comparisons(settlement_id(lane).as_str())
            .unwrap()
            .iter()
            .all(|comparison| comparison.matched)
    }));

    let kernel_path = database_path("kernel");
    register_all(&kernel_path);
    observe_after_restart(&kernel_path);
    let kernel_sink = Arc::new(Mutex::new(Vec::new()));
    let mut failed_dispatcher = SettlementDispatcher::new(
        SqliteSettlementStore::open(&kernel_path, 5_000).unwrap(),
        registry(DeliveryMode::Fail, Arc::clone(&kernel_sink)),
        1,
        10,
    );
    let failed_report = failed_dispatcher
        .dispatch_due_report(TARGET_MS + 10)
        .unwrap();
    assert!(failed_report.acknowledged_results.is_empty());
    assert!(kernel_sink.lock().unwrap().is_empty());
    drop(failed_dispatcher);

    let mut restarted_dispatcher = SettlementDispatcher::new(
        SqliteSettlementStore::open(&kernel_path, 5_000).unwrap(),
        registry(DeliveryMode::Succeed, Arc::clone(&kernel_sink)),
        1,
        10,
    );
    let acknowledged = restarted_dispatcher
        .dispatch_due_report(TARGET_MS + 20)
        .unwrap();
    assert_eq!(
        acknowledged.acknowledged_results.len(),
        SettlementLane::ALL.len()
    );

    let mut rows = kernel_sink.lock().unwrap().clone();
    rows.sort_by_key(|row| row.lane.as_str());
    let mut expected_sorted = expected.clone();
    expected_sorted.sort_by_key(|row| row.lane.as_str());
    assert_eq!(rows, expected_sorted);
    assert!(
        rows.iter()
            .all(|row| row.alpha_decision == alpha_decision_fixture())
    );
    assert_eq!(
        rows.iter()
            .map(|row| row.compatibility.settlement_id.clone())
            .collect::<HashSet<_>>()
            .len(),
        SettlementLane::ALL.len()
    );

    let mut replay_kernel =
        SettlementKernel::new(SqliteSettlementStore::open(&kernel_path, 5_000).unwrap());
    assert!(replay_kernel.observe_trades(trades()).unwrap().is_empty());
    assert!(
        restarted_dispatcher
            .dispatch_due_report(TARGET_MS + 30)
            .unwrap()
            .acknowledged_results
            .is_empty()
    );
    assert_eq!(kernel_sink.lock().unwrap().len(), SettlementLane::ALL.len());

    for lane in SettlementLane::ALL {
        let trace = load_trace(restarted_dispatcher.store(), settlement_id(lane).as_str()).unwrap();
        assert_eq!(trace.events.last().unwrap().event_type, "acknowledged");
        assert!(
            trace
                .events
                .iter()
                .any(|event| event.event_type == "delivery_retry_scheduled")
        );
    }
    let health = load_health(restarted_dispatcher.store(), TARGET_MS + 30).unwrap();
    assert_eq!(health.pending, 0);
    assert_eq!(health.overdue, 0);
    assert_eq!(health.retryable_error, 0);
    assert_eq!(health.quarantined, 0);
    assert_eq!(health.unacknowledged, Some(0));
    assert_eq!(health.statistics_status, "indexed");
    assert!(!health.degraded);

    drop(replay_kernel);
    drop(restarted_dispatcher);
    drop(shadow_dispatcher);
    let _ = std::fs::remove_file(kernel_path);
    let _ = std::fs::remove_file(shadow_path);
}
