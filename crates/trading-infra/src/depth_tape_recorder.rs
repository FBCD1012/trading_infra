use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicI64, AtomicU64, Ordering},
        mpsc::{Receiver, RecvTimeoutError, SyncSender, TrySendError, sync_channel},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

use chrono::Utc;
use tracing::warn;

use crate::depth_compact_archive::{
    DepthCompactArchiveWriter, DepthCompactPartitionManifestV1, DepthCompactSecondV1,
    DepthSecondAccumulator, DepthSecondAccumulatorStats,
};
use crate::depth_tape_persistence::{
    append_depth_behavior_window_csv, append_depth_delta_tape_csv,
};
use trading_core::liquidity_microstructure::{DepthBehaviorWindowRow, DepthDeltaTapeRow};

pub const DEFAULT_DEPTH_TAPE_QUEUE_CAPACITY: usize = 512;

#[derive(Debug, Clone)]
pub struct DepthTapeRecorderConfig {
    pub depth_path: PathBuf,
    pub behavior_path: PathBuf,
    pub slo_dir: PathBuf,
    pub queue_capacity: usize,
    pub compact: Option<DepthCompactRecorderConfig>,
}

#[derive(Debug, Clone)]
pub struct DepthCompactRecorderConfig {
    pub root: PathBuf,
    pub symbol: String,
    pub retention_days: u32,
}

pub struct DepthTapeRecorder {
    tx: SyncSender<DepthTapeRecorderCommand>,
    worker: Option<JoinHandle<()>>,
    stats: Arc<DepthTapeRecorderAtomicStats>,
    compact_enabled: bool,
}

const DEPTH_TAPE_BATCH_MESSAGES: usize = 128;
const DEPTH_TAPE_BATCH_WAIT: Duration = Duration::from_millis(10);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DepthTapeRecorderStats {
    pub queued_batches: u64,
    pub written_rows: u64,
    pub dropped_batches: u64,
    pub dropped_rows: u64,
    pub failed_rows: u64,
    pub compact_written_seconds: u64,
    pub compact_missing_seconds: u64,
    pub compact_late_rows: u64,
    pub compact_dropped_rows: u64,
    pub compact_publish_failures: u64,
    pub compact_oldest_finalized_hour_ms: Option<i64>,
    pub compact_newest_finalized_hour_ms: Option<i64>,
}

#[derive(Debug)]
struct DepthTapeRecorderAtomicStats {
    queued_batches: AtomicU64,
    written_rows: AtomicU64,
    dropped_batches: AtomicU64,
    dropped_rows: AtomicU64,
    failed_rows: AtomicU64,
    compact_written_seconds: AtomicU64,
    compact_missing_seconds: AtomicU64,
    compact_late_rows: AtomicU64,
    compact_dropped_rows: AtomicU64,
    compact_publish_failures: AtomicU64,
    compact_oldest_finalized_hour_ms: AtomicI64,
    compact_newest_finalized_hour_ms: AtomicI64,
}

impl Default for DepthTapeRecorderAtomicStats {
    fn default() -> Self {
        Self {
            queued_batches: AtomicU64::new(0),
            written_rows: AtomicU64::new(0),
            dropped_batches: AtomicU64::new(0),
            dropped_rows: AtomicU64::new(0),
            failed_rows: AtomicU64::new(0),
            compact_written_seconds: AtomicU64::new(0),
            compact_missing_seconds: AtomicU64::new(0),
            compact_late_rows: AtomicU64::new(0),
            compact_dropped_rows: AtomicU64::new(0),
            compact_publish_failures: AtomicU64::new(0),
            compact_oldest_finalized_hour_ms: AtomicI64::new(i64::MAX),
            compact_newest_finalized_hour_ms: AtomicI64::new(i64::MIN),
        }
    }
}

enum DepthTapeRecorderCommand {
    Rows {
        depth: Vec<DepthDeltaTapeRow>,
        behavior: Vec<DepthBehaviorWindowRow>,
    },
    Shutdown,
}

trait DepthTapeSink: Send + 'static {
    fn write_batch(
        &mut self,
        depth: &[DepthDeltaTapeRow],
        behavior: &[DepthBehaviorWindowRow],
    ) -> anyhow::Result<()>;

    fn shutdown(&mut self) -> anyhow::Result<()>;
}

#[cfg(test)]
struct ClosureDepthTapeSink<F> {
    write: F,
}

#[cfg(test)]
impl<F> DepthTapeSink for ClosureDepthTapeSink<F>
where
    F: FnMut(&[DepthDeltaTapeRow], &[DepthBehaviorWindowRow]) -> anyhow::Result<()>
        + Send
        + 'static,
{
    fn write_batch(
        &mut self,
        depth: &[DepthDeltaTapeRow],
        behavior: &[DepthBehaviorWindowRow],
    ) -> anyhow::Result<()> {
        (self.write)(depth, behavior)
    }

    fn shutdown(&mut self) -> anyhow::Result<()> {
        Ok(())
    }
}

struct ProductionDepthTapeSink {
    depth_path: PathBuf,
    behavior_path: PathBuf,
    compact: Option<CompactDepthTapeSink>,
    stats: Arc<DepthTapeRecorderAtomicStats>,
}

struct CompactDepthTapeSink {
    accumulator: DepthSecondAccumulator,
    accumulator_stats: DepthSecondAccumulatorStats,
    writer: DepthCompactArchiveWriter,
}

impl ProductionDepthTapeSink {
    fn new(config: &DepthTapeRecorderConfig, stats: Arc<DepthTapeRecorderAtomicStats>) -> Self {
        let compact = config.compact.as_ref().and_then(|compact| {
            match DepthCompactArchiveWriter::open(
                &compact.root,
                &compact.symbol,
                compact.retention_days,
            ) {
                Ok(writer) => Some(CompactDepthTapeSink {
                    accumulator: DepthSecondAccumulator::new(&compact.symbol),
                    accumulator_stats: DepthSecondAccumulatorStats::default(),
                    writer,
                }),
                Err(error) => {
                    stats
                        .compact_publish_failures
                        .fetch_add(1, Ordering::Relaxed);
                    warn!("compact depth archive is unavailable: {error:#}");
                    None
                }
            }
        });
        Self {
            depth_path: config.depth_path.clone(),
            behavior_path: config.behavior_path.clone(),
            compact,
            stats,
        }
    }

    fn record_compact_batch(
        &mut self,
        depth: &[DepthDeltaTapeRow],
        behavior: &[DepthBehaviorWindowRow],
    ) {
        let Some(compact) = self.compact.as_mut() else {
            return;
        };
        for row in behavior.iter().filter(|row| row.window_secs == 1) {
            compact.accumulator.observe_behavior_window(row.clone());
        }
        let mut rejected = 0_u64;
        let mut first_rejection = None;
        for row in depth {
            match compact.accumulator.push(row.clone(), None) {
                Ok(Some(second)) => {
                    publish_compact_second(compact, &self.stats, second);
                }
                Ok(None) => {}
                Err(error) => {
                    rejected = rejected.saturating_add(1);
                    if first_rejection.is_none() {
                        first_rejection = Some(format!("{error:#}"));
                    }
                }
            }
        }
        if rejected > 0 {
            warn!(
                rejected,
                reason = first_rejection.as_deref().unwrap_or("unknown"),
                "compact depth batch contained rejected rows"
            );
        }
        sync_compact_accumulator_stats(compact, &self.stats);
    }

    fn record_compact_shutdown(&mut self) {
        let Some(compact) = self.compact.as_mut() else {
            return;
        };
        if let Some(second) = compact.accumulator.flush() {
            publish_compact_second(compact, &self.stats, second);
        }
        sync_compact_accumulator_stats(compact, &self.stats);
        match compact.writer.shutdown() {
            Ok(Some(manifest)) => update_finalized_hours(&self.stats, &manifest),
            Ok(None) => {}
            Err(error) => {
                self.stats
                    .compact_publish_failures
                    .fetch_add(1, Ordering::Relaxed);
                warn!("failed to finalize compact depth archive: {error:#}");
            }
        }
        if let Err(error) = compact
            .writer
            .prune_finalized(Utc::now().timestamp_millis())
        {
            self.stats
                .compact_publish_failures
                .fetch_add(1, Ordering::Relaxed);
            warn!("failed to prune compact depth archive: {error:#}");
        }
    }
}

impl DepthTapeSink for ProductionDepthTapeSink {
    fn write_batch(
        &mut self,
        depth: &[DepthDeltaTapeRow],
        behavior: &[DepthBehaviorWindowRow],
    ) -> anyhow::Result<()> {
        let depth_result = append_depth_delta_tape_csv(&self.depth_path, depth);
        let behavior_result = append_depth_behavior_window_csv(&self.behavior_path, behavior);
        self.record_compact_batch(depth, behavior);
        match (depth_result, behavior_result) {
            (Ok(()), Ok(())) => Ok(()),
            (Err(depth_err), Ok(())) => Err(depth_err.context(format!(
                "failed to append depth tape {}",
                self.depth_path.display()
            ))),
            (Ok(()), Err(behavior_err)) => Err(behavior_err.context(format!(
                "failed to append depth behavior tape {}",
                self.behavior_path.display()
            ))),
            (Err(depth_err), Err(behavior_err)) => Err(anyhow::anyhow!(
                "depth tape write failed: {depth_err:#}; depth behavior write failed: {behavior_err:#}"
            )),
        }
    }

    fn shutdown(&mut self) -> anyhow::Result<()> {
        self.record_compact_shutdown();
        Ok(())
    }
}

fn publish_compact_second(
    compact: &mut CompactDepthTapeSink,
    stats: &DepthTapeRecorderAtomicStats,
    second: DepthCompactSecondV1,
) {
    match compact.writer.append(second) {
        Ok(manifest) => {
            stats
                .compact_written_seconds
                .fetch_add(1, Ordering::Relaxed);
            if let Some(manifest) = manifest {
                update_finalized_hours(stats, &manifest);
            }
        }
        Err(error) => {
            stats
                .compact_publish_failures
                .fetch_add(1, Ordering::Relaxed);
            stats.compact_dropped_rows.fetch_add(1, Ordering::Relaxed);
            warn!("failed to append compact depth second: {error:#}");
        }
    }
}

fn sync_compact_accumulator_stats(
    compact: &mut CompactDepthTapeSink,
    stats: &DepthTapeRecorderAtomicStats,
) {
    let current = compact.accumulator.stats();
    stats.compact_missing_seconds.fetch_add(
        current
            .missing_seconds
            .saturating_sub(compact.accumulator_stats.missing_seconds),
        Ordering::Relaxed,
    );
    stats.compact_late_rows.fetch_add(
        current
            .late_rows
            .saturating_sub(compact.accumulator_stats.late_rows),
        Ordering::Relaxed,
    );
    stats.compact_dropped_rows.fetch_add(
        current
            .dropped_rows
            .saturating_sub(compact.accumulator_stats.dropped_rows),
        Ordering::Relaxed,
    );
    compact.accumulator_stats = current;
}

fn update_finalized_hours(
    stats: &DepthTapeRecorderAtomicStats,
    manifest: &DepthCompactPartitionManifestV1,
) {
    stats
        .compact_oldest_finalized_hour_ms
        .fetch_min(manifest.hour_start_ms, Ordering::Relaxed);
    stats
        .compact_newest_finalized_hour_ms
        .fetch_max(manifest.hour_start_ms, Ordering::Relaxed);
}

fn atomic_optional_min(value: &AtomicI64) -> Option<i64> {
    let value = value.load(Ordering::Relaxed);
    (value != i64::MAX).then_some(value)
}

fn atomic_optional_max(value: &AtomicI64) -> Option<i64> {
    let value = value.load(Ordering::Relaxed);
    (value != i64::MIN).then_some(value)
}

impl DepthTapeRecorder {
    pub fn start(config: DepthTapeRecorderConfig) -> Self {
        let stats = Arc::new(DepthTapeRecorderAtomicStats::default());
        let sink = ProductionDepthTapeSink::new(&config, Arc::clone(&stats));
        Self::start_with_depth_sink(config, sink, stats)
    }

    #[cfg(test)]
    fn start_with_sink<F>(config: DepthTapeRecorderConfig, sink: F) -> Self
    where
        F: FnMut(&[DepthDeltaTapeRow], &[DepthBehaviorWindowRow]) -> anyhow::Result<()>
            + Send
            + 'static,
    {
        let stats = Arc::new(DepthTapeRecorderAtomicStats::default());
        Self::start_with_depth_sink(config, ClosureDepthTapeSink { write: sink }, stats)
    }

    fn start_with_depth_sink<S>(
        config: DepthTapeRecorderConfig,
        mut sink: S,
        stats: Arc<DepthTapeRecorderAtomicStats>,
    ) -> Self
    where
        S: DepthTapeSink,
    {
        let (tx, rx) = sync_channel(config.queue_capacity.max(1));
        let worker_stats = Arc::clone(&stats);
        let slo_dir = config.slo_dir.clone();
        let worker =
            std::thread::spawn(move || run_depth_tape_worker(rx, worker_stats, slo_dir, &mut sink));
        let compact_enabled = config.compact.is_some();
        Self {
            tx,
            worker: Some(worker),
            stats,
            compact_enabled,
        }
    }

    pub fn try_record(
        &self,
        depth: Vec<DepthDeltaTapeRow>,
        behavior: Vec<DepthBehaviorWindowRow>,
    ) -> bool {
        let compact_row_count = depth.len() as u64;
        let row_count = depth.len().saturating_add(behavior.len()) as u64;
        match self
            .tx
            .try_send(DepthTapeRecorderCommand::Rows { depth, behavior })
        {
            Ok(()) => {
                self.stats.queued_batches.fetch_add(1, Ordering::Relaxed);
                true
            }
            Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => {
                let dropped_batches = self
                    .stats
                    .dropped_batches
                    .fetch_add(1, Ordering::Relaxed)
                    .saturating_add(1);
                self.stats
                    .dropped_rows
                    .fetch_add(row_count, Ordering::Relaxed);
                if self.compact_enabled {
                    self.stats
                        .compact_dropped_rows
                        .fetch_add(compact_row_count, Ordering::Relaxed);
                }
                if dropped_batches.is_power_of_two() {
                    warn!(
                        "depth tape recorder queue unavailable; dropped_batches={dropped_batches} dropped_rows={}",
                        self.stats.dropped_rows.load(Ordering::Relaxed)
                    );
                }
                false
            }
        }
    }

    pub fn stats(&self) -> DepthTapeRecorderStats {
        DepthTapeRecorderStats {
            queued_batches: self.stats.queued_batches.load(Ordering::Relaxed),
            written_rows: self.stats.written_rows.load(Ordering::Relaxed),
            dropped_batches: self.stats.dropped_batches.load(Ordering::Relaxed),
            dropped_rows: self.stats.dropped_rows.load(Ordering::Relaxed),
            failed_rows: self.stats.failed_rows.load(Ordering::Relaxed),
            compact_written_seconds: self.stats.compact_written_seconds.load(Ordering::Relaxed),
            compact_missing_seconds: self.stats.compact_missing_seconds.load(Ordering::Relaxed),
            compact_late_rows: self.stats.compact_late_rows.load(Ordering::Relaxed),
            compact_dropped_rows: self.stats.compact_dropped_rows.load(Ordering::Relaxed),
            compact_publish_failures: self.stats.compact_publish_failures.load(Ordering::Relaxed),
            compact_oldest_finalized_hour_ms: atomic_optional_min(
                &self.stats.compact_oldest_finalized_hour_ms,
            ),
            compact_newest_finalized_hour_ms: atomic_optional_max(
                &self.stats.compact_newest_finalized_hour_ms,
            ),
        }
    }

    pub fn shutdown(mut self) -> anyhow::Result<DepthTapeRecorderStats> {
        self.shutdown_inner()?;
        Ok(self.stats())
    }

    fn shutdown_inner(&mut self) -> anyhow::Result<()> {
        if self.worker.is_none() {
            return Ok(());
        }
        self.tx
            .send(DepthTapeRecorderCommand::Shutdown)
            .map_err(|_| anyhow::anyhow!("depth tape recorder worker stopped before shutdown"))?;
        if let Some(worker) = self.worker.take() {
            worker
                .join()
                .map_err(|_| anyhow::anyhow!("depth tape recorder worker panicked"))?;
        }
        Ok(())
    }
}

impl Drop for DepthTapeRecorder {
    fn drop(&mut self) {
        if let Err(err) = self.shutdown_inner() {
            warn!("depth tape recorder shutdown failed: {err:#}");
        }
    }
}

fn run_depth_tape_worker<S>(
    rx: Receiver<DepthTapeRecorderCommand>,
    stats: Arc<DepthTapeRecorderAtomicStats>,
    slo_dir: PathBuf,
    sink: &mut S,
) where
    S: DepthTapeSink,
{
    let mut reported_lost_rows = 0_u64;
    let mut reported_compact_issues = CompactDepthSloCounters::default();
    let mut shutdown = false;
    while !shutdown {
        let Ok(command) = rx.recv() else {
            break;
        };
        let DepthTapeRecorderCommand::Rows {
            mut depth,
            mut behavior,
        } = command
        else {
            break;
        };

        let deadline = Instant::now() + DEPTH_TAPE_BATCH_WAIT;
        let mut messages = 1_usize;
        while messages < DEPTH_TAPE_BATCH_MESSAGES {
            let remaining = deadline.saturating_duration_since(Instant::now());
            match rx.recv_timeout(remaining) {
                Ok(DepthTapeRecorderCommand::Rows {
                    depth: next_depth,
                    behavior: next_behavior,
                }) => {
                    depth.extend(next_depth);
                    behavior.extend(next_behavior);
                    messages += 1;
                }
                Ok(DepthTapeRecorderCommand::Shutdown) => {
                    shutdown = true;
                    break;
                }
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => {
                    shutdown = true;
                    break;
                }
            }
        }

        let row_count = depth.len().saturating_add(behavior.len()) as u64;
        match sink.write_batch(&depth, &behavior) {
            Ok(()) => {
                stats.written_rows.fetch_add(row_count, Ordering::Relaxed);
            }
            Err(err) => {
                stats.failed_rows.fetch_add(row_count, Ordering::Relaxed);
                warn!("depth tape recorder failed to write {row_count} row(s): {err:#}");
            }
        }
        flush_depth_tape_loss_slo(&stats, &slo_dir, &mut reported_lost_rows);
        flush_compact_depth_slo(&stats, &slo_dir, &mut reported_compact_issues);
    }
    if let Err(error) = sink.shutdown() {
        warn!("depth tape sink shutdown failed: {error:#}");
    }
    flush_depth_tape_loss_slo(&stats, &slo_dir, &mut reported_lost_rows);
    flush_compact_depth_slo(&stats, &slo_dir, &mut reported_compact_issues);
}

fn flush_depth_tape_loss_slo(
    stats: &DepthTapeRecorderAtomicStats,
    slo_dir: &std::path::Path,
    reported_lost_rows: &mut u64,
) {
    let total_lost_rows = stats
        .dropped_rows
        .load(Ordering::Relaxed)
        .saturating_add(stats.failed_rows.load(Ordering::Relaxed));
    let pending = total_lost_rows.saturating_sub(*reported_lost_rows);
    if pending == 0 {
        return;
    }
    match crate::feed_slo::append_feed_observation_jsonl(
        slo_dir,
        "depth_tape_recorder",
        crate::feed_slo::FeedObservation::dropped(pending),
    ) {
        Ok(()) => *reported_lost_rows = total_lost_rows,
        Err(err) => warn!("failed to record depth tape recorder SLO: {err:#}"),
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
struct CompactDepthSloCounters {
    missing_seconds: u64,
    late_source_rows: u64,
    rejected_source_rows: u64,
    publish_failures: u64,
}

#[derive(serde::Serialize)]
struct CompactDepthSloObservation {
    schema_version: &'static str,
    #[serde(flatten)]
    quality: CompactDepthSloCounters,
    // Keep old SLO readers compatible, without labeling archive quality as a
    // websocket disconnect or mixing seconds/partitions into lost row counts.
    #[serde(flatten)]
    legacy: crate::feed_slo::FeedObservation,
}

fn flush_compact_depth_slo(
    stats: &DepthTapeRecorderAtomicStats,
    slo_dir: &std::path::Path,
    reported_issues: &mut CompactDepthSloCounters,
) {
    let current = CompactDepthSloCounters {
        missing_seconds: stats.compact_missing_seconds.load(Ordering::Relaxed),
        late_source_rows: stats.compact_late_rows.load(Ordering::Relaxed),
        rejected_source_rows: stats.compact_dropped_rows.load(Ordering::Relaxed),
        publish_failures: stats.compact_publish_failures.load(Ordering::Relaxed),
    };
    let pending = CompactDepthSloCounters {
        missing_seconds: current
            .missing_seconds
            .saturating_sub(reported_issues.missing_seconds),
        late_source_rows: current
            .late_source_rows
            .saturating_sub(reported_issues.late_source_rows),
        rejected_source_rows: current
            .rejected_source_rows
            .saturating_sub(reported_issues.rejected_source_rows),
        publish_failures: current
            .publish_failures
            .saturating_sub(reported_issues.publish_failures),
    };
    if pending == CompactDepthSloCounters::default() {
        return;
    }
    let observation = CompactDepthSloObservation {
        schema_version: "depth_compact_slo.v1",
        quality: pending,
        legacy: crate::feed_slo::FeedObservation {
            disconnected: false,
            ..crate::feed_slo::FeedObservation::dropped(
                pending
                    .late_source_rows
                    .saturating_add(pending.rejected_source_rows),
            )
        },
    };
    match crate::storage::jsonl::append(slo_dir.join("depth_compact_archive.jsonl"), &observation) {
        Ok(()) => *reported_issues = current,
        Err(error) => warn!("failed to record compact depth archive SLO: {error:#}"),
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use trading_core::liquidity_microstructure::{
        DepthBehaviorWindowRow, DepthDeltaTapeRow, PriceBucketSide,
    };

    use super::{DepthCompactRecorderConfig, DepthTapeRecorder, DepthTapeRecorderConfig};

    fn test_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "trading-system-depth-recorder-{}-{}-{name}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ))
    }

    #[test]
    fn compact_slo_separates_row_loss_missing_seconds_and_connection_state() {
        use std::sync::atomic::Ordering;
        let root = test_path("compact-slo-quality");
        let stats = super::DepthTapeRecorderAtomicStats::default();
        stats.compact_missing_seconds.store(3, Ordering::Relaxed);
        stats.compact_late_rows.store(2, Ordering::Relaxed);
        stats.compact_dropped_rows.store(4, Ordering::Relaxed);
        stats.compact_publish_failures.store(1, Ordering::Relaxed);
        let mut reported = Default::default();
        super::flush_compact_depth_slo(&stats, &root, &mut reported);
        super::flush_compact_depth_slo(&stats, &root, &mut reported);
        let path = root.join("depth_compact_archive.jsonl");
        let rows: Vec<serde_json::Value> = crate::storage::jsonl::read_all(&path).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["disconnected"], false);
        assert_eq!(rows[0]["dropped_events"], 6);
        assert_eq!(rows[0]["missing_seconds"], 3);
        assert_eq!(rows[0]["late_source_rows"], 2);
        assert_eq!(rows[0]["rejected_source_rows"], 4);
        assert_eq!(rows[0]["publish_failures"], 1);
        let compatible = crate::feed_slo::load_feed_observations_jsonl(&path).unwrap();
        assert_eq!(compatible[0].dropped_events, 6);
        stats.compact_missing_seconds.store(5, Ordering::Relaxed);
        super::flush_compact_depth_slo(&stats, &root, &mut reported);
        let rows: Vec<serde_json::Value> = crate::storage::jsonl::read_all(&path).unwrap();
        assert_eq!(rows[1]["missing_seconds"], 2);
        assert_eq!(rows[1]["dropped_events"], 0);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn compact_slo_write_failure_preserves_checkpoint_until_successful_retry() {
        use std::sync::atomic::Ordering;
        let root = test_path("compact-slo-retry");
        let path = root.join("depth_compact_archive.jsonl");
        std::fs::create_dir_all(&path).unwrap();
        let stats = super::DepthTapeRecorderAtomicStats::default();
        stats.compact_missing_seconds.store(3, Ordering::Relaxed);
        let mut reported = super::CompactDepthSloCounters::default();
        super::flush_compact_depth_slo(&stats, &root, &mut reported);
        assert_eq!(reported, super::CompactDepthSloCounters::default());
        std::fs::remove_dir(&path).unwrap();
        stats.compact_missing_seconds.store(5, Ordering::Relaxed);
        super::flush_compact_depth_slo(&stats, &root, &mut reported);
        assert_eq!(reported.missing_seconds, 5);
        let rows: Vec<serde_json::Value> = crate::storage::jsonl::read_all(&path).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["missing_seconds"], 5);
        super::flush_compact_depth_slo(&stats, &root, &mut reported);
        let rows: Vec<serde_json::Value> = crate::storage::jsonl::read_all(&path).unwrap();
        assert_eq!(rows.len(), 1);
        std::fs::remove_dir_all(root).unwrap();
    }

    fn depth_row() -> DepthDeltaTapeRow {
        DepthDeltaTapeRow {
            schema_version: "depth.v3".to_string(),
            observation_id: "depth:BTCUSDT:42".to_string(),
            symbol: "BTCUSDT".to_string(),
            ts_ms: 42_000,
            exchange_event_time_ms: Some(41_990),
            transaction_time_ms: Some(41_995),
            received_time_ms: 42_000,
            first_update_id: 40,
            final_update_id: 42,
            previous_final_update_id: Some(39),
            side: PriceBucketSide::Bid,
            price: 63_000.0,
            old_qty: 2.0,
            new_qty: 1.0,
            add_qty: 0.0,
            cancel_qty_est: 1.0,
            execute_qty_est: 0.0,
            cancel_rate: 0.5,
            add_rate: 0.0,
            churn_score: 0.0,
            vacuum_score: 0.5,
            behavior: "BidPulling".to_string(),
        }
    }

    fn behavior_row() -> DepthBehaviorWindowRow {
        DepthBehaviorWindowRow {
            window_start_ms: 40_000,
            window_secs: 5,
            row_count: 1,
            bid_pulling_count: 1,
            ask_pulling_count: 0,
            bid_refill_count: 0,
            ask_refill_count: 0,
            execute_count: 0,
            cancel_qty_est: 1.0,
            add_qty: 0.0,
            execute_qty_est: 0.0,
            max_churn_score: 0.0,
            max_vacuum_score: 0.5,
            bid_add_then_cancel_qty: 0.0,
            ask_add_then_cancel_qty: 0.0,
            bid_cancel_then_refill_qty: 0.0,
            ask_cancel_then_refill_qty: 0.0,
            bid_add_then_cancel_share: 0.0,
            ask_add_then_cancel_share: 0.0,
            bid_cancel_then_refill_share: 0.0,
            ask_cancel_then_refill_share: 0.0,
        }
    }

    #[test]
    fn shutdown_drains_depth_and_behavior_rows() {
        let depth_path = test_path("depth.csv");
        let behavior_path = test_path("behavior.csv");
        let slo_dir = test_path("slo");
        let recorder = DepthTapeRecorder::start(DepthTapeRecorderConfig {
            depth_path: depth_path.clone(),
            behavior_path: behavior_path.clone(),
            slo_dir,
            queue_capacity: 4,
            compact: None,
        });

        assert!(recorder.try_record(vec![depth_row()], vec![behavior_row()]));
        recorder.shutdown().expect("recorder shutdown");

        let depth = std::fs::read_to_string(&depth_path).expect("depth tape");
        let behavior = std::fs::read_to_string(&behavior_path).expect("behavior tape");
        assert!(depth.contains("depth:BTCUSDT:42"));
        assert!(behavior.contains("40000,5,1,1"));

        let _ = std::fs::remove_file(depth_path);
        let _ = std::fs::remove_file(behavior_path);
    }

    #[test]
    fn full_queue_drops_without_blocking_and_counts_rows() {
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let mut block_first_write = true;
        let slo_dir = test_path("queue-slo");
        let recorder = DepthTapeRecorder::start_with_sink(
            DepthTapeRecorderConfig {
                depth_path: test_path("unused-depth.csv"),
                behavior_path: test_path("unused-behavior.csv"),
                slo_dir: slo_dir.clone(),
                queue_capacity: 1,
                compact: Some(DepthCompactRecorderConfig {
                    root: test_path("queue-compact"),
                    symbol: "BTCUSDT".into(),
                    retention_days: 7,
                }),
            },
            move |_, _| {
                if block_first_write {
                    block_first_write = false;
                    entered_tx.send(()).expect("signal blocked sink");
                    release_rx.recv().expect("release blocked sink");
                }
                Ok(())
            },
        );

        assert!(recorder.try_record(vec![depth_row()], vec![behavior_row()]));
        entered_rx.recv().expect("sink entered");
        assert!(recorder.try_record(vec![depth_row()], vec![behavior_row()]));
        assert!(!recorder.try_record(vec![depth_row()], vec![behavior_row()]));

        let stats = recorder.stats();
        assert_eq!(stats.dropped_batches, 1);
        assert_eq!(stats.dropped_rows, 2);
        assert_eq!(stats.compact_dropped_rows, 1);

        release_tx.send(()).expect("release sink");
        recorder.shutdown().expect("recorder shutdown");

        let observations = crate::feed_slo::load_feed_observations_jsonl(
            &slo_dir.join("depth_tape_recorder.jsonl"),
        )
        .expect("recorder drop SLO");
        assert_eq!(
            observations
                .iter()
                .map(|row| row.dropped_events)
                .sum::<u64>(),
            2
        );
        let _ = std::fs::remove_dir_all(slo_dir);
    }

    #[test]
    fn queued_messages_are_batched_before_writing() {
        let sink_calls = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        let sink_rows = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        let worker_calls = std::sync::Arc::clone(&sink_calls);
        let worker_rows = std::sync::Arc::clone(&sink_rows);
        let recorder = DepthTapeRecorder::start_with_sink(
            DepthTapeRecorderConfig {
                depth_path: test_path("unused-depth.csv"),
                behavior_path: test_path("unused-behavior.csv"),
                slo_dir: test_path("batch-slo"),
                queue_capacity: 8,
                compact: None,
            },
            move |depth, behavior| {
                worker_calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                worker_rows.fetch_add(
                    depth.len().saturating_add(behavior.len()) as u64,
                    std::sync::atomic::Ordering::Relaxed,
                );
                Ok(())
            },
        );

        for _ in 0..3 {
            assert!(recorder.try_record(vec![depth_row()], vec![behavior_row()]));
        }
        recorder.shutdown().expect("recorder shutdown");

        assert_eq!(sink_calls.load(std::sync::atomic::Ordering::Relaxed), 1);
        assert_eq!(sink_rows.load(std::sync::atomic::Ordering::Relaxed), 6);
    }

    #[test]
    fn one_tape_failure_does_not_skip_the_other_tape() {
        let depth_path = test_path("depth-is-directory");
        let behavior_path = test_path("behavior-survives.csv");
        let slo_dir = test_path("write-failure-slo");
        std::fs::create_dir_all(&depth_path).expect("create invalid depth file path");
        let recorder = DepthTapeRecorder::start(DepthTapeRecorderConfig {
            depth_path: depth_path.clone(),
            behavior_path: behavior_path.clone(),
            slo_dir: slo_dir.clone(),
            queue_capacity: 4,
            compact: None,
        });

        assert!(recorder.try_record(vec![depth_row()], vec![behavior_row()]));
        let stats = recorder.shutdown().expect("recorder shutdown");

        assert_eq!(stats.failed_rows, 2);
        let behavior = std::fs::read_to_string(&behavior_path).expect("behavior tape survives");
        assert!(behavior.contains("40000,5,1,1"));
        let observations = crate::feed_slo::load_feed_observations_jsonl(
            &slo_dir.join("depth_tape_recorder.jsonl"),
        )
        .expect("write failure SLO");
        assert_eq!(
            observations
                .iter()
                .map(|row| row.dropped_events)
                .sum::<u64>(),
            2
        );

        let _ = std::fs::remove_dir_all(depth_path);
        let _ = std::fs::remove_file(behavior_path);
        let _ = std::fs::remove_dir_all(slo_dir);
    }

    #[test]
    fn compact_open_hour_stays_queryable_on_graceful_shutdown_without_changing_raw_tapes() {
        let depth_path = test_path("compact-depth.csv");
        let behavior_path = test_path("compact-behavior.csv");
        let compact_root = test_path("compact-root");
        let current_hour_ms =
            chrono::Utc::now().timestamp_millis().div_euclid(3_600_000) * 3_600_000;
        let mut current_depth_row = depth_row();
        current_depth_row.ts_ms = current_hour_ms + 42_000;
        current_depth_row.exchange_event_time_ms = Some(current_hour_ms + 41_990);
        current_depth_row.transaction_time_ms = Some(current_hour_ms + 41_995);
        current_depth_row.received_time_ms = current_hour_ms + 42_000;
        let recorder = DepthTapeRecorder::start(DepthTapeRecorderConfig {
            depth_path: depth_path.clone(),
            behavior_path: behavior_path.clone(),
            slo_dir: test_path("compact-slo"),
            queue_capacity: 4,
            compact: Some(DepthCompactRecorderConfig {
                root: compact_root.clone(),
                symbol: "BTCUSDT".into(),
                retention_days: 7,
            }),
        });

        assert!(recorder.try_record(vec![current_depth_row], vec![]));
        let stats = recorder.shutdown().expect("recorder shutdown");
        assert_eq!(stats.written_rows, 1);
        assert_eq!(stats.compact_written_seconds, 1);
        assert_eq!(stats.compact_publish_failures, 0);
        assert_eq!(stats.compact_oldest_finalized_hour_ms, None);
        assert_eq!(stats.compact_newest_finalized_hour_ms, None);

        let raw = std::fs::read_to_string(&depth_path).expect("raw depth tape");
        assert!(raw.contains("depth:BTCUSDT:42"));
        let (gzip, manifest) =
            crate::depth_compact_archive::final_partition_paths(&compact_root, current_hour_ms);
        assert!(!gzip.exists());
        assert!(!manifest.exists());
        let compact = crate::depth_compact_archive::load_compact_depth_range(
            &compact_root,
            "BTCUSDT",
            current_hour_ms + 42_000,
            current_hour_ms + 43_000,
        )
        .expect("open compact staging");
        assert_eq!(compact.rows.len(), 1);
        assert_eq!(compact.rows[0].bucket_start_ms, current_hour_ms + 42_000);
        assert_eq!(compact.coverage.staging_partitions, 1);

        let _ = std::fs::remove_file(depth_path);
        let _ = std::fs::remove_file(behavior_path);
        let _ = std::fs::remove_dir_all(compact_root);
    }

    #[test]
    fn compact_failure_is_isolated_and_late_or_missing_rows_are_counted() {
        let depth_path = test_path("compact-failure-depth.csv");
        let behavior_path = test_path("compact-failure-behavior.csv");
        let compact_root = test_path("compact-root-is-file");
        std::fs::write(&compact_root, "not a directory").expect("blocking root file");
        let recorder = DepthTapeRecorder::start(DepthTapeRecorderConfig {
            depth_path: depth_path.clone(),
            behavior_path: behavior_path.clone(),
            slo_dir: test_path("compact-failure-slo"),
            queue_capacity: 4,
            compact: Some(DepthCompactRecorderConfig {
                root: compact_root.clone(),
                symbol: "BTCUSDT".into(),
                retention_days: 7,
            }),
        });

        assert!(recorder.try_record(vec![depth_row()], vec![]));
        let stats = recorder
            .shutdown()
            .expect("compact failure stays non-fatal");
        assert_eq!(stats.failed_rows, 0);
        assert!(stats.compact_publish_failures >= 1);
        assert!(
            std::fs::read_to_string(&depth_path)
                .expect("raw write survives")
                .contains("depth:BTCUSDT:42")
        );

        let _ = std::fs::remove_file(depth_path);
        let _ = std::fs::remove_file(behavior_path);
        let _ = std::fs::remove_file(compact_root);

        let compact_root = test_path("compact-quality-root");
        let recorder = DepthTapeRecorder::start(DepthTapeRecorderConfig {
            depth_path: test_path("compact-quality-depth.csv"),
            behavior_path: test_path("compact-quality-behavior.csv"),
            slo_dir: test_path("compact-quality-slo"),
            queue_capacity: 4,
            compact: Some(DepthCompactRecorderConfig {
                root: compact_root.clone(),
                symbol: "BTCUSDT".into(),
                retention_days: 7,
            }),
        });
        let mut gap = depth_row();
        gap.ts_ms = 45_000;
        gap.received_time_ms = 45_000;
        gap.exchange_event_time_ms = Some(44_990);
        gap.transaction_time_ms = Some(44_995);
        gap.final_update_id = 45;
        let mut late = depth_row();
        late.ts_ms = 42_900;
        late.received_time_ms = 42_900;
        assert!(recorder.try_record(vec![depth_row(), gap, late], vec![]));
        let stats = recorder.shutdown().expect("quality shutdown");
        assert_eq!(stats.compact_missing_seconds, 2);
        assert_eq!(stats.compact_late_rows, 1);
        let _ = std::fs::remove_dir_all(compact_root);
    }

    #[test]
    fn disabled_compact_archive_creates_no_compact_root() {
        let compact_root = test_path("disabled-compact-root");
        let recorder = DepthTapeRecorder::start(DepthTapeRecorderConfig {
            depth_path: test_path("disabled-depth.csv"),
            behavior_path: test_path("disabled-behavior.csv"),
            slo_dir: test_path("disabled-slo"),
            queue_capacity: 4,
            compact: None,
        });
        assert!(recorder.try_record(vec![depth_row()], vec![]));
        recorder.shutdown().expect("disabled shutdown");
        assert!(!compact_root.exists());
    }
}
