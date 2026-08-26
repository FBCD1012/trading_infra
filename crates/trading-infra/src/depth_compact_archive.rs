use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
};

pub use crate::depth_compact_contract::{DEPTH_COMPACT_SCHEMA_V1, DepthCompactSecondV1};
use anyhow::{Context, ensure};
use chrono::{Datelike, TimeZone, Timelike, Utc};
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use trading_core::liquidity_microstructure::{
    DepthBehaviorSnapshotV1, DepthBehaviorWindowRow, DepthDeltaTapeRow, PriceBucketSide,
};

#[derive(Debug)]
struct ImmutableCompactPartitionConflict {
    hour_start_ms: i64,
}

impl std::fmt::Display for ImmutableCompactPartitionConflict {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "immutable compact partition conflict for hour {}",
            self.hour_start_ms
        )
    }
}

impl std::error::Error for ImmutableCompactPartitionConflict {}

fn is_immutable_partition_conflict(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<ImmutableCompactPartitionConflict>()
        .is_some()
}

struct PublishTempFiles {
    paths: Vec<PathBuf>,
}

impl PublishTempFiles {
    fn new(paths: Vec<PathBuf>) -> Self {
        Self { paths }
    }
}

impl Drop for PublishTempFiles {
    fn drop(&mut self) {
        for path in &self.paths {
            let _ = fs::remove_file(path);
        }
    }
}

mod accumulator;
mod writer;

pub use accumulator::{DepthSecondAccumulator, DepthSecondAccumulatorStats};
use writer::ActiveCompactPartition;
pub use writer::DepthCompactArchiveWriter;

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
    let _temp_files = PublishTempFiles::new(vec![gzip_temp.clone(), manifest_temp.clone()]);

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
            if existing.0.uncompressed_sha256 != manifest.uncompressed_sha256 {
                return Err(ImmutableCompactPartitionConflict {
                    hour_start_ms: active.hour_start_ms,
                }
                .into());
            }
            let _ = fs::remove_file(&gzip_temp);
            fs::remove_file(&active.staging_path)?;
            return Ok(existing.0);
        }
        (true, false) => {
            let existing_gzip = fs::read(&gzip_path)?;
            let mut decoder = GzDecoder::new(existing_gzip.as_slice());
            let mut existing_csv = Vec::new();
            decoder.read_to_end(&mut existing_csv)?;
            if existing_csv != csv_bytes {
                return Err(ImmutableCompactPartitionConflict {
                    hour_start_ms: active.hour_start_ms,
                }
                .into());
            }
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
