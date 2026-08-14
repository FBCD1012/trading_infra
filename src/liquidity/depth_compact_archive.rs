use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, ensure};
use chrono::{Datelike, TimeZone, Timelike, Utc};
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::liquidity::microstructure::{
    DepthBehaviorSnapshotV1, DepthBehaviorWindowRow, DepthDeltaTapeRow, PriceBucketSide,
};

pub const DEPTH_COMPACT_SCHEMA_V1: &str = "depth_compact_second.v1";
const SECOND_MS: i64 = 1_000;
const HOUR_MS: i64 = 3_600_000;
const DAY_MS: i64 = 86_400_000;
const COMPACT_CSV_FIELDS: &[&str] = &[
    "schema_version",
    "symbol",
    "bucket_start_ms",
    "bucket_end_ms",
    "last_exchange_event_time_ms",
    "last_received_time_ms",
    "input_row_count",
    "distinct_update_count",
    "bid_add_qty",
    "ask_add_qty",
    "bid_cancel_qty",
    "ask_cancel_qty",
    "bid_execute_qty",
    "ask_execute_qty",
    "bid_pulling_count",
    "ask_pulling_count",
    "bid_refill_count",
    "ask_refill_count",
    "bid_add_then_cancel_qty",
    "ask_add_then_cancel_qty",
    "bid_cancel_then_refill_qty",
    "ask_cancel_then_refill_qty",
    "cancel_to_execute_ratio",
    "cancel_asymmetry",
    "max_churn_score",
    "max_vacuum_score",
    "rapid_execution_count",
    "suspected_spoof_count",
    "late_source_row_count",
    "dropped_source_row_count",
    "data_quality_flags",
];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DepthCompactSecondV1 {
    pub schema_version: String,
    pub symbol: String,
    pub bucket_start_ms: i64,
    pub bucket_end_ms: i64,
    pub last_exchange_event_time_ms: Option<i64>,
    pub last_received_time_ms: i64,
    pub input_row_count: u64,
    pub distinct_update_count: u64,
    pub bid_add_qty: f64,
    pub ask_add_qty: f64,
    pub bid_cancel_qty: f64,
    pub ask_cancel_qty: f64,
    pub bid_execute_qty: f64,
    pub ask_execute_qty: f64,
    pub bid_pulling_count: u64,
    pub ask_pulling_count: u64,
    pub bid_refill_count: u64,
    pub ask_refill_count: u64,
    pub bid_add_then_cancel_qty: f64,
    pub ask_add_then_cancel_qty: f64,
    pub bid_cancel_then_refill_qty: f64,
    pub ask_cancel_then_refill_qty: f64,
    pub cancel_to_execute_ratio: Option<f64>,
    pub cancel_asymmetry: Option<f64>,
    pub max_churn_score: f64,
    pub max_vacuum_score: f64,
    pub rapid_execution_count: u64,
    pub suspected_spoof_count: u64,
    pub late_source_row_count: u64,
    pub dropped_source_row_count: u64,
    pub data_quality_flags: Vec<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DepthSecondAccumulatorStats {
    pub emitted_seconds: u64,
    pub missing_seconds: u64,
    pub late_rows: u64,
    pub dropped_rows: u64,
}

#[derive(Debug)]
pub struct DepthSecondAccumulator {
    symbol: String,
    current: Option<DepthSecondState>,
    pending_behavior: BTreeMap<i64, DepthBehaviorWindowRow>,
    pending_late_rows: u64,
    pending_dropped_rows: u64,
    stats: DepthSecondAccumulatorStats,
}

#[derive(Debug)]
struct DepthSecondState {
    bucket_start_ms: i64,
    last_exchange_event_time_ms: Option<i64>,
    last_received_time_ms: i64,
    input_row_count: u64,
    update_ids: BTreeSet<u64>,
    bid_add_qty: f64,
    ask_add_qty: f64,
    bid_cancel_qty: f64,
    ask_cancel_qty: f64,
    bid_execute_qty: f64,
    ask_execute_qty: f64,
    bid_pulling_count: u64,
    ask_pulling_count: u64,
    bid_refill_count: u64,
    ask_refill_count: u64,
    max_churn_score: f64,
    max_vacuum_score: f64,
    execute_count: u64,
}

impl DepthSecondAccumulator {
    pub fn new(symbol: impl Into<String>) -> Self {
        Self {
            symbol: symbol.into(),
            current: None,
            pending_behavior: BTreeMap::new(),
            pending_late_rows: 0,
            pending_dropped_rows: 0,
            stats: DepthSecondAccumulatorStats::default(),
        }
    }

    pub fn stats(&self) -> DepthSecondAccumulatorStats {
        self.stats
    }

    pub fn push(
        &mut self,
        row: DepthDeltaTapeRow,
        behavior: Option<DepthBehaviorWindowRow>,
    ) -> anyhow::Result<Option<DepthCompactSecondV1>> {
        if let Some(behavior) = behavior {
            self.observe_behavior(behavior);
        }

        ensure!(
            row.symbol == self.symbol,
            "depth compact symbol mismatch: expected {}, found {}",
            self.symbol,
            row.symbol
        );
        ensure_finite_non_negative(&row)?;

        let bucket_start_ms = row.ts_ms.div_euclid(SECOND_MS) * SECOND_MS;
        let bucket_end_ms = bucket_start_ms.saturating_add(SECOND_MS);
        if row.received_time_ms > bucket_end_ms
            || row
                .exchange_event_time_ms
                .is_some_and(|value| value > bucket_end_ms)
            || row
                .transaction_time_ms
                .is_some_and(|value| value > bucket_end_ms)
        {
            self.stats.dropped_rows = self.stats.dropped_rows.saturating_add(1);
            self.pending_dropped_rows = self.pending_dropped_rows.saturating_add(1);
            anyhow::bail!(
                "depth source timestamp exceeds bucket close {bucket_end_ms} for row {}",
                row.observation_id
            );
        }

        if self
            .current
            .as_ref()
            .is_some_and(|current| bucket_start_ms < current.bucket_start_ms)
        {
            self.stats.late_rows = self.stats.late_rows.saturating_add(1);
            self.pending_late_rows = self.pending_late_rows.saturating_add(1);
            return Ok(None);
        }

        let emitted = if let Some(current_start_ms) = self
            .current
            .as_ref()
            .map(|current| current.bucket_start_ms)
            .filter(|current_start_ms| bucket_start_ms > *current_start_ms)
        {
            let elapsed_seconds = bucket_start_ms
                .saturating_sub(current_start_ms)
                .div_euclid(SECOND_MS);
            self.stats.missing_seconds = self
                .stats
                .missing_seconds
                .saturating_add(elapsed_seconds.saturating_sub(1) as u64);
            self.emit_current()
        } else {
            None
        };

        let state = self
            .current
            .get_or_insert_with(|| DepthSecondState::new(bucket_start_ms));
        state.observe(&row);
        Ok(emitted)
    }

    pub fn flush(&mut self) -> Option<DepthCompactSecondV1> {
        self.emit_current()
    }

    pub fn observe_behavior_window(&mut self, behavior: DepthBehaviorWindowRow) {
        self.observe_behavior(behavior);
    }

    fn observe_behavior(&mut self, behavior: DepthBehaviorWindowRow) {
        if behavior.window_secs != 1 {
            return;
        }
        if self
            .current
            .as_ref()
            .is_some_and(|current| behavior.window_start_ms < current.bucket_start_ms)
        {
            self.stats.late_rows = self
                .stats
                .late_rows
                .saturating_add(behavior.row_count as u64);
            self.pending_late_rows = self
                .pending_late_rows
                .saturating_add(behavior.row_count as u64);
            return;
        }
        self.pending_behavior
            .entry(behavior.window_start_ms)
            .and_modify(|existing| merge_behavior(existing, &behavior))
            .or_insert(behavior);
    }

    fn emit_current(&mut self) -> Option<DepthCompactSecondV1> {
        let current = self.current.take()?;
        let behavior = self.pending_behavior.remove(&current.bucket_start_ms);
        let late_rows = std::mem::take(&mut self.pending_late_rows);
        let dropped_rows = std::mem::take(&mut self.pending_dropped_rows);
        self.stats.emitted_seconds = self.stats.emitted_seconds.saturating_add(1);
        Some(current.finish(&self.symbol, behavior.as_ref(), late_rows, dropped_rows))
    }
}

impl DepthSecondState {
    fn new(bucket_start_ms: i64) -> Self {
        Self {
            bucket_start_ms,
            last_exchange_event_time_ms: None,
            last_received_time_ms: i64::MIN,
            input_row_count: 0,
            update_ids: BTreeSet::new(),
            bid_add_qty: 0.0,
            ask_add_qty: 0.0,
            bid_cancel_qty: 0.0,
            ask_cancel_qty: 0.0,
            bid_execute_qty: 0.0,
            ask_execute_qty: 0.0,
            bid_pulling_count: 0,
            ask_pulling_count: 0,
            bid_refill_count: 0,
            ask_refill_count: 0,
            max_churn_score: 0.0,
            max_vacuum_score: 0.0,
            execute_count: 0,
        }
    }

    fn observe(&mut self, row: &DepthDeltaTapeRow) {
        self.input_row_count = self.input_row_count.saturating_add(1);
        self.update_ids.insert(row.final_update_id);
        self.last_exchange_event_time_ms =
            match (self.last_exchange_event_time_ms, row.exchange_event_time_ms) {
                (Some(left), Some(right)) => Some(left.max(right)),
                (None, value) | (value, None) => value,
            };
        self.last_received_time_ms = self.last_received_time_ms.max(row.received_time_ms);
        match row.side {
            PriceBucketSide::Bid => {
                self.bid_add_qty += row.add_qty;
                self.bid_cancel_qty += row.cancel_qty_est;
                self.bid_execute_qty += row.execute_qty_est;
            }
            PriceBucketSide::Ask => {
                self.ask_add_qty += row.add_qty;
                self.ask_cancel_qty += row.cancel_qty_est;
                self.ask_execute_qty += row.execute_qty_est;
            }
        }
        match (row.side, row.behavior.as_str()) {
            (PriceBucketSide::Bid, "BidPulling" | "BidPullingWithExecution") => {
                self.bid_pulling_count = self.bid_pulling_count.saturating_add(1)
            }
            (PriceBucketSide::Ask, "AskPulling" | "AskPullingWithExecution") => {
                self.ask_pulling_count = self.ask_pulling_count.saturating_add(1)
            }
            (PriceBucketSide::Bid, "Refill") => {
                self.bid_refill_count = self.bid_refill_count.saturating_add(1)
            }
            (PriceBucketSide::Ask, "Refill") => {
                self.ask_refill_count = self.ask_refill_count.saturating_add(1)
            }
            _ => {}
        }
        if row.execute_qty_est > 0.0 || row.behavior == "Execute" {
            self.execute_count = self.execute_count.saturating_add(1);
        }
        self.max_churn_score = self.max_churn_score.max(row.churn_score);
        self.max_vacuum_score = self.max_vacuum_score.max(row.vacuum_score);
    }

    fn finish(
        self,
        symbol: &str,
        behavior: Option<&DepthBehaviorWindowRow>,
        late_rows: u64,
        dropped_rows: u64,
    ) -> DepthCompactSecondV1 {
        let cancel_qty = self.bid_cancel_qty + self.ask_cancel_qty;
        let execute_qty = self.bid_execute_qty + self.ask_execute_qty;
        let cancel_to_execute_ratio = finite_ratio(cancel_qty, execute_qty);
        let cancel_asymmetry = if cancel_qty > f64::EPSILON {
            Some(((self.bid_cancel_qty - self.ask_cancel_qty) / cancel_qty).clamp(-1.0, 1.0))
        } else {
            None
        };
        let behavior_snapshot = behavior.map(DepthBehaviorSnapshotV1::from_window);
        let mut data_quality_flags = Vec::new();
        if late_rows > 0 {
            data_quality_flags.push("late_source_rows".into());
        }
        if dropped_rows > 0 {
            data_quality_flags.push("dropped_source_rows".into());
        }
        DepthCompactSecondV1 {
            schema_version: DEPTH_COMPACT_SCHEMA_V1.into(),
            symbol: symbol.into(),
            bucket_start_ms: self.bucket_start_ms,
            bucket_end_ms: self.bucket_start_ms.saturating_add(SECOND_MS),
            last_exchange_event_time_ms: self.last_exchange_event_time_ms,
            last_received_time_ms: self.last_received_time_ms,
            input_row_count: self.input_row_count,
            distinct_update_count: self.update_ids.len() as u64,
            bid_add_qty: self.bid_add_qty,
            ask_add_qty: self.ask_add_qty,
            bid_cancel_qty: self.bid_cancel_qty,
            ask_cancel_qty: self.ask_cancel_qty,
            bid_execute_qty: self.bid_execute_qty,
            ask_execute_qty: self.ask_execute_qty,
            bid_pulling_count: behavior
                .map(|row| row.bid_pulling_count as u64)
                .unwrap_or(self.bid_pulling_count),
            ask_pulling_count: behavior
                .map(|row| row.ask_pulling_count as u64)
                .unwrap_or(self.ask_pulling_count),
            bid_refill_count: behavior
                .map(|row| row.bid_refill_count as u64)
                .unwrap_or(self.bid_refill_count),
            ask_refill_count: behavior
                .map(|row| row.ask_refill_count as u64)
                .unwrap_or(self.ask_refill_count),
            bid_add_then_cancel_qty: behavior
                .map(|row| row.bid_add_then_cancel_qty)
                .unwrap_or(0.0),
            ask_add_then_cancel_qty: behavior
                .map(|row| row.ask_add_then_cancel_qty)
                .unwrap_or(0.0),
            bid_cancel_then_refill_qty: behavior
                .map(|row| row.bid_cancel_then_refill_qty)
                .unwrap_or(0.0),
            ask_cancel_then_refill_qty: behavior
                .map(|row| row.ask_cancel_then_refill_qty)
                .unwrap_or(0.0),
            cancel_to_execute_ratio,
            cancel_asymmetry,
            max_churn_score: behavior
                .map(|row| row.max_churn_score)
                .unwrap_or(self.max_churn_score)
                .max(self.max_churn_score),
            max_vacuum_score: behavior
                .map(|row| row.max_vacuum_score)
                .unwrap_or(self.max_vacuum_score)
                .max(self.max_vacuum_score),
            rapid_execution_count: behavior_snapshot
                .as_ref()
                .map(|row| u64::from(row.rapid_execution))
                .unwrap_or(self.execute_count.min(1)),
            suspected_spoof_count: behavior_snapshot
                .as_ref()
                .map(|row| u64::from(row.suspected_spoof_liquidity))
                .unwrap_or(0),
            late_source_row_count: late_rows,
            dropped_source_row_count: dropped_rows,
            data_quality_flags,
        }
    }
}

fn ensure_finite_non_negative(row: &DepthDeltaTapeRow) -> anyhow::Result<()> {
    for (name, value) in [
        ("add_qty", row.add_qty),
        ("cancel_qty_est", row.cancel_qty_est),
        ("execute_qty_est", row.execute_qty_est),
        ("churn_score", row.churn_score),
        ("vacuum_score", row.vacuum_score),
    ] {
        ensure!(
            value.is_finite() && value >= 0.0,
            "invalid {name} for depth row {}",
            row.observation_id
        );
    }
    ensure!(
        row.price.is_finite() && row.price > 0.0,
        "invalid price for depth row {}",
        row.observation_id
    );
    Ok(())
}

fn finite_ratio(numerator: f64, denominator: f64) -> Option<f64> {
    if numerator.is_finite() && denominator.is_finite() && denominator > f64::EPSILON {
        let ratio = numerator / denominator;
        ratio.is_finite().then_some(ratio)
    } else {
        None
    }
}

fn merge_behavior(target: &mut DepthBehaviorWindowRow, source: &DepthBehaviorWindowRow) {
    target.row_count = target.row_count.saturating_add(source.row_count);
    target.bid_pulling_count = target
        .bid_pulling_count
        .saturating_add(source.bid_pulling_count);
    target.ask_pulling_count = target
        .ask_pulling_count
        .saturating_add(source.ask_pulling_count);
    target.bid_refill_count = target
        .bid_refill_count
        .saturating_add(source.bid_refill_count);
    target.ask_refill_count = target
        .ask_refill_count
        .saturating_add(source.ask_refill_count);
    target.execute_count = target.execute_count.saturating_add(source.execute_count);
    target.cancel_qty_est += source.cancel_qty_est;
    target.add_qty += source.add_qty;
    target.execute_qty_est += source.execute_qty_est;
    target.max_churn_score = target.max_churn_score.max(source.max_churn_score);
    target.max_vacuum_score = target.max_vacuum_score.max(source.max_vacuum_score);
    target.bid_add_then_cancel_qty += source.bid_add_then_cancel_qty;
    target.ask_add_then_cancel_qty += source.ask_add_then_cancel_qty;
    target.bid_cancel_then_refill_qty += source.bid_cancel_then_refill_qty;
    target.ask_cancel_then_refill_qty += source.ask_cancel_then_refill_qty;
    target.bid_add_then_cancel_share = target
        .bid_add_then_cancel_share
        .max(source.bid_add_then_cancel_share);
    target.ask_add_then_cancel_share = target
        .ask_add_then_cancel_share
        .max(source.ask_add_then_cancel_share);
    target.bid_cancel_then_refill_share = target
        .bid_cancel_then_refill_share
        .max(source.bid_cancel_then_refill_share);
    target.ask_cancel_then_refill_share = target
        .ask_cancel_then_refill_share
        .max(source.ask_cancel_then_refill_share);
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DepthCompactPartitionManifestV1 {
    pub schema_version: String,
    pub record_schema_version: String,
    pub symbol: String,
    pub hour_start_ms: i64,
    pub hour_end_ms: i64,
    pub row_count: u64,
    pub first_bucket_start_ms: i64,
    pub last_bucket_start_ms: i64,
    pub uncompressed_sha256: String,
    pub gzip_sha256: String,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DepthCompactCoverageQualityV1 {
    Complete,
    Degraded,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DepthCompactRangeCoverageV1 {
    pub requested_start_ms: i64,
    pub requested_end_ms: i64,
    pub requested_seconds: u64,
    pub observed_seconds: u64,
    pub missing_seconds: u64,
    pub observed_start_ms: Option<i64>,
    pub observed_end_ms: Option<i64>,
    pub finalized_partitions: u64,
    pub staging_partitions: u64,
    pub duplicate_rows: u64,
    pub source_quality_issue_rows: u64,
    pub quality: DepthCompactCoverageQualityV1,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DepthCompactRangeV1 {
    pub rows: Vec<DepthCompactSecondV1>,
    pub coverage: DepthCompactRangeCoverageV1,
}

#[derive(Debug)]
pub struct DepthCompactArchiveWriter {
    root: PathBuf,
    symbol: String,
    retention_days: u32,
    active: Option<ActiveCompactPartition>,
}

#[derive(Debug)]
struct ActiveCompactPartition {
    hour_start_ms: i64,
    staging_path: PathBuf,
    rows: Vec<DepthCompactSecondV1>,
}

impl DepthCompactArchiveWriter {
    pub fn open(
        root: impl AsRef<Path>,
        symbol: impl Into<String>,
        retention_days: u32,
    ) -> anyhow::Result<Self> {
        ensure!(
            retention_days > 0,
            "compact depth retention must be positive"
        );
        let symbol = symbol.into();
        ensure!(!symbol.trim().is_empty(), "compact depth symbol is empty");
        Ok(Self {
            root: root.as_ref().to_path_buf(),
            symbol,
            retention_days,
            active: None,
        })
    }

    pub fn append(
        &mut self,
        row: DepthCompactSecondV1,
    ) -> anyhow::Result<Option<DepthCompactPartitionManifestV1>> {
        validate_compact_row(&row, &self.symbol)?;
        let hour_start_ms = row.bucket_start_ms.div_euclid(HOUR_MS) * HOUR_MS;
        let finalized = if self
            .active
            .as_ref()
            .is_some_and(|active| active.hour_start_ms != hour_start_ms)
        {
            let active_hour = self.active.as_ref().map(|active| active.hour_start_ms);
            ensure!(
                active_hour.is_none_or(|active_hour| hour_start_ms > active_hour),
                "compact depth row moved backwards from hour {:?} to {hour_start_ms}",
                active_hour
            );
            self.finalize_active()?
        } else {
            None
        };

        if self.active.is_none() {
            self.active = Some(self.open_active(hour_start_ms)?);
        }
        let active = self.active.as_mut().expect("active partition initialized");
        if let Some(position) = active
            .rows
            .iter()
            .position(|existing| existing.bucket_start_ms == row.bucket_start_ms)
        {
            ensure!(
                active.rows[position] == row,
                "compact depth staging conflict at bucket {}",
                row.bucket_start_ms
            );
            return Ok(finalized);
        }
        ensure!(
            active
                .rows
                .last()
                .is_none_or(|last| row.bucket_start_ms > last.bucket_start_ms),
            "compact depth rows are not chronological"
        );

        let line = compact_row_to_csv(&row)?;
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&active.staging_path)
            .with_context(|| {
                format!(
                    "failed to append compact staging {}",
                    active.staging_path.display()
                )
            })?;
        writeln!(file, "{line}")?;
        file.flush()?;
        file.sync_all()?;
        active.rows.push(row);
        Ok(finalized)
    }

    pub fn active_staging_path(&self) -> Option<&Path> {
        self.active
            .as_ref()
            .map(|active| active.staging_path.as_path())
    }

    pub fn shutdown(&mut self) -> anyhow::Result<Option<DepthCompactPartitionManifestV1>> {
        self.finalize_active()
    }

    pub fn prune_finalized(&mut self, now_ms: i64) -> anyhow::Result<u64> {
        let cutoff_ms = now_ms.saturating_sub(i64::from(self.retention_days) * DAY_MS);
        let mut manifests = Vec::new();
        collect_manifest_paths(&self.root, &mut manifests)?;
        let mut removed = 0_u64;
        for manifest_path in manifests {
            let manifest: DepthCompactPartitionManifestV1 =
                match serde_json::from_slice(&fs::read(&manifest_path)?) {
                    Ok(manifest) => manifest,
                    Err(_) => continue,
                };
            if manifest.hour_start_ms >= cutoff_ms {
                continue;
            }
            let (gzip_path, expected_manifest_path) =
                final_partition_paths(&self.root, manifest.hour_start_ms);
            if expected_manifest_path != manifest_path
                || load_and_verify_partition(&gzip_path, &manifest_path).is_err()
            {
                continue;
            }
            fs::remove_file(&gzip_path)?;
            fs::remove_file(&manifest_path)?;
            removed = removed.saturating_add(1);
        }
        Ok(removed)
    }

    fn open_active(&self, hour_start_ms: i64) -> anyhow::Result<ActiveCompactPartition> {
        let staging_path = staging_partition_path(&self.root, hour_start_ms);
        if let Some(parent) = staging_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let rows = if staging_path.exists() {
            load_staging_rows(&staging_path, &self.symbol, hour_start_ms)?
        } else {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&staging_path)?;
            writeln!(file, "{}", COMPACT_CSV_FIELDS.join(","))?;
            file.flush()?;
            file.sync_all()?;
            Vec::new()
        };
        Ok(ActiveCompactPartition {
            hour_start_ms,
            staging_path,
            rows,
        })
    }

    fn finalize_active(&mut self) -> anyhow::Result<Option<DepthCompactPartitionManifestV1>> {
        let Some(active) = self.active.take() else {
            return Ok(None);
        };
        if active.rows.is_empty() {
            return Ok(None);
        }
        match publish_staging(&self.root, &self.symbol, &active) {
            Ok(manifest) => Ok(Some(manifest)),
            Err(error) => {
                self.active = Some(active);
                Err(error)
            }
        }
    }
}

pub fn final_partition_paths(root: &Path, hour_start_ms: i64) -> (PathBuf, PathBuf) {
    let directory = hour_directory(root, hour_start_ms);
    let hour = utc_hour(hour_start_ms)
        .map(|time| format!("{:02}", time.hour()))
        .unwrap_or_else(|_| format!("invalid-{hour_start_ms}"));
    (
        directory.join(format!("{hour}.csv.gz")),
        directory.join(format!("{hour}.manifest.json")),
    )
}

pub fn load_and_verify_partition(
    gzip_path: &Path,
    manifest_path: &Path,
) -> anyhow::Result<(DepthCompactPartitionManifestV1, Vec<DepthCompactSecondV1>)> {
    let manifest_bytes = fs::read(manifest_path).with_context(|| {
        format!(
            "failed to read compact manifest {}",
            manifest_path.display()
        )
    })?;
    let manifest: DepthCompactPartitionManifestV1 = serde_json::from_slice(&manifest_bytes)
        .with_context(|| format!("invalid compact manifest {}", manifest_path.display()))?;
    ensure!(
        manifest.schema_version == "depth_compact_partition_manifest.v1",
        "unsupported compact partition manifest"
    );
    ensure!(
        manifest.record_schema_version == DEPTH_COMPACT_SCHEMA_V1,
        "unsupported compact record schema"
    );
    let gzip_bytes = fs::read(gzip_path)
        .with_context(|| format!("failed to read compact gzip {}", gzip_path.display()))?;
    ensure!(
        sha256_hex(&gzip_bytes) == manifest.gzip_sha256,
        "compact gzip hash mismatch"
    );
    let mut decoder = GzDecoder::new(gzip_bytes.as_slice());
    let mut csv_bytes = Vec::new();
    decoder.read_to_end(&mut csv_bytes)?;
    ensure!(
        sha256_hex(&csv_bytes) == manifest.uncompressed_sha256,
        "compact CSV hash mismatch"
    );
    let rows = parse_compact_csv(&csv_bytes, &manifest.symbol, manifest.hour_start_ms)?;
    validate_manifest_rows(&manifest, &rows)?;
    Ok((manifest, rows))
}

pub fn load_compact_depth_range(
    root: &Path,
    symbol: &str,
    start_ms: i64,
    end_ms: i64,
) -> anyhow::Result<DepthCompactRangeV1> {
    ensure!(start_ms < end_ms, "invalid compact depth range");
    ensure!(!symbol.trim().is_empty(), "compact depth symbol is empty");
    let first_hour = start_ms.div_euclid(HOUR_MS) * HOUR_MS;
    let last_hour = end_ms.saturating_sub(1).div_euclid(HOUR_MS) * HOUR_MS;
    let mut rows_by_bucket = BTreeMap::<i64, DepthCompactSecondV1>::new();
    let mut finalized_partitions = 0_u64;
    let mut staging_partitions = 0_u64;
    let mut duplicate_rows = 0_u64;
    let mut hour = first_hour;
    loop {
        let (gzip_path, manifest_path) = final_partition_paths(root, hour);
        match (gzip_path.exists(), manifest_path.exists()) {
            (true, true) => {
                let (manifest, rows) = load_and_verify_partition(&gzip_path, &manifest_path)?;
                ensure!(
                    manifest.symbol == symbol,
                    "compact partition symbol mismatch"
                );
                finalized_partitions = finalized_partitions.saturating_add(1);
                merge_range_rows(
                    &mut rows_by_bucket,
                    rows,
                    start_ms,
                    end_ms,
                    &mut duplicate_rows,
                )?;
            }
            (false, false) => {}
            _ => anyhow::bail!("compact partition is incomplete for hour {hour}"),
        }

        let staging_path = staging_partition_path(root, hour);
        if staging_path.exists() {
            let rows = load_staging_rows(&staging_path, symbol, hour)?;
            staging_partitions = staging_partitions.saturating_add(1);
            merge_range_rows(
                &mut rows_by_bucket,
                rows,
                start_ms,
                end_ms,
                &mut duplicate_rows,
            )?;
        }
        if hour == last_hour {
            break;
        }
        hour = hour
            .checked_add(HOUR_MS)
            .context("compact depth hour range overflow")?;
    }

    let rows = rows_by_bucket.into_values().collect::<Vec<_>>();
    let requested_seconds = end_ms
        .div_euclid(SECOND_MS)
        .saturating_sub(start_ms.div_euclid(SECOND_MS))
        .max(0) as u64;
    let observed_seconds = rows.len() as u64;
    let missing_seconds = requested_seconds.saturating_sub(observed_seconds);
    let source_quality_issue_rows = rows
        .iter()
        .filter(|row| {
            row.late_source_row_count > 0
                || row.dropped_source_row_count > 0
                || !row.data_quality_flags.is_empty()
        })
        .count() as u64;
    let quality = if missing_seconds == 0 && source_quality_issue_rows == 0 {
        DepthCompactCoverageQualityV1::Complete
    } else {
        DepthCompactCoverageQualityV1::Degraded
    };
    Ok(DepthCompactRangeV1 {
        coverage: DepthCompactRangeCoverageV1 {
            requested_start_ms: start_ms,
            requested_end_ms: end_ms,
            requested_seconds,
            observed_seconds,
            missing_seconds,
            observed_start_ms: rows.first().map(|row| row.bucket_start_ms),
            observed_end_ms: rows.last().map(|row| row.bucket_end_ms),
            finalized_partitions,
            staging_partitions,
            duplicate_rows,
            source_quality_issue_rows,
            quality,
        },
        rows,
    })
}

fn merge_range_rows(
    output: &mut BTreeMap<i64, DepthCompactSecondV1>,
    rows: Vec<DepthCompactSecondV1>,
    start_ms: i64,
    end_ms: i64,
    duplicate_rows: &mut u64,
) -> anyhow::Result<()> {
    for row in rows
        .into_iter()
        .filter(|row| row.bucket_end_ms > start_ms && row.bucket_end_ms <= end_ms)
    {
        if let Some(existing) = output.get(&row.bucket_start_ms) {
            ensure!(
                existing == &row,
                "conflicting compact depth row at bucket {}",
                row.bucket_start_ms
            );
            *duplicate_rows = duplicate_rows.saturating_add(1);
        } else {
            output.insert(row.bucket_start_ms, row);
        }
    }
    Ok(())
}

fn publish_staging(
    root: &Path,
    symbol: &str,
    active: &ActiveCompactPartition,
) -> anyhow::Result<DepthCompactPartitionManifestV1> {
    let csv_bytes = fs::read(&active.staging_path)?;
    let rows = parse_compact_csv(&csv_bytes, symbol, active.hour_start_ms)?;
    if rows != active.rows {
        let mismatch = rows
            .iter()
            .zip(&active.rows)
            .position(|(persisted, memory)| persisted != memory);
        anyhow::bail!(
            "compact staging changed during publication: persisted_rows={} memory_rows={} first_mismatch={mismatch:?} persisted={:?} memory={:?}",
            rows.len(),
            active.rows.len(),
            mismatch.and_then(|index| rows.get(index)),
            mismatch.and_then(|index| active.rows.get(index)),
        );
    }
    let uncompressed_sha256 = sha256_hex(&csv_bytes);
    let (gzip_path, manifest_path) = final_partition_paths(root, active.hour_start_ms);
    let parent = gzip_path
        .parent()
        .context("compact partition has no parent")?;
    fs::create_dir_all(parent)?;
    let nonce = format!(
        "{}.{}",
        std::process::id(),
        Utc::now().timestamp_nanos_opt().unwrap_or_default()
    );
    let gzip_temp = parent.join(format!(".compact-{nonce}.csv.gz.tmp"));
    let manifest_temp = parent.join(format!(".compact-{nonce}.manifest.tmp"));

    let gzip_file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&gzip_temp)?;
    let mut encoder = GzEncoder::new(gzip_file, Compression::fast());
    encoder.write_all(&csv_bytes)?;
    let mut gzip_file = encoder.finish()?;
    gzip_file.flush()?;
    gzip_file.sync_all()?;
    drop(gzip_file);
    let gzip_bytes = fs::read(&gzip_temp)?;
    let gzip_sha256 = sha256_hex(&gzip_bytes);
    let mut decoder = GzDecoder::new(gzip_bytes.as_slice());
    let mut verified_csv = Vec::new();
    decoder.read_to_end(&mut verified_csv)?;
    ensure!(
        verified_csv == csv_bytes,
        "compact gzip verification failed"
    );

    let manifest = DepthCompactPartitionManifestV1 {
        schema_version: "depth_compact_partition_manifest.v1".into(),
        record_schema_version: DEPTH_COMPACT_SCHEMA_V1.into(),
        symbol: symbol.into(),
        hour_start_ms: active.hour_start_ms,
        hour_end_ms: active.hour_start_ms.saturating_add(HOUR_MS),
        row_count: rows.len() as u64,
        first_bucket_start_ms: rows
            .first()
            .context("compact partition is empty")?
            .bucket_start_ms,
        last_bucket_start_ms: rows
            .last()
            .context("compact partition is empty")?
            .bucket_start_ms,
        uncompressed_sha256,
        gzip_sha256,
        created_at_ms: Utc::now().timestamp_millis(),
    };

    match (gzip_path.exists(), manifest_path.exists()) {
        (true, true) => {
            let existing = load_and_verify_partition(&gzip_path, &manifest_path)
                .context("existing compact partition is invalid")?;
            ensure!(
                existing.0.uncompressed_sha256 == manifest.uncompressed_sha256,
                "immutable compact partition conflict for hour {}",
                active.hour_start_ms
            );
            let _ = fs::remove_file(&gzip_temp);
            fs::remove_file(&active.staging_path)?;
            return Ok(existing.0);
        }
        (true, false) => {
            let existing_gzip = fs::read(&gzip_path)?;
            let mut decoder = GzDecoder::new(existing_gzip.as_slice());
            let mut existing_csv = Vec::new();
            decoder.read_to_end(&mut existing_csv)?;
            ensure!(
                existing_csv == csv_bytes,
                "immutable compact partition conflict for hour {}",
                active.hour_start_ms
            );
            let recovered_manifest = DepthCompactPartitionManifestV1 {
                gzip_sha256: sha256_hex(&existing_gzip),
                ..manifest
            };
            write_manifest_temp(&manifest_temp, &recovered_manifest)?;
            fs::rename(&manifest_temp, &manifest_path)?;
            sync_directory(parent)?;
            load_and_verify_partition(&gzip_path, &manifest_path)?;
            let _ = fs::remove_file(&gzip_temp);
            fs::remove_file(&active.staging_path)?;
            sync_directory(parent)?;
            return Ok(recovered_manifest);
        }
        (false, true) => {
            let _ = fs::remove_file(&gzip_temp);
            anyhow::bail!(
                "existing compact partition manifest has no gzip for hour {}",
                active.hour_start_ms
            );
        }
        (false, false) => {}
    }

    write_manifest_temp(&manifest_temp, &manifest)?;
    fs::rename(&gzip_temp, &gzip_path)?;
    fs::rename(&manifest_temp, &manifest_path)?;
    sync_directory(parent)?;
    load_and_verify_partition(&gzip_path, &manifest_path)?;
    fs::remove_file(&active.staging_path)?;
    sync_directory(parent)?;
    Ok(manifest)
}

fn write_manifest_temp(
    path: &Path,
    manifest: &DepthCompactPartitionManifestV1,
) -> anyhow::Result<()> {
    let manifest_bytes = serde_json::to_vec_pretty(manifest)?;
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    file.write_all(&manifest_bytes)?;
    file.write_all(b"\n")?;
    file.flush()?;
    file.sync_all()?;
    Ok(())
}

fn validate_manifest_rows(
    manifest: &DepthCompactPartitionManifestV1,
    rows: &[DepthCompactSecondV1],
) -> anyhow::Result<()> {
    ensure!(
        rows.len() as u64 == manifest.row_count,
        "compact partition row count mismatch"
    );
    let first = rows.first().context("compact partition is empty")?;
    let last = rows.last().context("compact partition is empty")?;
    ensure!(
        first.bucket_start_ms == manifest.first_bucket_start_ms
            && last.bucket_start_ms == manifest.last_bucket_start_ms,
        "compact partition bounds mismatch"
    );
    ensure!(
        manifest.hour_end_ms == manifest.hour_start_ms.saturating_add(HOUR_MS),
        "compact partition hour bounds are invalid"
    );
    Ok(())
}

fn load_staging_rows(
    path: &Path,
    symbol: &str,
    hour_start_ms: i64,
) -> anyhow::Result<Vec<DepthCompactSecondV1>> {
    let bytes = fs::read(path)
        .with_context(|| format!("failed to read compact staging {}", path.display()))?;
    parse_compact_csv(&bytes, symbol, hour_start_ms)
}

fn parse_compact_csv(
    bytes: &[u8],
    symbol: &str,
    hour_start_ms: i64,
) -> anyhow::Result<Vec<DepthCompactSecondV1>> {
    let mut lines = BufReader::new(bytes).lines();
    let header = lines.next().transpose()?.context("compact CSV is empty")?;
    ensure!(
        header == COMPACT_CSV_FIELDS.join(","),
        "compact CSV header mismatch"
    );
    let mut rows = Vec::new();
    for (offset, line) in lines.enumerate() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let row = compact_row_from_csv(&line)
            .with_context(|| format!("invalid compact CSV line {}", offset + 2))?;
        validate_compact_row(&row, symbol)?;
        ensure!(
            row.bucket_start_ms >= hour_start_ms
                && row.bucket_start_ms < hour_start_ms.saturating_add(HOUR_MS),
            "compact row is outside partition hour"
        );
        ensure!(
            rows.last().is_none_or(
                |last: &DepthCompactSecondV1| row.bucket_start_ms > last.bucket_start_ms
            ),
            "compact rows are not strictly chronological"
        );
        rows.push(row);
    }
    Ok(rows)
}

fn validate_compact_row(row: &DepthCompactSecondV1, symbol: &str) -> anyhow::Result<()> {
    ensure!(
        row.schema_version == DEPTH_COMPACT_SCHEMA_V1,
        "unsupported compact depth schema"
    );
    ensure!(row.symbol == symbol, "compact depth symbol mismatch");
    ensure!(
        row.bucket_end_ms == row.bucket_start_ms.saturating_add(SECOND_MS),
        "compact depth bucket bounds are invalid"
    );
    ensure!(
        row.last_received_time_ms <= row.bucket_end_ms
            && row
                .last_exchange_event_time_ms
                .is_none_or(|value| value <= row.bucket_end_ms),
        "compact depth row contains post-close data"
    );
    for value in [
        row.bid_add_qty,
        row.ask_add_qty,
        row.bid_cancel_qty,
        row.ask_cancel_qty,
        row.bid_execute_qty,
        row.ask_execute_qty,
        row.bid_add_then_cancel_qty,
        row.ask_add_then_cancel_qty,
        row.bid_cancel_then_refill_qty,
        row.ask_cancel_then_refill_qty,
        row.max_churn_score,
        row.max_vacuum_score,
    ] {
        ensure!(
            value.is_finite() && value >= 0.0,
            "invalid compact quantity"
        );
    }
    ensure!(
        row.cancel_to_execute_ratio
            .is_none_or(|value| value.is_finite() && value >= 0.0),
        "invalid compact cancel-to-execute ratio"
    );
    ensure!(
        row.cancel_asymmetry
            .is_none_or(|value| value.is_finite() && (-1.0..=1.0).contains(&value)),
        "invalid compact cancel asymmetry"
    );
    Ok(())
}

fn compact_row_to_csv(row: &DepthCompactSecondV1) -> anyhow::Result<String> {
    let value = serde_json::to_value(row)?;
    let object = value.as_object().context("compact row is not an object")?;
    COMPACT_CSV_FIELDS
        .iter()
        .map(|field| {
            let value = object
                .get(*field)
                .with_context(|| format!("compact row is missing {field}"))?;
            let raw = match value {
                serde_json::Value::Null => String::new(),
                serde_json::Value::String(value) => value.clone(),
                value => serde_json::to_string(value)?,
            };
            Ok(csv_escape(&raw))
        })
        .collect::<anyhow::Result<Vec<_>>>()
        .map(|fields| fields.join(","))
}

fn compact_row_from_csv(line: &str) -> anyhow::Result<DepthCompactSecondV1> {
    let fields = split_csv_line(line)?;
    ensure!(
        fields.len() == COMPACT_CSV_FIELDS.len(),
        "compact CSV field count mismatch"
    );
    let mut object = serde_json::Map::new();
    for (name, raw) in COMPACT_CSV_FIELDS.iter().zip(fields) {
        let value = match *name {
            "schema_version" | "symbol" => serde_json::Value::String(raw),
            "last_exchange_event_time_ms" | "cancel_to_execute_ratio" | "cancel_asymmetry"
                if raw.is_empty() =>
            {
                serde_json::Value::Null
            }
            "data_quality_flags" => serde_json::from_str(&raw)?,
            _ => serde_json::from_str(&raw)?,
        };
        object.insert((*name).to_string(), value);
    }
    Ok(serde_json::from_value(serde_json::Value::Object(object))?)
}

fn csv_escape(value: &str) -> String {
    if value.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}

fn split_csv_line(line: &str) -> anyhow::Result<Vec<String>> {
    let mut fields = Vec::new();
    let mut field = String::new();
    let mut chars = line.chars().peekable();
    let mut quoted = false;
    while let Some(ch) = chars.next() {
        match ch {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                field.push('"');
            }
            '"' => quoted = !quoted,
            ',' if !quoted => fields.push(std::mem::take(&mut field)),
            _ => field.push(ch),
        }
    }
    ensure!(!quoted, "unterminated compact CSV quote");
    fields.push(field);
    Ok(fields)
}

fn staging_partition_path(root: &Path, hour_start_ms: i64) -> PathBuf {
    let directory = hour_directory(root, hour_start_ms);
    let hour = utc_hour(hour_start_ms)
        .map(|time| format!("{:02}", time.hour()))
        .unwrap_or_else(|_| format!("invalid-{hour_start_ms}"));
    directory.join(format!(".{hour}.csv.staging"))
}

fn hour_directory(root: &Path, hour_start_ms: i64) -> PathBuf {
    match utc_hour(hour_start_ms) {
        Ok(time) => root
            .join(format!("{:04}", time.year()))
            .join(format!("{:02}", time.month()))
            .join(format!("{:02}", time.day())),
        Err(_) => root.join("invalid"),
    }
}

fn utc_hour(hour_start_ms: i64) -> anyhow::Result<chrono::DateTime<Utc>> {
    ensure!(
        hour_start_ms.rem_euclid(HOUR_MS) == 0,
        "partition hour is not aligned"
    );
    Utc.timestamp_millis_opt(hour_start_ms)
        .single()
        .context("partition hour is outside UTC range")
}

fn collect_manifest_paths(root: &Path, output: &mut Vec<PathBuf>) -> anyhow::Result<()> {
    if !root.exists() {
        return Ok(());
    }
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            collect_manifest_paths(&path, output)?;
        } else if path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.ends_with(".manifest.json"))
        {
            output.push(path);
        }
    }
    Ok(())
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn sync_directory(path: &Path) -> anyhow::Result<()> {
    File::open(path)?.sync_all()?;
    Ok(())
}
