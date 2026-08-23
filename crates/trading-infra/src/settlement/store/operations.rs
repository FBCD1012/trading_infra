use super::*;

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

    pub(in crate::settlement) fn health_counts(
        &self,
        now_ms: i64,
    ) -> anyhow::Result<SettlementHealthCounts> {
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
    pub(in crate::settlement) fn insert_shadow_comparison(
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

    pub(in crate::settlement) fn tasks_without_result_due(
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

    pub(in crate::settlement) fn persist_result(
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

    pub(in crate::settlement) fn unacknowledged_results_due(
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

    pub(in crate::settlement) fn record_delivery_success(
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

    pub(in crate::settlement) fn record_delivery_failure(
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

    pub(in crate::settlement) fn record_retryable_error(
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

    pub(in crate::settlement) fn quarantine(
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

    pub(in crate::settlement) fn observe_trades(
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
