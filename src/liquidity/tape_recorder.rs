use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc::{Receiver, RecvTimeoutError, SyncSender, TrySendError, sync_channel},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

use tracing::warn;

use crate::liquidity::microstructure::{
    DepthBehaviorWindowRow, DepthDeltaTapeRow, append_depth_behavior_window_csv,
    append_depth_delta_tape_csv,
};

const DEFAULT_DEPTH_TAPE_QUEUE_CAPACITY: usize = 512;

#[derive(Debug, Clone)]
pub struct DepthTapeRecorderConfig {
    pub depth_path: PathBuf,
    pub behavior_path: PathBuf,
    pub slo_dir: PathBuf,
    pub queue_capacity: usize,
}

impl DepthTapeRecorderConfig {
    pub fn from_config(config: &crate::config::Config) -> Self {
        Self {
            depth_path: PathBuf::from(&config.alert.depth_delta_tape_csv_path),
            behavior_path: PathBuf::from(&config.alert.depth_behavior_windows_csv_path),
            slo_dir: PathBuf::from(&config.slo.artifacts_dir),
            queue_capacity: DEFAULT_DEPTH_TAPE_QUEUE_CAPACITY,
        }
    }
}

pub struct DepthTapeRecorder {
    tx: SyncSender<DepthTapeRecorderCommand>,
    worker: Option<JoinHandle<()>>,
    stats: Arc<DepthTapeRecorderAtomicStats>,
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
}

#[derive(Debug, Default)]
struct DepthTapeRecorderAtomicStats {
    queued_batches: AtomicU64,
    written_rows: AtomicU64,
    dropped_batches: AtomicU64,
    dropped_rows: AtomicU64,
    failed_rows: AtomicU64,
}

enum DepthTapeRecorderCommand {
    Rows {
        depth: Vec<DepthDeltaTapeRow>,
        behavior: Vec<DepthBehaviorWindowRow>,
    },
    Shutdown,
}

impl DepthTapeRecorder {
    pub fn start(config: DepthTapeRecorderConfig) -> Self {
        let depth_path = config.depth_path.clone();
        let behavior_path = config.behavior_path.clone();
        Self::start_with_sink(config, move |depth, behavior| {
            let depth_result = append_depth_delta_tape_csv(&depth_path, depth);
            let behavior_result = append_depth_behavior_window_csv(&behavior_path, behavior);
            match (depth_result, behavior_result) {
                (Ok(()), Ok(())) => Ok(()),
                (Err(depth_err), Ok(())) => Err(depth_err.context(format!(
                    "failed to append depth tape {}",
                    depth_path.display()
                ))),
                (Ok(()), Err(behavior_err)) => Err(behavior_err.context(format!(
                    "failed to append depth behavior tape {}",
                    behavior_path.display()
                ))),
                (Err(depth_err), Err(behavior_err)) => Err(anyhow::anyhow!(
                    "depth tape write failed: {depth_err:#}; depth behavior write failed: {behavior_err:#}"
                )),
            }
        })
    }

    fn start_with_sink<F>(config: DepthTapeRecorderConfig, mut sink: F) -> Self
    where
        F: FnMut(&[DepthDeltaTapeRow], &[DepthBehaviorWindowRow]) -> anyhow::Result<()>
            + Send
            + 'static,
    {
        let (tx, rx) = sync_channel(config.queue_capacity.max(1));
        let stats = Arc::new(DepthTapeRecorderAtomicStats::default());
        let worker_stats = Arc::clone(&stats);
        let slo_dir = config.slo_dir.clone();
        let worker =
            std::thread::spawn(move || run_depth_tape_worker(rx, worker_stats, slo_dir, &mut sink));
        Self {
            tx,
            worker: Some(worker),
            stats,
        }
    }

    pub fn try_record(
        &self,
        depth: Vec<DepthDeltaTapeRow>,
        behavior: Vec<DepthBehaviorWindowRow>,
    ) -> bool {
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

fn run_depth_tape_worker<F>(
    rx: Receiver<DepthTapeRecorderCommand>,
    stats: Arc<DepthTapeRecorderAtomicStats>,
    slo_dir: PathBuf,
    sink: &mut F,
) where
    F: FnMut(&[DepthDeltaTapeRow], &[DepthBehaviorWindowRow]) -> anyhow::Result<()>,
{
    let mut reported_lost_rows = 0_u64;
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
        match sink(&depth, &behavior) {
            Ok(()) => {
                stats.written_rows.fetch_add(row_count, Ordering::Relaxed);
            }
            Err(err) => {
                stats.failed_rows.fetch_add(row_count, Ordering::Relaxed);
                warn!("depth tape recorder failed to write {row_count} row(s): {err:#}");
            }
        }
        flush_depth_tape_loss_slo(&stats, &slo_dir, &mut reported_lost_rows);
    }
    flush_depth_tape_loss_slo(&stats, &slo_dir, &mut reported_lost_rows);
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
    match crate::slo::append_feed_observation_jsonl(
        slo_dir,
        "depth_tape_recorder",
        crate::slo::FeedObservation::dropped(pending),
    ) {
        Ok(()) => *reported_lost_rows = total_lost_rows,
        Err(err) => warn!("failed to record depth tape recorder SLO: {err:#}"),
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use crate::liquidity::microstructure::{
        DepthBehaviorWindowRow, DepthDeltaTapeRow, PriceBucketSide,
    };

    use super::{DepthTapeRecorder, DepthTapeRecorderConfig};

    fn test_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "trading-system-depth-recorder-{}-{}-{name}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ))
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

        release_tx.send(()).expect("release sink");
        recorder.shutdown().expect("recorder shutdown");

        let observations =
            crate::slo::load_feed_observations_jsonl(&slo_dir.join("depth_tape_recorder.jsonl"))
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
        });

        assert!(recorder.try_record(vec![depth_row()], vec![behavior_row()]));
        let stats = recorder.shutdown().expect("recorder shutdown");

        assert_eq!(stats.failed_rows, 2);
        let behavior = std::fs::read_to_string(&behavior_path).expect("behavior tape survives");
        assert!(behavior.contains("40000,5,1,1"));
        let observations =
            crate::slo::load_feed_observations_jsonl(&slo_dir.join("depth_tape_recorder.jsonl"))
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
}
