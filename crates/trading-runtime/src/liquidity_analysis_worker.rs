//! Ordered, bounded CPU work. This queue never waits on a market-data producer.
use crate::liquidity_worker_diagnostics::{TaskCompletion, TaskKind, WorkerDiagnostics};
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicU64, AtomicUsize, Ordering},
    mpsc,
};
use std::thread::JoinHandle;
use std::time::Instant;
use trading_infra::observability::compute::{
    ComputeIntervalTimer, DiagnosticStage, TaskTraceCapture,
};
#[cfg(test)]
thread_local! {
    static BEFORE_CAPTURE_WAIT: std::cell::Cell<std::time::Duration> = const {
        std::cell::Cell::new(std::time::Duration::ZERO)
    };
}

#[derive(Default)]
struct Counters {
    epoch: AtomicU64,
    published_epoch: AtomicU64,
    queued: AtomicUsize,
    depths: AtomicUsize,
    high_water: AtomicUsize,
    dropped: AtomicU64,
    completed: AtomicU64,
    queue_wait_us: AtomicU64,
    compute_us: AtomicU64,
    diagnostics: WorkerDiagnostics,
    name: OnceLock<String>,
}

#[derive(Clone)]
pub(crate) struct Generation {
    counters: Arc<Counters>,
    epoch: u64,
}
impl Generation {
    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    pub fn is_current(&self) -> bool {
        self.epoch & 1 == 0 && self.counters.epoch.load(Ordering::Acquire) == self.epoch
    }

    /// A failed downstream stage may invalidate only its own source epoch.
    /// An old publisher must never poison a newer recovered generation.
    pub fn invalidate(&self) -> bool {
        self.counters
            .epoch
            .compare_exchange(
                self.epoch,
                self.epoch | 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
    }

    /// Atomic admission is the linearization point. Accepted complete facts may
    /// drain after a later reset, but work finishing after reset cannot enter.
    pub fn admit(&self, action: impl FnOnce()) -> bool {
        if self.epoch & 1 != 0
            || self
                .counters
                .epoch
                .compare_exchange(self.epoch, self.epoch, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
        {
            return false;
        }
        action();
        true
    }
    pub fn publish(&self, publish: impl FnOnce()) -> bool {
        if !self.admit(publish) {
            return false;
        }
        self.counters
            .published_epoch
            .store(self.epoch, Ordering::Release);
        true
    }
}

#[derive(Clone)]
pub(crate) struct AnalysisValidity {
    counters: Arc<Counters>,
}
impl AnalysisValidity {
    pub fn is_current(&self) -> bool {
        let epoch = self.counters.epoch.load(Ordering::Acquire);
        epoch & 1 == 0
            && self.counters.published_epoch.load(Ordering::Acquire) == epoch
            && self.counters.epoch.load(Ordering::Acquire) == epoch
    }
}

type Task<S> = Box<dyn FnOnce(&mut S, &Generation) + Send>;
struct PreparedState<S> {
    state: Option<S>,
    finish: Option<Box<dyn FnOnce(S) + Send>>,
}
impl<S> Drop for PreparedState<S> {
    fn drop(&mut self) {
        if let (Some(state), Some(finish)) = (self.state.take(), self.finish.take()) {
            finish(state);
        }
    }
}
struct Job<S> {
    epoch: u64,
    depth: bool,
    offered_at: Instant,
    task: Task<S>,
    id: u64,
    kind: TaskKind,
}

pub(crate) struct OrderedAnalysisWorker<S: Send + 'static> {
    sender: Option<mpsc::SyncSender<Job<S>>>,
    thread: Option<JoinHandle<()>>,
    counters: Arc<Counters>,
    depth_capacity: usize,
}

impl<S: Send + 'static> OrderedAnalysisWorker<S> {
    pub fn start(
        state: S,
        capacity: usize,
        depth_capacity: usize,
        reset: impl Fn(&mut S) + Send + 'static,
        finish: impl FnOnce(S) + Send + 'static,
        invalidate: impl Fn() + Send + Sync + 'static,
    ) -> std::io::Result<Self> {
        Self::start_named(
            "liquidity-analysis",
            state,
            capacity,
            depth_capacity,
            reset,
            finish,
            invalidate,
        )
    }

    pub fn start_named(
        name: &str,
        state: S,
        capacity: usize,
        depth_capacity: usize,
        reset: impl Fn(&mut S) + Send + 'static,
        finish: impl FnOnce(S) + Send + 'static,
        invalidate: impl Fn() + Send + Sync + 'static,
    ) -> std::io::Result<Self> {
        let name = name.to_owned();
        let worker_name = name.clone();
        let worker = Self::start_with_spawn(
            state,
            capacity,
            depth_capacity,
            reset,
            finish,
            invalidate,
            move |task| std::thread::Builder::new().name(name).spawn(task),
        )?;
        let _ = worker.counters.name.set(worker_name);
        Ok(worker)
    }

    fn start_with_spawn(
        state: S,
        capacity: usize,
        depth_capacity: usize,
        reset: impl Fn(&mut S) + Send + 'static,
        finish: impl FnOnce(S) + Send + 'static,
        invalidate: impl Fn() + Send + Sync + 'static,
        spawn: impl FnOnce(Box<dyn FnOnce() + Send>) -> std::io::Result<JoinHandle<()>>,
    ) -> std::io::Result<Self> {
        let (sender, receiver) = mpsc::sync_channel::<Job<S>>(capacity);
        let counters = Arc::new(Counters::default());
        counters.published_epoch.store(u64::MAX, Ordering::Release);
        let shared = counters.clone();
        let invalidate: Arc<dyn Fn() + Send + Sync> = Arc::new(invalidate);
        let failure = invalidate.clone();
        let mut prepared = PreparedState {
            state: Some(state),
            finish: Some(Box::new(finish)),
        };
        let thread = spawn(Box::new(move || {
            let state = prepared.state.as_mut().expect("owned worker state");
            let mut epoch = 0;
            let mut invalidated_epoch = None;
            while let Ok(job) = receiver.recv() {
                shared.queued.fetch_sub(1, Ordering::AcqRel);
                if job.depth {
                    shared.depths.fetch_sub(1, Ordering::AcqRel);
                }
                let current_epoch = shared.epoch.load(Ordering::Acquire);
                if (current_epoch & 1 != 0 || current_epoch != epoch)
                    && invalidated_epoch != Some(current_epoch)
                {
                    failure();
                    invalidated_epoch = Some(current_epoch);
                }
                if current_epoch & 1 != 0 || job.epoch != shared.epoch.load(Ordering::Acquire) {
                    continue;
                }
                let queue_wait_us =
                    job.offered_at.elapsed().as_micros().min(u64::MAX as u128) as u64;
                shared.queue_wait_us.store(queue_wait_us, Ordering::Relaxed);
                shared
                    .diagnostics
                    .started(job.id, job.kind, job.epoch, queue_wait_us);
                let timer = ComputeIntervalTimer::start();
                #[cfg(test)]
                BEFORE_CAPTURE_WAIT.with(|wait| {
                    std::thread::sleep(wait.replace(std::time::Duration::ZERO));
                });
                let capture = TaskTraceCapture::begin_at(timer.started_at());
                if epoch != job.epoch {
                    let reset_outcome =
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            let _reset = DiagnosticStage::start("worker.state_reset", None);
                            reset(state);
                        }));
                    if let Err(error) = reset_outcome {
                        let measured = timer.finish();
                        let trace = capture.finish();
                        shared
                            .diagnostics
                            .finished_with_trace(measured, true, Some(&trace));
                        shared.diagnostics.emit_completion_traced(
                            shared.name.get().map_or("ordered-worker", String::as_str),
                            crate::liquidity_worker_diagnostics::TaskCompletion {
                                id: job.id,
                                kind: job.kind,
                                epoch: job.epoch,
                                queue_wait_us,
                                measured,
                                panicked: true,
                            },
                            Some(&trace),
                        );
                        // Keep the original fatal reset semantics after saving evidence.
                        std::panic::resume_unwind(error);
                    }
                    epoch = job.epoch;
                }
                let generation = Generation {
                    counters: shared.clone(),
                    epoch,
                };
                let dispatch = DiagnosticStage::start("worker.dispatch", None);
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    (job.task)(state, &generation)
                }));
                drop(dispatch);
                let measured = timer.finish();
                let trace = capture.finish();
                shared
                    .diagnostics
                    .finished_with_trace(measured, outcome.is_err(), Some(&trace));
                let worker_name = shared.name.get().map_or("ordered-worker", String::as_str);
                shared.diagnostics.emit_completion_traced(
                    worker_name,
                    TaskCompletion {
                        id: job.id,
                        kind: job.kind,
                        epoch,
                        queue_wait_us,
                        measured,
                        panicked: outcome.is_err(),
                    },
                    Some(&trace),
                );
                if outcome.is_err() {
                    shared.epoch.fetch_or(1, Ordering::AcqRel);
                    failure();
                    tracing::error!(
                        event_code = "liquidity.analysis.worker_panicked",
                        "analysis failed; outputs invalidated"
                    );
                    // Recovery must reset state in a new generation;
                    // keep the bounded receiver alive until that happens.
                    continue;
                }
                shared.compute_us.store(measured.wall_us, Ordering::Relaxed);
                shared.completed.fetch_add(1, Ordering::Relaxed);
            }
            // PreparedState also finalizes on a failed thread spawn, so a
            // partially started publisher/recorder is never detached.
        }))?;
        Ok(Self {
            sender: Some(sender),
            thread: Some(thread),
            counters,
            depth_capacity,
        })
    }

    pub fn offer(
        &self,
        depth: bool,
        task: impl FnOnce(&mut S, &Generation) + Send + 'static,
    ) -> bool {
        self.offer_tagged(
            depth,
            if depth {
                TaskKind::Depth
            } else {
                TaskKind::Other
            },
            task,
        )
    }

    pub fn offer_tagged(
        &self,
        depth: bool,
        kind: TaskKind,
        task: impl FnOnce(&mut S, &Generation) + Send + 'static,
    ) -> bool {
        if self.failed() {
            return false;
        }
        if depth && self.counters.depths.fetch_add(1, Ordering::AcqRel) >= self.depth_capacity {
            self.counters.depths.fetch_sub(1, Ordering::AcqRel);
            self.fail();
            return false;
        }
        let queued = self.counters.queued.fetch_add(1, Ordering::AcqRel) + 1;
        self.counters
            .high_water
            .fetch_max(queued, Ordering::Relaxed);
        let job = Job {
            epoch: self.counters.epoch.load(Ordering::Acquire),
            depth,
            offered_at: Instant::now(),
            task: Box::new(task),
            id: self.counters.diagnostics.next_id(),
            kind,
        };
        if self
            .sender
            .as_ref()
            .is_none_or(|sender| sender.try_send(job).is_err())
        {
            self.counters.queued.fetch_sub(1, Ordering::AcqRel);
            if depth {
                self.counters.depths.fetch_sub(1, Ordering::AcqRel);
            }
            self.fail();
            return false;
        }
        true
    }

    fn fail(&self) {
        self.counters.dropped.fetch_add(1, Ordering::Relaxed);
        if self.counters.epoch.fetch_or(1, Ordering::AcqRel) & 1 == 0 {
            tracing::error!(
                event_code = "liquidity.analysis.queue_overflow",
                "bounded analysis queue overflow; derived outputs atomically invalidated"
            );
        }
    }

    pub fn reset(&self) {
        // Never wait for CPU, subscriber, recorder or filesystem locks here.
        self.counters
            .epoch
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |epoch| {
                Some((epoch | 1).wrapping_add(1))
            })
            .expect("infallible epoch update");
    }
    pub fn failed(&self) -> bool {
        self.counters.epoch.load(Ordering::Acquire) & 1 != 0
    }
    pub fn validity(&self) -> AnalysisValidity {
        AnalysisValidity {
            counters: self.counters.clone(),
        }
    }
    pub fn metrics(&self) -> serde_json::Value {
        let mut metrics = serde_json::json!({ "epoch": self.counters.epoch.load(Ordering::Acquire), "failed": self.failed(),
            "queued": self.counters.queued.load(Ordering::Relaxed), "depth_queued": self.counters.depths.load(Ordering::Relaxed),
            "high_water": self.counters.high_water.load(Ordering::Relaxed), "dropped": self.counters.dropped.load(Ordering::Relaxed),
            "completed": self.counters.completed.load(Ordering::Relaxed), "queue_wait_us": self.counters.queue_wait_us.load(Ordering::Relaxed),
            "compute_us": self.counters.compute_us.load(Ordering::Relaxed) });
        metrics.as_object_mut().expect("metrics object").extend(
            self.counters
                .diagnostics
                .snapshot()
                .as_object()
                .expect("diagnostic object")
                .clone(),
        );
        metrics["worker"] = self
            .counters
            .name
            .get()
            .map_or("ordered-worker", String::as_str)
            .into();
        metrics
    }
    pub fn shutdown(mut self) -> anyhow::Result<()> {
        drop(self.sender.take());
        if let Some(thread) = self.thread.take() {
            thread
                .join()
                .map_err(|_| anyhow::anyhow!("analysis worker shutdown panicked"))?;
        }
        if self.failed() {
            anyhow::bail!("analysis worker failed; outputs remain unavailable");
        }
        Ok(())
    }

    /// Both task execution/join and durable finalization must have succeeded.
    pub fn shutdown_with_finish_result(
        self,
        finished: mpsc::Receiver<anyhow::Result<()>>,
    ) -> anyhow::Result<()> {
        self.shutdown()?;
        finished.try_recv().map_err(|error| {
            anyhow::anyhow!("analysis finisher acknowledgement missing: {error}")
        })?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn successful_finisher_does_not_hide_failed_worker_shutdown() {
        let (tx, rx) = mpsc::channel();
        let finalized = Arc::new(AtomicBool::new(false));
        let finished = finalized.clone();
        let worker = OrderedAnalysisWorker::start(
            (),
            4,
            2,
            |_| {},
            move |_| {
                finished.store(true, Ordering::Release);
                tx.send(Ok(())).unwrap();
            },
            || {},
        )
        .unwrap();
        assert!(worker.offer(false, |_, _| panic!(
            "injected task failure before successful finalization"
        )));
        assert!(worker.shutdown_with_finish_result(rx).is_err());
        assert!(finalized.load(Ordering::Acquire));
    }

    #[test]
    fn wait_before_capture_is_reported_against_the_full_task_origin() {
        let worker = OrderedAnalysisWorker::start((), 4, 2, |_| {}, |_| {}, || {}).unwrap();
        assert!(worker.offer(false, |_, _| {
            BEFORE_CAPTURE_WAIT.with(|wait| wait.set(std::time::Duration::from_millis(400)));
        }));
        assert!(worker.offer(false, |_, _| {
            let _phase = DiagnosticStage::start("fast.body", Some("depth:prefix:1"));
        }));
        let deadline = Instant::now() + std::time::Duration::from_secs(3);
        while worker.metrics()["completed"].as_u64().unwrap() < 2 && Instant::now() < deadline {
            std::thread::yield_now();
        }
        let after = worker.metrics();
        worker.shutdown().unwrap();
        let max = &after["max_task"];
        assert!(max["wall_us"].as_u64().unwrap() >= 390_000, "{after}");
        let trace = &max["task_trace"];
        assert!(
            trace["uncovered_us"].as_u64().unwrap() >= 390_000,
            "pre-capture wait silently omitted from full task coverage: {after}"
        );
        let body = trace["stages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|stage| stage["phase"] == "fast.body")
            .unwrap();
        assert!(body["start_us"].as_u64().unwrap() >= 390_000, "{after}");
        assert!(body["wall_us"].as_u64().unwrap() < 100_000, "{after}");
        assert_eq!(body["event_id"], "depth:prefix:1");
    }

    #[test]
    fn reset_panic_retains_stages_without_recovering_a_previously_fatal_reset() {
        let worker = OrderedAnalysisWorker::start(
            (),
            4,
            2,
            |_| {
                let _phase = DiagnosticStage::start("reset.partial", None);
                panic!("injected state reset panic");
            },
            |_| {},
            || {},
        )
        .unwrap();
        worker.reset();
        assert!(worker.offer(false, |_, _| panic!("job must not run after reset panic")));
        let deadline = Instant::now() + std::time::Duration::from_secs(3);
        while !worker.thread.as_ref().unwrap().is_finished() && Instant::now() < deadline {
            std::thread::yield_now();
        }
        let after = worker.metrics();
        assert!(
            worker.shutdown().is_err(),
            "reset panic must still terminate the worker"
        );
        assert_eq!(after["max_task"]["outcome"], "panicked", "{after}");
        assert_eq!(after["max_task"]["trace_available"], true);
        let stages = after["max_task"]["task_trace"]["stages"]
            .as_array()
            .unwrap();
        let partial = stages
            .iter()
            .find(|s| s["phase"] == "reset.partial")
            .unwrap();
        assert_eq!(partial["panicked"], true);
    }

    #[test]
    fn wait_before_first_business_stage_is_retained_as_task_dispatch() {
        let worker = OrderedAnalysisWorker::start((), 4, 2, |_| {}, |_| {}, || {}).unwrap();
        assert!(worker.offer_tagged(false, TaskKind::Tick, |_, _| {
            std::thread::sleep(std::time::Duration::from_millis(400));
            let _tick = DiagnosticStage::start("delta.tick", None);
        }));
        let deadline = Instant::now() + std::time::Duration::from_secs(3);
        while worker.metrics()["completed"] == 0 && Instant::now() < deadline {
            std::thread::yield_now();
        }
        let after = worker.metrics();
        worker.shutdown().unwrap();
        let stages = after["max_task"]["task_trace"]["stages"]
            .as_array()
            .unwrap();
        let dispatch = stages
            .iter()
            .find(|stage| stage["phase"] == "worker.dispatch")
            .expect("dispatch interval missing before the first business stage");
        assert!(dispatch["wall_us"].as_u64().unwrap() >= 390_000);
        let tick = stages
            .iter()
            .find(|stage| stage["phase"] == "delta.tick")
            .unwrap();
        assert_eq!(tick["parent_id"], dispatch["id"]);
        // The dispatch envelope is not a diagnosis of lock wait or CPU work.
        assert!(
            after["max_task"]["task_trace"]["unattributed_us"]
                .as_u64()
                .unwrap()
                >= 390_000
        );
    }

    #[test]
    fn first_task_after_reset_uses_the_new_epoch_in_all_diagnostics() {
        let worker = OrderedAnalysisWorker::start((), 4, 2, |_| {}, |_| {}, || {}).unwrap();
        worker.reset();
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        worker.offer(true, move |_, generation| {
            entered_tx.send(generation.epoch()).unwrap();
            release_rx.recv().unwrap();
        });
        let epoch = entered_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        let during = worker.metrics();
        release_tx.send(()).unwrap();
        let deadline = Instant::now() + std::time::Duration::from_secs(2);
        while worker.metrics()["completed"] == 0 && Instant::now() < deadline {
            std::thread::yield_now();
        }
        let after = worker.metrics();
        worker.shutdown().unwrap();
        assert_eq!(during["active_task"]["epoch"], epoch);
        assert_eq!(after["last_completed_task"]["epoch"], epoch);
        assert_eq!(after["max_task"]["epoch"], epoch);
    }

    #[test]
    fn in_flight_task_age_is_visible_before_completion_and_clears_afterwards() {
        let worker = OrderedAnalysisWorker::start((), 4, 2, |_| {}, |_| {}, || {}).unwrap();
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        assert!(worker.offer(true, move |_, _| {
            entered_tx.send(()).unwrap();
            release_rx.recv().unwrap();
        }));
        entered_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(25));
        let during = worker.metrics();
        release_tx.send(()).unwrap();
        let deadline = Instant::now() + std::time::Duration::from_secs(2);
        while worker.metrics()["completed"] == 0 && Instant::now() < deadline {
            std::thread::yield_now();
        }
        let after = worker.metrics();
        worker.shutdown().unwrap();
        assert!(during["active_task"]["task_id"].is_u64(), "{during}");
        assert!(during["active_task"]["age_us"].as_u64().unwrap() >= 20_000);
        assert_eq!(during["active_task"]["kind"], "depth");
        assert!(during["last_completed_task"].is_null());
        assert!(after["active_task"].is_null(), "{after}");
        assert!(after["last_completed_task"]["wall_us"].as_u64().unwrap() >= 20_000);
        assert!(after["last_completed_task"].get("thread_cpu_us").is_some());
        assert_eq!(
            during["active_task"]["task_id"],
            after["last_completed_task"]["task_id"]
        );
    }

    #[test]
    fn panicked_task_clears_in_flight_identity_and_retains_measurement() {
        let worker = OrderedAnalysisWorker::start((), 4, 2, |_| {}, |_| {}, || {}).unwrap();
        worker.offer_tagged(false, TaskKind::Trade, |_, _| panic!("injected task panic"));
        let deadline = Instant::now() + std::time::Duration::from_secs(2);
        while !worker.failed() && Instant::now() < deadline {
            std::thread::yield_now();
        }
        let metrics = worker.metrics();
        let result = worker.shutdown();
        assert!(result.is_err());
        assert!(metrics["active_task"].is_null(), "{metrics}");
        assert_eq!(metrics["last_completed_task"]["kind"], "trade");
        assert_eq!(metrics["last_completed_task"]["outcome"], "panicked");
    }

    #[test]
    fn failed_thread_spawn_finalizes_owned_state_before_returning() {
        let (tx, rx) = mpsc::channel();
        let result = OrderedAnalysisWorker::start_with_spawn(
            7u64,
            1,
            1,
            |_| {},
            move |state| tx.send(state).unwrap(),
            || {},
            |_task| Err(std::io::Error::other("injected thread spawn failure")),
        );
        assert!(result.is_err());
        assert_eq!(rx.recv_timeout(std::time::Duration::from_secs(1)), Ok(7));
    }

    #[test]
    fn failed_analysis_spawn_drains_an_already_started_downstream_worker() {
        let (tx, rx) = mpsc::channel();
        let downstream = OrderedAnalysisWorker::start((), 2, 1, |_| {}, |_| {}, || {}).unwrap();
        assert!(downstream.offer(false, move |_, _| tx.send(()).unwrap()));
        let (finished_tx, finished_rx) = mpsc::channel();
        let result = OrderedAnalysisWorker::start_with_spawn(
            downstream,
            1,
            1,
            |_| {},
            move |worker| {
                worker.shutdown().unwrap();
                finished_tx.send(()).unwrap();
            },
            || {},
            |_task| Err(std::io::Error::other("injected analysis spawn failure")),
        );
        assert!(result.is_err());
        assert_eq!(rx.recv_timeout(std::time::Duration::from_secs(1)), Ok(()));
        assert_eq!(
            finished_rx.recv_timeout(std::time::Duration::from_secs(1)),
            Ok(())
        );
    }

    #[test]
    fn analysis_can_recover_with_fresh_state_after_a_panicked_job() {
        let worker =
            OrderedAnalysisWorker::start(0u64, 8, 4, |state| *state = 0, |_| {}, || {}).unwrap();
        worker.offer(false, |state, _| {
            *state = 99;
            panic!("injected compute failure");
        });
        let deadline = Instant::now() + std::time::Duration::from_secs(2);
        while !worker.failed() && Instant::now() < deadline {
            std::thread::yield_now();
        }
        assert!(worker.failed());
        worker.reset();
        let (tx, rx) = mpsc::channel();
        let accepted = worker.offer(false, move |state, generation| {
            generation.publish(|| {
                tx.send(*state).unwrap();
            });
        });
        let result = rx.recv_timeout(std::time::Duration::from_secs(2));
        let shutdown = worker.shutdown();
        assert!(
            accepted && result == Ok(0),
            "failed worker could not recover: {result:?}, {shutdown:?}"
        );
    }

    #[test]
    fn overflow_with_subscriber_borrow_invalidates_without_waiting() {
        let (snapshot_tx, snapshot_rx) = tokio::sync::watch::channel(0);
        let worker = OrderedAnalysisWorker::start((), 1, 1, |_| {}, |_| {}, || {}).unwrap();
        let validity = worker.validity();
        assert!(!validity.is_current());
        let (ready_tx, ready_rx) = mpsc::channel();
        worker.offer(false, move |_, generation| {
            generation.publish(|| {});
            ready_tx.send(()).unwrap();
        });
        ready_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        assert!(validity.is_current());
        let borrow = snapshot_rx.borrow();
        let (entered_tx, entered_rx) = mpsc::channel();
        worker.offer(false, move |_, generation| {
            entered_tx.send(()).unwrap();
            generation.publish(|| {
                snapshot_tx.send_replace(1);
            });
        });
        entered_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        assert!(worker.offer(true, |_, _| {}));
        let at = Instant::now();
        assert!(!worker.offer(true, |_, _| {}));
        let timely = at.elapsed() < std::time::Duration::from_millis(100);
        let invalid = !validity.is_current();
        drop(borrow);
        assert!(worker.shutdown().is_err());
        assert!(timely && invalid);
    }
    use std::sync::atomic::AtomicBool;

    #[test]
    fn subscriber_borrow_cannot_block_driver_reset() {
        let (snapshot_tx, snapshot_rx) = tokio::sync::watch::channel(0);
        let borrow = snapshot_rx.borrow();
        let (entered_tx, entered_rx) = mpsc::channel();
        let worker = OrderedAnalysisWorker::start((), 2, 2, |_| {}, |_| {}, || {}).unwrap();
        worker.offer(false, move |_, generation| {
            entered_tx.send(()).unwrap();
            generation.publish(|| {
                snapshot_tx.send_replace(1);
            });
        });
        entered_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        let (reset_tx, reset_rx) = mpsc::channel();
        let resetting = std::thread::spawn(move || {
            worker.reset();
            reset_tx.send(()).unwrap();
            worker
        });
        let timely = reset_rx
            .recv_timeout(std::time::Duration::from_millis(100))
            .is_ok();
        drop(borrow);
        let worker = resetting.join().unwrap();
        worker.shutdown().unwrap();
        assert!(timely, "subscriber blocked driver reset");
    }

    #[test]
    fn blocked_compute_never_blocks_offers_and_overflow_invalidates_outputs() {
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let invalid = Arc::new(AtomicBool::new(false));
        let flag = invalid.clone();
        let worker = OrderedAnalysisWorker::start(
            (),
            1,
            1,
            |_| {},
            |_| {},
            move || {
                flag.store(true, Ordering::Release);
            },
        )
        .unwrap();
        assert!(worker.offer(false, move |_, _| {
            entered_tx.send(()).unwrap();
            release_rx.recv().unwrap();
        }));
        entered_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        let started = Instant::now();
        assert!(worker.offer(true, |_, _| {}));
        let accepted = worker.offer(true, |_, _| {});
        let failed = worker.failed();
        release_tx.send(()).unwrap();
        let result = worker.shutdown();
        let invalidated = invalid.load(Ordering::Acquire);
        assert!(!accepted);
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        assert!(failed && invalidated);
        assert!(result.is_err());
    }

    #[test]
    fn reset_forbids_old_generation_publication_and_shutdown_drains_new_ordered_work() {
        let output = Arc::new(Mutex::new(Vec::new()));
        let old_output = output.clone();
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let worker = OrderedAnalysisWorker::start(
            Vec::<u64>::new(),
            10,
            10,
            |state| state.clear(),
            |_| {},
            || {},
        )
        .unwrap();
        worker.offer(false, move |state, generation| {
            state.push(1);
            entered_tx.send(()).unwrap();
            release_rx.recv().unwrap();
            generation.publish(|| old_output.lock().unwrap().push(state.clone()));
        });
        entered_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        worker.reset();
        for id in 2..5 {
            let output = output.clone();
            worker.offer(false, move |state, generation| {
                state.push(id);
                generation.publish(|| output.lock().unwrap().push(state.clone()));
            });
        }
        release_tx.send(()).unwrap();
        worker.shutdown().unwrap();
        assert_eq!(
            *output.lock().unwrap(),
            vec![vec![2], vec![2, 3], vec![2, 3, 4]]
        );
    }
}
