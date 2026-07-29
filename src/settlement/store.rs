use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, ensure};
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};

use super::{SettlementId, SettlementState, SettlementTaskDraft, schema};
use crate::config::SettlementLane;

#[derive(Debug, Clone, PartialEq)]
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

#[derive(Debug, Clone, PartialEq)]
pub struct Registration {
    pub inserted: bool,
    pub task: StoredSettlementTask,
}

#[derive(Debug, Clone, PartialEq)]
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
        let quick_check = self
            .connection
            .pragma_query_value(None, "quick_check", |row| row.get(0))?;
        Ok(SettlementStoreDiagnostics {
            journal_mode,
            foreign_keys,
            quick_check,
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
            draft,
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
            draft,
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
        && serde_json::to_string(&existing.payload_json)
            .ok()
            .as_deref()
            == Some(payload_json)
        && existing.target_ts_ms == draft.target_ts_ms
        && existing.max_lag_ms == draft.max_lag_ms
        && existing.price_protocol == draft.price_protocol
        && existing.track_extrema == draft.track_extrema
}

fn insert_trace(
    transaction: &Transaction<'_>,
    draft: &SettlementTaskDraft,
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
            draft.settlement_id.as_str(),
            draft.trace_id,
            event_type,
            from_state.map(SettlementState::as_str),
            to_state.map(SettlementState::as_str),
            event_ts_ms,
            serde_json::to_string(detail_json)?,
        ],
    )?;
    Ok(())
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
