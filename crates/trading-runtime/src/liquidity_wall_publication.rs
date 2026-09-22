//! Ordered delivery is isolated from ordered scientific state mutation.
use crate::{
    liquidity_analysis_worker::{Generation, OrderedAnalysisWorker},
    liquidity_driver::enrich_wall_persistence,
    liquidity_wall_v2::events::project_lifecycle_events,
};
use std::{sync::Arc, time::Instant};
use tokio::sync::{broadcast, watch};
use trading_core::liquidity_wall_v2::{LiquidityApiEventV2, LiquidityApiSnapshotV2};
use trading_infra::{
    liquidity_wall_storage::LiquidityWallRecorderV2,
    liquidity_wall_topology_v2::{TopologyDerivationContextV2, WallTopologyObservation},
    observability::compute::{ComputeObserver, ComputeOperation, ComputeOutput, ThreadCpuTimer},
};

pub(crate) struct WallPublicationState {
    pub observer: ComputeObserver,
    pub previous: LiquidityApiSnapshotV2,
    pub snapshot_tx: watch::Sender<LiquidityApiSnapshotV2>,
    pub event_tx: broadcast::Sender<LiquidityApiEventV2>,
    pub recorder: Option<Arc<LiquidityWallRecorderV2>>,
    source_epoch: Option<u64>,
}

impl WallPublicationState {
    pub fn new(
        observer: ComputeObserver,
        previous: LiquidityApiSnapshotV2,
        snapshot_tx: watch::Sender<LiquidityApiSnapshotV2>,
        event_tx: broadcast::Sender<LiquidityApiEventV2>,
        recorder: Option<Arc<LiquidityWallRecorderV2>>,
    ) -> Self {
        Self {
            observer,
            previous,
            snapshot_tx,
            event_tx,
            recorder,
            source_epoch: None,
        }
    }

    fn reset(&mut self) {
        self.source_epoch = None;
        self.previous.walls.clear();
        self.previous.topology_observed_at = None;
    }

    fn publish(&mut self, mut input: Publication) {
        let queue_wait_us = micros(input.offered_at);
        let operation = self.observer.begin(
            ComputeOperation::new("liquidity.wall_lifecycle_publish")
                .with_symbol(&input.next.symbol)
                .with_event_id(format!(
                    "wall:{}:{}",
                    input.next.run_id,
                    input.next.generated_at.timestamp_millis()
                )),
        );
        let publication_cpu = ThreadCpuTimer::start();
        if !input.generation.is_current() {
            operation.reject(
                "ANALYSIS_GENERATION_OBSOLETE",
                "queued old analysis output was not published",
            );
            return;
        }
        if self.source_epoch != Some(input.generation.epoch()) {
            self.reset();
            self.source_epoch = Some(input.generation.epoch());
        }
        let stats_started = Instant::now();
        enrich_wall_persistence(&mut input.next, self.recorder.as_deref());
        let persistence_stats_us = micros(stats_started);
        let projection_started = Instant::now();
        let events = project_lifecycle_events(&self.previous, &input.next, &input.next.symbol);
        let lifecycle_projection_us = micros(projection_started);
        let event_count = events.len();
        let clone_started = Instant::now();
        let next_for_watch = input.next.clone();
        let snapshot_clone_us = micros(clone_started);
        let mut serialization_us = 0u64;
        let mut recorder_enqueue_us = 0u64;
        let mut broadcast_us = 0u64;
        let mut snapshot_watch_replace_us = 0u64;
        let mut old_snapshot_drop_us = 0u64;
        let published = input.generation.publish(|| {
            let enqueue_started = Instant::now();
            if self.previous.topology_observed_at != input.next.topology_observed_at
                && let (Some(recorder), Some(observed_at), Some(derivation)) = (
                    self.recorder.as_ref(),
                    input.next.topology_observed_at,
                    input.derivation,
                )
                && let Err(error) = recorder.try_record_topology(
                    WallTopologyObservation {
                        observed_at,
                        trustworthy_bid_coverage_bps: input.next.trustworthy_bid_coverage_bps,
                        trustworthy_ask_coverage_bps: input.next.trustworthy_ask_coverage_bps,
                        depth_sequence_continuous: input.next.depth_sequence_continuous,
                        bid_segments: input.next.bid_segments.clone(),
                        ask_segments: input.next.ask_segments.clone(),
                        vacuum_regions: input.next.vacuum_regions.clone(),
                    },
                    derivation,
                )
            {
                tracing::warn!("Liquidity Wall V2 topology persistence queue failed: {error:#}");
            }
            recorder_enqueue_us += micros(enqueue_started);
            for event in &events {
                if let Some(recorder) = self.recorder.as_ref() {
                    let started = Instant::now();
                    let payload =
                        serde_json::to_value(&event.event).unwrap_or(serde_json::Value::Null);
                    serialization_us += micros(started);
                    let started = Instant::now();
                    if let Err(error) = recorder
                        .try_record_lifecycle(event.event.observed_at.timestamp_millis(), payload)
                    {
                        tracing::warn!(
                            "Liquidity Wall V2 lifecycle persistence queue failed: {error:#}"
                        );
                    }
                    recorder_enqueue_us += micros(started);
                }
            }
            let started = Instant::now();
            for event in events {
                let _ = self.event_tx.send(event);
            }
            broadcast_us = micros(started);
            let started = Instant::now();
            let old = self.snapshot_tx.send_replace(next_for_watch);
            snapshot_watch_replace_us = micros(started);
            let started = Instant::now();
            drop(old);
            old_snapshot_drop_us = micros(started);
        });
        if published {
            operation.complete(
                ComputeOutput::new("liquidity_api_snapshot.v2")
                    .with_quality("thread_cpu_us", publication_cpu.elapsed_us())
                    .with_quality("lifecycle_events", event_count)
                    .with_quality("queue_wait_us", queue_wait_us)
                    .with_quality("source_generation", input.generation.epoch())
                    .with_quality(
                        "publish_phases",
                        serde_json::json!({
                            "persistence_stats_us": persistence_stats_us,
                            "lifecycle_projection_us": lifecycle_projection_us,
                            "snapshot_clone_us": snapshot_clone_us,
                            "serialization_us": serialization_us,
                            "recorder_enqueue_us": recorder_enqueue_us,
                            "broadcast_us": broadcast_us,
                            "snapshot_watch_replace_us": snapshot_watch_replace_us,
                            "old_snapshot_drop_us": old_snapshot_drop_us,
                        }),
                    ),
            );
            self.previous = input.next;
        } else {
            operation.reject(
                "ANALYSIS_GENERATION_OBSOLETE",
                "analysis changed before actual publication",
            );
        }
    }
}

struct Publication {
    next: LiquidityApiSnapshotV2,
    derivation: Option<TopologyDerivationContextV2>,
    generation: Generation,
    offered_at: Instant,
}

pub(crate) struct WallPublicationWorker {
    worker: OrderedAnalysisWorker<WallPublicationState>,
    observer: ComputeObserver,
}

impl WallPublicationWorker {
    pub fn start(state: WallPublicationState, capacity: usize) -> std::io::Result<Self> {
        let observer = state.observer.clone();
        let worker = OrderedAnalysisWorker::start_named(
            "liquidity-publication",
            state,
            capacity,
            1,
            WallPublicationState::reset,
            |_| {},
            || {},
        )?;
        Ok(Self { worker, observer })
    }

    pub fn reset(&self) {
        self.worker.reset();
    }

    pub fn enqueue(
        &self,
        next: LiquidityApiSnapshotV2,
        derivation: Option<TopologyDerivationContextV2>,
        generation: &Generation,
    ) -> bool {
        if !generation.is_current() {
            return false;
        }
        let source = generation.clone();
        let failure_source = source.clone();
        let symbol = next.symbol.clone();
        let input = Publication {
            next,
            derivation,
            generation: source,
            offered_at: Instant::now(),
        };
        let accepted = self.worker.offer(false, move |state, _| {
            run_publication(&failure_source, || state.publish(input));
        });
        if !accepted {
            generation.invalidate();
            self.observer
                .begin(
                    ComputeOperation::new("liquidity.wall_publication_enqueue").with_symbol(symbol),
                )
                .reject(
                    "WALL_PUBLICATION_QUEUE_FULL_OR_FAILED",
                    "publication output could not be queued; source results invalidated",
                );
            tracing::error!(
                event_code = "liquidity.wall_publication.queue_full_or_failed",
                source_generation = generation.epoch(),
                "publication queue unavailable; source generation invalidated"
            );
        }
        tracing::debug!(event_code = "liquidity.wall_publication.queue_state",
            metrics = %self.worker.metrics(), "publication queue summary");
        accepted
    }

    pub fn shutdown(self) -> anyhow::Result<()> {
        self.worker.shutdown()
    }
}

fn run_publication(generation: &Generation, publish: impl FnOnce()) {
    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(publish)).is_err() {
        generation.invalidate();
        tracing::error!(
            event_code = "liquidity.wall_publication.panicked",
            source_generation = generation.epoch(),
            "publication failed; its source generation was invalidated"
        );
    }
}

fn micros(started: Instant) -> u64 {
    started.elapsed().as_micros().min(u64::MAX as u128) as u64
}

#[cfg(test)]
#[path = "liquidity_wall_publication_tests.rs"]
mod tests;
