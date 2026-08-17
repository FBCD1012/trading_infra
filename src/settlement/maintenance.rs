use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, ensure};
use rusqlite::{Connection, OpenFlags};

const RETENTION_INDEXES: [(&str, &str); 4] = [
    (
        "settlement_results_acknowledged_at",
        "CREATE INDEX settlement_results_acknowledged_at
         ON settlement_results(acknowledged_at_ms, settlement_id)
         WHERE acknowledged_at_ms IS NOT NULL",
    ),
    (
        "settlement_shadow_compared_at",
        "CREATE INDEX settlement_shadow_compared_at
         ON settlement_shadow_comparisons(compared_at_ms, comparison_id)",
    ),
    (
        "settlement_delivery_attempts_settlement_id",
        "CREATE INDEX settlement_delivery_attempts_settlement_id
         ON settlement_delivery_attempts(settlement_id, attempt_id)",
    ),
    (
        "settlement_trace_events_settlement_id",
        "CREATE INDEX settlement_trace_events_settlement_id
         ON settlement_trace_events(settlement_id, sequence)",
    ),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettlementIndexPreparation {
    pub created: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SettlementCheckpoint {
    pub busy_frames: u64,
    pub log_frames: u64,
    pub checkpointed_frames: u64,
}

pub struct SettlementMaintenance {
    path: PathBuf,
    connection: Connection,
    compaction_was_run: bool,
}

impl SettlementMaintenance {
    pub fn open(path: impl AsRef<Path>, busy_timeout_ms: u64) -> anyhow::Result<Self> {
        let path = path.as_ref();
        ensure!(
            path.is_file(),
            "settlement database does not exist: {}",
            path.display()
        );
        let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)
            .with_context(|| format!("failed to open settlement database {}", path.display()))?;
        connection.busy_timeout(Duration::from_millis(busy_timeout_ms))?;
        connection.pragma_update(None, "foreign_keys", "ON")?;
        connection
            .execute_batch("BEGIN IMMEDIATE; ROLLBACK;")
            .context("settlement database has an active writer; stop live services first")?;
        Ok(Self {
            path: path.to_path_buf(),
            connection,
            compaction_was_run: false,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn prepare_indexes(&mut self) -> anyhow::Result<SettlementIndexPreparation> {
        let mut created = Vec::new();
        for (name, sql) in RETENTION_INDEXES {
            let existed: bool = self.connection.query_row(
                "SELECT EXISTS(
                     SELECT 1 FROM sqlite_master
                     WHERE type = 'index' AND name = ?1
                 )",
                [name],
                |row| row.get(0),
            )?;
            if !existed {
                self.connection
                    .execute(sql, [])
                    .with_context(|| format!("failed to create settlement index {name}"))?;
                created.push(name.to_string());
            }
        }
        Ok(SettlementIndexPreparation { created })
    }

    pub fn integrity_check(&self) -> anyhow::Result<String> {
        let quick_check: String = self
            .connection
            .pragma_query_value(None, "quick_check", |row| row.get(0))
            .context("failed to run offline settlement quick_check")?;
        ensure!(
            quick_check.eq_ignore_ascii_case("ok"),
            "settlement database quick_check failed: {quick_check}"
        );
        Ok(quick_check)
    }

    pub fn checkpoint(&self) -> anyhow::Result<SettlementCheckpoint> {
        self.connection
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
                Ok(SettlementCheckpoint {
                    busy_frames: row.get(0)?,
                    log_frames: row.get(1)?,
                    checkpointed_frames: row.get(2)?,
                })
            })
            .context("failed to checkpoint settlement WAL")
    }

    pub fn compact(&mut self) -> anyhow::Result<()> {
        self.connection
            .execute_batch("VACUUM")
            .context("failed to compact settlement database")?;
        self.compaction_was_run = true;
        Ok(())
    }

    pub const fn compaction_was_run(&self) -> bool {
        self.compaction_was_run
    }
}
