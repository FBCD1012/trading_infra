use std::path::PathBuf;

use trading_system::{
    config::SettlementLane,
    settlement::{
        SettlementId, SettlementKernel, SettlementState, SettlementTaskDraft, SettlementTrade,
        SqliteSettlementStore,
    },
};

fn database_path(label: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "trading-system-settlement-engine-{label}-{}-{}.sqlite3",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ))
}

fn task(external_key: &str, target_ts_ms: i64, max_lag_ms: i64) -> SettlementTaskDraft {
    SettlementTaskDraft {
        settlement_id: SettlementId::new(SettlementLane::TenMinutePricing, external_key).unwrap(),
        trace_id: format!("trace-{external_key}"),
        lane: SettlementLane::TenMinutePricing,
        adapter_version: "ten-minute-pricing.v1".into(),
        payload_version: "ten-minute-pricing-payload.v1".into(),
        payload_json: serde_json::json!({"sample_id": external_key}),
        target_ts_ms,
        max_lag_ms,
        price_protocol: "first-post-boundary-agg-trade.v1".into(),
        track_extrema: true,
    }
}

fn trade(id: i64, event_ts_ms: i64, price: f64) -> SettlementTrade {
    SettlementTrade {
        aggregate_trade_id: id,
        event_ts_ms,
        price,
        source: "AggTradeLast".into(),
        aggressive_buy: None,
    }
}

fn kernel(label: &str) -> (PathBuf, SettlementKernel) {
    let path = database_path(label);
    let store = SqliteSettlementStore::open(&path, 5_000).unwrap();
    (path, SettlementKernel::new(store))
}

#[test]
fn batch_is_sorted_and_locks_the_first_post_boundary_trade() {
    let (path, mut kernel) = kernel("ordered");
    kernel
        .register(&task("sample-1", 600_000, 5_000), 0)
        .unwrap();

    let resolved = kernel
        .observe_trades([
            trade(3, 600_002, 98.0),
            trade(1, 599_999, 99.0),
            trade(2, 600_001, 101.0),
        ])
        .unwrap();

    assert_eq!(resolved.len(), 1);
    assert_eq!(resolved[0].aggregate_trade_id, 2);
    assert_eq!(resolved[0].actual_ts_ms, 600_001);
    assert_eq!(resolved[0].price, 101.0);
    assert_eq!(resolved[0].high_price, Some(101.0));
    assert_eq!(resolved[0].low_price, Some(99.0));

    drop(kernel);
    let _ = std::fs::remove_file(path);
}

#[test]
fn equal_timestamp_uses_the_lowest_aggregate_trade_id() {
    let (path, mut kernel) = kernel("tie");
    kernel
        .register(&task("sample-2", 600_000, 5_000), 0)
        .unwrap();

    let resolved = kernel
        .observe_trades([trade(9, 600_001, 99.0), trade(5, 600_001, 101.0)])
        .unwrap();

    assert_eq!(resolved[0].aggregate_trade_id, 5);
    assert_eq!(resolved[0].price, 101.0);

    drop(kernel);
    let _ = std::fs::remove_file(path);
}

#[test]
fn late_trade_creates_invalid_late_evidence() {
    let (path, mut kernel) = kernel("late");
    let registration = kernel
        .register(&task("sample-3", 600_000, 5_000), 0)
        .unwrap();

    let resolved = kernel.observe_trades([trade(1, 605_001, 101.0)]).unwrap();

    assert_eq!(resolved.len(), 1);
    assert!(!resolved[0].timely);
    assert_eq!(resolved[0].lag_ms, 5_001);
    assert_eq!(
        kernel
            .task(&registration.task.settlement_id)
            .unwrap()
            .unwrap()
            .state,
        SettlementState::InvalidLate
    );

    drop(kernel);
    let _ = std::fs::remove_file(path);
}

#[test]
fn duplicate_trade_batch_does_not_resolve_twice() {
    let (path, mut kernel) = kernel("duplicate-trade");
    kernel
        .register(&task("sample-4", 600_000, 5_000), 0)
        .unwrap();
    let batch = [trade(1, 600_001, 101.0)];

    assert_eq!(kernel.observe_trades(batch.clone()).unwrap().len(), 1);
    assert!(kernel.observe_trades(batch).unwrap().is_empty());
    assert_eq!(kernel.observed_trade_count(), 1);

    drop(kernel);
    let _ = std::fs::remove_file(path);
}

#[test]
fn overlapping_snapshot_batches_only_observe_new_aggregate_trades() {
    let (path, mut kernel) = kernel("overlapping-batches");

    assert!(
        kernel
            .observe_trades([
                trade(1, 100, 100.0),
                trade(2, 200, 101.0),
                trade(3, 300, 102.0),
            ])
            .unwrap()
            .is_empty()
    );
    assert!(
        kernel
            .observe_trades([
                trade(2, 200, 101.0),
                trade(3, 300, 102.0),
                trade(4, 400, 103.0),
            ])
            .unwrap()
            .is_empty()
    );

    assert_eq!(kernel.observed_trade_batches(), 2);
    assert_eq!(kernel.observed_trade_count(), 4);

    drop(kernel);
    let _ = std::fs::remove_file(path);
}

#[test]
fn observing_a_due_trade_does_not_deserialize_future_tasks() {
    let (path, mut kernel) = kernel("due-only");
    kernel
        .register(&task("due-now", 600_000, 5_000), 0)
        .unwrap();
    let future = kernel
        .register(&task("far-future", 1_200_000, 5_000), 0)
        .unwrap();
    let external = rusqlite::Connection::open(&path).unwrap();
    external
        .execute(
            "UPDATE settlement_tasks SET payload_json = 'not-json' WHERE settlement_id = ?1",
            [future.task.settlement_id.as_str()],
        )
        .unwrap();

    let resolved = kernel.observe_trades([trade(1, 600_001, 101.0)]).unwrap();

    assert_eq!(resolved.len(), 1);
    assert_eq!(
        resolved[0].settlement_id,
        SettlementId::new(SettlementLane::TenMinutePricing, "due-now").unwrap()
    );

    drop(external);
    drop(kernel);
    let _ = std::fs::remove_file(path);
}

#[test]
fn extrema_ignore_trades_older_than_registration() {
    let (path, mut kernel) = kernel("extrema");
    kernel
        .register(&task("sample-5", 600_000, 5_000), 100)
        .unwrap();

    let resolved = kernel
        .observe_trades([
            trade(1, 50, 50.0),
            trade(2, 200, 90.0),
            trade(3, 300, 110.0),
            trade(4, 600_000, 100.0),
        ])
        .unwrap();

    assert_eq!(resolved[0].high_price, Some(110.0));
    assert_eq!(resolved[0].high_ts_ms, Some(300));
    assert_eq!(resolved[0].low_price, Some(90.0));
    assert_eq!(resolved[0].low_ts_ms, Some(200));

    drop(kernel);
    let _ = std::fs::remove_file(path);
}

#[test]
fn resolved_task_keeps_a_complete_ordered_trace() {
    let (path, mut kernel) = kernel("trace");
    let registration = kernel
        .register(&task("sample-6", 600_000, 5_000), 100)
        .unwrap();
    kernel.observe_trades([trade(7, 600_001, 101.0)]).unwrap();

    let trace = kernel
        .trace(registration.task.settlement_id.as_str())
        .unwrap();
    let event_types = trace
        .iter()
        .map(|event| event.event_type.as_str())
        .collect::<Vec<_>>();

    assert_eq!(event_types, ["registered", "armed", "due", "resolved"]);
    assert_eq!(
        trace.last().unwrap().detail_json["aggregate_trade_id"],
        serde_json::json!(7)
    );

    drop(kernel);
    let _ = std::fs::remove_file(path);
}
