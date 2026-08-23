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

mod operations;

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
