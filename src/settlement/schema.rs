use anyhow::ensure;
use rusqlite::Connection;

const SCHEMA_VERSION: i64 = 2;

pub(super) fn initialize(connection: &mut Connection) -> anyhow::Result<()> {
    let current_version: i64 =
        connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    ensure!(
        current_version <= SCHEMA_VERSION,
        "settlement database schema {current_version} is newer than supported {SCHEMA_VERSION}"
    );
    if current_version == 0 {
        let transaction = connection.transaction()?;
        transaction.execute_batch(
            "
            CREATE TABLE settlement_tasks (
                settlement_id TEXT PRIMARY KEY,
                trace_id TEXT NOT NULL UNIQUE,
                lane TEXT NOT NULL,
                adapter_version TEXT NOT NULL,
                payload_version TEXT NOT NULL,
                payload_json TEXT NOT NULL,
                target_ts_ms INTEGER NOT NULL,
                max_lag_ms INTEGER NOT NULL,
                price_protocol TEXT NOT NULL,
                track_extrema INTEGER NOT NULL,
                state TEXT NOT NULL,
                retry_count INTEGER NOT NULL DEFAULT 0,
                next_retry_ts_ms INTEGER,
                last_error TEXT,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL
            );

            CREATE INDEX settlement_tasks_due
            ON settlement_tasks(state, target_ts_ms);

            CREATE TABLE settlement_price_paths (
                settlement_id TEXT PRIMARY KEY
                    REFERENCES settlement_tasks(settlement_id) ON DELETE CASCADE,
                high_price REAL,
                high_ts_ms INTEGER,
                low_price REAL,
                low_ts_ms INTEGER
            );

            CREATE TABLE settlement_evidence (
                settlement_id TEXT PRIMARY KEY
                    REFERENCES settlement_tasks(settlement_id) ON DELETE CASCADE,
                aggregate_trade_id INTEGER NOT NULL,
                source TEXT NOT NULL,
                target_ts_ms INTEGER NOT NULL,
                actual_ts_ms INTEGER NOT NULL,
                price REAL NOT NULL,
                lag_ms INTEGER NOT NULL,
                timely INTEGER NOT NULL,
                evidence_json TEXT NOT NULL
            );

            CREATE TABLE settlement_results (
                settlement_id TEXT PRIMARY KEY
                    REFERENCES settlement_tasks(settlement_id) ON DELETE CASCADE,
                result_version TEXT NOT NULL,
                result_json TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL,
                acknowledged_at_ms INTEGER
            );

            CREATE INDEX settlement_results_unacknowledged
            ON settlement_results(acknowledged_at_ms)
            WHERE acknowledged_at_ms IS NULL;

            CREATE INDEX settlement_results_acknowledged_at
            ON settlement_results(acknowledged_at_ms, settlement_id)
            WHERE acknowledged_at_ms IS NOT NULL;

            CREATE TABLE settlement_delivery_attempts (
                attempt_id INTEGER PRIMARY KEY AUTOINCREMENT,
                settlement_id TEXT NOT NULL
                    REFERENCES settlement_tasks(settlement_id) ON DELETE CASCADE,
                attempted_at_ms INTEGER NOT NULL,
                succeeded INTEGER NOT NULL,
                error TEXT
            );

            CREATE INDEX settlement_delivery_attempts_settlement_id
            ON settlement_delivery_attempts(settlement_id, attempt_id);

            CREATE TABLE settlement_trace_events (
                sequence INTEGER PRIMARY KEY AUTOINCREMENT,
                settlement_id TEXT NOT NULL
                    REFERENCES settlement_tasks(settlement_id) ON DELETE CASCADE,
                trace_id TEXT NOT NULL,
                event_type TEXT NOT NULL,
                from_state TEXT,
                to_state TEXT,
                event_ts_ms INTEGER NOT NULL,
                detail_json TEXT NOT NULL
            );

            CREATE INDEX settlement_trace_by_trace_id
            ON settlement_trace_events(trace_id, sequence);

            CREATE INDEX settlement_trace_events_settlement_id
            ON settlement_trace_events(settlement_id, sequence);

            CREATE TABLE settlement_shadow_comparisons (
                comparison_id INTEGER PRIMARY KEY AUTOINCREMENT,
                settlement_id TEXT NOT NULL,
                lane TEXT NOT NULL,
                compared_at_ms INTEGER NOT NULL,
                matched INTEGER NOT NULL,
                legacy_json TEXT NOT NULL,
                kernel_json TEXT NOT NULL,
                diff_json TEXT NOT NULL
            );

            CREATE INDEX settlement_shadow_by_settlement_id
            ON settlement_shadow_comparisons(settlement_id, comparison_id);

            CREATE INDEX settlement_shadow_compared_at
            ON settlement_shadow_comparisons(compared_at_ms, comparison_id);
            ",
        )?;
        transaction.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        transaction.commit()?;
    }
    if current_version == 1 {
        let transaction = connection.transaction()?;
        transaction.execute_batch(
            "
            CREATE TABLE settlement_shadow_comparisons (
                comparison_id INTEGER PRIMARY KEY AUTOINCREMENT,
                settlement_id TEXT NOT NULL,
                lane TEXT NOT NULL,
                compared_at_ms INTEGER NOT NULL,
                matched INTEGER NOT NULL,
                legacy_json TEXT NOT NULL,
                kernel_json TEXT NOT NULL,
                diff_json TEXT NOT NULL
            );

            CREATE INDEX settlement_shadow_by_settlement_id
            ON settlement_shadow_comparisons(settlement_id, comparison_id);
            ",
        )?;
        transaction.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        transaction.commit()?;
    }

    Ok(())
}
