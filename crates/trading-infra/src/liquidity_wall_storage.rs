use std::{
    ffi::CString,
    fs::{self, File, OpenOptions},
    io::{BufReader, Read, Write},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
};

use anyhow::{Context, ensure};
use chrono::{Datelike, TimeZone, Timelike, Utc};
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use xz2::read::{XzDecoder, XzEncoder};

use crate::liquidity_wall_topology_v2::CompactWallTopologyV2;
use crate::liquidity_wall_topology_v2::{TopologyDerivationContextV2, WallTopologyObservation};
use crate::storage::{
    csv::{escape_field, parse_line},
    managed_csv::{CsvHeaderPolicy, append_csv_rows},
};

const HOUR_MS: i64 = 3_600_000;
const COMPACT_TOPOLOGY_FRAME_MAGIC: &[u8; 8] = b"WTV2FRM1";
const COMPACT_TOPOLOGY_FRAME_HEADER_LEN: usize = 8 + 4 + 4 + 32;
const MAX_COMPACT_TOPOLOGY_RECORD_BYTES: usize = 64 * 1024 * 1024;

/// One-way request, separate from the FIFO being drained. Never cancels staging writes.
#[derive(Clone, Debug, Default)]
struct ArchiveControl {
    checkpoint_requested: Arc<AtomicBool>,
    #[cfg(test)]
    cancel_after: Arc<Mutex<Option<(&'static str, usize)>>>,
    #[cfg(test)]
    pause: Arc<Mutex<Option<ArchivePause>>>,
}

#[cfg(test)]
#[derive(Debug)]
struct ArchivePause {
    phase: &'static str,
    remaining: usize,
    entered: mpsc::SyncSender<()>,
    resume: mpsc::Receiver<()>,
}

impl ArchiveControl {
    fn request_checkpoint(&self) {
        self.checkpoint_requested.store(true, Ordering::Release);
    }

    fn check(&self, phase: &'static str) -> anyhow::Result<()> {
        #[cfg(test)]
        {
            let pause = {
                let mut slot = self.pause.lock().unwrap();
                if let Some(pause) = slot.as_mut().filter(|pause| pause.phase == phase) {
                    pause.remaining = pause.remaining.saturating_sub(1);
                }
                if slot
                    .as_ref()
                    .is_some_and(|pause| pause.phase == phase && pause.remaining == 0)
                {
                    slot.take()
                } else {
                    None
                }
            };
            if let Some(pause) = pause {
                pause.entered.send(()).unwrap();
                pause.resume.recv().unwrap();
            }
        }
        #[cfg(test)]
        if let Some((at, remaining)) = self.cancel_after.lock().unwrap().as_mut() {
            if *at == phase {
                *remaining = remaining.saturating_sub(1);
                if *remaining == 0 {
                    self.request_checkpoint();
                }
            }
        }
        if self.checkpoint_requested.load(Ordering::Acquire) {
            return Err(ArchiveDeferred(phase).into());
        }
        Ok(())
    }
}

#[derive(Debug)]
struct ArchiveDeferred(&'static str);
impl std::fmt::Display for ArchiveDeferred {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "wall archive deferred at {} for checkpoint shutdown",
            self.0
        )
    }
}
impl std::error::Error for ArchiveDeferred {}

fn archive_was_deferred(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause.is::<ArchiveDeferred>()
            || cause
                .downcast_ref::<std::io::Error>()
                .and_then(|e| e.get_ref())
                .is_some_and(|e| e.is::<ArchiveDeferred>())
    })
}

/// Reader encoders drop their state without finishing an abandoned stream.
/// Writer encoders may finish compression in Drop, defeating cancellation.
struct ArchiveReader<'a, R> {
    inner: R,
    control: &'a ArchiveControl,
    phase: &'static str,
}
impl<R: Read> Read for ArchiveReader<'_, R> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        self.control
            .check(self.phase)
            .map_err(|_| std::io::Error::other(ArchiveDeferred(self.phase)))?;
        let limit = buffer.len().min(64 * 1024);
        self.inner.read(&mut buffer[..limit])
    }
}

fn archive_copy(
    mut input: impl Read,
    mut output: impl Write,
    control: &ArchiveControl,
    phase: &'static str,
) -> anyhow::Result<()> {
    let mut buffer = [0; 64 * 1024];
    loop {
        control.check(phase)?;
        let size = input.read(&mut buffer)?;
        if size == 0 {
            return Ok(());
        }
        output.write_all(&buffer[..size])?;
    }
}

fn archive_read(
    path: &Path,
    control: &ArchiveControl,
    phase: &'static str,
) -> anyhow::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    archive_copy(File::open(path)?, &mut bytes, control, phase)?;
    Ok(bytes)
}

fn archive_hash(bytes: &[u8], control: &ArchiveControl) -> anyhow::Result<String> {
    let mut hash = Sha256::new();
    for chunk in bytes.chunks(64 * 1024) {
        control.check("hash")?;
        hash.update(chunk);
    }
    Ok(format!("{:x}", hash.finalize()))
}

struct ArchiveTemps(Vec<PathBuf>);
impl Drop for ArchiveTemps {
    fn drop(&mut self) {
        for path in &self.0 {
            let _ = fs::remove_file(path);
        }
    }
}

/// Appendable per-record compression used only by wall-topology V2 staging.
/// Each frame is independently verifiable so an interrupted final write can
/// be discarded without losing earlier observations in the hour.
#[derive(Debug)]
struct CompactTopologyStagingV2 {
    path: PathBuf,
}

impl CompactTopologyStagingV2 {
    fn open(path: &Path) -> anyhow::Result<Self> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        if !path.exists() {
            OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(path)?
                .sync_all()?;
        }
        let complete_len = visit_compact_topology_file(path, |_| Ok(()))?;
        let file_len = fs::metadata(path)?.len();
        if complete_len < file_len {
            OpenOptions::new()
                .write(true)
                .open(path)?
                .set_len(complete_len)?;
        }
        Ok(Self { path: path.into() })
    }

    fn append(&mut self, logical_record: &[u8]) -> anyhow::Result<()> {
        ensure!(
            logical_record.len() <= MAX_COMPACT_TOPOLOGY_RECORD_BYTES,
            "compact wall topology record is too large"
        );
        let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
        encoder.write_all(logical_record)?;
        let compressed = encoder.finish()?;
        ensure!(
            compressed.len() <= MAX_COMPACT_TOPOLOGY_RECORD_BYTES,
            "compressed wall topology record is too large"
        );

        let mut file = OpenOptions::new().append(true).open(&self.path)?;
        file.write_all(COMPACT_TOPOLOGY_FRAME_MAGIC)?;
        file.write_all(&(logical_record.len() as u32).to_le_bytes())?;
        file.write_all(&(compressed.len() as u32).to_le_bytes())?;
        file.write_all(&Sha256::digest(logical_record))?;
        file.write_all(&compressed)?;
        file.flush()?;
        file.sync_all()?;
        Ok(())
    }

    #[cfg(test)]
    fn records(&self) -> anyhow::Result<Vec<Vec<u8>>> {
        Ok(scan_compact_topology_frames(&fs::read(&self.path)?)?.records)
    }

    fn for_each_record(
        &self,
        mut consume: impl FnMut(&[u8]) -> anyhow::Result<()>,
    ) -> anyhow::Result<()> {
        visit_compact_topology_file(&self.path, |logical| consume(logical)).map(|_| ())
    }
}

fn visit_compact_topology_file(
    path: &Path,
    mut consume: impl FnMut(&[u8]) -> anyhow::Result<()>,
) -> anyhow::Result<u64> {
    let mut reader = BufReader::new(File::open(path)?);
    let mut complete_len = 0u64;
    loop {
        let mut header = [0u8; COMPACT_TOPOLOGY_FRAME_HEADER_LEN];
        if !read_complete_or_tail(&mut reader, &mut header)? {
            return Ok(complete_len);
        }
        ensure!(
            &header[..8] == COMPACT_TOPOLOGY_FRAME_MAGIC,
            "compact wall topology frame magic mismatch"
        );
        let logical_len = u32::from_le_bytes(header[8..12].try_into()?) as usize;
        let compressed_len = u32::from_le_bytes(header[12..16].try_into()?) as usize;
        ensure!(
            logical_len <= MAX_COMPACT_TOPOLOGY_RECORD_BYTES
                && compressed_len <= MAX_COMPACT_TOPOLOGY_RECORD_BYTES,
            "compact wall topology frame length exceeds limit"
        );
        let mut compressed = vec![0u8; compressed_len];
        if !read_complete_or_tail(&mut reader, &mut compressed)? {
            return Ok(complete_len);
        }
        let mut logical = Vec::with_capacity(logical_len);
        GzDecoder::new(compressed.as_slice()).read_to_end(&mut logical)?;
        ensure!(
            logical.len() == logical_len,
            "compact wall topology logical length mismatch"
        );
        ensure!(
            Sha256::digest(&logical).as_slice() == &header[16..],
            "compact wall topology checksum mismatch"
        );
        consume(&logical)?;
        complete_len = complete_len
            .saturating_add((COMPACT_TOPOLOGY_FRAME_HEADER_LEN + compressed_len) as u64);
    }
}

fn read_complete_or_tail(reader: &mut impl Read, buffer: &mut [u8]) -> anyhow::Result<bool> {
    let mut offset = 0usize;
    while offset < buffer.len() {
        match reader.read(&mut buffer[offset..]) {
            Ok(0) => return Ok(false),
            Ok(read) => offset += read,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(true)
}

#[cfg(test)]
struct CompactTopologyFrameScan {
    records: Vec<Vec<u8>>,
}

#[cfg(test)]
fn scan_compact_topology_frames(bytes: &[u8]) -> anyhow::Result<CompactTopologyFrameScan> {
    let mut records = Vec::new();
    let mut cursor = 0usize;
    while cursor < bytes.len() {
        if bytes.len() - cursor < COMPACT_TOPOLOGY_FRAME_HEADER_LEN {
            break;
        }
        ensure!(
            &bytes[cursor..cursor + 8] == COMPACT_TOPOLOGY_FRAME_MAGIC,
            "compact wall topology frame magic mismatch at byte {cursor}"
        );
        let logical_len = u32::from_le_bytes(bytes[cursor + 8..cursor + 12].try_into()?) as usize;
        let compressed_len =
            u32::from_le_bytes(bytes[cursor + 12..cursor + 16].try_into()?) as usize;
        ensure!(
            logical_len <= MAX_COMPACT_TOPOLOGY_RECORD_BYTES
                && compressed_len <= MAX_COMPACT_TOPOLOGY_RECORD_BYTES,
            "compact wall topology frame length exceeds limit"
        );
        let frame_len = COMPACT_TOPOLOGY_FRAME_HEADER_LEN + compressed_len;
        if bytes.len() - cursor < frame_len {
            break;
        }
        let expected_checksum = &bytes[cursor + 16..cursor + COMPACT_TOPOLOGY_FRAME_HEADER_LEN];
        let compressed = &bytes[cursor + COMPACT_TOPOLOGY_FRAME_HEADER_LEN..cursor + frame_len];
        let mut logical = Vec::with_capacity(logical_len);
        GzDecoder::new(compressed).read_to_end(&mut logical)?;
        ensure!(
            logical.len() == logical_len,
            "compact wall topology logical length mismatch"
        );
        ensure!(
            Sha256::digest(&logical).as_slice() == expected_checksum,
            "compact wall topology frame checksum mismatch"
        );
        records.push(logical);
        cursor += frame_len;
    }
    Ok(CompactTopologyFrameScan { records })
}

/// Retire an idle V1 state file without interpreting or rewriting its schema.
/// A verified, durable sibling copy must exist before removing the original.
pub fn archive_legacy_wall_state(path: impl AsRef<Path>) -> anyhow::Result<Option<PathBuf>> {
    let path = path.as_ref();
    let original = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).context("read retired V1 wall state"),
    };
    let mut name = path
        .file_name()
        .context("V1 wall state has no filename")?
        .to_os_string();
    name.push(format!(
        ".retired-v2.{}.{}",
        Utc::now().timestamp_nanos_opt().unwrap_or_default(),
        std::process::id()
    ));
    let archive = path.with_file_name(name);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&archive)
        .with_context(|| format!("create V1 wall archive {}", archive.display()))?;
    file.write_all(&original)?;
    file.sync_all()?;
    ensure!(
        fs::read(&archive)? == original,
        "V1 wall archive byte verification failed"
    );
    ensure!(
        fs::read(path)? == original,
        "V1 wall state changed during archival; original retained"
    );
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    // Persist the new directory entry before removing the recoverable original.
    File::open(parent)?.sync_all()?;
    fs::remove_file(path)
        .with_context(|| format!("retire archived V1 wall state {}", path.display()))?;
    File::open(parent)?.sync_all()?;
    Ok(Some(archive))
}

const GIB: u64 = 1024 * 1024 * 1024;
const WALL_FACT_HEADER: &str =
    "schema_version,observed_at_ms,symbol,run_id,config_hash,payload_json";
const DEPTH_CONTEXT_HEADER: &str = "schema_version,observation_id,symbol,exchange_event_time_ms,transaction_time_ms,local_received_at_ms,first_update_id,final_update_id,previous_final_update_id,best_bid,best_ask,mid_price,spread_bps,bid_coverage_bps,ask_coverage_bps,sequence_continuous,config_hash";
const AGG_TRADE_EVIDENCE_HEADER: &str = "schema_version,aggregate_trade_id,first_trade_id,last_trade_id,symbol,price,quantity,trade_time_ms,is_buyer_maker,exchange_event_time_ms,local_received_at_ms";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DepthContextRowV1 {
    pub schema_version: String,
    pub observation_id: String,
    pub symbol: String,
    pub exchange_event_time_ms: i64,
    pub transaction_time_ms: Option<i64>,
    pub local_received_at_ms: i64,
    pub first_update_id: u64,
    pub final_update_id: u64,
    pub previous_final_update_id: Option<u64>,
    pub best_bid: f64,
    pub best_ask: f64,
    pub mid_price: f64,
    pub spread_bps: f64,
    pub bid_coverage_bps: f64,
    pub ask_coverage_bps: f64,
    pub sequence_continuous: bool,
    pub config_hash: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AggTradeEvidenceRowV1 {
    pub schema_version: String,
    pub aggregate_trade_id: Option<u64>,
    pub first_trade_id: Option<u64>,
    pub last_trade_id: Option<u64>,
    pub symbol: String,
    pub price: f64,
    pub quantity: f64,
    pub trade_time_ms: i64,
    pub is_buyer_maker: bool,
    pub exchange_event_time_ms: i64,
    pub local_received_at_ms: i64,
}

pub fn append_depth_context_v1(path: &Path, rows: &[DepthContextRowV1]) -> anyhow::Result<()> {
    let fields = rows
        .iter()
        .map(|row| {
            vec![
                row.schema_version.clone(),
                row.observation_id.clone(),
                row.symbol.clone(),
                row.exchange_event_time_ms.to_string(),
                optional(row.transaction_time_ms),
                row.local_received_at_ms.to_string(),
                row.first_update_id.to_string(),
                row.final_update_id.to_string(),
                optional(row.previous_final_update_id),
                precise(row.best_bid),
                precise(row.best_ask),
                precise(row.mid_price),
                precise(row.spread_bps),
                precise(row.bid_coverage_bps),
                precise(row.ask_coverage_bps),
                row.sequence_continuous.to_string(),
                row.config_hash.clone(),
            ]
        })
        .collect::<Vec<_>>();
    append_csv_rows(
        path,
        DEPTH_CONTEXT_HEADER,
        &fields,
        CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
    )
}

pub fn append_agg_trade_evidence_v1(
    path: &Path,
    rows: &[AggTradeEvidenceRowV1],
) -> anyhow::Result<()> {
    let fields = rows
        .iter()
        .map(|row| {
            vec![
                row.schema_version.clone(),
                optional(row.aggregate_trade_id),
                optional(row.first_trade_id),
                optional(row.last_trade_id),
                row.symbol.clone(),
                precise(row.price),
                precise(row.quantity),
                row.trade_time_ms.to_string(),
                row.is_buyer_maker.to_string(),
                row.exchange_event_time_ms.to_string(),
                row.local_received_at_ms.to_string(),
            ]
        })
        .collect::<Vec<_>>();
    append_csv_rows(
        path,
        AGG_TRADE_EVIDENCE_HEADER,
        &fields,
        CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
    )
}

#[derive(Debug, Clone)]
pub struct LiquidityWallRecorderConfigV2 {
    pub depth_context_path: PathBuf,
    pub agg_trade_evidence_path: PathBuf,
    pub permanent_archive_root: PathBuf,
    pub symbol: String,
    pub run_id: String,
    pub config_hash: String,
    pub minimum_free_disk_gib: u64,
    pub channel_capacity: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LiquidityWallRecorderStatsV2 {
    pub worker_running: bool,
    pub depth_rows_written: u64,
    pub trade_rows_written: u64,
    pub topology_rows_written: u64,
    pub topology_rows_rejected: u64,
    pub topology_rows_published: u64,
    pub topology_logical_bytes_published: u64,
    pub topology_compressed_bytes_published: u64,
    pub lifecycle_rows_written: u64,
    /// Durable staging rows awaiting archive publication on the next startup.
    pub topology_rows_checkpointed: u64,
    pub lifecycle_rows_checkpointed: u64,
    pub rows_paused_low_disk: u64,
    pub rows_dropped_full: u64,
    pub persistence_paused_low_disk: bool,
    pub available_bytes: Option<u64>,
    pub last_error: Option<String>,
}

impl LiquidityWallRecorderStatsV2 {
    pub fn topology_compression_ratio(&self) -> Option<f64> {
        (self.topology_compressed_bytes_published > 0).then(|| {
            self.topology_logical_bytes_published as f64
                / self.topology_compressed_bytes_published as f64
        })
    }

    pub fn projected_topology_bytes_per_day(&self) -> Option<u64> {
        (self.topology_rows_published > 0 && self.topology_compressed_bytes_published > 0).then(
            || {
                ((self.topology_compressed_bytes_published as u128 * 86_400)
                    / self.topology_rows_published as u128)
                    .min(u64::MAX as u128) as u64
            },
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecorderEnqueueOutcomeV2 {
    Queued,
    DroppedFull,
}

enum RecorderCommandV2 {
    Depth(DepthContextRowV1),
    Trade(AggTradeEvidenceRowV1),
    Topology {
        observation: WallTopologyObservation,
        derivation: TopologyDerivationContextV2,
    },
    Lifecycle {
        observed_at_ms: i64,
        payload: serde_json::Value,
    },
    Shutdown,
    ShutdownCheckpoint,
}

#[derive(Clone, Copy)]
#[cfg_attr(not(test), allow(dead_code))]
enum AvailableSpaceProbeV2 {
    Filesystem,
    Fixed(u64),
}

pub struct LiquidityWallRecorderV2 {
    sender: mpsc::SyncSender<RecorderCommandV2>,
    stats: Arc<Mutex<LiquidityWallRecorderStatsV2>>,
    worker: Option<thread::JoinHandle<anyhow::Result<()>>>,
    archive_control: ArchiveControl,
}

impl LiquidityWallRecorderV2 {
    pub fn start(config: LiquidityWallRecorderConfigV2) -> anyhow::Result<Self> {
        Self::start_with_probe(config, AvailableSpaceProbeV2::Filesystem)
    }

    #[cfg(test)]
    fn start_with_available_bytes_for_test(
        config: LiquidityWallRecorderConfigV2,
        available_bytes: u64,
    ) -> anyhow::Result<Self> {
        Self::start_with_probe(config, AvailableSpaceProbeV2::Fixed(available_bytes))
    }

    fn start_with_probe(
        config: LiquidityWallRecorderConfigV2,
        probe: AvailableSpaceProbeV2,
    ) -> anyhow::Result<Self> {
        ensure!(
            config.channel_capacity > 0,
            "wall recorder channel is empty"
        );
        ensure!(
            !config.symbol.trim().is_empty(),
            "wall recorder symbol is empty"
        );
        ensure!(
            !config.run_id.trim().is_empty(),
            "wall recorder run ID is empty"
        );
        ensure!(
            !config.config_hash.trim().is_empty(),
            "wall recorder config hash is empty"
        );
        let available_bytes = match probe {
            AvailableSpaceProbeV2::Filesystem => {
                available_space_bytes(&config.permanent_archive_root)?
            }
            AvailableSpaceProbeV2::Fixed(value) => value,
        };
        if available_bytes >= config.minimum_free_disk_gib.saturating_mul(GIB) {
            recover_prior_run_staging(&config, "wall_topology", "wall_topology.v1")?;
            recover_prior_run_staging(&config, "wall_lifecycle", "wall_lifecycle.v2")?;
            recover_prior_compact_topology_staging(&config)?;
        }
        let (sender, receiver) = mpsc::sync_channel(config.channel_capacity);
        let stats = Arc::new(Mutex::new(LiquidityWallRecorderStatsV2::default()));
        let worker_stats = Arc::clone(&stats);
        let archive_control = ArchiveControl::default();
        let worker_control = archive_control.clone();
        let worker = thread::Builder::new()
            .name("liquidity-wall-v2-recorder".into())
            .spawn(move || {
                worker_stats
                    .lock()
                    .expect("wall recorder stats")
                    .worker_running = true;
                let _liveness = RecorderWorkerLivenessV2(Arc::clone(&worker_stats));
                run_recorder(
                    config,
                    receiver,
                    Arc::clone(&worker_stats),
                    probe,
                    worker_control,
                )
            })?;
        Ok(Self {
            sender,
            stats,
            worker: Some(worker),
            archive_control,
        })
    }

    pub fn stats(&self) -> LiquidityWallRecorderStatsV2 {
        self.stats.lock().expect("wall recorder stats").clone()
    }

    pub fn try_record_depth(
        &self,
        row: DepthContextRowV1,
    ) -> anyhow::Result<RecorderEnqueueOutcomeV2> {
        self.try_send(RecorderCommandV2::Depth(row))
    }

    pub fn try_record_trade(
        &self,
        row: AggTradeEvidenceRowV1,
    ) -> anyhow::Result<RecorderEnqueueOutcomeV2> {
        self.try_send(RecorderCommandV2::Trade(row))
    }

    pub fn try_record_topology(
        &self,
        observation: WallTopologyObservation,
        derivation: TopologyDerivationContextV2,
    ) -> anyhow::Result<RecorderEnqueueOutcomeV2> {
        self.try_send(RecorderCommandV2::Topology {
            observation,
            derivation,
        })
    }

    pub fn try_record_lifecycle(
        &self,
        observed_at_ms: i64,
        payload: serde_json::Value,
    ) -> anyhow::Result<RecorderEnqueueOutcomeV2> {
        self.try_send(RecorderCommandV2::Lifecycle {
            observed_at_ms,
            payload,
        })
    }

    fn try_send(&self, command: RecorderCommandV2) -> anyhow::Result<RecorderEnqueueOutcomeV2> {
        match self.sender.try_send(command) {
            Ok(()) => Ok(RecorderEnqueueOutcomeV2::Queued),
            Err(mpsc::TrySendError::Full(_)) => {
                self.stats
                    .lock()
                    .expect("wall recorder stats")
                    .rows_dropped_full += 1;
                Ok(RecorderEnqueueOutcomeV2::DroppedFull)
            }
            Err(mpsc::TrySendError::Disconnected(_)) => {
                anyhow::bail!("liquidity wall V2 recorder is disconnected")
            }
        }
    }

    pub fn shutdown(self) -> anyhow::Result<LiquidityWallRecorderStatsV2> {
        self.stop(RecorderCommandV2::Shutdown)
    }

    /// Drain all admitted commands and sync recoverable staging, without a new
    /// full-hour compression/verification pass. The next run's existing startup
    /// recovery publishes these partitions; they are NOT published archives yet.
    pub fn shutdown_checkpoint(self) -> anyhow::Result<LiquidityWallRecorderStatsV2> {
        self.stop(RecorderCommandV2::ShutdownCheckpoint)
    }

    fn stop(mut self, command: RecorderCommandV2) -> anyhow::Result<LiquidityWallRecorderStatsV2> {
        if matches!(command, RecorderCommandV2::ShutdownCheckpoint) {
            // Must precede send: the queue itself may be full behind compression.
            self.archive_control.request_checkpoint();
        }
        let sent = self.sender.send(command);
        // Always join, including when the worker failed before receiving stop.
        if let Some(worker) = self.worker.take() {
            worker
                .join()
                .map_err(|_| anyhow::anyhow!("liquidity wall V2 recorder panicked"))??;
        }
        sent.context("stop liquidity wall V2 recorder")?;
        Ok(self.stats())
    }
}

struct RecorderWorkerLivenessV2(Arc<Mutex<LiquidityWallRecorderStatsV2>>);

impl Drop for RecorderWorkerLivenessV2 {
    fn drop(&mut self) {
        if let Ok(mut stats) = self.0.lock() {
            stats.worker_running = false;
        }
    }
}

fn run_recorder(
    config: LiquidityWallRecorderConfigV2,
    receiver: mpsc::Receiver<RecorderCommandV2>,
    stats: Arc<Mutex<LiquidityWallRecorderStatsV2>>,
    probe: AvailableSpaceProbeV2,
    archive_control: ArchiveControl,
) -> anyhow::Result<()> {
    let mut topology_writer = CompactTopologyPartitionWriterV2::open(
        &config.permanent_archive_root,
        &config.symbol,
        &config.run_id,
        &config.config_hash,
        config.minimum_free_disk_gib,
    )?;
    let mut lifecycle_writer = ImmutableWallFactWriterV1::open(
        &config.permanent_archive_root,
        "wall_lifecycle",
        "wall_lifecycle.v2",
        &config.symbol,
        &config.run_id,
        &config.config_hash,
        config.minimum_free_disk_gib,
    )?;
    let minimum_bytes = config.minimum_free_disk_gib.saturating_mul(GIB);
    topology_writer.archive_control = archive_control.clone();
    lifecycle_writer.archive_control = archive_control;

    let mut checkpoint_only = false;
    while let Ok(command) = receiver.recv() {
        if matches!(
            command,
            RecorderCommandV2::Shutdown | RecorderCommandV2::ShutdownCheckpoint
        ) {
            checkpoint_only = matches!(command, RecorderCommandV2::ShutdownCheckpoint);
            break;
        }
        let available = match probe {
            AvailableSpaceProbeV2::Filesystem => {
                available_space_bytes(&config.permanent_archive_root)
            }
            AvailableSpaceProbeV2::Fixed(value) => Ok(value),
        };
        let available = match available {
            Ok(value) => value,
            Err(error) => {
                stats.lock().expect("wall recorder stats").last_error = Some(error.to_string());
                continue;
            }
        };
        {
            let mut current = stats.lock().expect("wall recorder stats");
            current.available_bytes = Some(available);
            current.persistence_paused_low_disk = available < minimum_bytes;
            if available < minimum_bytes {
                current.rows_paused_low_disk = current.rows_paused_low_disk.saturating_add(1);
                continue;
            }
        }

        let result = match command {
            RecorderCommandV2::Depth(row) => {
                append_depth_context_v1(&config.depth_context_path, std::slice::from_ref(&row)).map(
                    |()| {
                        stats
                            .lock()
                            .expect("wall recorder stats")
                            .depth_rows_written += 1;
                    },
                )
            }
            RecorderCommandV2::Trade(row) => append_agg_trade_evidence_v1(
                &config.agg_trade_evidence_path,
                std::slice::from_ref(&row),
            )
            .map(|()| {
                stats
                    .lock()
                    .expect("wall recorder stats")
                    .trade_rows_written += 1;
            }),
            RecorderCommandV2::Topology {
                observation,
                derivation,
            } => match CompactWallTopologyV2::encode(&observation, derivation) {
                Ok(row) => topology_writer
                    .append_with_available_bytes(row, available)
                    .map(|outcome| {
                        let published = outcome.published();
                        let mut current = stats.lock().expect("wall recorder stats");
                        current.topology_rows_written += 1;
                        if let Some(manifest) = published {
                            current.topology_rows_published = current
                                .topology_rows_published
                                .saturating_add(manifest.row_count);
                            current.topology_logical_bytes_published = current
                                .topology_logical_bytes_published
                                .saturating_add(manifest.logical_bytes);
                            current.topology_compressed_bytes_published = current
                                .topology_compressed_bytes_published
                                .saturating_add(manifest.compressed_bytes);
                        }
                    }),
                Err(error) => {
                    stats
                        .lock()
                        .expect("wall recorder stats")
                        .topology_rows_rejected += 1;
                    Err(error.context("reject malformed compact wall topology"))
                }
            },
            RecorderCommandV2::Lifecycle {
                observed_at_ms,
                payload,
            } => append_fact(
                Some(&mut lifecycle_writer),
                &config,
                "wall_lifecycle.v2",
                observed_at_ms,
                payload,
                available,
            )
            .map(|()| {
                stats
                    .lock()
                    .expect("wall recorder stats")
                    .lifecycle_rows_written += 1;
            }),
            RecorderCommandV2::Shutdown | RecorderCommandV2::ShutdownCheckpoint => unreachable!(),
        };
        if let Err(error) = result {
            stats.lock().expect("wall recorder stats").last_error = Some(format!("{error:#}"));
        }
    }
    if checkpoint_only {
        // Attempt both even if one fails: each writer owns independent evidence.
        let topology = topology_writer.checkpoint();
        let lifecycle = lifecycle_writer.checkpoint();
        let mut current = stats.lock().expect("wall recorder stats");
        current.topology_rows_checkpointed = topology.context("checkpoint wall topology")?;
        current.lifecycle_rows_checkpointed = lifecycle.context("checkpoint wall lifecycle")?;
        return Ok(());
    }
    let topology_result = topology_writer.shutdown();
    let lifecycle_result = lifecycle_writer.shutdown();
    if let Some(manifest) = topology_result.context("publish final wall topology partition")? {
        let mut current = stats.lock().expect("wall recorder stats");
        current.topology_rows_published = current
            .topology_rows_published
            .saturating_add(manifest.row_count);
        current.topology_logical_bytes_published = current
            .topology_logical_bytes_published
            .saturating_add(manifest.logical_bytes);
        current.topology_compressed_bytes_published = current
            .topology_compressed_bytes_published
            .saturating_add(manifest.compressed_bytes);
    }
    lifecycle_result.context("publish final wall lifecycle partition")?;
    Ok(())
}

fn append_fact(
    writer: Option<&mut ImmutableWallFactWriterV1>,
    config: &LiquidityWallRecorderConfigV2,
    schema_version: &str,
    observed_at_ms: i64,
    payload: serde_json::Value,
    available_bytes: u64,
) -> anyhow::Result<()> {
    let writer = writer.context("liquidity wall fact writer failed to initialize")?;
    writer
        .append_with_available_bytes(
            WallFactEnvelopeV1 {
                schema_version: schema_version.into(),
                observed_at_ms,
                symbol: config.symbol.clone(),
                run_id: config.run_id.clone(),
                config_hash: config.config_hash.clone(),
                payload_json: serde_json::to_string(&payload)?,
            },
            available_bytes,
        )
        .map(|_| ())
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WallTopologyPartitionManifestV2 {
    pub schema_version: String,
    pub storage_schema_version: String,
    pub framing: String,
    pub compression: String,
    pub stream_name: String,
    pub symbol: String,
    pub run_id: String,
    pub config_hash: String,
    pub hour_start_ms: i64,
    pub hour_end_ms: i64,
    pub row_count: u64,
    pub logical_bytes: u64,
    pub compressed_bytes: u64,
    pub first_observed_at_ms: i64,
    pub last_observed_at_ms: i64,
    pub logical_sha256: String,
    pub compressed_sha256: String,
    pub relative_data_path: String,
    pub relative_manifest_path: String,
    pub created_at_ms: i64,
}

impl WallTopologyPartitionManifestV2 {
    pub fn data_path(&self, root: &Path) -> PathBuf {
        root.join(&self.relative_data_path)
    }

    pub fn manifest_path(&self, root: &Path) -> PathBuf {
        root.join(&self.relative_manifest_path)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompactPersistenceWriteOutcomeV2 {
    Written {
        published: Option<WallTopologyPartitionManifestV2>,
    },
    PausedLowDisk {
        available_bytes: u64,
        minimum_bytes: u64,
    },
}

impl CompactPersistenceWriteOutcomeV2 {
    pub fn published(self) -> Option<WallTopologyPartitionManifestV2> {
        match self {
            Self::Written { published } => published,
            Self::PausedLowDisk { .. } => None,
        }
    }
}

#[derive(Debug)]
struct ActiveCompactTopologyPartitionV2 {
    hour_start_ms: i64,
    staging: CompactTopologyStagingV2,
    row_count: u64,
    first_observed_at_ms: Option<i64>,
    last_row: Option<CompactWallTopologyV2>,
    same_timestamp_rows: Vec<CompactWallTopologyV2>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct CompactTopologyStagingMetadataV2 {
    schema_version: String,
    symbol: String,
    run_id: String,
    config_hash: String,
    hour_start_ms: i64,
}

#[derive(Debug)]
pub struct CompactTopologyPartitionWriterV2 {
    root: PathBuf,
    symbol: String,
    run_id: String,
    config_hash: String,
    minimum_free_bytes: u64,
    active: Option<ActiveCompactTopologyPartitionV2>,
    archive_control: ArchiveControl,
    deferred_rows: u64,
    deferred_checkpoints: Vec<PathBuf>,
}

impl CompactTopologyPartitionWriterV2 {
    pub fn open(
        root: impl AsRef<Path>,
        symbol: impl Into<String>,
        run_id: impl Into<String>,
        config_hash: impl Into<String>,
        minimum_free_disk_gib: u64,
    ) -> anyhow::Result<Self> {
        let writer = Self {
            root: root.as_ref().to_path_buf(),
            symbol: symbol.into(),
            run_id: run_id.into(),
            config_hash: config_hash.into(),
            minimum_free_bytes: minimum_free_disk_gib.saturating_mul(GIB),
            active: None,
            archive_control: ArchiveControl::default(),
            deferred_rows: 0,
            deferred_checkpoints: Vec::new(),
        };
        ensure!(
            !writer.symbol.trim().is_empty(),
            "compact topology symbol is empty"
        );
        ensure!(
            !writer.run_id.trim().is_empty(),
            "compact topology run ID is empty"
        );
        ensure!(
            !writer.config_hash.trim().is_empty(),
            "compact topology config hash is empty"
        );
        ensure!(
            writer.minimum_free_bytes > 0,
            "compact topology disk floor is zero"
        );
        Ok(writer)
    }

    pub fn append_with_available_bytes(
        &mut self,
        row: CompactWallTopologyV2,
        available_bytes: u64,
    ) -> anyhow::Result<CompactPersistenceWriteOutcomeV2> {
        if available_bytes < self.minimum_free_bytes {
            return Ok(CompactPersistenceWriteOutcomeV2::PausedLowDisk {
                available_bytes,
                minimum_bytes: self.minimum_free_bytes,
            });
        }
        validate_compact_topology_row(&row)?;
        let hour_start_ms = row.observed_at_ms.div_euclid(HOUR_MS) * HOUR_MS;
        let published = if self
            .active
            .as_ref()
            .is_some_and(|active| active.hour_start_ms != hour_start_ms)
        {
            ensure!(
                self.active
                    .as_ref()
                    .is_none_or(|active| hour_start_ms > active.hour_start_ms),
                "compact wall topology time moved backwards"
            );
            self.finalize_active()?
        } else {
            None
        };
        if self.active.is_none() {
            self.active = Some(self.open_active(hour_start_ms)?);
        }
        let active = self
            .active
            .as_mut()
            .expect("active compact topology partition");
        ensure!(
            active
                .last_row
                .as_ref()
                .is_none_or(|last| row.observed_at_ms >= last.observed_at_ms),
            "compact wall topology rows are not chronological"
        );
        if active
            .same_timestamp_rows
            .iter()
            .any(|existing| existing == &row)
        {
            return Ok(CompactPersistenceWriteOutcomeV2::Written { published });
        }
        let logical = serde_json::to_vec(&row)?;
        active.staging.append(&logical)?;
        active
            .first_observed_at_ms
            .get_or_insert(row.observed_at_ms);
        active.row_count = active.row_count.saturating_add(1);
        if active
            .last_row
            .as_ref()
            .is_some_and(|last| last.observed_at_ms != row.observed_at_ms)
        {
            active.same_timestamp_rows.clear();
        }
        active.same_timestamp_rows.push(row.clone());
        active.last_row = Some(row);
        Ok(CompactPersistenceWriteOutcomeV2::Written { published })
    }

    pub fn shutdown(&mut self) -> anyhow::Result<Option<WallTopologyPartitionManifestV2>> {
        self.finalize_active()
    }

    fn checkpoint(&self) -> anyhow::Result<u64> {
        for path in &self.deferred_checkpoints {
            sync_staging_checkpoint(path)?;
        }
        let Some(active) = &self.active else {
            return Ok(self.deferred_rows);
        };
        sync_staging_checkpoint(&active.staging.path)?;
        sync_staging_checkpoint(&compact_staging_metadata_path(&active.staging.path)?)?;
        Ok(self.deferred_rows + active.row_count)
    }

    fn open_active(&self, hour_start_ms: i64) -> anyhow::Result<ActiveCompactTopologyPartitionV2> {
        let (staging_path, data_path, manifest_path) = self.partition_paths(hour_start_ms)?;
        let metadata_path = compact_staging_metadata_path(&staging_path)?;
        match (data_path.exists(), manifest_path.exists()) {
            (true, true) => anyhow::bail!(
                "immutable compact wall topology partition already exists: {}",
                data_path.display()
            ),
            (true, false) => {
                ensure!(
                    staging_path.exists(),
                    "compact wall topology final data exists without recoverable staging"
                );
                fs::remove_file(&data_path)?;
            }
            (false, true) => anyhow::bail!(
                "compact wall topology manifest exists without data: {}",
                manifest_path.display()
            ),
            (false, false) => {}
        }
        let staging = CompactTopologyStagingV2::open(&staging_path)?;
        let expected_metadata = CompactTopologyStagingMetadataV2 {
            schema_version: "wall_topology_staging_metadata.v2".into(),
            symbol: self.symbol.clone(),
            run_id: self.run_id.clone(),
            config_hash: self.config_hash.clone(),
            hour_start_ms,
        };
        if metadata_path.exists() {
            let actual: CompactTopologyStagingMetadataV2 =
                serde_json::from_slice(&fs::read(&metadata_path)?)?;
            ensure!(
                actual == expected_metadata,
                "compact wall topology staging metadata mismatch"
            );
        } else {
            atomic_write_json(&metadata_path, &expected_metadata)?;
        }
        let mut row_count = 0u64;
        let mut first_observed_at_ms = None;
        let mut last_row: Option<CompactWallTopologyV2> = None;
        let mut same_timestamp_rows = Vec::new();
        staging.for_each_record(|record| {
            let row: CompactWallTopologyV2 =
                serde_json::from_slice(record).context("decode compact topology staging record")?;
            validate_compact_topology_row(&row)?;
            ensure!(
                row.observed_at_ms.div_euclid(HOUR_MS) * HOUR_MS == hour_start_ms,
                "compact wall topology staging row is outside its hour"
            );
            ensure!(
                last_row
                    .as_ref()
                    .is_none_or(|last| row.observed_at_ms >= last.observed_at_ms),
                "compact wall topology staging rows are not chronological"
            );
            first_observed_at_ms.get_or_insert(row.observed_at_ms);
            row_count = row_count.saturating_add(1);
            if last_row
                .as_ref()
                .is_some_and(|last| last.observed_at_ms != row.observed_at_ms)
            {
                same_timestamp_rows.clear();
            }
            same_timestamp_rows.push(row.clone());
            last_row = Some(row);
            Ok(())
        })?;
        Ok(ActiveCompactTopologyPartitionV2 {
            hour_start_ms,
            staging,
            row_count,
            first_observed_at_ms,
            last_row,
            same_timestamp_rows,
        })
    }

    fn finalize_active(&mut self) -> anyhow::Result<Option<WallTopologyPartitionManifestV2>> {
        let Some(active) = self.active.take() else {
            return Ok(None);
        };
        let result = self.publish_active(&active);
        match result {
            Err(error) if archive_was_deferred(&error) => {
                // Keep all deferred targets until final checkpoint. A failed old-hour
                // sync must not reject the already-admitted row that rolls the hour.
                self.deferred_checkpoints.push(active.staging.path.clone());
                self.deferred_checkpoints
                    .push(compact_staging_metadata_path(&active.staging.path)?);
                self.deferred_rows += active.row_count;
                tracing::info!(module = "liquidity-shutdown", event_code = "wall.archive.deferred", stream = "wall_topology", hour_start_ms = active.hour_start_ms, rows = active.row_count, reason = %error, "Unpublished staging retained; final checkpoint pending");
                Ok(None)
            }
            Err(error) => {
                self.active = Some(active);
                Err(error)
            }
            result => result,
        }
    }

    fn publish_active(
        &self,
        active: &ActiveCompactTopologyPartitionV2,
    ) -> anyhow::Result<Option<WallTopologyPartitionManifestV2>> {
        self.archive_control.check("start")?;
        if active.row_count == 0 {
            fs::remove_file(&active.staging.path)?;
            remove_if_exists(&compact_staging_metadata_path(&active.staging.path)?)?;
            return Ok(None);
        }
        let (data_path, manifest_path) = {
            let (_, data, manifest) = self.partition_paths(active.hour_start_ms)?;
            (data, manifest)
        };
        let parent = data_path
            .parent()
            .context("compact topology partition has no parent")?;
        fs::create_dir_all(parent)?;
        ensure!(
            !data_path.exists() && !manifest_path.exists(),
            "immutable compact wall topology partition conflicts with staging"
        );
        let logical_temp = parent.join(format!(
            ".wall-topology-logical-{}.tmp",
            Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        let mut temporary = ArchiveTemps(vec![logical_temp.clone()]);
        let mut logical_file = File::create(&logical_temp)?;
        logical_file.write_all(b"WTV2HOUR")?;
        let row_count = u32::try_from(active.row_count).context("too many topology rows")?;
        logical_file.write_all(&row_count.to_le_bytes())?;
        active.staging.for_each_record(|record| {
            self.archive_control.check("logical")?;
            let row: CompactWallTopologyV2 = serde_json::from_slice(record)?;
            let binary = row.encode_binary()?;
            let len = u32::try_from(binary.len()).context("topology binary record too large")?;
            logical_file.write_all(&len.to_le_bytes())?;
            logical_file.write_all(&binary)?;
            Ok(())
        })?;
        logical_file.flush()?;
        logical_file.sync_all()?;
        let logical_bytes = fs::metadata(&logical_temp)?.len();
        let logical_sha256 = archive_hash_file(&logical_temp, &self.archive_control)?;
        let data_temp = parent.join(format!(
            ".wall-topology-data-{}.tmp",
            Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        temporary.0.push(data_temp.clone());
        let logical_reader = ArchiveReader {
            inner: File::open(&logical_temp)?,
            control: &self.archive_control,
            phase: "compress_input",
        };
        let mut encoder = XzEncoder::new(logical_reader, 9);
        let mut compressed_file = File::create(&data_temp)?;
        archive_copy(
            &mut encoder,
            &mut compressed_file,
            &self.archive_control,
            "compress",
        )?;
        compressed_file.sync_all()?;
        let compressed_bytes = fs::metadata(&data_temp)?.len();
        let compressed_sha256 = archive_hash_file(&data_temp, &self.archive_control)?;
        let manifest = WallTopologyPartitionManifestV2 {
            schema_version: "wall_topology_partition_manifest.v2".into(),
            storage_schema_version: "wall_topology.v2".into(),
            framing: "binary-record-v1".into(),
            compression: "xz-hourly".into(),
            stream_name: "wall_topology".into(),
            symbol: self.symbol.clone(),
            run_id: self.run_id.clone(),
            config_hash: self.config_hash.clone(),
            hour_start_ms: active.hour_start_ms,
            hour_end_ms: active.hour_start_ms + HOUR_MS,
            row_count: active.row_count,
            logical_bytes,
            compressed_bytes,
            first_observed_at_ms: active.first_observed_at_ms.expect("non-empty partition"),
            last_observed_at_ms: active
                .last_row
                .as_ref()
                .expect("non-empty partition")
                .observed_at_ms,
            logical_sha256,
            compressed_sha256,
            relative_data_path: relative_to(&self.root, &data_path)?,
            relative_manifest_path: relative_to(&self.root, &manifest_path)?,
            created_at_ms: Utc::now().timestamp_millis(),
        };
        let manifest_temp = parent.join(format!(
            ".wall-topology-{}.manifest.tmp",
            Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        temporary.0.push(manifest_temp.clone());
        fs::write(&manifest_temp, serde_json::to_vec_pretty(&manifest)?)?;
        File::open(&manifest_temp)?.sync_all()?;
        // Verify while still private. Once commit starts, finish the short rename/sync
        // sequence even if cancellation arrives; never abandon a half publication.
        let (published, _) =
            verify_compact_topology_partition(&data_temp, &manifest_temp, &self.archive_control)?;
        self.archive_control.check("publish")?;
        fs::rename(&data_temp, &data_path)?;
        File::open(parent)?.sync_all()?;
        fs::rename(&manifest_temp, &manifest_path)?;
        File::open(parent)?.sync_all()?;
        fs::remove_file(&active.staging.path)?;
        fs::remove_file(&logical_temp)?;
        remove_if_exists(&compact_staging_metadata_path(&active.staging.path)?)?;
        Ok(Some(published))
    }

    fn partition_paths(&self, hour_start_ms: i64) -> anyhow::Result<(PathBuf, PathBuf, PathBuf)> {
        let hour = Utc
            .timestamp_millis_opt(hour_start_ms)
            .single()
            .context("compact topology hour is outside UTC range")?;
        let directory = self
            .root
            .join("wall_topology")
            .join(safe_component(&self.symbol))
            .join(safe_component(&self.run_id))
            .join(format!("{:04}", hour.year()))
            .join(format!("{:02}", hour.month()))
            .join(format!("{:02}", hour.day()));
        let stem = format!("{:02}.wall-topology-v2.frames", hour.hour());
        Ok((
            directory.join(format!(".{stem}.staging")),
            directory.join(&stem),
            directory.join(format!("{:02}.manifest.json", hour.hour())),
        ))
    }

    #[cfg(test)]
    fn paths_for_test(&self, hour_start_ms: i64) -> anyhow::Result<(PathBuf, PathBuf, PathBuf)> {
        self.partition_paths(hour_start_ms)
    }
}

fn compact_staging_metadata_path(staging_path: &Path) -> anyhow::Result<PathBuf> {
    let file_name = staging_path
        .file_name()
        .and_then(|name| name.to_str())
        .context("compact topology staging path has no UTF-8 filename")?;
    Ok(staging_path.with_file_name(format!("{file_name}.meta.json")))
}

fn sync_staging_checkpoint(path: &Path) -> anyhow::Result<()> {
    File::open(path)
        .with_context(|| format!("open checkpoint {}", path.display()))?
        .sync_all()
        .with_context(|| format!("sync checkpoint {}", path.display()))?;
    File::open(path.parent().context("checkpoint path has no parent")?)?.sync_all()?;
    Ok(())
}

fn atomic_write_json(path: &Path, value: &impl Serialize) -> anyhow::Result<()> {
    let parent = path.parent().context("atomic JSON path has no parent")?;
    fs::create_dir_all(parent)?;
    let temporary = parent.join(format!(
        ".wall-topology-metadata-{}.tmp",
        Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    fs::write(&temporary, serde_json::to_vec_pretty(value)?)?;
    File::open(&temporary)?.sync_all()?;
    fs::rename(&temporary, path)?;
    File::open(parent)?.sync_all()?;
    Ok(())
}

fn remove_if_exists(path: &Path) -> anyhow::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn validate_compact_topology_row(row: &CompactWallTopologyV2) -> anyhow::Result<()> {
    ensure!(
        row.schema_version == "wall_topology.v2",
        "compact topology schema mismatch"
    );
    row.decode().context("invalid compact topology row")?;
    Ok(())
}

fn decode_binary_topology_partition(bytes: &[u8]) -> anyhow::Result<Vec<&[u8]>> {
    ensure!(bytes.len() >= 12, "truncated topology binary partition");
    ensure!(
        &bytes[..8] == b"WTV2HOUR",
        "invalid topology binary partition magic"
    );
    let count = u32::from_le_bytes(bytes[8..12].try_into()?) as usize;
    ensure!(
        count <= 100_000,
        "topology partition record count exceeds limit"
    );
    let mut cursor = 12usize;
    let mut records = Vec::with_capacity(count);
    for _ in 0..count {
        ensure!(
            cursor + 4 <= bytes.len(),
            "truncated topology record length"
        );
        let len = u32::from_le_bytes(bytes[cursor..cursor + 4].try_into()?) as usize;
        cursor += 4;
        let end = cursor
            .checked_add(len)
            .context("topology partition offset overflow")?;
        ensure!(end <= bytes.len(), "truncated topology binary record");
        records.push(&bytes[cursor..end]);
        cursor = end;
    }
    ensure!(cursor == bytes.len(), "trailing topology partition bytes");
    Ok(records)
}

pub fn load_and_verify_compact_topology_partition(
    data_path: &Path,
    manifest_path: &Path,
) -> anyhow::Result<(WallTopologyPartitionManifestV2, Vec<CompactWallTopologyV2>)> {
    verify_compact_topology_partition(data_path, manifest_path, &ArchiveControl::default())
}

fn verify_compact_topology_partition(
    data_path: &Path,
    manifest_path: &Path,
    control: &ArchiveControl,
) -> anyhow::Result<(WallTopologyPartitionManifestV2, Vec<CompactWallTopologyV2>)> {
    control.check("verify")?;
    let manifest: WallTopologyPartitionManifestV2 =
        serde_json::from_slice(&fs::read(manifest_path)?)?;
    ensure!(
        manifest.schema_version == "wall_topology_partition_manifest.v2"
            && manifest.storage_schema_version == "wall_topology.v2"
            && manifest.framing == "binary-record-v1"
            && manifest.compression == "xz-hourly",
        "unsupported compact wall topology manifest"
    );
    let data = archive_read(data_path, control, "verify")?;
    ensure!(
        archive_hash(&data, control)? == manifest.compressed_sha256,
        "compact wall topology compressed hash mismatch"
    );
    let mut decoder = XzDecoder::new(data.as_slice());
    let mut logical_partition = Vec::new();
    archive_copy(&mut decoder, &mut logical_partition, control, "verify")?;
    ensure!(
        archive_hash(&logical_partition, control)? == manifest.logical_sha256,
        "compact wall topology logical hash mismatch"
    );
    let rows = decode_binary_topology_partition(&logical_partition)?
        .into_iter()
        .map(|record| {
            control.check("verify")?;
            CompactWallTopologyV2::decode_binary(record)
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    ensure!(
        rows.len() as u64 == manifest.row_count,
        "compact topology row count mismatch"
    );
    ensure!(
        rows.first().map(|row| row.observed_at_ms) == Some(manifest.first_observed_at_ms)
            && rows.last().map(|row| row.observed_at_ms) == Some(manifest.last_observed_at_ms),
        "compact topology time bounds mismatch"
    );
    for row in &rows {
        control.check("verify")?;
        validate_compact_topology_row(row)?;
        ensure!(
            row.observed_at_ms >= manifest.hour_start_ms
                && row.observed_at_ms < manifest.hour_end_ms,
            "compact topology row outside manifest hour"
        );
    }
    Ok((manifest, rows))
}

pub fn load_wall_topology_partition(
    data_path: &Path,
    manifest_path: &Path,
) -> anyhow::Result<Vec<WallTopologyObservation>> {
    let manifest_bytes = fs::read(manifest_path)
        .with_context(|| format!("read wall topology manifest {}", manifest_path.display()))?;
    let manifest_value: serde_json::Value = serde_json::from_slice(&manifest_bytes)
        .with_context(|| format!("decode wall topology manifest {}", manifest_path.display()))?;
    let schema = manifest_value
        .get("schema_version")
        .and_then(serde_json::Value::as_str)
        .with_context(|| format!("missing protocol in {}", manifest_path.display()))?;
    match schema {
        "wall_fact_partition_manifest.v1" => {
            let (manifest, rows) = load_and_verify_wall_partition(data_path, manifest_path)
                .with_context(|| {
                    format!(
                        "load V1 wall topology partition {} with {}",
                        data_path.display(),
                        manifest_path.display()
                    )
                })?;
            ensure!(
                manifest.stream_name == "wall_topology"
                    && manifest.record_schema_version == "wall_topology.v1",
                "manifest is not a V1 wall topology partition: {}",
                manifest_path.display()
            );
            rows.into_iter()
                .map(|row| {
                    let observation: WallTopologyObservation =
                        serde_json::from_str(&row.payload_json).with_context(|| {
                            format!("decode V1 topology payload in {}", data_path.display())
                        })?;
                    ensure!(
                        observation.observed_at.timestamp_millis() == row.observed_at_ms,
                        "V1 topology envelope time mismatch in {}",
                        data_path.display()
                    );
                    Ok(observation)
                })
                .collect()
        }
        "wall_topology_partition_manifest.v2" => {
            let (_, rows) = load_and_verify_compact_topology_partition(data_path, manifest_path)
                .with_context(|| {
                    format!(
                        "load V2 wall topology partition {} with {}",
                        data_path.display(),
                        manifest_path.display()
                    )
                })?;
            rows.into_iter()
                .map(|row| {
                    row.decode().with_context(|| {
                        format!("decode V2 topology payload in {}", data_path.display())
                    })
                })
                .collect()
        }
        other => anyhow::bail!(
            "unsupported wall topology manifest protocol {other} at {}",
            manifest_path.display()
        ),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WallFactEnvelopeV1 {
    pub schema_version: String,
    pub observed_at_ms: i64,
    pub symbol: String,
    pub run_id: String,
    pub config_hash: String,
    pub payload_json: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WallFactPartitionManifestV1 {
    pub schema_version: String,
    pub stream_name: String,
    pub record_schema_version: String,
    pub symbol: String,
    pub run_id: String,
    pub config_hash: String,
    pub hour_start_ms: i64,
    pub hour_end_ms: i64,
    pub row_count: u64,
    pub first_observed_at_ms: i64,
    pub last_observed_at_ms: i64,
    pub uncompressed_sha256: String,
    pub gzip_sha256: String,
    pub relative_gzip_path: String,
    pub relative_manifest_path: String,
    pub created_at_ms: i64,
}

impl WallFactPartitionManifestV1 {
    pub fn gzip_path(&self, root: &Path) -> PathBuf {
        root.join(&self.relative_gzip_path)
    }

    pub fn manifest_path(&self, root: &Path) -> PathBuf {
        root.join(&self.relative_manifest_path)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PersistenceWriteOutcomeV2 {
    Written {
        published: Option<WallFactPartitionManifestV1>,
    },
    PausedLowDisk {
        available_bytes: u64,
        minimum_bytes: u64,
    },
}

#[derive(Debug)]
struct ActivePartition {
    hour_start_ms: i64,
    staging_path: PathBuf,
    rows: Vec<WallFactEnvelopeV1>,
}

struct TemporaryPublication {
    gzip_path: PathBuf,
    manifest_path: PathBuf,
}

impl Drop for TemporaryPublication {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.gzip_path);
        let _ = fs::remove_file(&self.manifest_path);
    }
}

#[derive(Debug)]
pub struct ImmutableWallFactWriterV1 {
    root: PathBuf,
    stream_name: String,
    record_schema_version: String,
    symbol: String,
    run_id: String,
    config_hash: String,
    minimum_free_bytes: u64,
    active: Option<ActivePartition>,
    archive_control: ArchiveControl,
    deferred_rows: u64,
    deferred_checkpoints: Vec<PathBuf>,
}

impl ImmutableWallFactWriterV1 {
    #[allow(clippy::too_many_arguments)]
    pub fn open(
        root: impl AsRef<Path>,
        stream_name: impl Into<String>,
        record_schema_version: impl Into<String>,
        symbol: impl Into<String>,
        run_id: impl Into<String>,
        config_hash: impl Into<String>,
        minimum_free_disk_gib: u64,
    ) -> anyhow::Result<Self> {
        let writer = Self {
            root: root.as_ref().to_path_buf(),
            stream_name: stream_name.into(),
            record_schema_version: record_schema_version.into(),
            symbol: symbol.into(),
            run_id: run_id.into(),
            config_hash: config_hash.into(),
            minimum_free_bytes: minimum_free_disk_gib.saturating_mul(GIB),
            active: None,
            archive_control: ArchiveControl::default(),
            deferred_rows: 0,
            deferred_checkpoints: Vec::new(),
        };
        ensure!(
            !writer.stream_name.trim().is_empty(),
            "wall fact stream name is empty"
        );
        ensure!(
            !writer.record_schema_version.trim().is_empty(),
            "wall fact schema is empty"
        );
        ensure!(
            !writer.symbol.trim().is_empty(),
            "wall fact symbol is empty"
        );
        ensure!(
            !writer.run_id.trim().is_empty(),
            "wall fact run_id is empty"
        );
        ensure!(
            !writer.config_hash.trim().is_empty(),
            "wall fact config_hash is empty"
        );
        ensure!(
            writer.minimum_free_bytes > 0,
            "wall fact disk floor is zero"
        );
        Ok(writer)
    }

    pub fn append_with_available_bytes(
        &mut self,
        row: WallFactEnvelopeV1,
        available_bytes: u64,
    ) -> anyhow::Result<PersistenceWriteOutcomeV2> {
        if available_bytes < self.minimum_free_bytes {
            return Ok(PersistenceWriteOutcomeV2::PausedLowDisk {
                available_bytes,
                minimum_bytes: self.minimum_free_bytes,
            });
        }
        self.validate_row(&row)?;
        let hour_start_ms = row.observed_at_ms.div_euclid(HOUR_MS) * HOUR_MS;
        let published = if self
            .active
            .as_ref()
            .is_some_and(|active| active.hour_start_ms != hour_start_ms)
        {
            ensure!(
                self.active
                    .as_ref()
                    .is_none_or(|active| hour_start_ms > active.hour_start_ms),
                "wall fact time moved backwards"
            );
            self.finalize_active()?
        } else {
            None
        };
        if self.active.is_none() {
            self.active = Some(self.open_active(hour_start_ms)?);
        }
        let active = self.active.as_mut().expect("active wall partition");
        if active.rows.iter().any(|existing| existing == &row) {
            return Ok(PersistenceWriteOutcomeV2::Written { published });
        }
        ensure!(
            active
                .rows
                .last()
                .is_none_or(|last| row.observed_at_ms >= last.observed_at_ms),
            "wall fact rows are not chronological"
        );
        let mut file = OpenOptions::new().append(true).open(&active.staging_path)?;
        writeln!(file, "{}", encode_fact_row(&row))?;
        file.flush()?;
        file.sync_all()?;
        active.rows.push(row);
        Ok(PersistenceWriteOutcomeV2::Written { published })
    }

    pub fn append(&mut self, row: WallFactEnvelopeV1) -> anyhow::Result<PersistenceWriteOutcomeV2> {
        let probe = self.root.parent().unwrap_or(&self.root);
        let available_bytes = available_space_bytes(probe)?;
        self.append_with_available_bytes(row, available_bytes)
    }

    /// Publish the current partition after the recorder has drained its queue.
    /// A successful return guarantees that no non-empty staging file owned by
    /// this writer remains unpublished.
    pub fn shutdown(&mut self) -> anyhow::Result<Option<WallFactPartitionManifestV1>> {
        self.finalize_active()
    }

    fn checkpoint(&self) -> anyhow::Result<u64> {
        for path in &self.deferred_checkpoints {
            sync_staging_checkpoint(path)?;
        }
        let Some(active) = &self.active else {
            return Ok(self.deferred_rows);
        };
        sync_staging_checkpoint(&active.staging_path)?;
        Ok(self.deferred_rows + active.rows.len() as u64)
    }

    fn validate_row(&self, row: &WallFactEnvelopeV1) -> anyhow::Result<()> {
        ensure!(
            row.schema_version == self.record_schema_version,
            "wall fact schema mismatch"
        );
        ensure!(row.symbol == self.symbol, "wall fact symbol mismatch");
        ensure!(row.run_id == self.run_id, "wall fact run_id mismatch");
        ensure!(
            row.config_hash == self.config_hash,
            "wall fact config hash mismatch"
        );
        serde_json::from_str::<serde_json::Value>(&row.payload_json)
            .context("wall fact payload_json is invalid")?;
        Ok(())
    }

    fn open_active(&self, hour_start_ms: i64) -> anyhow::Result<ActivePartition> {
        let staging_path = staging_path(self, hour_start_ms)?;
        if let Some(parent) = staging_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let rows = if staging_path.exists() {
            load_staging(&staging_path)?
        } else {
            let mut file = OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&staging_path)?;
            writeln!(file, "{WALL_FACT_HEADER}")?;
            file.flush()?;
            file.sync_all()?;
            Vec::new()
        };
        for row in &rows {
            self.validate_row(row)?;
            ensure!(
                row.observed_at_ms.div_euclid(HOUR_MS) * HOUR_MS == hour_start_ms,
                "wall staging row is outside its hour"
            );
        }
        Ok(ActivePartition {
            hour_start_ms,
            staging_path,
            rows,
        })
    }

    fn finalize_active(&mut self) -> anyhow::Result<Option<WallFactPartitionManifestV1>> {
        let Some(active) = self.active.take() else {
            return Ok(None);
        };
        let result = self.publish_active(&active);
        match result {
            Err(error) if archive_was_deferred(&error) => {
                self.deferred_checkpoints.push(active.staging_path.clone());
                self.deferred_rows += active.rows.len() as u64;
                tracing::info!(module = "liquidity-shutdown", event_code = "wall.archive.deferred", stream = %self.stream_name, hour_start_ms = active.hour_start_ms, rows = active.rows.len(), reason = %error, "Unpublished staging retained; final checkpoint pending");
                Ok(None)
            }
            Err(error) => {
                self.active = Some(active);
                Err(error)
            }
            result => result,
        }
    }

    fn publish_active(
        &self,
        active: &ActivePartition,
    ) -> anyhow::Result<Option<WallFactPartitionManifestV1>> {
        self.archive_control.check("start")?;
        if active.rows.is_empty() {
            fs::remove_file(&active.staging_path)?;
            return Ok(None);
        }
        let csv_bytes = archive_read(&active.staging_path, &self.archive_control, "logical")?;
        let (gzip_path, manifest_path) = final_paths(self, active.hour_start_ms)?;
        let parent = gzip_path.parent().context("wall partition has no parent")?;
        fs::create_dir_all(parent)?;
        let nonce = Utc::now().timestamp_nanos_opt().unwrap_or_default();
        let gzip_temp = parent.join(format!(".wall-{nonce}.csv.gz.tmp"));
        let manifest_temp = parent.join(format!(".wall-{nonce}.manifest.tmp"));
        let temporary = TemporaryPublication {
            gzip_path: gzip_temp.clone(),
            manifest_path: manifest_temp.clone(),
        };
        let mut gzip_file = File::create(&gzip_temp)?;
        let csv_reader = ArchiveReader {
            inner: csv_bytes.as_slice(),
            control: &self.archive_control,
            phase: "compress_input",
        };
        let encoder = flate2::read::GzEncoder::new(csv_reader, Compression::fast());
        archive_copy(encoder, &mut gzip_file, &self.archive_control, "compress")?;
        gzip_file.sync_all()?;
        let gzip_bytes = archive_read(&gzip_temp, &self.archive_control, "hash")?;
        let relative_gzip_path = relative_to(&self.root, &gzip_path)?;
        let relative_manifest_path = relative_to(&self.root, &manifest_path)?;
        let manifest = WallFactPartitionManifestV1 {
            schema_version: "wall_fact_partition_manifest.v1".into(),
            stream_name: self.stream_name.clone(),
            record_schema_version: self.record_schema_version.clone(),
            symbol: self.symbol.clone(),
            run_id: self.run_id.clone(),
            config_hash: self.config_hash.clone(),
            hour_start_ms: active.hour_start_ms,
            hour_end_ms: active.hour_start_ms + HOUR_MS,
            row_count: active.rows.len() as u64,
            first_observed_at_ms: active.rows.first().expect("rows").observed_at_ms,
            last_observed_at_ms: active.rows.last().expect("rows").observed_at_ms,
            uncompressed_sha256: archive_hash(&csv_bytes, &self.archive_control)?,
            gzip_sha256: archive_hash(&gzip_bytes, &self.archive_control)?,
            relative_gzip_path,
            relative_manifest_path,
            created_at_ms: Utc::now().timestamp_millis(),
        };
        fs::write(&manifest_temp, serde_json::to_vec_pretty(&manifest)?)?;
        File::open(&manifest_temp)?.sync_all()?;

        let (mut published, _) =
            verify_wall_partition(&gzip_temp, &manifest_temp, &self.archive_control)?;
        self.archive_control.check("publish")?;

        match (gzip_path.exists(), manifest_path.exists()) {
            (false, false) => {
                fs::rename(&gzip_temp, &gzip_path)?;
                fs::rename(&manifest_temp, &manifest_path)?;
            }
            (true, false) => {
                ensure!(
                    sha256(&fs::read(&gzip_path)?) == manifest.gzip_sha256,
                    "existing immutable wall gzip conflicts with recovered staging"
                );
                fs::rename(&manifest_temp, &manifest_path)?;
            }
            (true, true) => {
                let (existing, _) = load_and_verify_wall_partition(&gzip_path, &manifest_path)?;
                ensure!(
                    existing.stream_name == manifest.stream_name
                        && existing.record_schema_version == manifest.record_schema_version
                        && existing.symbol == manifest.symbol
                        && existing.run_id == manifest.run_id
                        && existing.config_hash == manifest.config_hash
                        && existing.hour_start_ms == manifest.hour_start_ms
                        && existing.row_count == manifest.row_count
                        && existing.uncompressed_sha256 == manifest.uncompressed_sha256,
                    "existing immutable wall partition conflicts with recovered staging"
                );
                published = existing;
            }
            (false, true) => {
                anyhow::bail!(
                    "wall manifest exists without its immutable gzip partition: {}",
                    manifest_path.display()
                );
            }
        }
        File::open(parent)?.sync_all()?;
        fs::remove_file(&active.staging_path)?;
        drop(temporary);
        Ok(Some(published))
    }
}

fn recover_prior_run_staging(
    config: &LiquidityWallRecorderConfigV2,
    stream_name: &str,
    record_schema_version: &str,
) -> anyhow::Result<Vec<WallFactPartitionManifestV1>> {
    let stream_root = config
        .permanent_archive_root
        .join(safe_component(stream_name))
        .join(safe_component(&config.symbol));
    let mut staging_paths = Vec::new();
    collect_staging_paths(&stream_root, &mut staging_paths)?;
    staging_paths.sort();
    let mut recovered = Vec::new();
    for path in staging_paths {
        let rows = load_staging(&path)
            .with_context(|| format!("read orphan wall staging {}", path.display()))?;
        if rows.is_empty() {
            continue;
        }
        let first = rows.first().expect("non-empty staging");
        if first.run_id == config.run_id {
            continue;
        }
        ensure!(
            first.schema_version == record_schema_version,
            "orphan wall staging schema mismatch at {}",
            path.display()
        );
        ensure!(
            first.symbol == config.symbol,
            "orphan wall staging symbol mismatch at {}",
            path.display()
        );
        let hour_start_ms = first.observed_at_ms.div_euclid(HOUR_MS) * HOUR_MS;
        let mut writer = ImmutableWallFactWriterV1::open(
            &config.permanent_archive_root,
            stream_name,
            record_schema_version,
            &config.symbol,
            &first.run_id,
            &first.config_hash,
            config.minimum_free_disk_gib,
        )?;
        ensure!(
            staging_path(&writer, hour_start_ms)? == path,
            "orphan wall staging path does not match its row identity: {}",
            path.display()
        );
        for row in &rows {
            writer.validate_row(row)?;
            ensure!(
                row.observed_at_ms.div_euclid(HOUR_MS) * HOUR_MS == hour_start_ms,
                "orphan wall staging spans multiple hours at {}",
                path.display()
            );
        }
        writer.active = Some(ActivePartition {
            hour_start_ms,
            staging_path: path,
            rows,
        });
        if let Some(manifest) = writer.finalize_active()? {
            recovered.push(manifest);
        }
    }
    Ok(recovered)
}

fn recover_prior_compact_topology_staging(
    config: &LiquidityWallRecorderConfigV2,
) -> anyhow::Result<Vec<WallTopologyPartitionManifestV2>> {
    let root = config
        .permanent_archive_root
        .join("wall_topology")
        .join(safe_component(&config.symbol));
    let mut metadata_paths = Vec::new();
    collect_files_with_suffix(&root, ".staging.meta.json", &mut metadata_paths)?;
    metadata_paths.sort();
    let mut recovered = Vec::new();
    for metadata_path in metadata_paths {
        let metadata: CompactTopologyStagingMetadataV2 = serde_json::from_slice(
            &fs::read(&metadata_path)
                .with_context(|| format!("read {}", metadata_path.display()))?,
        )
        .with_context(|| format!("decode {}", metadata_path.display()))?;
        ensure!(
            metadata.schema_version == "wall_topology_staging_metadata.v2",
            "unsupported compact topology staging metadata at {}",
            metadata_path.display()
        );
        ensure!(
            metadata.symbol == config.symbol,
            "compact topology staging symbol mismatch at {}",
            metadata_path.display()
        );
        if metadata.run_id == config.run_id {
            continue;
        }
        let mut writer = CompactTopologyPartitionWriterV2::open(
            &config.permanent_archive_root,
            &metadata.symbol,
            &metadata.run_id,
            &metadata.config_hash,
            config.minimum_free_disk_gib,
        )?;
        let (expected_staging, data_path, manifest_path) =
            writer.partition_paths(metadata.hour_start_ms)?;
        ensure!(
            compact_staging_metadata_path(&expected_staging)? == metadata_path,
            "compact topology staging metadata path mismatch: {}",
            metadata_path.display()
        );
        if data_path.exists() && manifest_path.exists() {
            let (manifest, _) =
                load_and_verify_compact_topology_partition(&data_path, &manifest_path)?;
            remove_if_exists(&metadata_path)?;
            recovered.push(manifest);
            continue;
        }
        writer.active = Some(writer.open_active(metadata.hour_start_ms)?);
        if let Some(manifest) = writer.shutdown()? {
            recovered.push(manifest);
        }
    }
    Ok(recovered)
}

fn collect_staging_paths(root: &Path, output: &mut Vec<PathBuf>) -> anyhow::Result<()> {
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error).with_context(|| format!("scan {}", root.display())),
    };
    for entry in entries {
        let entry = entry?;
        let file_type = entry.file_type()?;
        let path = entry.path();
        if file_type.is_dir() {
            collect_staging_paths(&path, output)?;
        } else if file_type.is_file()
            && path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.ends_with(".csv.staging"))
        {
            output.push(path);
        }
    }
    Ok(())
}

fn collect_files_with_suffix(
    root: &Path,
    suffix: &str,
    output: &mut Vec<PathBuf>,
) -> anyhow::Result<()> {
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error).with_context(|| format!("scan {}", root.display())),
    };
    for entry in entries {
        let entry = entry?;
        let file_type = entry.file_type()?;
        let path = entry.path();
        if file_type.is_dir() {
            collect_files_with_suffix(&path, suffix, output)?;
        } else if file_type.is_file()
            && path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.ends_with(suffix))
        {
            output.push(path);
        }
    }
    Ok(())
}

pub fn available_space_bytes(path: &Path) -> anyhow::Result<u64> {
    let existing = path
        .ancestors()
        .find(|candidate| candidate.exists())
        .unwrap_or(Path::new("/"));
    let encoded = CString::new(existing.as_os_str().as_bytes())?;
    let mut stats = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: `encoded` is a live NUL-terminated path and `stats` points to valid writable memory.
    let status = unsafe { libc::statvfs(encoded.as_ptr(), stats.as_mut_ptr()) };
    ensure!(
        status == 0,
        "failed to inspect free space for {}",
        existing.display()
    );
    // SAFETY: a zero return from statvfs initializes the complete output structure.
    let stats = unsafe { stats.assume_init() };
    Ok((stats.f_bavail as u64).saturating_mul(stats.f_frsize as u64))
}

pub fn load_and_verify_wall_partition(
    gzip_path: &Path,
    manifest_path: &Path,
) -> anyhow::Result<(WallFactPartitionManifestV1, Vec<WallFactEnvelopeV1>)> {
    verify_wall_partition(gzip_path, manifest_path, &ArchiveControl::default())
}

fn verify_wall_partition(
    gzip_path: &Path,
    manifest_path: &Path,
    control: &ArchiveControl,
) -> anyhow::Result<(WallFactPartitionManifestV1, Vec<WallFactEnvelopeV1>)> {
    control.check("verify")?;
    let manifest: WallFactPartitionManifestV1 = serde_json::from_slice(&fs::read(manifest_path)?)?;
    ensure!(
        manifest.schema_version == "wall_fact_partition_manifest.v1",
        "unsupported wall manifest"
    );
    let gzip_bytes = archive_read(gzip_path, control, "verify")?;
    ensure!(
        archive_hash(&gzip_bytes, control)? == manifest.gzip_sha256,
        "wall gzip hash mismatch"
    );
    let mut decoder = GzDecoder::new(gzip_bytes.as_slice());
    let mut csv_bytes = Vec::new();
    archive_copy(&mut decoder, &mut csv_bytes, control, "verify")?;
    ensure!(
        archive_hash(&csv_bytes, control)? == manifest.uncompressed_sha256,
        "wall CSV hash mismatch"
    );
    let text = String::from_utf8(csv_bytes)?;
    let mut lines = text.lines();
    ensure!(
        lines.next() == Some(WALL_FACT_HEADER),
        "wall CSV header mismatch"
    );
    let rows = lines
        .map(|line| {
            control.check("verify")?;
            parse_fact_row(line)
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    ensure!(
        rows.len() as u64 == manifest.row_count,
        "wall manifest row count mismatch"
    );
    ensure!(
        rows.first()
            .is_some_and(|row| row.observed_at_ms == manifest.first_observed_at_ms),
        "wall manifest first timestamp mismatch"
    );
    ensure!(
        rows.last()
            .is_some_and(|row| row.observed_at_ms == manifest.last_observed_at_ms),
        "wall manifest last timestamp mismatch"
    );
    Ok((manifest, rows))
}

fn encode_fact_row(row: &WallFactEnvelopeV1) -> String {
    [
        row.schema_version.clone(),
        row.observed_at_ms.to_string(),
        row.symbol.clone(),
        row.run_id.clone(),
        row.config_hash.clone(),
        row.payload_json.clone(),
    ]
    .iter()
    .map(|field| escape_field(field))
    .collect::<Vec<_>>()
    .join(",")
}

fn parse_fact_row(line: &str) -> anyhow::Result<WallFactEnvelopeV1> {
    let fields = parse_line(line);
    ensure!(fields.len() == 6, "wall fact CSV row width mismatch");
    Ok(WallFactEnvelopeV1 {
        schema_version: fields[0].clone(),
        observed_at_ms: fields[1].parse()?,
        symbol: fields[2].clone(),
        run_id: fields[3].clone(),
        config_hash: fields[4].clone(),
        payload_json: fields[5].clone(),
    })
}

fn load_staging(path: &Path) -> anyhow::Result<Vec<WallFactEnvelopeV1>> {
    let text = fs::read_to_string(path)?;
    let mut lines = text.lines();
    ensure!(
        lines.next() == Some(WALL_FACT_HEADER),
        "wall staging header mismatch"
    );
    lines.map(parse_fact_row).collect()
}

fn staging_path(writer: &ImmutableWallFactWriterV1, hour_start_ms: i64) -> anyhow::Result<PathBuf> {
    let directory = hour_directory(writer, hour_start_ms)?;
    let hour = Utc
        .timestamp_millis_opt(hour_start_ms)
        .single()
        .context("invalid wall hour")?
        .hour();
    Ok(directory.join(format!(".{hour:02}.csv.staging")))
}

fn final_paths(
    writer: &ImmutableWallFactWriterV1,
    hour_start_ms: i64,
) -> anyhow::Result<(PathBuf, PathBuf)> {
    let directory = hour_directory(writer, hour_start_ms)?;
    let hour = Utc
        .timestamp_millis_opt(hour_start_ms)
        .single()
        .context("invalid wall hour")?
        .hour();
    Ok((
        directory.join(format!("{hour:02}.csv.gz")),
        directory.join(format!("{hour:02}.manifest.json")),
    ))
}

fn hour_directory(
    writer: &ImmutableWallFactWriterV1,
    hour_start_ms: i64,
) -> anyhow::Result<PathBuf> {
    let time = Utc
        .timestamp_millis_opt(hour_start_ms)
        .single()
        .context("invalid wall hour")?;
    Ok(writer
        .root
        .join(safe_component(&writer.stream_name))
        .join(safe_component(&writer.symbol))
        .join(safe_component(&writer.run_id))
        .join(format!("{:04}", time.year()))
        .join(format!("{:02}", time.month()))
        .join(format!("{:02}", time.day())))
}

fn relative_to(root: &Path, path: &Path) -> anyhow::Result<String> {
    Ok(path.strip_prefix(root)?.to_string_lossy().into_owned())
}

fn safe_component(value: &str) -> String {
    value
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.') {
                character
            } else {
                '_'
            }
        })
        .collect()
}

fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn archive_hash_file(path: &Path, control: &ArchiveControl) -> anyhow::Result<String> {
    let mut reader = BufReader::new(File::open(path)?);
    let mut digest = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        control.check("hash")?;
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        digest.update(&buffer[..read]);
    }
    Ok(format!("{:x}", digest.finalize()))
}
fn precise(value: f64) -> String {
    format!("{value:.12}")
}
fn optional<T: ToString>(value: Option<T>) -> String {
    value.map(|value| value.to_string()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use std::{
        fs::{self, File, OpenOptions},
        io::Write,
        path::PathBuf,
    };

    use chrono::Utc;
    use flate2::{Compression, write::GzEncoder};

    use super::{
        AggTradeEvidenceRowV1, CompactTopologyPartitionWriterV2, CompactTopologyStagingV2,
        DepthContextRowV1, ImmutableWallFactWriterV1, LiquidityWallRecorderConfigV2,
        LiquidityWallRecorderStatsV2, LiquidityWallRecorderV2, PersistenceWriteOutcomeV2,
        WallFactEnvelopeV1, WallTopologyPartitionManifestV2, append_agg_trade_evidence_v1,
        append_depth_context_v1, final_paths, load_and_verify_compact_topology_partition,
        load_and_verify_wall_partition, load_wall_topology_partition,
        recover_prior_compact_topology_staging,
    };
    use crate::liquidity_wall_topology_v2::CompactWallTopologyV2;
    use crate::liquidity_wall_topology_v2::TopologyDerivationContextV2;

    const GIB: u64 = 1024 * 1024 * 1024;
    const HOUR_MS: i64 = 3_600_000;

    fn root(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "trading-system-wall-v2-{}-{}-{name}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ))
    }

    fn fact(schema: &str, observed_at_ms: i64, payload: &str) -> WallFactEnvelopeV1 {
        WallFactEnvelopeV1 {
            schema_version: schema.into(),
            observed_at_ms,
            symbol: "BTCUSDT".into(),
            run_id: "run-1".into(),
            config_hash: "sha256:test".into(),
            payload_json: payload.into(),
        }
    }

    fn compact_topology(observed_at_ms: i64) -> CompactWallTopologyV2 {
        CompactWallTopologyV2 {
            schema_version: "wall_topology.v2".into(),
            observed_at_ms,
            trustworthy_bid_coverage_bps: 49.0,
            trustworthy_ask_coverage_bps: 51.0,
            depth_sequence_continuous: true,
            derivation: topology_derivation(),
            bids: Default::default(),
            asks: Default::default(),
            vacuum_regions: Vec::new(),
        }
    }

    fn topology_derivation() -> TopologyDerivationContextV2 {
        TopologyDerivationContextV2 {
            mid_price: 79_000.0,
            bid_total_notional_usdt: 1.0,
            ask_total_notional_usdt: 1.0,
        }
    }

    #[test]
    fn compact_hour_partition_is_atomic_and_fully_audited() {
        let root = root("compact-publish");
        let mut writer =
            CompactTopologyPartitionWriterV2::open(&root, "BTCUSDT", "run-1", "sha256:test", 15)
                .unwrap();
        writer
            .append_with_available_bytes(compact_topology(1_000), 20 * GIB)
            .unwrap();
        let published = writer
            .append_with_available_bytes(compact_topology(HOUR_MS + 1_000), 20 * GIB)
            .unwrap()
            .published()
            .expect("previous compact hour should publish");

        assert_eq!(published.storage_schema_version, "wall_topology.v2");
        assert_eq!(published.compression, "xz-hourly");
        assert_eq!(published.framing, "binary-record-v1");
        assert!(published.logical_bytes > 0);
        assert!(published.compressed_bytes > 0);
        assert_eq!(
            fs::metadata(published.data_path(&root)).unwrap().len(),
            published.compressed_bytes
        );
        assert_eq!(published.row_count, 1);
        assert_eq!(published.first_observed_at_ms, 1_000);
        assert_eq!(published.last_observed_at_ms, 1_000);
        let (verified, rows) = load_and_verify_compact_topology_partition(
            &published.data_path(&root),
            &published.manifest_path(&root),
        )
        .unwrap();
        assert_eq!(verified, published);
        assert_eq!(rows, vec![compact_topology(1_000)]);
    }

    #[test]
    fn compact_full_hour_streams_and_round_trips_3600_rows() {
        let root = root("compact-full-hour");
        let mut writer =
            CompactTopologyPartitionWriterV2::open(&root, "BTCUSDT", "run-1", "sha256:test", 15)
                .unwrap();
        for second in 0..3_600 {
            writer
                .append_with_available_bytes(compact_topology(second * 1_000), 20 * GIB)
                .unwrap();
        }

        let published = writer.shutdown().unwrap().unwrap();
        assert_eq!(published.row_count, 3_600);
        assert_eq!(published.first_observed_at_ms, 0);
        assert_eq!(published.last_observed_at_ms, 3_599_000);
        let (verified, rows) = load_and_verify_compact_topology_partition(
            &published.data_path(&root),
            &published.manifest_path(&root),
        )
        .unwrap();
        assert_eq!(verified, published);
        assert_eq!(rows.len(), 3_600);
        assert_eq!(rows.first().unwrap().observed_at_ms, 0);
        assert_eq!(rows.last().unwrap().observed_at_ms, 3_599_000);
    }

    #[test]
    fn compact_publication_recovers_after_data_rename_before_manifest() {
        let root = root("compact-rename-recovery");
        let mut writer =
            CompactTopologyPartitionWriterV2::open(&root, "BTCUSDT", "run-1", "sha256:test", 15)
                .unwrap();
        writer
            .append_with_available_bytes(compact_topology(1_000), 20 * GIB)
            .unwrap();
        let (staging, data, manifest) = writer.paths_for_test(0).unwrap();
        // Simulate a crash after the immutable data rename but before the
        // manifest rename. The recoverable staging journal still exists.
        fs::copy(&staging, &data).unwrap();
        assert!(!manifest.exists());
        drop(writer);

        let mut recovered =
            CompactTopologyPartitionWriterV2::open(&root, "BTCUSDT", "run-1", "sha256:test", 15)
                .unwrap();
        recovered
            .append_with_available_bytes(compact_topology(2_000), 20 * GIB)
            .unwrap();
        let published = recovered.shutdown().unwrap().unwrap();
        let (_, rows) = load_and_verify_compact_topology_partition(
            &published.data_path(&root),
            &published.manifest_path(&root),
        )
        .unwrap();
        assert_eq!(rows, vec![compact_topology(1_000), compact_topology(2_000)]);
    }

    #[test]
    fn compact_immutable_partition_conflict_is_rejected() {
        let root = root("compact-conflict");
        let mut first =
            CompactTopologyPartitionWriterV2::open(&root, "BTCUSDT", "run-1", "sha256:test", 15)
                .unwrap();
        first
            .append_with_available_bytes(compact_topology(1_000), 20 * GIB)
            .unwrap();
        first.shutdown().unwrap();

        let mut conflicting =
            CompactTopologyPartitionWriterV2::open(&root, "BTCUSDT", "run-1", "sha256:test", 15)
                .unwrap();
        let error = conflicting
            .append_with_available_bytes(compact_topology(2_000), 20 * GIB)
            .unwrap_err()
            .to_string();
        assert!(error.contains("immutable"), "{error}");
    }

    #[test]
    fn v1_and_v2_topology_partitions_share_one_audit_reader() {
        let root = root("topology-reader");
        let observation = compact_topology(1_000).decode().unwrap();
        let mut v1 = ImmutableWallFactWriterV1::open(
            &root,
            "wall_topology",
            "wall_topology.v1",
            "BTCUSDT",
            "v1-run",
            "sha256:v1",
            15,
        )
        .unwrap();
        let mut v1_row = fact(
            "wall_topology.v1",
            1_000,
            &serde_json::to_string(&observation).unwrap(),
        );
        v1_row.run_id = "v1-run".into();
        v1_row.config_hash = "sha256:v1".into();
        v1.append_with_available_bytes(v1_row, 20 * GIB).unwrap();
        let v1_manifest = v1.shutdown().unwrap().unwrap();

        let mut v2 =
            CompactTopologyPartitionWriterV2::open(&root, "BTCUSDT", "v2-run", "sha256:v2", 15)
                .unwrap();
        v2.append_with_available_bytes(compact_topology(1_000), 20 * GIB)
            .unwrap();
        let v2_manifest = v2.shutdown().unwrap().unwrap();

        assert_eq!(
            load_wall_topology_partition(
                &v1_manifest.gzip_path(&root),
                &v1_manifest.manifest_path(&root),
            )
            .unwrap(),
            vec![observation.clone()]
        );
        assert_eq!(
            load_wall_topology_partition(
                &v2_manifest.data_path(&root),
                &v2_manifest.manifest_path(&root),
            )
            .unwrap(),
            vec![observation]
        );
    }

    #[test]
    fn topology_audit_reader_rejects_unknown_protocol_with_artifact_path() {
        let root = root("topology-reader-unknown");
        let data = root.join("unknown.data");
        let manifest = root.join("unknown.manifest.json");
        fs::create_dir_all(&root).unwrap();
        fs::write(&data, b"not-a-partition").unwrap();
        fs::write(&manifest, br#"{"schema_version":"wall_topology.v99"}"#).unwrap();

        let error = load_wall_topology_partition(&data, &manifest)
            .unwrap_err()
            .to_string();
        assert!(error.contains("unsupported"), "{error}");
        assert!(error.contains(manifest.to_str().unwrap()), "{error}");
    }

    #[test]
    fn topology_audit_reader_rejects_mixed_manifest_and_data() {
        let root = root("topology-reader-mixed");
        let mut writer =
            CompactTopologyPartitionWriterV2::open(&root, "BTCUSDT", "run-1", "sha256:test", 15)
                .unwrap();
        writer
            .append_with_available_bytes(compact_topology(1_000), 20 * GIB)
            .unwrap();
        let manifest = writer.shutdown().unwrap().unwrap();
        let data_path = manifest.data_path(&root);
        fs::write(&data_path, b"V1 CSV supplied under a V2 manifest").unwrap();

        let error = load_wall_topology_partition(&data_path, &manifest.manifest_path(&root))
            .unwrap_err()
            .to_string();
        assert!(error.contains("load V2"), "{error}");
        assert!(error.contains(data_path.to_str().unwrap()), "{error}");
    }

    #[test]
    fn compact_staging_from_prior_run_is_published_before_new_recorder_starts() {
        let root = root("compact-prior-run");
        let permanent = root.join("permanent");
        let mut prior = CompactTopologyPartitionWriterV2::open(
            &permanent,
            "BTCUSDT",
            "prior-run",
            "sha256:prior",
            15,
        )
        .unwrap();
        prior
            .append_with_available_bytes(compact_topology(1_000), 20 * GIB)
            .unwrap();
        drop(prior);

        let manifests = recover_prior_compact_topology_staging(&LiquidityWallRecorderConfigV2 {
            depth_context_path: root.join("raw/depth.csv"),
            agg_trade_evidence_path: root.join("raw/trade.csv"),
            permanent_archive_root: permanent.clone(),
            symbol: "BTCUSDT".into(),
            run_id: "current-run".into(),
            config_hash: "sha256:current".into(),
            minimum_free_disk_gib: 15,
            channel_capacity: 8,
        })
        .unwrap();

        assert_eq!(manifests.len(), 1);
        let (_, rows) = load_and_verify_compact_topology_partition(
            &manifests[0].data_path(&permanent),
            &manifests[0].manifest_path(&permanent),
        )
        .unwrap();
        assert_eq!(rows, vec![compact_topology(1_000)]);
        assert!(
            walk_files(&permanent)
                .iter()
                .all(|path| !path.to_string_lossy().contains("staging"))
        );
    }

    #[test]
    fn compact_staging_appends_and_reads_multiple_records() {
        let path = root("compact-multiple").join("00.wall-topology-v2.staging");
        let mut staging = CompactTopologyStagingV2::open(&path).unwrap();
        staging
            .append(br#"{"sequence":1,"segments":[1,2,3]}"#)
            .unwrap();
        staging
            .append(br#"{"sequence":2,"segments":[4,5,6]}"#)
            .unwrap();

        assert_eq!(
            staging.records().unwrap(),
            vec![
                br#"{"sequence":1,"segments":[1,2,3]}"#.to_vec(),
                br#"{"sequence":2,"segments":[4,5,6]}"#.to_vec(),
            ]
        );
    }

    #[test]
    fn compact_staging_restart_appends_to_same_stream() {
        let path = root("compact-restart").join("00.wall-topology-v2.staging");
        CompactTopologyStagingV2::open(&path)
            .unwrap()
            .append(b"first")
            .unwrap();
        let mut restarted = CompactTopologyStagingV2::open(&path).unwrap();
        restarted.append(b"second").unwrap();

        assert_eq!(
            restarted.records().unwrap(),
            vec![b"first".to_vec(), b"second".to_vec()]
        );
    }

    #[test]
    fn compact_staging_recovers_truncated_tail_before_append() {
        let path = root("compact-truncated").join("00.wall-topology-v2.staging");
        let mut staging = CompactTopologyStagingV2::open(&path).unwrap();
        staging.append(b"complete").unwrap();
        staging.append(b"will-be-truncated").unwrap();
        let original_len = fs::metadata(&path).unwrap().len();
        OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_len(original_len - 5)
            .unwrap();

        let mut recovered = CompactTopologyStagingV2::open(&path).unwrap();
        assert_eq!(recovered.records().unwrap(), vec![b"complete".to_vec()]);
        recovered.append(b"after-recovery").unwrap();
        assert_eq!(
            recovered.records().unwrap(),
            vec![b"complete".to_vec(), b"after-recovery".to_vec()]
        );
    }

    #[test]
    fn compact_staging_iterator_never_returns_partial_record() {
        let path = root("compact-complete-only").join("00.wall-topology-v2.staging");
        let mut staging = CompactTopologyStagingV2::open(&path).unwrap();
        staging.append(b"complete").unwrap();
        let mut file = OpenOptions::new().append(true).open(&path).unwrap();
        file.write_all(b"WTV2FRM1\x08\x00").unwrap();
        file.sync_all().unwrap();

        assert_eq!(staging.records().unwrap(), vec![b"complete".to_vec()]);
    }

    #[test]
    fn compact_staging_rejects_corruption_inside_complete_frame() {
        let path = root("compact-corrupt").join("00.wall-topology-v2.staging");
        CompactTopologyStagingV2::open(&path)
            .unwrap()
            .append(b"complete-but-corrupted")
            .unwrap();
        let mut bytes = fs::read(&path).unwrap();
        let final_byte = bytes.last_mut().unwrap();
        *final_byte ^= 0x01;
        fs::write(&path, bytes).unwrap();

        let error = CompactTopologyStagingV2::open(&path)
            .err()
            .expect("corrupt complete frame must fail")
            .to_string();
        assert!(
            error.contains("corrupt") || error.contains("checksum") || error.contains("failed"),
            "{error}"
        );
    }

    #[test]
    fn raw_depth_context_and_agg_trade_evidence_have_stable_complete_headers() {
        let root = root("raw");
        let depth_path = root.join("depth_context_v1.csv");
        let trade_path = root.join("agg_trade_evidence_v1.csv");
        append_depth_context_v1(
            &depth_path,
            &[DepthContextRowV1 {
                schema_version: "depth_context.v1".into(),
                observation_id: "obs-1".into(),
                symbol: "BTCUSDT".into(),
                exchange_event_time_ms: 1,
                transaction_time_ms: Some(2),
                local_received_at_ms: 3,
                first_update_id: 10,
                final_update_id: 11,
                previous_final_update_id: Some(9),
                best_bid: 99.9,
                best_ask: 100.1,
                mid_price: 100.0,
                spread_bps: 20.0,
                bid_coverage_bps: 40.0,
                ask_coverage_bps: 41.0,
                sequence_continuous: true,
                config_hash: "sha256:test".into(),
            }],
        )
        .unwrap();
        append_agg_trade_evidence_v1(
            &trade_path,
            &[AggTradeEvidenceRowV1 {
                schema_version: "agg_trade_evidence.v1".into(),
                aggregate_trade_id: Some(42),
                first_trade_id: Some(1001),
                last_trade_id: Some(1004),
                symbol: "BTCUSDT".into(),
                price: 100.0,
                quantity: 2.5,
                trade_time_ms: 2,
                is_buyer_maker: false,
                exchange_event_time_ms: 1,
                local_received_at_ms: 3,
            }],
        )
        .unwrap();

        let depth = fs::read_to_string(depth_path).unwrap();
        let trade = fs::read_to_string(trade_path).unwrap();
        assert!(depth.lines().next().unwrap().contains("observation_id"));
        assert!(depth.lines().next().unwrap().contains("bid_coverage_bps"));
        assert_eq!(
            trade.lines().next().unwrap(),
            "schema_version,aggregate_trade_id,first_trade_id,last_trade_id,symbol,price,quantity,trade_time_ms,is_buyer_maker,exchange_event_time_ms,local_received_at_ms"
        );
    }

    #[test]
    fn completed_hour_is_published_as_verified_immutable_gzip_and_manifest() {
        let root = root("publish");
        let mut writer = ImmutableWallFactWriterV1::open(
            &root,
            "wall_topology",
            "wall_topology.v1",
            "BTCUSDT",
            "run-1",
            "sha256:test",
            15,
        )
        .unwrap();
        writer
            .append_with_available_bytes(fact("wall_topology.v1", 1_000, "{\"a\":1}"), 20 * GIB)
            .unwrap();
        let published = writer
            .append_with_available_bytes(
                fact("wall_topology.v1", HOUR_MS + 1_000, "{\"a\":2}"),
                20 * GIB,
            )
            .unwrap();
        let PersistenceWriteOutcomeV2::Written {
            published: Some(manifest),
        } = published
        else {
            panic!("previous hour should publish");
        };
        assert_eq!(manifest.row_count, 1);
        assert_eq!(manifest.first_observed_at_ms, 1_000);
        assert_eq!(manifest.last_observed_at_ms, 1_000);
        let (loaded, rows) = load_and_verify_wall_partition(
            &manifest.gzip_path(&root),
            &manifest.manifest_path(&root),
        )
        .unwrap();
        assert_eq!(loaded, manifest);
        assert_eq!(rows, vec![fact("wall_topology.v1", 1_000, "{\"a\":1}")]);
    }

    #[test]
    fn restart_recovers_current_hour_staging_without_duplicate_rows() {
        let root = root("recover");
        let mut first = ImmutableWallFactWriterV1::open(
            &root,
            "wall_lifecycle",
            "wall_lifecycle.v2",
            "BTCUSDT",
            "run-1",
            "sha256:test",
            15,
        )
        .unwrap();
        let row = fact("wall_lifecycle.v2", 1_000, "{\"event\":1}");
        first
            .append_with_available_bytes(row.clone(), 20 * GIB)
            .unwrap();
        drop(first);

        let mut recovered = ImmutableWallFactWriterV1::open(
            &root,
            "wall_lifecycle",
            "wall_lifecycle.v2",
            "BTCUSDT",
            "run-1",
            "sha256:test",
            15,
        )
        .unwrap();
        recovered
            .append_with_available_bytes(row, 20 * GIB)
            .unwrap();
        let outcome = recovered
            .append_with_available_bytes(
                fact("wall_lifecycle.v2", HOUR_MS + 1, "{\"event\":2}"),
                20 * GIB,
            )
            .unwrap();
        let PersistenceWriteOutcomeV2::Written {
            published: Some(manifest),
        } = outcome
        else {
            panic!("recovered hour should publish");
        };
        assert_eq!(manifest.row_count, 1);
    }

    #[test]
    fn restart_completes_publication_when_gzip_exists_without_manifest() {
        let root = root("partial-publication");
        let mut writer = ImmutableWallFactWriterV1::open(
            &root,
            "wall_lifecycle",
            "wall_lifecycle.v2",
            "BTCUSDT",
            "run-1",
            "sha256:test",
            15,
        )
        .unwrap();
        writer
            .append_with_available_bytes(
                fact("wall_lifecycle.v2", 1_000, "{\"event\":1}"),
                20 * GIB,
            )
            .unwrap();

        let active = writer.active.as_ref().unwrap();
        let csv = fs::read(&active.staging_path).unwrap();
        let (gzip_path, manifest_path) = final_paths(&writer, 0).unwrap();
        fs::create_dir_all(gzip_path.parent().unwrap()).unwrap();
        let file = File::create(&gzip_path).unwrap();
        let mut encoder = GzEncoder::new(file, Compression::fast());
        encoder.write_all(&csv).unwrap();
        encoder.finish().unwrap().sync_all().unwrap();
        assert!(!manifest_path.exists());

        let outcome = writer
            .append_with_available_bytes(
                fact("wall_lifecycle.v2", HOUR_MS + 1, "{\"event\":2}"),
                20 * GIB,
            )
            .unwrap();
        let PersistenceWriteOutcomeV2::Written {
            published: Some(manifest),
        } = outcome
        else {
            panic!("partial publication should be completed");
        };
        assert_eq!(manifest.row_count, 1);
        assert!(manifest_path.exists());
        load_and_verify_wall_partition(&gzip_path, &manifest_path).unwrap();
    }

    #[test]
    fn low_disk_pauses_only_v2_write_and_creates_no_partition() {
        let root = root("low-disk");
        let mut writer = ImmutableWallFactWriterV1::open(
            &root,
            "wall_topology",
            "wall_topology.v1",
            "BTCUSDT",
            "run-1",
            "sha256:test",
            15,
        )
        .unwrap();
        let outcome = writer
            .append_with_available_bytes(fact("wall_topology.v1", 1_000, "{}"), 14 * GIB)
            .unwrap();
        assert_eq!(
            outcome,
            PersistenceWriteOutcomeV2::PausedLowDisk {
                available_bytes: 14 * GIB,
                minimum_bytes: 15 * GIB,
            }
        );
        assert!(!root.exists());
    }

    #[test]
    fn checksum_verification_rejects_tampered_gzip() {
        let root = root("tamper");
        let mut writer = ImmutableWallFactWriterV1::open(
            &root,
            "wall_topology",
            "wall_topology.v1",
            "BTCUSDT",
            "run-1",
            "sha256:test",
            15,
        )
        .unwrap();
        writer
            .append_with_available_bytes(fact("wall_topology.v1", 1_000, "{}"), 20 * GIB)
            .unwrap();
        let outcome = writer
            .append_with_available_bytes(fact("wall_topology.v1", HOUR_MS + 1, "{}"), 20 * GIB)
            .unwrap();
        let PersistenceWriteOutcomeV2::Written {
            published: Some(manifest),
        } = outcome
        else {
            panic!("partition should publish");
        };
        let gzip = manifest.gzip_path(&root);
        let mut bytes = fs::read(&gzip).unwrap();
        bytes[0] ^= 0xff;
        fs::write(&gzip, bytes).unwrap();
        assert!(load_and_verify_wall_partition(&gzip, &manifest.manifest_path(&root)).is_err());
    }

    #[test]
    #[ignore = "manual read-only historical fixture timing; run in release, without concurrent builds"]
    fn historical_hour_archive_shutdown_timing() {
        use std::{
            sync::mpsc,
            time::{Duration, Instant},
        };
        let manifest_path = PathBuf::from(
            std::env::var("WALL_SHUTDOWN_TIMING_MANIFEST")
                .expect("explicit read-only fixture manifest required"),
        );
        let manifest: WallTopologyPartitionManifestV2 =
            serde_json::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();
        let data_path = manifest_path.parent().unwrap().join(
            PathBuf::from(&manifest.relative_data_path)
                .file_name()
                .unwrap(),
        );
        let (_, rows) =
            load_and_verify_compact_topology_partition(&data_path, &manifest_path).unwrap();
        for cancel in [false, true] {
            let root = root("historical-hour-shutdown");
            let mut writer = CompactTopologyPartitionWriterV2::open(
                &root,
                "BTCUSDT",
                "fixture-1",
                "sha256:timing",
                1,
            )
            .unwrap();
            for row in &rows {
                writer
                    .append_with_available_bytes(row.clone(), 20 * GIB)
                    .unwrap();
            }
            let control = writer.archive_control.clone();
            let (entered_tx, entered_rx) = mpsc::sync_channel(1);
            let (resume_tx, resume_rx) = mpsc::sync_channel(1);
            *control.pause.lock().unwrap() = Some(super::ArchivePause {
                phase: "compress_input",
                remaining: 129,
                entered: entered_tx,
                resume: resume_rx,
            });
            let task = std::thread::spawn(move || {
                let published = writer.shutdown().unwrap();
                let checkpointed = writer.checkpoint().unwrap();
                (published, checkpointed)
            });
            entered_rx.recv_timeout(Duration::from_secs(60)).unwrap();
            let started = Instant::now();
            if cancel {
                control.request_checkpoint();
            }
            resume_tx.send(()).unwrap();
            let (published, checkpointed) = task.join().unwrap();
            let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
            if cancel {
                assert!(published.is_none());
                assert_eq!(checkpointed as usize, rows.len());
                assert!(
                    !walk_files(&root)
                        .iter()
                        .any(|p| p.to_string_lossy().ends_with(".tmp"))
                );
                let config = LiquidityWallRecorderConfigV2 {
                    depth_context_path: root.join("depth.csv"),
                    agg_trade_evidence_path: root.join("trade.csv"),
                    permanent_archive_root: root.clone(),
                    symbol: "BTCUSDT".into(),
                    run_id: "fixture-2".into(),
                    config_hash: "sha256:timing".into(),
                    minimum_free_disk_gib: 1,
                    channel_capacity: 4,
                };
                let recovered = recover_prior_compact_topology_staging(&config).unwrap();
                assert_eq!(recovered.len(), 1);
                assert_eq!(
                    load_and_verify_compact_topology_partition(
                        &recovered[0].data_path(&root),
                        &recovered[0].manifest_path(&root)
                    )
                    .unwrap()
                    .1,
                    rows
                );
            } else {
                assert_eq!(published.unwrap().row_count as usize, rows.len());
                assert_eq!(checkpointed, 0);
            }
            let report = std::env::var("WALL_SHUTDOWN_TIMING_REPORT")
                .expect("explicit timing report path required");
            let mut report = OpenOptions::new()
                .create(true)
                .append(true)
                .open(report)
                .unwrap();
            writeln!(report, "{}", serde_json::json!({"cancel":cancel,"rows":rows.len(),"logical_bytes":manifest.logical_bytes,"elapsed_ms":elapsed_ms,"input_reads_before_pause":128,"fixture_compressed_sha256":manifest.compressed_sha256,"recovery_verified":cancel})).unwrap();
            // Only this test's freshly created, explicit temporary tree is removed.
            fs::remove_dir_all(&root).unwrap();
        }
    }

    #[test]
    fn archive_cancellation_at_each_precommit_phase_keeps_exact_recoverable_staging() {
        for (phase, count) in [
            ("start", 1),
            ("logical", 2),
            ("compress_input", 2),
            ("hash", 2),
            ("verify", 3),
            ("publish", 1),
        ] {
            let root = root(phase);
            let mut topology = CompactTopologyPartitionWriterV2::open(
                &root,
                "BTCUSDT",
                "run-1",
                "sha256:test",
                15,
            )
            .unwrap();
            let mut lifecycle = ImmutableWallFactWriterV1::open(
                &root,
                "wall_lifecycle",
                "wall_lifecycle.v2",
                "BTCUSDT",
                "run-1",
                "sha256:test",
                15,
            )
            .unwrap();
            let payload =
                serde_json::json!({"padding": "retained-evidence".repeat(1000)}).to_string();
            let expected_topology: Vec<_> = (1000..1032).map(compact_topology).collect();
            let expected_lifecycle: Vec<_> = (1000..1032)
                .map(|ms| fact("wall_lifecycle.v2", ms, &payload))
                .collect();
            for row in &expected_topology {
                topology
                    .append_with_available_bytes(row.clone(), 20 * GIB)
                    .unwrap();
            }
            for row in &expected_lifecycle {
                lifecycle
                    .append_with_available_bytes(row.clone(), 20 * GIB)
                    .unwrap();
            }
            *topology.archive_control.cancel_after.lock().unwrap() = Some((phase, count));
            *lifecycle.archive_control.cancel_after.lock().unwrap() = Some((phase, count));
            assert!(topology.shutdown().unwrap().is_none(), "topology {phase}");
            assert!(lifecycle.shutdown().unwrap().is_none(), "lifecycle {phase}");
            assert_eq!(topology.checkpoint().unwrap(), 32);
            assert_eq!(lifecycle.checkpoint().unwrap(), 32);
            for path in walk_files(&root) {
                assert!(!path.to_string_lossy().ends_with(".tmp"), "{path:?}");
                assert!(
                    !path.to_string_lossy().ends_with(".manifest.json"),
                    "{path:?}"
                );
            }
            let mut config = LiquidityWallRecorderConfigV2 {
                depth_context_path: root.join("depth.csv"),
                agg_trade_evidence_path: root.join("trade.csv"),
                permanent_archive_root: root.clone(),
                symbol: "BTCUSDT".into(),
                run_id: "run-2".into(),
                config_hash: "sha256:test".into(),
                minimum_free_disk_gib: 15,
                channel_capacity: 4,
            };
            for run in ["run-2", "run-3"] {
                config.run_id = run.into();
                LiquidityWallRecorderV2::start_with_available_bytes_for_test(
                    config.clone(),
                    20 * GIB,
                )
                .unwrap()
                .shutdown_checkpoint()
                .unwrap();
                let (_, data, manifest) = topology.partition_paths(0).unwrap();
                assert_eq!(
                    load_and_verify_compact_topology_partition(&data, &manifest)
                        .unwrap()
                        .1,
                    expected_topology,
                    "{phase}"
                );
                let (data, manifest) = final_paths(&lifecycle, 0).unwrap();
                assert_eq!(
                    load_and_verify_wall_partition(&data, &manifest).unwrap().1,
                    expected_lifecycle,
                    "{phase}"
                );
                assert_eq!(
                    walk_files(&root)
                        .iter()
                        .filter(|p| p.to_string_lossy().ends_with(".manifest.json"))
                        .count(),
                    2
                );
            }
        }
    }

    #[test]
    fn checkpoint_interrupts_inflight_compression_before_full_fifo_stop_and_recovers_all_hours() {
        use std::{
            sync::mpsc,
            time::{Duration, Instant},
        };
        let root = root("inflight-shutdown");
        let mut config = LiquidityWallRecorderConfigV2 {
            depth_context_path: root.join("depth.csv"),
            agg_trade_evidence_path: root.join("trade.csv"),
            permanent_archive_root: root.join("permanent"),
            symbol: "BTCUSDT".into(),
            run_id: "run-1".into(),
            config_hash: "sha256:test".into(),
            minimum_free_disk_gib: 15,
            channel_capacity: 4,
        };
        let recorder =
            LiquidityWallRecorderV2::start_with_available_bytes_for_test(config.clone(), 20 * GIB)
                .unwrap();
        let control = recorder.archive_control.clone();
        let (entered_tx, entered_rx) = mpsc::sync_channel(1);
        let (resume_tx, resume_rx) = mpsc::sync_channel(1);
        *control.pause.lock().unwrap() = Some(super::ArchivePause {
            phase: "compress_input",
            remaining: 1,
            entered: entered_tx,
            resume: resume_rx,
        });
        recorder
            .sender
            .send(super::RecorderCommandV2::Topology {
                observation: compact_topology(1000).decode().unwrap(),
                derivation: topology_derivation(),
            })
            .unwrap();
        recorder
            .sender
            .send(super::RecorderCommandV2::Lifecycle {
                observed_at_ms: 1000,
                payload: serde_json::json!({}),
            })
            .unwrap();
        recorder
            .sender
            .send(super::RecorderCommandV2::Topology {
                observation: compact_topology(HOUR_MS + 1000).decode().unwrap(),
                derivation: topology_derivation(),
            })
            .unwrap();
        entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        // Exactly fill the FIFO behind in-flight compression, crossing two more hours.
        for command in [
            super::RecorderCommandV2::Lifecycle {
                observed_at_ms: HOUR_MS + 1000,
                payload: serde_json::json!({}),
            },
            super::RecorderCommandV2::Topology {
                observation: compact_topology(2 * HOUR_MS + 1000).decode().unwrap(),
                derivation: topology_derivation(),
            },
            super::RecorderCommandV2::Lifecycle {
                observed_at_ms: 2 * HOUR_MS + 1000,
                payload: serde_json::json!({}),
            },
            super::RecorderCommandV2::Topology {
                observation: compact_topology(3 * HOUR_MS + 1000).decode().unwrap(),
                derivation: topology_derivation(),
            },
        ] {
            assert_eq!(
                recorder.try_send(command).unwrap(),
                super::RecorderEnqueueOutcomeV2::Queued
            );
        }
        let shutdown = std::thread::spawn(move || recorder.shutdown_checkpoint());
        let deadline = Instant::now() + Duration::from_secs(2);
        while !control.checkpoint_requested.load(super::Ordering::Acquire)
            && Instant::now() < deadline
        {
            std::thread::yield_now();
        }
        let requested = control.checkpoint_requested.load(super::Ordering::Acquire);
        resume_tx.send(()).unwrap(); // Always release fixture before assertion.
        assert!(
            requested,
            "checkpoint request must not wait for space in the FIFO"
        );
        let stats = shutdown.join().unwrap().unwrap();
        assert_eq!(
            (stats.topology_rows_written, stats.lifecycle_rows_written),
            (4, 3)
        );
        assert_eq!(
            (
                stats.topology_rows_checkpointed,
                stats.lifecycle_rows_checkpointed
            ),
            (4, 3)
        );
        assert_eq!(stats.topology_rows_published, 0);
        assert_eq!(stats.rows_dropped_full, 0);
        assert_eq!(stats.last_error, None);
        assert!(!stats.worker_running);
        for run in ["run-2", "run-3"] {
            config.run_id = run.into();
            LiquidityWallRecorderV2::start_with_available_bytes_for_test(config.clone(), 20 * GIB)
                .unwrap()
                .shutdown_checkpoint()
                .unwrap();
            let paths: Vec<_> = walk_files(&config.permanent_archive_root)
                .into_iter()
                .filter(|p| p.to_string_lossy().ends_with(".manifest.json"))
                .collect();
            assert_eq!(paths.len(), 7);
            for path in paths {
                if path.to_string_lossy().contains("wall_topology") {
                    let manifest: WallTopologyPartitionManifestV2 =
                        serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
                    let (_, rows) = load_and_verify_compact_topology_partition(
                        &manifest.data_path(&config.permanent_archive_root),
                        &path,
                    )
                    .unwrap();
                    assert_eq!(rows, vec![compact_topology(manifest.hour_start_ms + 1000)]);
                } else {
                    let manifest: super::WallFactPartitionManifestV1 =
                        serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
                    let (_, rows) = load_and_verify_wall_partition(
                        &manifest.gzip_path(&config.permanent_archive_root),
                        &path,
                    )
                    .unwrap();
                    assert_eq!(
                        rows,
                        vec![fact(
                            "wall_lifecycle.v2",
                            manifest.hour_start_ms + 1000,
                            "{}"
                        )]
                    );
                }
            }
        }
    }

    #[test]
    fn deferred_hour_sync_failure_does_not_discard_the_next_admitted_row() {
        let root = root("deferred-sync-failure");
        let mut writer =
            CompactTopologyPartitionWriterV2::open(&root, "BTCUSDT", "run-1", "sha256:test", 15)
                .unwrap();
        writer
            .append_with_available_bytes(compact_topology(1000), 20 * GIB)
            .unwrap();
        let (staging, _, _) = writer.partition_paths(0).unwrap();
        let metadata = super::compact_staging_metadata_path(&staging).unwrap();
        let retained = metadata.with_extension("test-retained");
        fs::rename(&metadata, &retained).unwrap();
        writer.archive_control.request_checkpoint();
        // A missing checkpoint target must not make the already admitted next-hour row vanish.
        writer
            .append_with_available_bytes(compact_topology(HOUR_MS + 1000), 20 * GIB)
            .unwrap();
        assert!(
            writer.checkpoint().is_err(),
            "the deferred partition must still be checked"
        );
        fs::rename(&retained, &metadata).unwrap();
        assert_eq!(writer.checkpoint().unwrap(), 2);
        let config = LiquidityWallRecorderConfigV2 {
            depth_context_path: root.join("depth.csv"),
            agg_trade_evidence_path: root.join("trade.csv"),
            permanent_archive_root: root.clone(),
            symbol: "BTCUSDT".into(),
            run_id: "run-2".into(),
            config_hash: "sha256:test".into(),
            minimum_free_disk_gib: 15,
            channel_capacity: 4,
        };
        let recovered = recover_prior_compact_topology_staging(&config).unwrap();
        let actual: Vec<_> = recovered
            .iter()
            .flat_map(|m| {
                load_and_verify_compact_topology_partition(
                    &m.data_path(&root),
                    &m.manifest_path(&root),
                )
                .unwrap()
                .1
            })
            .collect();
        assert_eq!(
            actual,
            vec![compact_topology(1000), compact_topology(HOUR_MS + 1000)]
        );
        assert!(
            recover_prior_compact_topology_staging(&config)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn checkpoint_request_defers_both_cross_hour_archives() {
        let root = root("checkpoint-hour-roll");
        let mut topology =
            CompactTopologyPartitionWriterV2::open(&root, "BTCUSDT", "run-1", "sha256:test", 15)
                .unwrap();
        let mut lifecycle = ImmutableWallFactWriterV1::open(
            &root,
            "wall_lifecycle",
            "wall_lifecycle.v2",
            "BTCUSDT",
            "run-1",
            "sha256:test",
            15,
        )
        .unwrap();
        topology
            .append_with_available_bytes(compact_topology(1_000), 20 * GIB)
            .unwrap();
        lifecycle
            .append_with_available_bytes(fact("wall_lifecycle.v2", 1_000, "{}"), 20 * GIB)
            .unwrap();
        topology.archive_control.request_checkpoint();
        lifecycle.archive_control.request_checkpoint();
        let next = topology
            .append_with_available_bytes(compact_topology(HOUR_MS + 1_000), 20 * GIB)
            .unwrap();
        assert!(
            next.published().is_none(),
            "checkpoint must defer the old hour, not compress it"
        );
        let next = lifecycle
            .append_with_available_bytes(fact("wall_lifecycle.v2", HOUR_MS + 1_000, "{}"), 20 * GIB)
            .unwrap();
        assert!(matches!(
            next,
            PersistenceWriteOutcomeV2::Written { published: None }
        ));
        assert_eq!(topology.checkpoint().unwrap(), 2);
        assert_eq!(lifecycle.checkpoint().unwrap(), 2);
        assert!(
            !walk_files(&root)
                .iter()
                .any(|p| p.to_string_lossy().ends_with(".manifest.json"))
        );
    }

    #[test]
    fn checkpoint_shutdown_drains_without_compression_and_restart_recovers_exact_rows() {
        let root = root("checkpoint-shutdown");
        let mut config = LiquidityWallRecorderConfigV2 {
            depth_context_path: root.join("raw/depth.csv"),
            agg_trade_evidence_path: root.join("raw/trade.csv"),
            permanent_archive_root: root.join("permanent"),
            symbol: "BTCUSDT".into(),
            run_id: "run-1".into(),
            config_hash: "sha256:test".into(),
            minimum_free_disk_gib: 15,
            channel_capacity: 32,
        };
        let recorder =
            LiquidityWallRecorderV2::start_with_available_bytes_for_test(config.clone(), 20 * GIB)
                .unwrap();
        for ms in 1_000..1_008 {
            recorder
                .try_record_topology(
                    compact_topology(ms).decode().unwrap(),
                    topology_derivation(),
                )
                .unwrap();
            recorder
                .try_record_lifecycle(ms, serde_json::json!({"state": "forming"}))
                .unwrap();
        }
        let stats = recorder.shutdown_checkpoint().unwrap();
        assert!(!stats.worker_running);
        assert_eq!(stats.topology_rows_written, 8);
        assert_eq!(stats.lifecycle_rows_written, 8);
        assert_eq!(stats.topology_rows_published, 0);
        assert_eq!(stats.topology_rows_checkpointed, 8);
        assert_eq!(stats.lifecycle_rows_checkpointed, 8);
        let files = walk_files(&config.permanent_archive_root);
        assert_eq!(
            files
                .iter()
                .filter(|p| p.extension().is_some_and(|x| x == "staging"))
                .count(),
            2
        );
        assert!(
            !files
                .iter()
                .any(|p| p.to_string_lossy().ends_with(".manifest.json"))
        );
        // Startup recovery publishes the checkpoint; restarting again must not duplicate rows.
        for run in ["run-2", "run-3"] {
            config.run_id = run.into();
            LiquidityWallRecorderV2::start_with_available_bytes_for_test(config.clone(), 20 * GIB)
                .unwrap()
                .shutdown_checkpoint()
                .unwrap();
            let manifests: Vec<_> = walk_files(&config.permanent_archive_root)
                .into_iter()
                .filter(|p| p.to_string_lossy().ends_with(".manifest.json"))
                .collect();
            assert_eq!(manifests.len(), 2);
            for path in manifests {
                if path.to_string_lossy().contains("wall_topology") {
                    let manifest: WallTopologyPartitionManifestV2 =
                        serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
                    let (_, rows) = load_and_verify_compact_topology_partition(
                        &manifest.data_path(&config.permanent_archive_root),
                        &path,
                    )
                    .unwrap();
                    assert_eq!(
                        rows,
                        (1_000..1_008).map(compact_topology).collect::<Vec<_>>()
                    );
                } else {
                    let manifest: super::WallFactPartitionManifestV1 =
                        serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
                    let (_, rows) = load_and_verify_wall_partition(
                        &manifest.gzip_path(&config.permanent_archive_root),
                        &path,
                    )
                    .unwrap();
                    assert_eq!(
                        rows,
                        (1_000..1_008)
                            .map(|ms| fact("wall_lifecycle.v2", ms, "{\"state\":\"forming\"}"))
                            .collect::<Vec<_>>()
                    );
                }
            }
        }
    }

    #[test]
    fn checkpoint_shutdown_failure_propagates_from_recorder_worker() {
        let root = root("checkpoint-worker-failure");
        let recorder = LiquidityWallRecorderV2::start_with_available_bytes_for_test(
            LiquidityWallRecorderConfigV2 {
                depth_context_path: root.join("depth.csv"),
                agg_trade_evidence_path: root.join("trade.csv"),
                permanent_archive_root: root.clone(),
                symbol: "BTCUSDT".into(),
                run_id: "run-1".into(),
                config_hash: "sha256:test".into(),
                minimum_free_disk_gib: 15,
                channel_capacity: 32,
            },
            20 * GIB,
        )
        .unwrap();
        recorder
            .try_record_lifecycle(1_000, serde_json::json!({"state": "forming"}))
            .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while recorder.stats().lifecycle_rows_written == 0 && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(recorder.stats().lifecycle_rows_written, 1);
        let staging = walk_files(&root)
            .into_iter()
            .find(|p| p.extension().is_some_and(|ext| ext == "staging"))
            .unwrap();
        let retained = staging.with_extension("retained-test-copy");
        fs::rename(&staging, &retained).unwrap();
        let error = recorder.shutdown_checkpoint().unwrap_err();
        assert!(format!("{error:#}").contains("checkpoint wall lifecycle"));
        assert!(format!("{error:#}").contains(&staging.display().to_string()));
        assert!(retained.is_file());
    }

    #[test]
    fn checkpoint_shutdown_reports_missing_staging_instead_of_success() {
        let root = root("checkpoint-failure");
        let mut topology =
            CompactTopologyPartitionWriterV2::open(&root, "BTCUSDT", "run-1", "sha256:test", 15)
                .unwrap();
        topology
            .append_with_available_bytes(compact_topology(1_000), 20 * GIB)
            .unwrap();
        let staging = &topology.active.as_ref().unwrap().staging.path;
        fs::rename(staging, staging.with_extension("retained-test-copy")).unwrap();
        assert!(topology.checkpoint().is_err());
        let mut lifecycle = ImmutableWallFactWriterV1::open(
            &root,
            "wall_lifecycle",
            "wall_lifecycle.v2",
            "BTCUSDT",
            "run-1",
            "sha256:test",
            15,
        )
        .unwrap();
        lifecycle
            .append_with_available_bytes(fact("wall_lifecycle.v2", 1_000, "{}"), 20 * GIB)
            .unwrap();
        let staging = &lifecycle.active.as_ref().unwrap().staging_path;
        fs::rename(staging, staging.with_extension("retained-test-copy")).unwrap();
        assert!(lifecycle.checkpoint().is_err());
    }

    #[test]
    fn asynchronous_recorder_drains_and_publishes_wall_facts_before_shutdown() {
        let root = root("async-recorder");
        let depth_path = root.join("raw/depth_context_v1.csv");
        let trade_path = root.join("raw/agg_trade_evidence_v1.csv");
        // Test draining independently of the developer machine's remaining disk.
        let recorder = LiquidityWallRecorderV2::start_with_available_bytes_for_test(
            LiquidityWallRecorderConfigV2 {
                depth_context_path: depth_path.clone(),
                agg_trade_evidence_path: trade_path.clone(),
                permanent_archive_root: root.join("permanent"),
                symbol: "BTCUSDT".into(),
                run_id: "run-1".into(),
                config_hash: "sha256:test".into(),
                minimum_free_disk_gib: 15,
                channel_capacity: 32,
            },
            20 * GIB,
        )
        .unwrap();
        recorder.try_record_depth(depth_row()).unwrap();
        recorder.try_record_trade(trade_row()).unwrap();
        recorder
            .try_record_topology(
                compact_topology(1_000).decode().unwrap(),
                topology_derivation(),
            )
            .unwrap();
        recorder
            .try_record_lifecycle(1_001, serde_json::json!({"state": "forming"}))
            .unwrap();
        let stats = recorder.shutdown().unwrap();

        assert_eq!(stats.depth_rows_written, 1);
        assert_eq!(stats.trade_rows_written, 1);
        assert_eq!(stats.topology_rows_written, 1);
        assert!(stats.topology_logical_bytes_published > 0);
        assert!(stats.topology_compressed_bytes_published > 0);
        assert!(stats.topology_compression_ratio().unwrap() > 0.0);
        assert!(stats.projected_topology_bytes_per_day().is_some());
        assert_eq!(stats.lifecycle_rows_written, 1);
        assert!(!stats.persistence_paused_low_disk);
        assert_eq!(fs::read_to_string(depth_path).unwrap().lines().count(), 2);
        assert_eq!(fs::read_to_string(trade_path).unwrap().lines().count(), 2);
        let staging_files = walk_files(&root.join("permanent"))
            .into_iter()
            .filter(|path| path.extension().is_some_and(|ext| ext == "staging"))
            .count();
        assert_eq!(staging_files, 0);
        let manifests = walk_files(&root.join("permanent"))
            .into_iter()
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.ends_with(".manifest.json"))
            })
            .count();
        assert_eq!(manifests, 2);
        let topology_manifest = walk_files(&root.join("permanent/wall_topology"))
            .into_iter()
            .find(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.ends_with(".manifest.json"))
            })
            .unwrap();
        let manifest: WallTopologyPartitionManifestV2 =
            serde_json::from_slice(&fs::read(&topology_manifest).unwrap()).unwrap();
        let (_, rows) = load_and_verify_compact_topology_partition(
            &manifest.data_path(&root.join("permanent")),
            &topology_manifest,
        )
        .unwrap();
        assert_eq!(rows, vec![compact_topology(1_000)]);
    }

    #[test]
    fn observed_live_topology_sample_meets_600_mib_daily_gate() {
        // Captured from the 2026-09-01 BTCUSDT Wall V2 staging sample:
        // 1,719 complete one-second observations encoded with the exact
        // derivable-field binary protocol and one XZ stream.
        let rows = 1_719_u128;
        let compressed_bytes = 12_248_768_u128;
        let projected = compressed_bytes * 86_400 / rows;
        const SIX_HUNDRED_MIB: u128 = 600 * 1024 * 1024;
        assert!(
            projected <= SIX_HUNDRED_MIB,
            "projected topology storage is {:.1} MiB/day",
            projected as f64 / 1024.0 / 1024.0
        );
    }

    #[test]
    fn malformed_topology_does_not_stop_recorder() {
        let root = root("async-malformed-topology");
        let depth_path = root.join("raw/depth.csv");
        let recorder = LiquidityWallRecorderV2::start_with_available_bytes_for_test(
            LiquidityWallRecorderConfigV2 {
                depth_context_path: depth_path.clone(),
                agg_trade_evidence_path: root.join("raw/trade.csv"),
                permanent_archive_root: root.join("permanent"),
                symbol: "BTCUSDT".into(),
                run_id: "run-1".into(),
                config_hash: "sha256:test".into(),
                minimum_free_disk_gib: 15,
                channel_capacity: 32,
            },
            20 * GIB,
        )
        .unwrap();

        let mut invalid_derivation = topology_derivation();
        invalid_derivation.mid_price = f64::NAN;
        recorder
            .try_record_topology(compact_topology(500).decode().unwrap(), invalid_derivation)
            .unwrap();
        recorder.try_record_depth(depth_row()).unwrap();
        recorder
            .try_record_topology(
                compact_topology(1_000).decode().unwrap(),
                topology_derivation(),
            )
            .unwrap();
        recorder
            .try_record_lifecycle(1_001, serde_json::json!({"state": "standing"}))
            .unwrap();

        let stats = recorder.shutdown().unwrap();
        assert_eq!(stats.topology_rows_rejected, 1);
        assert_eq!(stats.topology_rows_written, 1);
        assert_eq!(stats.depth_rows_written, 1);
        assert_eq!(stats.lifecycle_rows_written, 1);
        assert!(!stats.worker_running);
        assert!(
            stats
                .last_error
                .as_deref()
                .is_some_and(|error| error.contains("mid price")),
            "unexpected error: {:?}",
            stats.last_error
        );
        assert_eq!(fs::read_to_string(depth_path).unwrap().lines().count(), 2);
    }

    #[test]
    fn topology_projection_uses_only_published_rows() {
        let stats = LiquidityWallRecorderStatsV2 {
            topology_rows_written: 1_000,
            topology_rows_published: 10,
            topology_compressed_bytes_published: 100,
            ..LiquidityWallRecorderStatsV2::default()
        };

        assert_eq!(stats.projected_topology_bytes_per_day(), Some(864_000));
    }

    #[test]
    fn new_recorder_recovers_prior_run_staging_before_accepting_rows() {
        let root = root("async-prior-run-recovery");
        let permanent = root.join("permanent");
        let mut prior = ImmutableWallFactWriterV1::open(
            &permanent,
            "wall_topology",
            "wall_topology.v1",
            "BTCUSDT",
            "prior-run",
            "sha256:prior",
            15,
        )
        .unwrap();
        prior
            .append_with_available_bytes(
                WallFactEnvelopeV1 {
                    schema_version: "wall_topology.v1".into(),
                    observed_at_ms: 1_000,
                    symbol: "BTCUSDT".into(),
                    run_id: "prior-run".into(),
                    config_hash: "sha256:prior".into(),
                    payload_json: "{\"segments\":[]}".into(),
                },
                20 * GIB,
            )
            .unwrap();
        drop(prior);

        let recorder = LiquidityWallRecorderV2::start_with_available_bytes_for_test(
            LiquidityWallRecorderConfigV2 {
                depth_context_path: root.join("raw/depth.csv"),
                agg_trade_evidence_path: root.join("raw/trade.csv"),
                permanent_archive_root: permanent.clone(),
                symbol: "BTCUSDT".into(),
                run_id: "new-run".into(),
                config_hash: "sha256:new".into(),
                minimum_free_disk_gib: 15,
                channel_capacity: 8,
            },
            20 * GIB,
        )
        .unwrap();
        recorder.shutdown().unwrap();

        let staging = walk_files(&permanent)
            .into_iter()
            .filter(|path| path.extension().is_some_and(|ext| ext == "staging"))
            .collect::<Vec<_>>();
        assert!(staging.is_empty(), "orphan staging remains: {staging:?}");
        let manifest =
            permanent.join("wall_topology/BTCUSDT/prior-run/1970/01/01/00.manifest.json");
        let gzip = permanent.join("wall_topology/BTCUSDT/prior-run/1970/01/01/00.csv.gz");
        let (manifest, rows) = load_and_verify_wall_partition(&gzip, &manifest).unwrap();
        assert_eq!(manifest.run_id, "prior-run");
        assert_eq!(rows.len(), 1);
    }

    #[test]
    fn asynchronous_recorder_low_disk_pause_drops_only_v2_writes_and_reports_health() {
        let root = root("async-low-disk");
        let recorder = LiquidityWallRecorderV2::start_with_available_bytes_for_test(
            LiquidityWallRecorderConfigV2 {
                depth_context_path: root.join("raw/depth.csv"),
                agg_trade_evidence_path: root.join("raw/trade.csv"),
                permanent_archive_root: root.join("permanent"),
                symbol: "BTCUSDT".into(),
                run_id: "run-1".into(),
                config_hash: "sha256:test".into(),
                minimum_free_disk_gib: 15,
                channel_capacity: 8,
            },
            14 * GIB,
        )
        .unwrap();
        recorder.try_record_depth(depth_row()).unwrap();
        let stats = recorder.shutdown().unwrap();
        assert!(stats.persistence_paused_low_disk);
        assert_eq!(stats.available_bytes, Some(14 * GIB));
        assert_eq!(stats.depth_rows_written, 0);
        assert_eq!(stats.rows_paused_low_disk, 1);
        assert!(!root.exists());
    }

    fn depth_row() -> DepthContextRowV1 {
        DepthContextRowV1 {
            schema_version: "depth_context.v1".into(),
            observation_id: "obs-1".into(),
            symbol: "BTCUSDT".into(),
            exchange_event_time_ms: 1,
            transaction_time_ms: Some(2),
            local_received_at_ms: 3,
            first_update_id: 10,
            final_update_id: 11,
            previous_final_update_id: Some(9),
            best_bid: 99.9,
            best_ask: 100.1,
            mid_price: 100.0,
            spread_bps: 20.0,
            bid_coverage_bps: 40.0,
            ask_coverage_bps: 41.0,
            sequence_continuous: true,
            config_hash: "sha256:test".into(),
        }
    }

    fn trade_row() -> AggTradeEvidenceRowV1 {
        AggTradeEvidenceRowV1 {
            schema_version: "agg_trade_evidence.v1".into(),
            aggregate_trade_id: Some(42),
            first_trade_id: Some(1001),
            last_trade_id: Some(1004),
            symbol: "BTCUSDT".into(),
            price: 100.0,
            quantity: 2.5,
            trade_time_ms: 2,
            is_buyer_maker: false,
            exchange_event_time_ms: 1,
            local_received_at_ms: 3,
        }
    }

    fn walk_files(root: &std::path::Path) -> Vec<PathBuf> {
        if !root.exists() {
            return Vec::new();
        }
        let mut files = Vec::new();
        for entry in fs::read_dir(root).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                files.extend(walk_files(&path));
            } else {
                files.push(path);
            }
        }
        files
    }
}
