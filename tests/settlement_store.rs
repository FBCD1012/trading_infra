use std::path::PathBuf;

use trading_system::{
    config::SettlementLane,
    settlement::{
        SettlementId, SettlementMaintenance, SettlementState, SettlementTaskDraft,
        SqliteSettlementStore, load_health,
    },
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

#[test]
fn store_creates_selective_unacknowledged_result_index() {
    let path = database_path("unack-index");
    let store = SqliteSettlementStore::open(&path, 5_000).unwrap();
    drop(store);

    let connection = rusqlite::Connection::open(&path).unwrap();
    let index: String = connection
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type='index' AND name='settlement_results_unacknowledged'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(index.contains("acknowledged_at_ms IS NULL"));

    let _ = std::fs::remove_file(path);
}

#[test]
fn opening_existing_v2_database_does_not_build_maintenance_indexes() {
    let path = database_path("existing-no-maintenance-index");
    let store = SqliteSettlementStore::open(&path, 5_000).unwrap();
    drop(store);

    let connection = rusqlite::Connection::open(&path).unwrap();
    connection
        .execute("DROP INDEX settlement_results_unacknowledged", [])
        .unwrap();
    drop(connection);

    let store = SqliteSettlementStore::open(&path, 5_000).unwrap();
    drop(store);

    let connection = rusqlite::Connection::open(&path).unwrap();
    let index_exists: bool = connection
        .query_row(
            "SELECT EXISTS(
                 SELECT 1 FROM sqlite_master
                 WHERE type='index' AND name='settlement_results_unacknowledged'
             )",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(
        !index_exists,
        "startup must not build a large database index"
    );

    drop(connection);
    let _ = std::fs::remove_file(path);
}

#[test]
fn health_defers_unindexed_result_counts() {
    let path = database_path("health-deferred-no-index");
    let store = SqliteSettlementStore::open(&path, 5_000).unwrap();
    drop(store);

    let connection = rusqlite::Connection::open(&path).unwrap();
    connection
        .execute("DROP INDEX settlement_results_unacknowledged", [])
        .unwrap();
    drop(connection);

    let store = SqliteSettlementStore::open(&path, 5_000).unwrap();
    let health = load_health(&store, 10_000).unwrap();

    assert_eq!(health.unacknowledged, None);
    assert_eq!(health.statistics_status, "deferred_missing_index");

    drop(store);
    let _ = std::fs::remove_file(path);
}

#[test]
fn cleanup_removes_only_old_acknowledged_tasks() {
    let path = database_path("cleanup");
    let mut store = SqliteSettlementStore::open(&path, 5_000).unwrap();
    store.register(&task("old", 600_000), 100).unwrap();
    store.register(&task("new", 600_000), 200).unwrap();
    drop(store);

    let connection = rusqlite::Connection::open(&path).unwrap();
    connection
        .execute(
            "UPDATE settlement_tasks SET state='acknowledged', updated_at_ms=?1 WHERE settlement_id=?2",
            rusqlite::params![100_i64, "alpha_paper:old"],
        )
        .unwrap();
    connection
        .execute(
            "UPDATE settlement_tasks SET state='acknowledged', updated_at_ms=?1 WHERE settlement_id=?2",
            rusqlite::params![9_000_i64, "alpha_paper:new"],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO settlement_results(settlement_id,result_version,result_json,created_at_ms,acknowledged_at_ms) VALUES (?1,?2,?3,?4,?5)",
            rusqlite::params!["alpha_paper:old", "v1", "{}", 100_i64, 100_i64],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO settlement_results(settlement_id,result_version,result_json,created_at_ms,acknowledged_at_ms) VALUES (?1,?2,?3,?4,?5)",
            rusqlite::params!["alpha_paper:new", "v1", "{}", 9_000_i64, 9_000_i64],
        )
        .unwrap();
    drop(connection);

    let mut store = SqliteSettlementStore::open(&path, 5_000).unwrap();
    let cleanup = store.cleanup_acknowledged_before(1_000, 100).unwrap();
    assert_eq!(cleanup.tasks_deleted, 1);
    assert!(cleanup.checkpoint_attempted);
    assert_eq!(store.nonterminal_tasks().unwrap().len(), 0);

    let connection = rusqlite::Connection::open(&path).unwrap();
    assert_eq!(
        connection
            .query_row(
                "SELECT COUNT(*) FROM settlement_tasks WHERE settlement_id='alpha_paper:new'",
                [],
                |row| row.get::<_, i64>(0),
            )
            .unwrap(),
        1
    );
    drop(connection);
    let _ = std::fs::remove_file(path);
}

#[test]
fn cleanup_deletes_at_most_one_batch() {
    let path = database_path("cleanup-batch-limit");
    let mut store = SqliteSettlementStore::open(&path, 5_000).unwrap();
    for id in ["old-1", "old-2", "old-3"] {
        store.register(&task(id, 600_000), 100).unwrap();
    }
    drop(store);

    let connection = rusqlite::Connection::open(&path).unwrap();
    for id in ["old-1", "old-2", "old-3"] {
        let settlement_id = format!("alpha_paper:{id}");
        connection
            .execute(
                "UPDATE settlement_tasks SET state='acknowledged', updated_at_ms=100 WHERE settlement_id=?1",
                [&settlement_id],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO settlement_results(settlement_id,result_version,result_json,created_at_ms,acknowledged_at_ms) VALUES (?1,'v1','{}',100,100)",
                [&settlement_id],
            )
            .unwrap();
    }
    drop(connection);

    let mut store = SqliteSettlementStore::open(&path, 5_000).unwrap();
    let first = store.cleanup_acknowledged_before(1_000, 2).unwrap();
    assert_eq!(first.tasks_deleted, 2);
    assert!(first.more_remaining);

    let second = store.cleanup_acknowledged_before(1_000, 2).unwrap();
    assert_eq!(second.tasks_deleted, 1);
    assert!(!second.more_remaining);

    drop(store);
    let _ = std::fs::remove_file(path);
}

#[test]
fn maintenance_query_plan_uses_retention_indexes() {
    let path = database_path("maintenance-query-plan");
    let store = SqliteSettlementStore::open(&path, 5_000).unwrap();
    drop(store);

    let connection = rusqlite::Connection::open(&path).unwrap();
    let result_plan = connection
        .prepare(
            "EXPLAIN QUERY PLAN
             SELECT results.settlement_id
             FROM settlement_results AS results
                  INDEXED BY settlement_results_acknowledged_at
             WHERE results.acknowledged_at_ms IS NOT NULL
               AND results.acknowledged_at_ms < ?1
               AND EXISTS (
                   SELECT 1
                   FROM settlement_tasks AS tasks
                   WHERE tasks.settlement_id = results.settlement_id
                     AND tasks.state = 'acknowledged'
               )
             ORDER BY results.acknowledged_at_ms, results.settlement_id
             LIMIT ?2",
        )
        .unwrap()
        .query_map(rusqlite::params![1_000_i64, 100_i64], |row| {
            row.get::<_, String>(3)
        })
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap()
        .join(" | ");
    assert!(
        result_plan.contains("settlement_results_acknowledged_at"),
        "unexpected result retention plan: {result_plan}"
    );
    assert!(
        !result_plan.contains("TEMP B-TREE"),
        "result cleanup must preserve retention-index order: {result_plan}"
    );
    for (table, expected_index) in [
        (
            "settlement_delivery_attempts",
            "settlement_delivery_attempts_settlement_id",
        ),
        (
            "settlement_trace_events",
            "settlement_trace_events_settlement_id",
        ),
    ] {
        let plan = connection
            .prepare(&format!(
                "EXPLAIN QUERY PLAN SELECT 1 FROM {table} WHERE settlement_id = ?1"
            ))
            .unwrap()
            .query_map(["alpha_paper:test"], |row| row.get::<_, String>(3))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
            .join(" | ");
        assert!(
            plan.contains(expected_index),
            "foreign-key cascade would scan {table}: {plan}"
        );
    }

    let shadow_plan = connection
        .prepare(
            "EXPLAIN QUERY PLAN
             SELECT comparison_id
             FROM settlement_shadow_comparisons
             WHERE compared_at_ms < ?1
             ORDER BY compared_at_ms, comparison_id
             LIMIT ?2",
        )
        .unwrap()
        .query_map(rusqlite::params![1_000_i64, 100_i64], |row| {
            row.get::<_, String>(3)
        })
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap()
        .join(" | ");
    assert!(
        shadow_plan.contains("settlement_shadow_compared_at"),
        "unexpected shadow retention plan: {shadow_plan}"
    );

    drop(connection);
    let _ = std::fs::remove_file(path);
}

#[test]
fn online_cleanup_skips_when_retention_indexes_are_missing() {
    let path = database_path("cleanup-missing-indexes");
    let store = SqliteSettlementStore::open(&path, 5_000).unwrap();
    drop(store);

    let connection = rusqlite::Connection::open(&path).unwrap();
    connection
        .execute("DROP INDEX settlement_results_acknowledged_at", [])
        .unwrap();
    connection
        .execute("DROP INDEX settlement_shadow_compared_at", [])
        .unwrap();
    drop(connection);

    let mut store = SqliteSettlementStore::open(&path, 5_000).unwrap();
    let cleanup = store.cleanup_acknowledged_before(1_000, 100).unwrap();

    assert!(cleanup.skipped_missing_indexes);
    assert_eq!(cleanup.tasks_deleted, 0);
    assert_eq!(cleanup.shadow_comparisons_deleted, 0);

    drop(store);
    let _ = std::fs::remove_file(path);
}

#[test]
fn offline_maintenance_prepares_retention_indexes() {
    let path = database_path("offline-index-prepare");
    let store = SqliteSettlementStore::open(&path, 5_000).unwrap();
    drop(store);

    let connection = rusqlite::Connection::open(&path).unwrap();
    connection
        .execute("DROP INDEX settlement_results_acknowledged_at", [])
        .unwrap();
    connection
        .execute("DROP INDEX settlement_shadow_compared_at", [])
        .unwrap();
    connection
        .execute("DROP INDEX settlement_delivery_attempts_settlement_id", [])
        .unwrap();
    connection
        .execute("DROP INDEX settlement_trace_events_settlement_id", [])
        .unwrap();
    drop(connection);

    let mut maintenance = SettlementMaintenance::open(&path, 5_000).unwrap();
    let prepared = maintenance.prepare_indexes().unwrap();

    assert_eq!(
        prepared.created,
        vec![
            "settlement_results_acknowledged_at".to_string(),
            "settlement_shadow_compared_at".to_string(),
            "settlement_delivery_attempts_settlement_id".to_string(),
            "settlement_trace_events_settlement_id".to_string(),
        ]
    );

    drop(maintenance);
    let _ = std::fs::remove_file(path);
}

#[test]
fn offline_maintenance_runs_integrity_and_checkpoint_without_compaction() {
    let path = database_path("offline-checkpoint");
    let store = SqliteSettlementStore::open(&path, 5_000).unwrap();
    drop(store);

    let maintenance = SettlementMaintenance::open(&path, 5_000).unwrap();
    assert_eq!(maintenance.integrity_check().unwrap(), "ok");
    let checkpoint = maintenance.checkpoint().unwrap();
    assert_eq!(checkpoint.busy_frames, 0);
    assert!(!maintenance.compaction_was_run());

    drop(maintenance);
    let _ = std::fs::remove_file(path);
}

#[test]
fn online_cleanup_yields_when_database_is_busy() {
    let path = database_path("cleanup-busy");
    let store = SqliteSettlementStore::open(&path, 1).unwrap();
    let writer = rusqlite::Connection::open(&path).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE").unwrap();

    let mut store = store;
    let cleanup = store.cleanup_acknowledged_before(1_000, 100).unwrap();
    assert!(cleanup.skipped_busy);
    assert_eq!(cleanup.tasks_deleted, 0);

    writer.execute_batch("ROLLBACK").unwrap();
    drop(store);
    drop(writer);
    let _ = std::fs::remove_file(path);
}
