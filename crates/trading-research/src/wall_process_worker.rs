//! Bounded, ordered research sidecar. Never serializes or syncs evidence on the
//! original inference thread. Progress is published only after durable work.
use crate::wall_process_collection::{ProcessFrame, ProcessProgress, ProcessStore};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::{mpsc, Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

// Bound retained allocations rather than the number of poll calls. A single
// disk commit can span many empty polls; those are not eight full data batches.
const MAX_TASKS: usize = 1024;
const MAX_FRAMES: usize = 256;
const MAX_POINTS: usize = 8192;
const MAX_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProcessWorkerHealth {
    pub outstanding_tasks: usize,
    pub outstanding_frames: usize,
    pub outstanding_points: usize,
    pub retained_bytes: usize,
    pub high_water_tasks: usize,
    pub high_water_bytes: usize,
    pub completed_tasks: u64,
    pub max_queue_wait_us: u64,
    pub max_task_us: u64,
}

#[derive(Clone, Copy, Default)]
struct Cost {
    tasks: usize,
    frames: usize,
    points: usize,
    bytes: usize,
}
struct Reservation {
    health: Arc<Mutex<ProcessWorkerHealth>>,
    cost: Cost,
}
impl Drop for Reservation {
    fn drop(&mut self) {
        let mut h = self.health.lock().expect("process budget");
        h.outstanding_tasks -= self.cost.tasks;
        h.outstanding_frames -= self.cost.frames;
        h.outstanding_points -= self.cost.points;
        h.retained_bytes -= self.cost.bytes;
    }
}
struct QueuedWork {
    work: Work,
    submitted: Instant,
    // Keep the reservation until processing finishes, not just until dequeue.
    _reservation: Option<Reservation>,
}

enum Work {
    Ingest(Vec<ProcessFrame>, bool, i64),
    Pair(i64),
    Barrier(bool, mpsc::Sender<std::result::Result<(), String>>),
}
impl Work {
    fn cost(&self) -> Cost {
        let mut cost = Cost {
            tasks: 1,
            bytes: std::mem::size_of::<QueuedWork>() + 128,
            ..Cost::default()
        };
        if let Self::Ingest(frames, _, _) = self {
            cost.frames = frames.len();
            cost.bytes += frames.capacity() * std::mem::size_of::<ProcessFrame>();
            for f in frames {
                cost.points += f.walls.len();
                cost.bytes = cost
                    .bytes
                    .saturating_add(f.source_run_id.capacity())
                    .saturating_add(f.run_id.capacity())
                    .saturating_add(f.config_hash.capacity())
                    .saturating_add(f.rejection.as_ref().map_or(0, String::capacity))
                    .saturating_add(f.source_evidence.as_ref().map_or(0, |d| d.retained_bytes()))
                    .saturating_add(
                        f.walls.capacity()
                            * std::mem::size_of::<crate::dynamic_wall_lifecycle::LifecyclePoint>(),
                    );
                for w in &f.walls {
                    cost.bytes = cost
                        .bytes
                        .saturating_add(w.run_id.capacity())
                        .saturating_add(w.config_hash.capacity())
                        .saturating_add(w.wall_id.capacity());
                }
            }
        }
        cost
    }
}
pub struct ProcessWorker {
    // The channel is bounded by reservations, including work currently running.
    tx: Option<mpsc::Sender<QueuedWork>>,
    worker: Option<thread::JoinHandle<()>>,
    state: Arc<Mutex<(ProcessProgress, Option<String>)>>,
    health: Arc<Mutex<ProcessWorkerHealth>>,
    existing: BTreeSet<i64>,
    legacy: usize,
    parent: PathBuf,
}
impl ProcessWorker {
    pub fn open(root: &Path, now: i64, reserve: u64) -> Result<Self> {
        let store = ProcessStore::open(root, now, reserve)?;
        let parent = root
            .parent()
            .ok_or_else(|| anyhow::anyhow!("PROCESS_PARENT"))?
            .to_owned();
        Self::spawn(store, parent, || {})
    }
    fn spawn(
        mut store: ProcessStore,
        parent: PathBuf,
        mut before_work: impl FnMut() + Send + 'static,
    ) -> Result<Self> {
        let (tx, rx) = mpsc::channel::<QueuedWork>();
        let state = Arc::new(Mutex::new((store.progress().clone(), None::<String>)));
        let shared = state.clone();
        let health = Arc::new(Mutex::new(ProcessWorkerHealth::default()));
        let worker_health = health.clone();
        let existing = store.window_starts();
        let root = parent.clone();
        let worker=thread::Builder::new().name("joint-process-evidence".into()).spawn(move||{
            let mut failure=None::<String>;
            for queued in rx {
                let started = Instant::now();
                let queue_wait_ms = queued.submitted.elapsed().as_secs_f64() * 1000.;
                before_work();
                let mut ingest_ms = 0.;
                let mut pair_ms = 0.;
                let watermark;
                let result=match queued.work {
                    Work::Ingest(frames,failed,now) if failure.is_none()=> {
                        watermark = Some(now);
                        let t = Instant::now();
                        let ingest = store.ingest(frames,failed,now);
                        ingest_ms = t.elapsed().as_secs_f64() * 1000.;
                        ingest.and_then(|_| {
                            let t = Instant::now();
                            let paired = store.pair_available(&root,now);
                            pair_ms = t.elapsed().as_secs_f64() * 1000.;
                            paired
                        })
                    },
                    Work::Pair(now) if failure.is_none()=> {
                        watermark = Some(now);
                        let t = Instant::now();
                        let paired = store.pair_available(&root,now);
                        pair_ms = t.elapsed().as_secs_f64() * 1000.;
                        paired
                    },
                    Work::Barrier(stop,reply)=>{
                        if stop {
                            // One ordered drain includes final label pairing. The
                            // read time affects labels only, never feature cuts.
                            let t = Instant::now();
                            if let Err(error) = store.flush_pending() {
                                failure = Some(match failure.take() {
                                    Some(previous) => format!("{previous}; PROCESS_FINAL_FLUSH_FAILED:{error:#}"),
                                    None => format!("PROCESS_FINAL_FLUSH_FAILED:{error:#}"),
                                });
                            }
                            let paired = if failure.is_none() {
                                store.pair_available(&root,chrono::Utc::now().timestamp_millis())
                            } else { Ok(()) };
                            let pair_ms = t.elapsed().as_secs_f64() * 1000.;
                            if pair_ms >= 100. {
                                tracing::warn!(event_code="continuous.process.shutdown_pair_slow",pair_ms,
                                    "final process label pairing delayed");
                            }
                            if let Err(error)=paired {
                                let reason=format!("{error:#}");
                                tracing::error!(event_code="continuous.process.failed",error=%reason,"process final pairing failed closed");
                                failure=Some(reason);
                            }
                            let mut progress=store.progress().clone();
                            if let Some(reason)=&failure {progress.load_state="FAILED".into();progress.latest_reason=Some(reason.clone());}
                            *shared.lock().expect("process progress")=(progress,failure.clone());
                        }
                        let _=reply.send(failure.clone().map_or(Ok(()),Err));
                        if stop {break;} else {continue;}
                    },
                    _=>continue,
                };
                if let Err(error)=result {
                    let reason=format!("{error:#}");
                    tracing::error!(event_code="continuous.process.failed",error=%reason,"process sidecar failed closed");
                    failure=Some(reason);
                }
                let task_ms = started.elapsed().as_secs_f64() * 1000.;
                let mut h = worker_health.lock().expect("process budget");
                h.completed_tasks += 1;
                h.max_queue_wait_us = h.max_queue_wait_us.max((queue_wait_ms * 1000.) as u64);
                h.max_task_us = h.max_task_us.max((task_ms * 1000.) as u64);
                if task_ms >= 100. || queue_wait_ms >= 1000. {
                    tracing::warn!(event_code="continuous.process.task_slow",?watermark,
                        queue_wait_ms,task_ms,ingest_ms,pair_ms,
                        outstanding_tasks=h.outstanding_tasks,retained_bytes=h.retained_bytes,
                        "process evidence background work delayed; wall times, not CPU or fsync times");
                }
                drop(h);
                let mut progress=store.progress().clone();
                if let Some(reason)=&failure {progress.load_state="FAILED".into();progress.latest_reason=Some(reason.clone());}
                *shared.lock().expect("process progress")=(progress,failure.clone());
            }
        })?;
        Ok(Self {
            tx: Some(tx),
            worker: Some(worker),
            state,
            health,
            existing,
            legacy: 0,
            parent,
        })
    }
    fn send(&self, work: Work) -> Result<()> {
        let failure = self.state.lock().expect("process progress").1.clone();
        ensure!(
            failure.is_none(),
            "PROCESS_WORKER_FAILED:{}",
            failure.unwrap_or_default()
        );
        let cost = work.cost();
        let mut h = self.health.lock().expect("process budget");
        ensure!(
            h.outstanding_tasks + cost.tasks <= MAX_TASKS
                && h.outstanding_frames + cost.frames <= MAX_FRAMES
                && h.outstanding_points + cost.points <= MAX_POINTS
                && h.retained_bytes.saturating_add(cost.bytes) <= MAX_BYTES,
            "PROCESS_WORKER_BACKLOG_LIMIT:tasks={}/{} frames={}/{} points={}/{} bytes={}/{}",
            h.outstanding_tasks + cost.tasks,
            MAX_TASKS,
            h.outstanding_frames + cost.frames,
            MAX_FRAMES,
            h.outstanding_points + cost.points,
            MAX_POINTS,
            h.retained_bytes.saturating_add(cost.bytes),
            MAX_BYTES
        );
        h.outstanding_tasks += cost.tasks;
        h.outstanding_frames += cost.frames;
        h.outstanding_points += cost.points;
        h.retained_bytes += cost.bytes;
        h.high_water_tasks = h.high_water_tasks.max(h.outstanding_tasks);
        h.high_water_bytes = h.high_water_bytes.max(h.retained_bytes);
        drop(h);
        let queued = QueuedWork {
            work,
            submitted: Instant::now(),
            _reservation: Some(Reservation {
                health: self.health.clone(),
                cost,
            }),
        };
        self.tx
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("PROCESS_WORKER_STOPPED"))?
            .send(queued)
            .map_err(|_| anyhow::anyhow!("PROCESS_WORKER_DISCONNECTED"))
    }
    pub fn ingest(&self, frames: Vec<ProcessFrame>, failed: bool, now: i64) -> Result<()> {
        ensure!(frames.len() <= 32, "PROCESS_WORKER_BATCH_LIMIT");
        self.send(Work::Ingest(frames, failed, now))
    }
    pub fn pair_available(&self, parent: &Path, now: i64) -> Result<()> {
        ensure!(parent == self.parent, "PROCESS_WORKER_PARENT_CHANGED");
        self.send(Work::Pair(now))
    }
    pub fn mark_legacy(&mut self, start: i64) {
        if !self.existing.contains(&start) {
            self.legacy += 1;
        }
    }
    pub fn progress(&self) -> ProcessProgress {
        let mut p = self.state.lock().expect("process progress").0.clone();
        p.legacy_without_process = self.legacy;
        p.worker = Some(self.health.lock().expect("process budget").clone());
        p
    }
    fn barrier(&self, stop: bool, timeout: Duration) -> Result<()> {
        let Some(tx) = &self.tx else {
            return Ok(());
        };
        let (reply, receive) = mpsc::channel();
        let deadline = Instant::now() + timeout;
        // One ordered control message can always follow fully budgeted data.
        tx.send(QueuedWork {
            work: Work::Barrier(stop, reply),
            submitted: Instant::now(),
            _reservation: None,
        })
        .map_err(|_| anyhow::anyhow!("PROCESS_WORKER_DISCONNECTED"))?;
        receive
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|_| anyhow::anyhow!("PROCESS_DRAIN_TIMEOUT"))?
            .map_err(anyhow::Error::msg)
    }
    pub fn flush(&self) -> Result<()> {
        self.barrier(false, Duration::from_secs(10))
    }
    pub fn shutdown(&mut self) -> Result<()> {
        self.shutdown_with_timeout(Duration::from_secs(10))
    }
    fn shutdown_with_timeout(&mut self, timeout: Duration) -> Result<()> {
        if self.tx.is_none() {
            return Ok(());
        }
        let result = self.barrier(true, timeout);
        self.tx.take();
        // A stuck filesystem must not turn Ctrl-C into an unbounded join.
        if result.is_ok() {
            if let Some(worker) = self.worker.take() {
                worker
                    .join()
                    .map_err(|_| anyhow::anyhow!("PROCESS_WORKER_PANIC"))?;
            }
        }
        result
    }
}
impl Drop for ProcessWorker {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn old_progress_records_remain_readable_without_worker_diagnostics() {
        let mut row = serde_json::to_value(ProcessProgress::default()).unwrap();
        row.as_object_mut().unwrap().remove("worker");
        let legacy: ProcessProgress = serde_json::from_value(row).unwrap();
        assert_eq!(legacy.worker, None);
        assert_eq!(legacy.line(), ProcessProgress::default().line());
    }
    fn frame(at: i64) -> ProcessFrame {
        ProcessFrame {
            received_at_ms: at,
            generated_at_ms: at - 1,
            source_run_id: "source".into(),
            run_id: "engine".into(),
            config_hash: "config".into(),
            quality_epoch: Some(1),
            rejection: None,
            source_evidence: None,
            walls: vec![],
        }
    }
    fn temp_root(label: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "process-{label}-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap()
        ))
    }

    #[test]
    fn ordered_shutdown_persists_last_partial_chunk_without_claiming_complete_window() {
        let root = temp_root("shutdown-chunk");
        let process = root.join("process");
        let mut worker = ProcessWorker::open(&process, 599999, 0).unwrap();
        worker
            .ingest(vec![frame(600000), frame(601000)], false, 601000)
            .unwrap();
        worker.shutdown().unwrap();
        let chunk = process.join("windows/600000/chunks/000000.json");
        assert!(chunk.exists());
        assert!(!process.join("windows/600000/evidence.json").exists());
        let bytes = std::fs::read(&chunk).unwrap();
        let reopened = ProcessStore::open(&process, 780001, 0).unwrap();
        assert_eq!(reopened.progress().rejected, 1);
        assert_eq!(reopened.progress().loaded, 0);
        assert_eq!(std::fs::read(chunk).unwrap(), bytes);
    }

    #[test]
    fn shutdown_after_batch_failure_still_preserves_already_accepted_prefix() {
        let root = temp_root("failed-shutdown-chunk");
        let process = root.join("process");
        let mut worker = ProcessWorker::open(&process, 599999, 0).unwrap();
        worker
            .ingest(vec![frame(600000), frame(601000)], false, 601000)
            .unwrap();
        worker.flush().unwrap();
        worker.ingest(vec![frame(602001)], false, 602000).unwrap();
        assert!(worker
            .flush()
            .unwrap_err()
            .to_string()
            .contains("PROCESS_BATCH_CLOCK"));
        assert!(worker
            .shutdown()
            .unwrap_err()
            .to_string()
            .contains("PROCESS_BATCH_CLOCK"));
        let chunk = process.join("windows/600000/chunks/000000.json");
        let row: serde_json::Value =
            serde_json::from_slice(&std::fs::read(chunk).unwrap()).unwrap();
        assert_eq!(row["frames"].as_array().unwrap().len(), 2);
        let reopened = ProcessStore::open(&process, 780001, 0).unwrap();
        assert_eq!(reopened.progress().rejected, 1);
        assert_eq!(reopened.progress().loaded, 0);
    }

    #[test]
    fn retained_payload_limits_include_inflight_work_and_rollback_rejections() {
        for limit in ["frames", "points", "bytes"] {
            let root = temp_root(limit);
            let store = ProcessStore::open(&root.join("process"), 599999, 0).unwrap();
            let (entered_tx, entered_rx) = mpsc::channel();
            let (release_tx, release_rx) = mpsc::channel();
            let mut first = true;
            let mut worker = ProcessWorker::spawn(store, root, move || {
                if first {
                    first = false;
                    entered_tx.send(()).unwrap();
                    release_rx.recv().unwrap();
                }
            })
            .unwrap();
            // Exercise the queue's larger admission budget before the first
            // window. Per-frame storage limits are independently tested.
            let mut f = frame(599999);
            if limit == "points" {
                let point = crate::dynamic_wall_lifecycle::LifecyclePoint {
                    run_id: "engine".into(),
                    config_hash: "config".into(),
                    wall_id: "wall".into(),
                    observed_at_ms: 599999,
                    available_at_ms: Some(600000),
                    sequence: 1,
                    bid: true,
                    inner_price: 99.,
                    outer_price: 99.,
                    mid_price: 100.,
                    quantity: 1.,
                    peak_quantity: 1.,
                    executed: 0.,
                    cancelled: 0.,
                    refilled: 0.,
                    distance_bps: 100.,
                    healthy: true,
                    attribution_complete: true,
                    visible: true,
                };
                f.walls = vec![point; MAX_POINTS];
            } else if limit == "bytes" {
                f.source_run_id = "x".repeat(MAX_BYTES / 2);
            }
            worker.ingest(vec![f.clone()], false, 599999).unwrap();
            entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
            if limit == "frames" {
                for _ in 1..MAX_FRAMES {
                    worker.ingest(vec![f.clone()], false, 599999).unwrap();
                }
            }
            let before = worker.progress().worker.unwrap();
            let error = worker.ingest(vec![f], false, 599999).unwrap_err();
            assert!(
                error.to_string().contains("PROCESS_WORKER_BACKLOG_LIMIT"),
                "{limit}: {error}"
            );
            assert_eq!(
                before,
                worker.progress().worker.unwrap(),
                "reservation leaked after {limit} rejection"
            );
            release_tx.send(()).unwrap();
            worker.flush().unwrap();
            let after = worker.progress().worker.unwrap();
            assert_eq!(
                (
                    after.outstanding_tasks,
                    after.outstanding_frames,
                    after.outstanding_points,
                    after.retained_bytes
                ),
                (0, 0, 0, 0)
            );
            worker.shutdown().unwrap();
        }
    }

    #[test]
    fn worker_storage_failure_is_not_swallowed_and_later_batches_are_rejected() {
        let root = temp_root("failure");
        let store = ProcessStore::open(&root.join("process"), 599999, u64::MAX).unwrap();
        let mut worker = ProcessWorker::spawn(store, root, || {}).unwrap();
        worker.ingest(vec![frame(600000)], false, 600000).unwrap();
        assert!(worker
            .flush()
            .unwrap_err()
            .to_string()
            .contains("PROCESS_COLLECTION_LOW_DISK"));
        assert_eq!(worker.progress().load_state, "FAILED");
        assert!(worker
            .ingest(vec![], false, 600001)
            .unwrap_err()
            .to_string()
            .contains("PROCESS_WORKER_FAILED"));
        assert_eq!(worker.progress().worker.unwrap().retained_bytes, 0);
        assert!(worker.shutdown().is_err());
        worker.worker.take().unwrap().join().unwrap();
    }

    #[test]
    fn disconnected_worker_releases_send_reservation() {
        let root = temp_root("disconnect");
        let store = ProcessStore::open(&root.join("process"), 599999, 0).unwrap();
        let mut worker = ProcessWorker::spawn(store, root, || {}).unwrap();
        worker.barrier(true, Duration::from_secs(2)).unwrap();
        worker.worker.take().unwrap().join().unwrap();
        assert!(worker
            .ingest(vec![frame(600000)], false, 600000)
            .unwrap_err()
            .to_string()
            .contains("PROCESS_WORKER_DISCONNECTED"));
        assert_eq!(worker.progress().worker.unwrap().outstanding_tasks, 0);
        worker.tx.take();
    }

    #[test]
    #[ignore = "read-only historical fixture selected via PROCESS_REPLAY_EVIDENCE"]
    fn large_real_evidence_commit_preserves_backlog_and_payload() {
        let source = std::env::var("PROCESS_REPLAY_EVIDENCE").unwrap();
        let source_bytes = std::fs::read(&source).unwrap();
        let original: serde_json::Value = serde_json::from_slice(&source_bytes).unwrap();
        crate::joint_microstructure_rebuild::live_wall::check_seal(&original).unwrap();
        let start = original["window_start_ms"].as_i64().unwrap();
        let cutoff = original["cutoff_ms"].as_i64().unwrap();
        let frames: Vec<ProcessFrame> = serde_json::from_value(original["frames"].clone()).unwrap();
        let count = frames.len();
        let root = temp_root("real-replay");
        let mut baseline = ProcessStore::open(&root.join("baseline"), start - 1, 0).unwrap();
        for f in &frames {
            baseline
                .ingest(vec![f.clone()], false, f.received_at_ms)
                .unwrap();
        }
        baseline.ingest(vec![], false, cutoff + 1).unwrap();
        let mut worker = ProcessWorker::open(&root.join("process"), start - 1, 0).unwrap();
        for f in frames {
            let at = f.received_at_ms;
            worker.ingest(vec![f], false, at).unwrap();
            worker.flush().unwrap();
        }
        let started = Instant::now();
        worker.ingest(vec![], false, cutoff + 1).unwrap();
        for offset in 2..=65 {
            worker.ingest(vec![], false, cutoff + offset).unwrap();
        }
        worker.flush().unwrap();
        let elapsed = started.elapsed();
        let replay: serde_json::Value = serde_json::from_slice(
            &std::fs::read(root.join(format!("process/windows/{start}/evidence.json"))).unwrap(),
        )
        .unwrap();
        crate::joint_microstructure_rebuild::live_wall::check_seal(&replay).unwrap();
        // Archived rejection may include an omitted overflowing observation or
        // poll-failure flag. Verify payload, never promote a rejected old sample.
        for field in ["cutoff_ms", "window_start_ms"] {
            assert_eq!(replay[field], original[field], "replay changed {field}");
        }
        let mut replayed_frames = vec![];
        crate::wall_process_collection::visit_process_frames(
            &root.join(format!("process/windows/{start}/evidence.json")),
            |frame| {
                replayed_frames.push(frame);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(
            serde_json::to_value(replayed_frames).unwrap(),
            original["frames"]
        );
        assert_eq!(
            std::fs::read(root.join(format!("process/windows/{start}/evidence.json"))).unwrap(),
            std::fs::read(root.join(format!("baseline/windows/{start}/evidence.json"))).unwrap(),
            "backlog replay must match synchronous replay byte for byte"
        );
        assert_eq!(
            std::fs::read(&source).unwrap(),
            source_bytes,
            "original evidence changed"
        );
        let report_path = std::env::var_os("PROCESS_REPLAY_REPORT")
            .map(PathBuf::from)
            .unwrap_or_else(|| root.join("replay_report.json"));
        let report = serde_json::json!({"frames":count,"source_bytes":source_bytes.len(),
            "source":source,"historical_rejection":original["rejection"],
            "commit_and_drain_ms":elapsed.as_secs_f64()*1000.,"worker":worker.progress().worker,
            "output":root,"source_unchanged":true,"synchronous_replay_bytes_match":true,
            "note":"Isolated payload replay, not live collection or re-admission of rejected history"});
        std::fs::write(report_path, serde_json::to_vec_pretty(&report).unwrap()).unwrap();
        worker.shutdown().unwrap();
    }
    #[test]
    fn transient_writer_stall_preserves_more_than_eight_batches_in_order() {
        let root = std::env::temp_dir().join(format!(
            "process-backlog-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap()
        ));
        let store = ProcessStore::open(&root.join("process"), 599999, 0).unwrap();
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let mut first = true;
        let mut worker = ProcessWorker::spawn(store, root.clone(), move || {
            if first {
                first = false;
                entered_tx.send(()).unwrap();
                release_rx.recv().unwrap();
            }
        })
        .unwrap();
        worker.ingest(vec![], false, 599999).unwrap();
        entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let mut baseline = ProcessStore::open(&root.join("baseline"), 599999, 0).unwrap();
        let before = Instant::now();
        let mut failure = None;
        for i in 0..64 {
            let at = 600000 + i * 1000;
            let frame = ProcessFrame {
                received_at_ms: at,
                generated_at_ms: at - 1,
                source_run_id: "source".into(),
                run_id: "engine".into(),
                config_hash: "config".into(),
                quality_epoch: Some(1),
                rejection: None,
                source_evidence: None,
                walls: vec![],
            };
            baseline.ingest(vec![frame.clone()], false, at).unwrap();
            if let Err(error) = worker.ingest(vec![frame], false, at) {
                failure = Some(error.to_string());
                break;
            }
        }
        let enqueue_elapsed = before.elapsed();
        release_tx.send(()).unwrap();
        worker.flush().unwrap();
        assert!(
            failure.is_none(),
            "transient backlog lost a batch: {failure:?}"
        );
        assert!(enqueue_elapsed < Duration::from_secs(1));
        baseline.ingest(vec![], false, 780001).unwrap();
        worker.ingest(vec![], false, 780001).unwrap();
        worker.flush().unwrap();
        assert_eq!(
            std::fs::read(root.join("process/windows/600000/evidence.json")).unwrap(),
            std::fs::read(root.join("baseline/windows/600000/evidence.json")).unwrap(),
            "queued execution must match synchronous evidence byte for byte"
        );
        worker.shutdown().unwrap();
    }
    #[test]
    fn shutdown_timeout_is_single_budget_and_drop_does_not_retry() {
        let root = std::env::temp_dir().join(format!(
            "process-timeout-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap()
        ));
        let store = ProcessStore::open(&root.join("process"), 599999, 0).unwrap();
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let mut first = true;
        let mut worker = ProcessWorker::spawn(store, root, move || {
            if first {
                first = false;
                entered_tx.send(()).unwrap();
                release_rx.recv().unwrap();
            }
        })
        .unwrap();
        worker.ingest(vec![], false, 599999).unwrap();
        entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let before = Instant::now();
        assert!(worker
            .shutdown_with_timeout(Duration::from_millis(50))
            .unwrap_err()
            .to_string()
            .contains("PROCESS_DRAIN_TIMEOUT"));
        assert!(worker.tx.is_none());
        let handle = worker.worker.take().unwrap();
        drop(worker);
        assert!(
            before.elapsed() < Duration::from_secs(1),
            "Drop must not add another ten-second wait"
        );
        release_tx.send(()).unwrap();
        handle.join().unwrap();
    }
    #[test]
    fn paused_writer_does_not_block_ingress_and_counts_wait_for_commit() {
        let root = std::env::temp_dir().join(format!(
            "process-worker-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap()
        ));
        let store =
            crate::wall_process_collection::ProcessStore::open(&root.join("process"), 599999, 0)
                .unwrap();
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let mut first = true;
        let mut worker = ProcessWorker::spawn(store, root, move || {
            if first {
                first = false;
                entered_tx.send(()).unwrap();
                release_rx.recv().unwrap();
            }
        })
        .unwrap();
        worker.ingest(vec![], false, 780001).unwrap();
        entered_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        assert_eq!(
            worker.progress().rejected,
            0,
            "no count before durable completion"
        );
        for i in 0..MAX_TASKS - 1 {
            worker.ingest(vec![], false, 780002 + i as i64).unwrap();
        }
        assert!(
            worker
                .ingest(vec![], false, 790000)
                .unwrap_err()
                .to_string()
                .contains("PROCESS_WORKER_BACKLOG_LIMIT"),
            "bounded queue cannot silently drop"
        );
        release_tx.send(()).unwrap();
        worker.flush().unwrap();
        assert_eq!(
            worker.progress().worker.as_ref().unwrap().outstanding_tasks,
            0
        );
        assert_eq!(worker.progress().rejected, 1);
        worker.shutdown().unwrap();
    }
}
