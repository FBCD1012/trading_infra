use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, ensure};
use rusqlite::{
    Connection, ErrorCode, OptionalExtension, Row, Transaction, TransactionBehavior, params,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use super::SettlementShadowComparison;
use super::{
    DeliveryReceipt, SettlementEvidence, SettlementId, SettlementState, SettlementTaskDraft,
    SettlementTrade, schema,
};
use trading_core::settlement::SettlementLane;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoredSettlementTask {
    pub settlement_id: SettlementId,
    pub trace_id: String,
    pub lane: SettlementLane,
    pub adapter_version: String,
    pub payload_version: String,
    pub payload_json: serde_json::Value,
    pub target_ts_ms: i64,
    pub max_lag_ms: i64,
    pub price_protocol: String,
    pub track_extrema: bool,
    pub state: SettlementState,
    pub retry_count: u32,
    pub next_retry_ts_ms: Option<i64>,
    pub last_error: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

impl StoredSettlementTask {
    pub fn decode_payload<T: DeserializeOwned>(&self) -> anyhow::Result<T> {
        serde_json::from_value(self.payload_json.clone()).with_context(|| {
            format!(
                "invalid settlement payload {} for {}",
                self.payload_version, self.settlement_id
            )
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Registration {
    pub inserted: bool,
    pub task: StoredSettlementTask,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoredSettlementResult {
    pub settlement_id: SettlementId,
    pub result_version: String,
    pub result_json: serde_json::Value,
    pub created_at_ms: i64,
    pub acknowledged_at_ms: Option<i64>,
}

impl StoredSettlementResult {
    pub fn decode_result<T: DeserializeOwned>(&self) -> anyhow::Result<T> {
        serde_json::from_value(self.result_json.clone()).with_context(|| {
            format!(
                "invalid settlement result {} for {}",
                self.result_version, self.settlement_id
            )
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SettlementTraceEvent {
    pub sequence: i64,
    pub settlement_id: SettlementId,
    pub trace_id: String,
    pub event_type: String,
    pub from_state: Option<SettlementState>,
    pub to_state: Option<SettlementState>,
    pub event_ts_ms: i64,
    pub detail_json: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettlementStoreDiagnostics {
    pub journal_mode: String,
    pub foreign_keys: bool,
    pub quick_check: String,
}

pub(super) struct SettlementHealthCounts {
    pub pending: u64,
    pub overdue: u64,
    pub retryable_error: u64,
    pub quarantined: u64,
    pub unacknowledged: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SettlementCleanupStats {
    pub tasks_deleted: u64,
    pub shadow_comparisons_deleted: u64,
    pub more_remaining: bool,
    pub skipped_missing_indexes: bool,
    pub checkpoint_attempted: bool,
    pub skipped_busy: bool,
}

pub struct SqliteSettlementStore {
    path: PathBuf,
    connection: Connection,
}

impl SqliteSettlementStore {
    pub fn open(path: impl AsRef<Path>, busy_timeout_ms: u64) -> anyhow::Result<Self> {
        let path = path.as_ref();
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            std::fs::create_dir_all(parent).with_context(|| {
                format!(
                    "failed to create settlement database directory {}",
                    parent.display()
                )
            })?;
        }
        let mut connection = Connection::open(path)
            .with_context(|| format!("failed to open settlement database {}", path.display()))?;
        connection.busy_timeout(Duration::from_millis(busy_timeout_ms))?;
        connection.pragma_update(None, "foreign_keys", "ON")?;
        connection.pragma_update(None, "journal_mode", "WAL")?;
        schema::initialize(&mut connection)?;
        Ok(Self {
            path: path.to_path_buf(),
            connection,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn diagnostics(&self) -> anyhow::Result<SettlementStoreDiagnostics> {
        let journal_mode = self
            .connection
            .pragma_query_value(None, "journal_mode", |row| row.get(0))?;
        let foreign_keys = self
            .connection
            .pragma_query_value(None, "foreign_keys", |row| row.get::<_, i64>(0))?
            == 1;
        Ok(SettlementStoreDiagnostics {
            journal_mode,
            foreign_keys,
            quick_check: "deferred".to_string(),
        })
    }

    pub fn integrity_check(&self) -> anyhow::Result<String> {
        let quick_check: String = self
            .connection
            .pragma_query_value(None, "quick_check", |row| row.get(0))
            .context("failed to run settlement database quick_check")?;
        ensure!(
            quick_check.eq_ignore_ascii_case("ok"),
            "settlement database quick_check failed: {quick_check}"
        );
        Ok(quick_check)
    }

    /// Remove only terminal, acknowledged settlement history older than the
    /// supplied cutoff. The caller runs this from a background maintenance
    /// connection so the live settlement connection never waits on cleanup.
    pub fn cleanup_acknowledged_before(
        &mut self,
        cutoff_ms: i64,
        batch_size: u64,
    ) -> anyhow::Result<SettlementCleanupStats> {
        ensure!(
            cutoff_ms >= 0,
            "settlement cleanup cutoff must be non-negative"
        );
        ensure!(batch_size > 0, "settlement cleanup batch must be positive");
        let retention_index_count: u64 = self.connection.query_row(
            "SELECT COUNT(*)
             FROM sqlite_master
             WHERE type = 'index'
               AND name IN (
                   'settlement_results_acknowledged_at',
                   'settlement_shadow_compared_at',
                   'settlement_delivery_attempts_settlement_id',
                   'settlement_trace_events_settlement_id'
               )",
            [],
            |row| row.get(0),
        )?;
        if retention_index_count != 4 {
            return Ok(SettlementCleanupStats {
                skipped_missing_indexes: true,
                ..SettlementCleanupStats::default()
            });
        }
        let batch_size =
            i64::try_from(batch_size).context("settlement cleanup batch is too large")?;
        let transaction = match self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
        {
            Ok(transaction) => transaction,
            Err(error) if is_busy_error(&error) => {
                return Ok(SettlementCleanupStats {
                    skipped_busy: true,
                    ..SettlementCleanupStats::default()
                });
            }
            Err(error) => return Err(error.into()),
        };
        let shadow_comparisons_deleted = transaction.execute(
            "DELETE FROM settlement_shadow_comparisons
             WHERE comparison_id IN (
                 SELECT comparison_id
                 FROM settlement_shadow_comparisons
                 WHERE compared_at_ms < ?1
                 ORDER BY compared_at_ms, comparison_id
                 LIMIT ?2
             )",
            params![cutoff_ms, batch_size],
        )? as u64;
        let tasks_deleted = transaction.execute(
            "DELETE FROM settlement_tasks
             WHERE settlement_id IN (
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
                   LIMIT ?2
               )",
            params![cutoff_ms, batch_size],
        )? as u64;
        transaction.commit()?;
        let checkpoint_attempted = self
            .connection
            .query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |_| Ok(()))
            .is_ok();
        let batch_size = batch_size as u64;
        Ok(SettlementCleanupStats {
            tasks_deleted,
            shadow_comparisons_deleted,
            more_remaining: tasks_deleted == batch_size || shadow_comparisons_deleted == batch_size,
            skipped_missing_indexes: false,
            checkpoint_attempted,
            skipped_busy: false,
        })
    }

    pub fn register(
        &mut self,
        draft: &SettlementTaskDraft,
        now_ms: i64,
    ) -> anyhow::Result<Registration> {
        draft.validate()?;
        ensure!(now_ms >= 0, "registration timestamp is negative");
        let payload_json = serde_json::to_string(&draft.payload_json)?;
        let transaction = self.connection.transaction()?;
        if let Some(existing) = select_task(
            &transaction,
            "SELECT * FROM settlement_tasks WHERE settlement_id = ?1",
            [draft.settlement_id.as_str()],
        )? {
            ensure!(
                same_registration_contract(&existing, draft, &payload_json),
                "conflicting duplicate settlement registration for {}",
                draft.settlement_id
            );
            transaction.commit()?;
            return Ok(Registration {
                inserted: false,
                task: existing,
            });
        }

        transaction.execute(
            "
            INSERT INTO settlement_tasks (
                settlement_id, trace_id, lane, adapter_version, payload_version,
                payload_json, target_ts_ms, max_lag_ms, price_protocol,
                track_extrema, state, created_at_ms, updated_at_ms
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?12)
            ",
            params![
                draft.settlement_id.as_str(),
                draft.trace_id,
                draft.lane.as_str(),
                draft.adapter_version,
                draft.payload_version,
                payload_json,
                draft.target_ts_ms,
                draft.max_lag_ms,
                draft.price_protocol,
                draft.track_extrema,
                SettlementState::Registered.as_str(),
                now_ms,
            ],
        )?;
        transaction.execute(
            "INSERT INTO settlement_price_paths (settlement_id) VALUES (?1)",
            [draft.settlement_id.as_str()],
        )?;
        insert_trace(
            &transaction,
            &draft.settlement_id,
            &draft.trace_id,
            "registered",
            None,
            Some(SettlementState::Registered),
            now_ms,
            &serde_json::json!({"target_ts_ms": draft.target_ts_ms}),
        )?;
        transaction.execute(
            "
            UPDATE settlement_tasks
            SET state = ?1, updated_at_ms = ?2
            WHERE settlement_id = ?3
            ",
            params![
                SettlementState::Armed.as_str(),
                now_ms,
                draft.settlement_id.as_str()
            ],
        )?;
        insert_trace(
            &transaction,
            &draft.settlement_id,
            &draft.trace_id,
            "armed",
            Some(SettlementState::Registered),
            Some(SettlementState::Armed),
            now_ms,
            &serde_json::json!({}),
        )?;
        transaction.commit()?;

        let task = self
            .task(&draft.settlement_id)?
            .context("registered settlement task disappeared")?;
        Ok(Registration {
            inserted: true,
            task,
        })
    }

    pub fn task(
        &self,
        settlement_id: &SettlementId,
    ) -> anyhow::Result<Option<StoredSettlementTask>> {
        select_task(
            &self.connection,
            "SELECT * FROM settlement_tasks WHERE settlement_id = ?1",
            [settlement_id.as_str()],
        )
    }

    pub fn nonterminal_tasks(&self) -> anyhow::Result<Vec<StoredSettlementTask>> {
        let mut statement = self.connection.prepare(
            "
            SELECT * FROM settlement_tasks
            WHERE state NOT IN ('acknowledged', 'quarantined')
            ORDER BY target_ts_ms, settlement_id
            ",
        )?;
        let tasks = statement
            .query_map([], task_from_row)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(tasks)
    }

    pub fn trace(&self, id: &str) -> anyhow::Result<Vec<SettlementTraceEvent>> {
        let mut statement = self.connection.prepare(
            "
            SELECT sequence, settlement_id, trace_id, event_type, from_state,
                   to_state, event_ts_ms, detail_json
            FROM settlement_trace_events
            WHERE settlement_id = ?1 OR trace_id = ?1
            ORDER BY sequence
            ",
        )?;
        let events = statement
            .query_map([id], trace_from_row)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(events)
    }

    pub fn evidence(
        &self,
        settlement_id: &SettlementId,
    ) -> anyhow::Result<Option<SettlementEvidence>> {
        Ok(self
            .connection
            .query_row(
                "
                SELECT evidence_json
                FROM settlement_evidence
                WHERE settlement_id = ?1
                ",
                [settlement_id.as_str()],
                |row| {
                    parse_sql(row.get::<_, String>(0)?, |value| {
                        Ok(serde_json::from_str(&value)?)
                    })
                },
            )
            .optional()?)
    }

    pub fn result(
        &self,
        settlement_id: &SettlementId,
    ) -> anyhow::Result<Option<StoredSettlementResult>> {
        Ok(self
            .connection
            .query_row(
                "
                SELECT settlement_id, result_version, result_json,
                       created_at_ms, acknowledged_at_ms
                FROM settlement_results
                WHERE settlement_id = ?1
                ",
                [settlement_id.as_str()],
                result_from_row,
            )
            .optional()?)
    }

    pub fn delivery_attempt_count(&self, settlement_id: &SettlementId) -> anyhow::Result<u64> {
        let count = self.connection.query_row(
            "
            SELECT COUNT(*)
            FROM settlement_delivery_attempts
            WHERE settlement_id = ?1
            ",
            [settlement_id.as_str()],
            |row| row.get(0),
        )?;
        Ok(count)
    }

    pub(super) fn health_counts(&self, now_ms: i64) -> anyhow::Result<SettlementHealthCounts> {
        let pending = self.connection.query_row(
            "
            SELECT COUNT(*)
            FROM settlement_tasks
            WHERE state IN ('registered', 'armed', 'due')
            ",
            [],
            |row| row.get(0),
        )?;
        let overdue = self.connection.query_row(
            "
            SELECT COUNT(*)
            FROM settlement_tasks
            WHERE state IN ('registered', 'armed', 'due') AND target_ts_ms < ?1
            ",
            [now_ms],
            |row| row.get(0),
        )?;
        let retryable_error = self.connection.query_row(
            "SELECT COUNT(*) FROM settlement_tasks WHERE state = 'retryable_error'",
            [],
            |row| row.get(0),
        )?;
        let quarantined = self.connection.query_row(
            "SELECT COUNT(*) FROM settlement_tasks WHERE state = 'quarantined'",
            [],
            |row| row.get(0),
        )?;
        let has_unacknowledged_index: bool = self.connection.query_row(
            "SELECT EXISTS(
                 SELECT 1 FROM sqlite_master
                 WHERE type = 'index'
                   AND name = 'settlement_results_unacknowledged'
             )",
            [],
            |row| row.get(0),
        )?;
        let unacknowledged = if has_unacknowledged_index {
            Some(self.connection.query_row(
                "
                SELECT COUNT(*)
                FROM settlement_results
                WHERE acknowledged_at_ms IS NULL
                ",
                [],
                |row| row.get(0),
            )?)
        } else {
            None
        };
        Ok(SettlementHealthCounts {
            pending,
            overdue,
            retryable_error,
            quarantined,
            unacknowledged,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn insert_shadow_comparison(
        &mut self,
        settlement_id: &SettlementId,
        lane: SettlementLane,
        compared_at_ms: i64,
        legacy_json: &serde_json::Value,
        kernel_json: &serde_json::Value,
        diff_json: &serde_json::Value,
    ) -> anyhow::Result<SettlementShadowComparison> {
        let matched = diff_json.as_object().is_some_and(serde_json::Map::is_empty);
        self.connection.execute(
            "
            INSERT INTO settlement_shadow_comparisons (
                settlement_id, lane, compared_at_ms, matched,
                legacy_json, kernel_json, diff_json
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
            ",
            params![
                settlement_id.as_str(),
                lane.as_str(),
                compared_at_ms,
                matched,
                serde_json::to_string(legacy_json)?,
                serde_json::to_string(kernel_json)?,
                serde_json::to_string(diff_json)?,
            ],
        )?;
        let comparison_id = self.connection.last_insert_rowid();
        Ok(SettlementShadowComparison {
            comparison_id,
            settlement_id: settlement_id.clone(),
            lane,
            compared_at_ms,
            matched,
            legacy_json: legacy_json.clone(),
            kernel_json: kernel_json.clone(),
            diff_json: diff_json.clone(),
        })
    }

    pub fn shadow_comparisons(&self, id: &str) -> anyhow::Result<Vec<SettlementShadowComparison>> {
        let mut statement = self.connection.prepare(
            "
            SELECT comparison_id, settlement_id, lane, compared_at_ms, matched,
                   legacy_json, kernel_json, diff_json
            FROM settlement_shadow_comparisons
            WHERE settlement_id = ?1
            ORDER BY comparison_id
            ",
        )?;
        Ok(statement
            .query_map([id], shadow_comparison_from_row)?
            .collect::<Result<Vec<_>, _>>()?)
    }

    pub(super) fn tasks_without_result_due(
        &self,
        now_ms: i64,
    ) -> anyhow::Result<Vec<(StoredSettlementTask, SettlementEvidence)>> {
        let mut statement = self.connection.prepare(
            "
            SELECT settlement_id
            FROM settlement_tasks
            WHERE (
                state IN ('resolved', 'invalid_late')
                OR (state = 'retryable_error' AND next_retry_ts_ms <= ?1)
            )
            AND NOT EXISTS (
                SELECT 1 FROM settlement_results
                WHERE settlement_results.settlement_id = settlement_tasks.settlement_id
            )
            ORDER BY target_ts_ms, settlement_id
            ",
        )?;
        let ids = statement
            .query_map([now_ms], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        ids.into_iter()
            .map(|value| {
                let settlement_id = SettlementId::parse(value)?;
                let task = self
                    .task(&settlement_id)?
                    .context("settlement task disappeared while loading resolver work")?;
                let evidence = self
                    .evidence(&settlement_id)?
                    .context("resolved settlement has no evidence")?;
                Ok((task, evidence))
            })
            .collect()
    }

    pub(super) fn persist_result(
        &mut self,
        settlement_id: &SettlementId,
        result_version: &str,
        result_json: &serde_json::Value,
        now_ms: i64,
    ) -> anyhow::Result<StoredSettlementResult> {
        let serialized = serde_json::to_string(result_json)?;
        let transaction = self.connection.transaction()?;
        let existing = transaction
            .query_row(
                "
                SELECT settlement_id, result_version, result_json,
                       created_at_ms, acknowledged_at_ms
                FROM settlement_results
                WHERE settlement_id = ?1
                ",
                [settlement_id.as_str()],
                result_from_row,
            )
            .optional()?;
        if let Some(existing) = existing {
            ensure!(
                existing.result_version == result_version
                    && serde_json::to_string(&existing.result_json)? == serialized,
                "conflicting immutable settlement result for {settlement_id}"
            );
            transaction.commit()?;
            return Ok(existing);
        }
        transaction.execute(
            "
            INSERT INTO settlement_results (
                settlement_id, result_version, result_json, created_at_ms
            ) VALUES (?1, ?2, ?3, ?4)
            ",
            params![settlement_id.as_str(), result_version, serialized, now_ms],
        )?;
        let task = select_task(
            &transaction,
            "SELECT * FROM settlement_tasks WHERE settlement_id = ?1",
            [settlement_id.as_str()],
        )?
        .context("settlement task disappeared while storing result")?;
        insert_trace(
            &transaction,
            settlement_id,
            &task.trace_id,
            "result_persisted",
            Some(task.state),
            Some(task.state),
            now_ms,
            &serde_json::json!({"result_version": result_version}),
        )?;
        transaction.commit()?;
        self.result(settlement_id)?
            .context("persisted settlement result disappeared")
    }

    pub(super) fn unacknowledged_results_due(
        &self,
        now_ms: i64,
    ) -> anyhow::Result<Vec<(StoredSettlementTask, StoredSettlementResult)>> {
        let mut statement = self.connection.prepare(
            "
            SELECT settlement_tasks.settlement_id
            FROM settlement_tasks
            JOIN settlement_results USING (settlement_id)
            WHERE settlement_results.acknowledged_at_ms IS NULL
              AND (
                  settlement_tasks.state IN ('resolved', 'invalid_late')
                  OR (
                      settlement_tasks.state = 'retryable_error'
                      AND settlement_tasks.next_retry_ts_ms <= ?1
                  )
              )
            ORDER BY settlement_results.created_at_ms, settlement_tasks.settlement_id
            ",
        )?;
        let ids = statement
            .query_map([now_ms], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        ids.into_iter()
            .map(|value| {
                let settlement_id = SettlementId::parse(value)?;
                let task = self
                    .task(&settlement_id)?
                    .context("settlement task disappeared while loading delivery work")?;
                let result = self
                    .result(&settlement_id)?
                    .context("settlement result disappeared while loading delivery work")?;
                Ok((task, result))
            })
            .collect()
    }

    pub(super) fn record_delivery_success(
        &mut self,
        settlement_id: &SettlementId,
        now_ms: i64,
        receipt: &DeliveryReceipt,
    ) -> anyhow::Result<()> {
        let transaction = self.connection.transaction()?;
        let task = select_task(
            &transaction,
            "SELECT * FROM settlement_tasks WHERE settlement_id = ?1",
            [settlement_id.as_str()],
        )?
        .context("settlement task disappeared while acknowledging delivery")?;
        transaction.execute(
            "
            INSERT INTO settlement_delivery_attempts (
                settlement_id, attempted_at_ms, succeeded, error
            ) VALUES (?1, ?2, 1, NULL)
            ",
            params![settlement_id.as_str(), now_ms],
        )?;
        transition_task(
            &transaction,
            &task,
            SettlementState::Delivered,
            now_ms,
            "delivered",
            &serde_json::json!({"already_present": receipt.already_present}),
        )?;
        let delivered = StoredSettlementTask {
            state: SettlementState::Delivered,
            ..task
        };
        transition_task(
            &transaction,
            &delivered,
            SettlementState::Acknowledged,
            now_ms,
            "acknowledged",
            &serde_json::json!({}),
        )?;
        transaction.execute(
            "
            UPDATE settlement_results
            SET acknowledged_at_ms = ?1
            WHERE settlement_id = ?2 AND acknowledged_at_ms IS NULL
            ",
            params![now_ms, settlement_id.as_str()],
        )?;
        transaction.commit()?;
        Ok(())
    }

    pub(super) fn record_delivery_failure(
        &mut self,
        settlement_id: &SettlementId,
        now_ms: i64,
        next_retry_ts_ms: i64,
        error: &str,
    ) -> anyhow::Result<()> {
        let transaction = self.connection.transaction()?;
        transaction.execute(
            "
            INSERT INTO settlement_delivery_attempts (
                settlement_id, attempted_at_ms, succeeded, error
            ) VALUES (?1, ?2, 0, ?3)
            ",
            params![settlement_id.as_str(), now_ms, error],
        )?;
        record_retryable_error_in_transaction(
            &transaction,
            settlement_id,
            now_ms,
            next_retry_ts_ms,
            error,
            "delivery_retry_scheduled",
        )?;
        transaction.commit()?;
        Ok(())
    }

    pub(super) fn record_retryable_error(
        &mut self,
        settlement_id: &SettlementId,
        now_ms: i64,
        next_retry_ts_ms: i64,
        error: &str,
        event_type: &str,
    ) -> anyhow::Result<()> {
        let transaction = self.connection.transaction()?;
        record_retryable_error_in_transaction(
            &transaction,
            settlement_id,
            now_ms,
            next_retry_ts_ms,
            error,
            event_type,
        )?;
        transaction.commit()?;
        Ok(())
    }

    pub(super) fn quarantine(
        &mut self,
        settlement_id: &SettlementId,
        now_ms: i64,
        reason: &str,
    ) -> anyhow::Result<()> {
        let transaction = self.connection.transaction()?;
        let task = select_task(
            &transaction,
            "SELECT * FROM settlement_tasks WHERE settlement_id = ?1",
            [settlement_id.as_str()],
        )?
        .context("settlement task disappeared while quarantining")?;
        ensure!(
            task.state.can_transition_to(SettlementState::Quarantined),
            "cannot quarantine settlement task {} from {}",
            settlement_id,
            task.state.as_str()
        );
        transaction.execute(
            "
            UPDATE settlement_tasks
            SET state = 'quarantined', last_error = ?1,
                next_retry_ts_ms = NULL, updated_at_ms = ?2
            WHERE settlement_id = ?3
            ",
            params![reason, now_ms, settlement_id.as_str()],
        )?;
        insert_trace(
            &transaction,
            settlement_id,
            &task.trace_id,
            "quarantined",
            Some(task.state),
            Some(SettlementState::Quarantined),
            now_ms,
            &serde_json::json!({"reason": reason}),
        )?;
        transaction.commit()?;
        Ok(())
    }

    pub(super) fn observe_trades(
        &mut self,
        trades: &[SettlementTrade],
    ) -> anyhow::Result<Vec<SettlementEvidence>> {
        let transaction = self.connection.transaction()?;
        let mut resolved = Vec::new();
        for trade in trades {
            transaction.execute(
                "
                UPDATE settlement_price_paths
                SET
                    high_price = CASE
                        WHEN high_price IS NULL OR ?1 > high_price THEN ?1
                        ELSE high_price
                    END,
                    high_ts_ms = CASE
                        WHEN high_price IS NULL OR ?1 > high_price THEN ?2
                        ELSE high_ts_ms
                    END,
                    low_price = CASE
                        WHEN low_price IS NULL OR ?1 < low_price THEN ?1
                        ELSE low_price
                    END,
                    low_ts_ms = CASE
                        WHEN low_price IS NULL OR ?1 < low_price THEN ?2
                        ELSE low_ts_ms
                    END
                WHERE settlement_id IN (
                    SELECT settlement_id
                    FROM settlement_tasks
                    WHERE state = 'armed'
                      AND track_extrema = 1
                      AND created_at_ms <= ?2
                )
                ",
                params![trade.price, trade.event_ts_ms],
            )?;
            let tasks = {
                let mut statement = transaction.prepare(
                    "
                    SELECT * FROM settlement_tasks
                    WHERE state = 'armed'
                      AND created_at_ms <= ?1
                      AND target_ts_ms <= ?1
                    ORDER BY target_ts_ms, settlement_id
                    ",
                )?;
                statement
                    .query_map([trade.event_ts_ms], task_from_row)?
                    .collect::<Result<Vec<_>, _>>()?
            };
            for task in tasks {
                resolved.push(resolve_due_task(&transaction, &task, trade)?);
            }
        }
        transaction.commit()?;
        Ok(resolved)
    }
}

fn resolve_due_task(
    transaction: &Transaction<'_>,
    task: &StoredSettlementTask,
    trade: &SettlementTrade,
) -> anyhow::Result<SettlementEvidence> {
    transition_task(
        transaction,
        task,
        SettlementState::Due,
        trade.event_ts_ms,
        "due",
        &serde_json::json!({
            "aggregate_trade_id": trade.aggregate_trade_id,
            "actual_ts_ms": trade.event_ts_ms,
        }),
    )?;
    let (high_price, high_ts_ms, low_price, low_ts_ms) = transaction.query_row(
        "
        SELECT high_price, high_ts_ms, low_price, low_ts_ms
        FROM settlement_price_paths
        WHERE settlement_id = ?1
        ",
        [task.settlement_id.as_str()],
        |row| {
            Ok((
                row.get::<_, Option<f64>>(0)?,
                row.get::<_, Option<i64>>(1)?,
                row.get::<_, Option<f64>>(2)?,
                row.get::<_, Option<i64>>(3)?,
            ))
        },
    )?;
    let lag_ms = trade.event_ts_ms.saturating_sub(task.target_ts_ms);
    let timely = lag_ms <= task.max_lag_ms;
    let evidence = SettlementEvidence {
        settlement_id: task.settlement_id.clone(),
        aggregate_trade_id: trade.aggregate_trade_id,
        source: trade.source.clone(),
        target_ts_ms: task.target_ts_ms,
        actual_ts_ms: trade.event_ts_ms,
        price: trade.price,
        lag_ms,
        timely,
        aggressive_buy: trade.aggressive_buy,
        high_price,
        high_ts_ms,
        low_price,
        low_ts_ms,
    };
    transaction.execute(
        "
        INSERT INTO settlement_evidence (
            settlement_id, aggregate_trade_id, source, target_ts_ms,
            actual_ts_ms, price, lag_ms, timely, evidence_json
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
        ",
        params![
            task.settlement_id.as_str(),
            trade.aggregate_trade_id,
            trade.source,
            task.target_ts_ms,
            trade.event_ts_ms,
            trade.price,
            lag_ms,
            timely,
            serde_json::to_string(&evidence)?,
        ],
    )?;
    let final_state = if timely {
        SettlementState::Resolved
    } else {
        SettlementState::InvalidLate
    };
    transition_task_from(
        transaction,
        task,
        SettlementState::Due,
        final_state,
        trade.event_ts_ms,
        final_state.as_str(),
        &serde_json::json!({
            "aggregate_trade_id": trade.aggregate_trade_id,
            "price": trade.price,
            "source": trade.source,
            "lag_ms": lag_ms,
            "timely": timely,
        }),
    )?;
    Ok(evidence)
}

fn select_task<P>(
    connection: &Connection,
    sql: &str,
    parameters: P,
) -> anyhow::Result<Option<StoredSettlementTask>>
where
    P: rusqlite::Params,
{
    Ok(connection
        .prepare(sql)?
        .query_row(parameters, task_from_row)
        .optional()?)
}

fn same_registration_contract(
    existing: &StoredSettlementTask,
    draft: &SettlementTaskDraft,
    payload_json: &str,
) -> bool {
    existing.trace_id == draft.trace_id
        && existing.lane == draft.lane
        && existing.adapter_version == draft.adapter_version
        && existing.payload_version == draft.payload_version
        && serde_json::from_str::<serde_json::Value>(payload_json)
            .ok()
            .as_ref()
            == Some(&existing.payload_json)
        && existing.target_ts_ms == draft.target_ts_ms
        && existing.max_lag_ms == draft.max_lag_ms
        && existing.price_protocol == draft.price_protocol
        && existing.track_extrema == draft.track_extrema
}

fn insert_trace(
    transaction: &Transaction<'_>,
    settlement_id: &SettlementId,
    trace_id: &str,
    event_type: &str,
    from_state: Option<SettlementState>,
    to_state: Option<SettlementState>,
    event_ts_ms: i64,
    detail_json: &serde_json::Value,
) -> anyhow::Result<()> {
    transaction.execute(
        "
        INSERT INTO settlement_trace_events (
            settlement_id, trace_id, event_type, from_state, to_state,
            event_ts_ms, detail_json
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
        ",
        params![
            settlement_id.as_str(),
            trace_id,
            event_type,
            from_state.map(SettlementState::as_str),
            to_state.map(SettlementState::as_str),
            event_ts_ms,
            serde_json::to_string(detail_json)?,
        ],
    )?;
    Ok(())
}

fn transition_task(
    transaction: &Transaction<'_>,
    task: &StoredSettlementTask,
    next_state: SettlementState,
    event_ts_ms: i64,
    event_type: &str,
    detail_json: &serde_json::Value,
) -> anyhow::Result<()> {
    transition_task_from(
        transaction,
        task,
        task.state,
        next_state,
        event_ts_ms,
        event_type,
        detail_json,
    )
}

#[allow(clippy::too_many_arguments)]
fn transition_task_from(
    transaction: &Transaction<'_>,
    task: &StoredSettlementTask,
    from_state: SettlementState,
    next_state: SettlementState,
    event_ts_ms: i64,
    event_type: &str,
    detail_json: &serde_json::Value,
) -> anyhow::Result<()> {
    ensure!(
        from_state.can_transition_to(next_state),
        "invalid settlement transition {} -> {}",
        from_state.as_str(),
        next_state.as_str()
    );
    let updated = transaction.execute(
        "
        UPDATE settlement_tasks
        SET state = ?1, updated_at_ms = ?2
        WHERE settlement_id = ?3 AND state = ?4
        ",
        params![
            next_state.as_str(),
            event_ts_ms,
            task.settlement_id.as_str(),
            from_state.as_str(),
        ],
    )?;
    ensure!(
        updated == 1,
        "settlement task {} changed concurrently",
        task.settlement_id
    );
    insert_trace(
        transaction,
        &task.settlement_id,
        &task.trace_id,
        event_type,
        Some(from_state),
        Some(next_state),
        event_ts_ms,
        detail_json,
    )
}

fn task_from_row(row: &Row<'_>) -> rusqlite::Result<StoredSettlementTask> {
    Ok(StoredSettlementTask {
        settlement_id: parse_sql(row.get::<_, String>("settlement_id")?, SettlementId::parse)?,
        trace_id: row.get("trace_id")?,
        lane: parse_sql(row.get::<_, String>("lane")?, |value| {
            SettlementLane::parse(&value)
        })?,
        adapter_version: row.get("adapter_version")?,
        payload_version: row.get("payload_version")?,
        payload_json: parse_sql(row.get::<_, String>("payload_json")?, |value| {
            Ok(serde_json::from_str(&value)?)
        })?,
        target_ts_ms: row.get("target_ts_ms")?,
        max_lag_ms: row.get("max_lag_ms")?,
        price_protocol: row.get("price_protocol")?,
        track_extrema: row.get("track_extrema")?,
        state: parse_sql(row.get::<_, String>("state")?, |value| {
            SettlementState::parse(&value)
        })?,
        retry_count: row.get("retry_count")?,
        next_retry_ts_ms: row.get("next_retry_ts_ms")?,
        last_error: row.get("last_error")?,
        created_at_ms: row.get("created_at_ms")?,
        updated_at_ms: row.get("updated_at_ms")?,
    })
}

fn trace_from_row(row: &Row<'_>) -> rusqlite::Result<SettlementTraceEvent> {
    Ok(SettlementTraceEvent {
        sequence: row.get("sequence")?,
        settlement_id: parse_sql(row.get::<_, String>("settlement_id")?, SettlementId::parse)?,
        trace_id: row.get("trace_id")?,
        event_type: row.get("event_type")?,
        from_state: row
            .get::<_, Option<String>>("from_state")?
            .map(|value| parse_sql(value, |value| SettlementState::parse(&value)))
            .transpose()?,
        to_state: row
            .get::<_, Option<String>>("to_state")?
            .map(|value| parse_sql(value, |value| SettlementState::parse(&value)))
            .transpose()?,
        event_ts_ms: row.get("event_ts_ms")?,
        detail_json: parse_sql(row.get::<_, String>("detail_json")?, |value| {
            Ok(serde_json::from_str(&value)?)
        })?,
    })
}

fn result_from_row(row: &Row<'_>) -> rusqlite::Result<StoredSettlementResult> {
    Ok(StoredSettlementResult {
        settlement_id: parse_sql(row.get::<_, String>("settlement_id")?, SettlementId::parse)?,
        result_version: row.get("result_version")?,
        result_json: parse_sql(row.get::<_, String>("result_json")?, |value| {
            Ok(serde_json::from_str(&value)?)
        })?,
        created_at_ms: row.get("created_at_ms")?,
        acknowledged_at_ms: row.get("acknowledged_at_ms")?,
    })
}

fn shadow_comparison_from_row(row: &Row<'_>) -> rusqlite::Result<SettlementShadowComparison> {
    Ok(SettlementShadowComparison {
        comparison_id: row.get("comparison_id")?,
        settlement_id: parse_sql(row.get::<_, String>("settlement_id")?, SettlementId::parse)?,
        lane: parse_sql(row.get::<_, String>("lane")?, |value| {
            SettlementLane::parse(&value)
        })?,
        compared_at_ms: row.get("compared_at_ms")?,
        matched: row.get("matched")?,
        legacy_json: parse_sql(row.get::<_, String>("legacy_json")?, |value| {
            Ok(serde_json::from_str(&value)?)
        })?,
        kernel_json: parse_sql(row.get::<_, String>("kernel_json")?, |value| {
            Ok(serde_json::from_str(&value)?)
        })?,
        diff_json: parse_sql(row.get::<_, String>("diff_json")?, |value| {
            Ok(serde_json::from_str(&value)?)
        })?,
    })
}

fn record_retryable_error_in_transaction(
    transaction: &Transaction<'_>,
    settlement_id: &SettlementId,
    now_ms: i64,
    next_retry_ts_ms: i64,
    error: &str,
    event_type: &str,
) -> anyhow::Result<()> {
    let task = select_task(
        transaction,
        "SELECT * FROM settlement_tasks WHERE settlement_id = ?1",
        [settlement_id.as_str()],
    )?
    .context("settlement task disappeared while scheduling retry")?;
    ensure!(
        task.state == SettlementState::RetryableError
            || task
                .state
                .can_transition_to(SettlementState::RetryableError),
        "cannot retry settlement task {} from {}",
        settlement_id,
        task.state.as_str()
    );
    transaction.execute(
        "
        UPDATE settlement_tasks
        SET state = 'retryable_error', retry_count = retry_count + 1,
            next_retry_ts_ms = ?1, last_error = ?2, updated_at_ms = ?3
        WHERE settlement_id = ?4
        ",
        params![next_retry_ts_ms, error, now_ms, settlement_id.as_str()],
    )?;
    insert_trace(
        transaction,
        settlement_id,
        &task.trace_id,
        event_type,
        Some(task.state),
        Some(SettlementState::RetryableError),
        now_ms,
        &serde_json::json!({
            "error": error,
            "next_retry_ts_ms": next_retry_ts_ms,
            "retry_count": task.retry_count + 1,
        }),
    )
}

fn parse_sql<T>(
    value: String,
    parser: impl FnOnce(String) -> anyhow::Result<T>,
) -> rusqlite::Result<T> {
    parser(value).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(
            0,
            rusqlite::types::Type::Text,
            Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                error.to_string(),
            )),
        )
    })
}

fn is_busy_error(error: &rusqlite::Error) -> bool {
    matches!(
        error,
        rusqlite::Error::SqliteFailure(code, _)
            if matches!(code.code, ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked)
    )
}
