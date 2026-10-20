//! Ordered research work must never wait on disk from the market driver.
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, SyncSender, TrySendError},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use trading_core::market_data::Candle;
use trading_infra::observability::{
    HealthState, ModuleContext, ModuleDescriptor, ModuleKind, ObservabilityLayer, ProcessIdentity,
    current_process_identity,
};

use crate::{
    liquidity_monitor::AggTradeSample,
    path_risk_v2_feature_tape::{PathRiskV2FeatureTapeConfig, PathRiskV2FeatureTapeRecorder},
};

#[derive(Default)]
struct WorkerHealth {
    failed: AtomicBool,
    running: AtomicBool,
    queued: AtomicU64,
    processed: AtomicU64,
    dropped: AtomicU64,
    last_queue_wait_us: AtomicU64,
    last_processing_us: AtomicU64,
}

struct QueuedCommand<C> {
    enqueued_at: Instant,
    command: C,
}

struct OrderedWorker<C> {
    sender: SyncSender<QueuedCommand<C>>,
    health: Arc<WorkerHealth>,
    task: JoinHandle<anyhow::Result<()>>,
    context: ModuleContext,
}

impl<C: Send + 'static> OrderedWorker<C> {
    fn spawn<S: Send + 'static>(
        capacity: usize,
        context: ModuleContext,
        open: impl FnOnce() -> anyhow::Result<S> + Send + 'static,
        mut handle: impl FnMut(&mut S, C) -> anyhow::Result<()> + Send + 'static,
        finish: impl FnOnce(&mut S, bool) -> anyhow::Result<()> + Send + 'static,
    ) -> anyhow::Result<Self> {
        anyhow::ensure!(capacity > 0, "research queue capacity must be positive");
        let (sender, receiver) = mpsc::sync_channel::<QueuedCommand<C>>(capacity);
        let health = Arc::new(WorkerHealth::default());
        let worker_health = Arc::clone(&health);
        let worker_context = context.clone();
        context.registered();
        context.started();
        let task = thread::Builder::new()
            .name("path-risk-v2-research".into())
            .spawn(move || {
                // Mark a panic/early exit unavailable as well as ordinary I/O errors.
                struct Liveness {
                    health: Arc<WorkerHealth>,
                    finished: bool,
                }
                impl Drop for Liveness {
                    fn drop(&mut self) {
                        self.health.running.store(false, Ordering::Release);
                        if !self.finished {
                            self.health.failed.store(true, Ordering::Release);
                        }
                    }
                }
                let mut liveness = Liveness {
                    health: Arc::clone(&worker_health),
                    finished: false,
                };
                let mut state = match open() {
                    Ok(state) => state,
                    Err(error) => {
                        worker_health.failed.store(true, Ordering::Release);
                        worker_context.error(
                            "research.worker.open_failed",
                            "research worker unavailable; market ingestion remains active",
                            &error,
                        );
                        worker_context
                            .health(HealthState::Unavailable, "recorder initialization failed");
                        worker_context.stopped();
                        return Err(error);
                    }
                };
                worker_health.running.store(true, Ordering::Release);
                worker_context.health(HealthState::Healthy, "ordered research worker ready");
                let mut first_error = None;
                while let Ok(queued) = receiver.recv() {
                    worker_health
                        .queued
                        .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                            Some(n.saturating_sub(1))
                        })
                        .ok();
                    if worker_health.failed.load(Ordering::Acquire) {
                        break;
                    }
                    let queue_wait_us =
                        u64::try_from(queued.enqueued_at.elapsed().as_micros()).unwrap_or(u64::MAX);
                    let started = Instant::now();
                    let result = handle(&mut state, queued.command);
                    worker_health.last_processing_us.store(
                        u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX),
                        Ordering::Relaxed,
                    );
                    worker_health
                        .last_queue_wait_us
                        .store(queue_wait_us, Ordering::Relaxed);
                    if let Err(error) = result {
                        worker_health.failed.store(true, Ordering::Release);
                        worker_context.error(
                            "research.worker.write_failed",
                            "research writer failed; market ingestion remains active",
                            &error,
                        );
                        first_error = Some(error);
                        break;
                    }
                    worker_health.processed.fetch_add(1, Ordering::Relaxed);
                }
                let failed = worker_health.failed.load(Ordering::Acquire);
                if failed {
                    worker_context.health(
                        HealthState::Unavailable,
                        "research queue or writer failed; pending paths rejected",
                    );
                }
                if let Err(error) = finish(&mut state, failed) {
                    worker_health.failed.store(true, Ordering::Release);
                    worker_context.error(
                        "research.worker.flush_failed",
                        "research worker finalization failed",
                        &error,
                    );
                    first_error.get_or_insert(error);
                }
                worker_health.queued.store(0, Ordering::Release);
                let mut event = worker_context.event(
                    tracing::Level::INFO,
                    "research.worker.summary",
                    "research worker drained or disabled",
                );
                event.fields.insert(
                    "processed_commands".into(),
                    worker_health.processed.load(Ordering::Relaxed).into(),
                );
                event.fields.insert(
                    "dropped_commands".into(),
                    worker_health.dropped.load(Ordering::Relaxed).into(),
                );
                event.fields.insert(
                    "failed".into(),
                    worker_health.failed.load(Ordering::Acquire).into(),
                );
                worker_context.emit(event);
                worker_context.stopped();
                liveness.finished = true;
                first_error.map_or(Ok(()), Err)
            })?;
        Ok(Self {
            sender,
            health,
            task,
            context,
        })
    }

    fn try_enqueue(&self, command: C) -> bool {
        if self.health.failed.load(Ordering::Acquire) {
            return false;
        }
        self.health.queued.fetch_add(1, Ordering::AcqRel);
        match self.sender.try_send(QueuedCommand {
            enqueued_at: Instant::now(),
            command,
        }) {
            Ok(()) => true,
            Err(error) => {
                self.health
                    .queued
                    .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                        Some(n.saturating_sub(1))
                    })
                    .ok();
                self.health.dropped.fetch_add(1, Ordering::Relaxed);
                if !self.health.failed.swap(true, Ordering::AcqRel) {
                    let reason = match error {
                        TrySendError::Full(_) => "RESEARCH_QUEUE_FULL",
                        TrySendError::Disconnected(_) => "RESEARCH_WORKER_UNAVAILABLE",
                    };
                    self.context.rejected(
                        reason,
                        "research worker disabled; market ingestion remains active",
                    );
                }
                false
            }
        }
    }

    fn shutdown(self) -> anyhow::Result<()> {
        drop(self.sender);
        self.task
            .join()
            .map_err(|_| anyhow::anyhow!("research worker panicked"))?
    }
}

enum ResearchCommand {
    Trade(AggTradeSample),
    Tick {
        now_ms: i64,
        phase_input: Option<(Vec<Candle>, Vec<AggTradeSample>)>,
    },
}

pub(crate) struct PathRiskV2Worker {
    worker: OrderedWorker<ResearchCommand>,
    last_enqueued_phase: Option<(i64, i64)>,
    last_progress: Option<Instant>,
}

impl PathRiskV2Worker {
    pub(crate) fn start(config: PathRiskV2FeatureTapeConfig, symbol: &str) -> anyhow::Result<Self> {
        let context = ModuleContext::new(
            current_process_identity()
                .unwrap_or_else(|| ProcessIdentity::from_env("trading-system")),
            ModuleDescriptor::new(
                "path-risk-v2-research-writer",
                ObservabilityLayer::Research,
                "1",
                ModuleKind::ResearchTask,
            ),
        )
        .with_symbol(symbol);
        let worker = OrderedWorker::spawn(
            4096,
            context,
            move || PathRiskV2FeatureTapeRecorder::open(config),
            |recorder, command| {
                match command {
                    ResearchCommand::Trade(sample) => {
                        recorder.observe_runtime_sample(&sample)?;
                    }
                    ResearchCommand::Tick {
                        now_ms,
                        phase_input,
                    } => {
                        if let Some((candles, trades)) = phase_input {
                            recorder.record_runtime_tick(now_ms, &candles, &trades)?;
                        }
                        recorder.expire_settlements(now_ms)?;
                        recorder.checkpoint()?;
                    }
                }
                Ok(())
            },
            |recorder, failed| {
                if failed {
                    // No path that lost a command may acquire an accepted settlement
                    // later, including after a restart. Existing schema's gap rejection.
                    recorder.expire_settlements(i64::MAX)?;
                }
                recorder.checkpoint()
            },
        )?;
        Ok(Self {
            worker,
            last_enqueued_phase: None,
            last_progress: None,
        })
    }

    pub(crate) fn try_observe_trade(&self, sample: &AggTradeSample) {
        if !self.worker.health.failed.load(Ordering::Acquire) {
            self.worker
                .try_enqueue(ResearchCommand::Trade(sample.clone()));
        }
    }

    pub(crate) fn try_tick(
        &mut self,
        now_ms: i64,
        phase_input: impl FnOnce() -> (Vec<Candle>, Vec<AggTradeSample>),
    ) {
        self.emit_progress();
        if self.worker.health.failed.load(Ordering::Acquire) {
            return;
        }
        let window = now_ms.div_euclid(600_000) * 600_000;
        let elapsed = now_ms - window;
        let phase = if elapsed >= 180_000 {
            Some((window, 180_000))
        } else if elapsed >= 120_000 {
            Some((window, 120_000))
        } else {
            None
        };
        let due = phase.is_some() && phase != self.last_enqueued_phase;
        let input = due.then(phase_input);
        if self.worker.try_enqueue(ResearchCommand::Tick {
            now_ms,
            phase_input: input,
        }) && due
        {
            self.last_enqueued_phase = phase;
        }
    }

    fn emit_progress(&mut self) {
        if self
            .last_progress
            .is_some_and(|at| at.elapsed() < Duration::from_secs(1))
        {
            return;
        }
        self.last_progress = Some(Instant::now());
        let health = &self.worker.health;
        let mut event = self.worker.context.event(
            tracing::Level::DEBUG,
            "research.worker.progress",
            "ordered research writer progress; timings are last completed command measurements",
        );
        for (name, counter) in [
            ("queue_depth", &health.queued),
            ("processed_commands", &health.processed),
            ("dropped_commands", &health.dropped),
            ("last_queue_wait_us", &health.last_queue_wait_us),
            ("last_processing_us", &health.last_processing_us),
        ] {
            event
                .fields
                .insert(name.into(), counter.load(Ordering::Relaxed).into());
        }
        event.fields.insert(
            "worker_running".into(),
            health.running.load(Ordering::Acquire).into(),
        );
        event.fields.insert(
            "failed".into(),
            health.failed.load(Ordering::Acquire).into(),
        );
        self.worker.context.emit(event);
    }

    pub(crate) fn shutdown(self) -> anyhow::Result<()> {
        self.worker.shutdown()
    }
}

#[cfg(test)]
#[path = "path_risk_v2_worker_stress.rs"]
mod stress;

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeZone, Utc};
    use std::time::Duration;
    use trading_core::path_risk_v2_features::{PathRiskV2PhaseV1, PathRiskV2TradeV1};

    fn config(root: &std::path::Path) -> PathRiskV2FeatureTapeConfig {
        PathRiskV2FeatureTapeConfig {
            feature_path: root.join("features.csv"),
            state_path: root.join("state.json"),
            settlement_path: root.join("settlements.csv"),
            max_observation_age_ms: 2000,
            settlement_grace_ms: 5000,
        }
    }

    fn root(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "path-worker-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    fn sample(id: u64, ms: i64, price: f64) -> AggTradeSample {
        let ts = Utc.timestamp_millis_opt(ms).single().unwrap();
        AggTradeSample {
            aggregate_trade_id: Some(id),
            first_trade_id: None,
            last_trade_id: None,
            ts,
            price,
            quantity: 1.0,
            aggressive_buy: id % 2 == 0,
            exchange_event_time: Some(ts),
            transaction_time: Some(ts),
            local_received_at: ts,
            committed_frame: None,
        }
    }

    fn phase_trades() -> Vec<AggTradeSample> {
        vec![
            sample(1, 1_140_000, 100.0),
            sample(2, 1_260_000, 101.0),
            sample(3, 1_310_000, 102.0),
            sample(4, 1_320_000, 103.0),
        ]
    }

    #[test]
    fn real_worker_matches_synchronous_features_labels_and_durable_state() {
        let sync_root = root("sync");
        let async_root = root("async");
        let candles = [(600_000, 100.0), (900_000, 101.0), (1_200_000, 99.0)]
            .into_iter()
            .map(|(close_time, close)| Candle {
                open_time: close_time - 59_999,
                close_time,
                open: close,
                high: close,
                low: close,
                close,
                volume: 1.0,
                is_closed: true,
            })
            .collect::<Vec<_>>();
        let trades = phase_trades();
        let mut sync = PathRiskV2FeatureTapeRecorder::open(config(&sync_root)).unwrap();
        let rows = sync
            .record_runtime_tick(1_320_000, &candles, &trades)
            .unwrap();
        assert_eq!(rows[0].row.quality_status, "accepted");
        let mut worker = PathRiskV2Worker::start(config(&async_root), "BTCUSDT").unwrap();
        worker.try_tick(1_320_000, || (candles, trades));
        for trade in [sample(5, 1_500_000, 108.0), sample(6, 1_800_000, 105.0)] {
            sync.observe_runtime_sample(&trade).unwrap();
            worker.try_observe_trade(&trade);
        }
        sync.expire_settlements(1_800_000).unwrap();
        sync.checkpoint().unwrap();
        worker.try_tick(1_800_000, || panic!("no new phase input is due"));
        worker.shutdown().unwrap();
        for file in ["features.csv", "settlements.csv", "state.json"] {
            assert_eq!(
                std::fs::read(sync_root.join(file)).unwrap(),
                std::fs::read(async_root.join(file)).unwrap(),
                "worker must preserve {file}"
            );
        }
        std::fs::remove_dir_all(sync_root).unwrap();
        std::fs::remove_dir_all(async_root).unwrap();
    }

    #[test]
    fn overflow_persists_pending_labels_as_rejected_before_restart() {
        let root = root("overflow");
        let worker_config = config(&root);
        let mut recorder = PathRiskV2FeatureTapeRecorder::open(worker_config.clone()).unwrap();
        let trades = phase_trades()
            .into_iter()
            .map(|s| PathRiskV2TradeV1 {
                aggregate_trade_id: s.aggregate_trade_id.unwrap(),
                timestamp_ms: s.ts.timestamp_millis(),
                price: s.price,
                quantity: s.quantity,
                aggressive_buy: s.aggressive_buy,
            })
            .collect::<Vec<_>>();
        recorder
            .record_phase(1_200_000, PathRiskV2PhaseV1::M2, 25.0, &trades)
            .unwrap();
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let worker = OrderedWorker::spawn(
            1,
            context(),
            move || Ok(recorder),
            move |_, _: u8| {
                entered_tx.send(()).unwrap();
                release_rx.recv().unwrap();
                Ok(())
            },
            |recorder, failed| {
                if failed {
                    recorder.expire_settlements(i64::MAX)?;
                }
                recorder.checkpoint()
            },
        )
        .unwrap();
        assert!(worker.try_enqueue(1));
        entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(worker.try_enqueue(2));
        assert!(!worker.try_enqueue(3));
        release_tx.send(()).unwrap();
        worker.shutdown().unwrap();
        let csv = std::fs::read_to_string(root.join("settlements.csv")).unwrap();
        assert!(csv.contains("rejected") && csv.contains("settlement_trade_gap"));
        let mut restarted = PathRiskV2FeatureTapeRecorder::open(worker_config).unwrap();
        assert!(
            restarted
                .observe_runtime_sample(&sample(5, 1_800_000, 110.0))
                .unwrap()
                .is_empty()
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    fn context() -> ModuleContext {
        ModuleContext::new(
            ProcessIdentity::with_ids("test", "test", "test"),
            ModuleDescriptor::new(
                "test-research-worker",
                ObservabilityLayer::Research,
                "1",
                ModuleKind::ResearchTask,
            ),
        )
    }

    #[test]
    fn producer_returns_while_writer_is_stalled_and_overflow_is_fail_closed() {
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let (finish_tx, finish_rx) = mpsc::channel();
        let worker = OrderedWorker::spawn(
            1,
            context(),
            || Ok(()),
            move |_, _: u8| {
                entered_tx.send(()).unwrap();
                release_rx.recv().unwrap();
                Ok(())
            },
            move |_, failed| {
                finish_tx.send(failed).unwrap();
                Ok(())
            },
        )
        .unwrap();
        assert!(worker.try_enqueue(1));
        entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(worker.try_enqueue(2));
        let (returned_tx, returned_rx) = mpsc::channel();
        let producer = thread::spawn(move || {
            let result = worker.try_enqueue(3);
            returned_tx.send(result).unwrap();
            worker.shutdown()
        });
        let returned = returned_rx.recv_timeout(Duration::from_millis(200));
        // Always release stalled work before assertion so RED cannot leak threads.
        for _ in 0..3 {
            let _ = release_tx.send(());
        }
        producer.join().unwrap().unwrap();
        assert_eq!(
            returned.ok(),
            Some(false),
            "producer must not wait for disk or queue space"
        );
        assert!(
            finish_rx.recv().unwrap(),
            "overflow must invalidate pending research"
        );
    }

    #[test]
    fn graceful_shutdown_drains_accepted_commands_in_order() {
        let (finish_tx, finish_rx) = mpsc::channel();
        let worker = OrderedWorker::spawn(
            8,
            context(),
            || Ok(Vec::new()),
            |state, command: u8| {
                state.push(command);
                Ok(())
            },
            move |state, failed| {
                finish_tx.send((state.clone(), failed)).unwrap();
                Ok(())
            },
        )
        .unwrap();
        for command in 0..8 {
            assert!(worker.try_enqueue(command));
        }
        worker.shutdown().unwrap();
        assert_eq!(
            finish_rx.recv().unwrap(),
            ((0..8).collect::<Vec<_>>(), false)
        );
    }

    #[test]
    fn writer_error_marks_pending_research_invalid() {
        let (finish_tx, finish_rx) = mpsc::channel();
        let worker = OrderedWorker::spawn(
            2,
            context(),
            || Ok(()),
            |_, _: u8| anyhow::bail!("disk failed"),
            move |_, failed| {
                finish_tx.send(failed).unwrap();
                Ok(())
            },
        )
        .unwrap();
        assert!(worker.try_enqueue(1));
        assert!(worker.shutdown().is_err());
        assert!(finish_rx.recv().unwrap());
    }
}
