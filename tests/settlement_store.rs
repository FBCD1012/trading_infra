use std::path::PathBuf;

use trading_system::{
    config::SettlementLane,
    settlement::{SettlementId, SettlementState, SettlementTaskDraft, SqliteSettlementStore},
};

fn database_path(label: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "trading-system-settlement-{label}-{}-{}.sqlite3",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ))
}

fn task(external_key: &str, target_ts_ms: i64) -> SettlementTaskDraft {
    SettlementTaskDraft {
        settlement_id: SettlementId::new(SettlementLane::AlphaPaper, external_key).unwrap(),
        trace_id: format!("trace-{external_key}"),
        lane: SettlementLane::AlphaPaper,
        adapter_version: "alpha-paper.v1".into(),
        payload_version: "alpha-paper-payload.v1".into(),
        payload_json: serde_json::json!({"signal_id": external_key}),
        target_ts_ms,
        max_lag_ms: 5_000,
        price_protocol: "first-post-boundary-agg-trade.v1".into(),
        track_extrema: true,
    }
}

#[test]
fn duplicate_registration_returns_the_original_task() {
    let path = database_path("duplicate");
    let mut store = SqliteSettlementStore::open(&path, 5_000).unwrap();

    let first = store.register(&task("signal-1", 600_000), 100).unwrap();
    let duplicate = store.register(&task("signal-1", 600_000), 200).unwrap();

    assert!(first.inserted);
    assert!(!duplicate.inserted);
    assert_eq!(duplicate.task.created_at_ms, 100);
    assert_eq!(store.nonterminal_tasks().unwrap().len(), 1);
    let trace = store.trace("alpha_paper:signal-1").unwrap();
    assert_eq!(trace.len(), 2);
    assert_eq!(trace[0].event_type, "registered");
    assert_eq!(trace[1].event_type, "armed");

    drop(store);
    let _ = std::fs::remove_file(path);
}

#[test]
fn conflicting_duplicate_registration_is_rejected() {
    let path = database_path("conflict");
    let mut store = SqliteSettlementStore::open(&path, 5_000).unwrap();
    store.register(&task("signal-2", 600_000), 100).unwrap();

    let error = store
        .register(&task("signal-2", 700_000), 200)
        .expect_err("same id with a different target must fail closed");

    assert!(error.to_string().contains("conflicting duplicate"));
    assert_eq!(store.nonterminal_tasks().unwrap().len(), 1);

    drop(store);
    let _ = std::fs::remove_file(path);
}

#[test]
fn reopening_store_restores_nonterminal_work() {
    let path = database_path("reopen");
    {
        let mut store = SqliteSettlementStore::open(&path, 5_000).unwrap();
        store.register(&task("signal-3", 600_000), 100).unwrap();
    }

    let store = SqliteSettlementStore::open(&path, 5_000).unwrap();
    let restored = store.nonterminal_tasks().unwrap();

    assert_eq!(restored.len(), 1);
    assert_eq!(restored[0].state, SettlementState::Armed);
    assert_eq!(restored[0].settlement_id.as_str(), "alpha_paper:signal-3");

    drop(store);
    let _ = std::fs::remove_file(path);
}

#[test]
fn store_enables_wal_and_foreign_keys_without_running_integrity_scan() {
    let path = database_path("pragmas");
    let store = SqliteSettlementStore::open(&path, 5_000).unwrap();
    let diagnostics = store.diagnostics().expect("read store diagnostics");

    assert_eq!(diagnostics.journal_mode.to_ascii_lowercase(), "wal");
    assert!(diagnostics.foreign_keys);
    assert_eq!(diagnostics.quick_check, "deferred");
    assert_eq!(
        store
            .integrity_check()
            .expect("run explicit integrity check"),
        "ok"
    );

    drop(store);
    let _ = std::fs::remove_file(path);
}

#[test]
fn unsupported_schema_version_fails_startup() {
    let path = database_path("future-schema");
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection.pragma_update(None, "user_version", 99).unwrap();
    drop(connection);

    let error = match SqliteSettlementStore::open(&path, 5_000) {
        Ok(_) => panic!("future schema must not be opened"),
        Err(error) => error,
    };

    assert!(error.to_string().contains("newer than supported"));

    let _ = std::fs::remove_file(path);
}

#[test]
fn schema_v1_is_migrated_to_shadow_comparison_schema() {
    let path = database_path("schema-v1");
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection.pragma_update(None, "user_version", 1).unwrap();
    drop(connection);

    let store = SqliteSettlementStore::open(&path, 5_000).unwrap();
    assert!(
        store
            .shadow_comparisons("alpha_paper:none")
            .unwrap()
            .is_empty()
    );
    drop(store);

    let connection = rusqlite::Connection::open(&path).unwrap();
    let version: i64 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, 2);
    drop(connection);
    let _ = std::fs::remove_file(path);
}
