//! All full-book scientific computation lives on the ordered analysis worker.
use crate::{
    liquidity_analysis_worker::Generation,
    liquidity_compute_observability::LiquidityComputeObservers,
    liquidity_delta_compute_pool::OrderedComputePool,
    liquidity_driver::{LiquidityWatchPolicy, compute_wall_v2_snapshot},
    liquidity_engine_state::LiquidityEngineState,
    liquidity_monitor::AggTradeSample,
    liquidity_wall_publication::WallPublicationWorker,
    liquidity_wall_v2::{attribution::ExecutionEvidenceV1, engine::WallDepthFrameV2},
};
use chrono::{DateTime, Utc};
use std::sync::Arc;
use tokio::sync::watch;
#[cfg(test)]
use trading_core::liquidity_microstructure::DepthBehaviorSnapshotV1;
use trading_core::liquidity_microstructure::{DepthBehaviorPublicationV1, DepthDeltaTapeMetadata};
use trading_infra::{
    binance_ws::BookTickerEvent,
    depth_tape_recorder::DepthTapeRecorder,
    liquidity_wall_storage::{AggTradeEvidenceRowV1, DepthContextRowV1, LiquidityWallRecorderV2},
    observability::compute::{ComputeOperation, ComputeOutput, DiagnosticStage, ThreadCpuTimer},
    orderbook::OrderBookLevel,
    storage_maintenance::StorageMaintenance,
};

pub(crate) struct DepthAnalysisInput {
    /// Only present when ID and both clocks match the actual applied book.
    pub aggregate_depth_event_at_ms: Option<i64>,
    pub snapshot_depth_coverage: Option<trading_core::range_depth::SnapshotDepthCoverageV1>,
    pub metadata: DepthDeltaTapeMetadata,
    pub since: DateTime<Utc>,
    pub old_bids: Arc<[OrderBookLevel]>,
    pub old_asks: Arc<[OrderBookLevel]>,
    pub bids: Arc<[OrderBookLevel]>,
    pub asks: Arc<[OrderBookLevel]>,
    pub book_ticker: Option<BookTickerEvent>,
    pub trade_stream_healthy: bool,
    pub trade_transport: Option<trading_core::liquidity_service::AggTradeTransportV1>,
    pub consumed_trade_through_ms: Option<i64>,
    pub receipt_interval_complete: bool,
    pub execution_since_ms: Option<i64>,
    pub trade_connection_ms: Option<i64>,
}

#[path = "liquidity_depth_analysis_delta.rs"]
mod delta;
pub(crate) use delta::{
    DeltaAttributionState, DeltaComputeOutput, DeltaComputeRequest, start_delta_compute_pool,
};

pub(crate) type DeltaComputePool = OrderedComputePool<DeltaComputeRequest, DeltaComputeOutput>;

#[cfg(test)]
#[path = "liquidity_depth_analysis_tests.rs"]
mod tests;

pub(crate) struct DepthAnalysisState {
    pub delta: DeltaAttributionState,
    pub delta_compute: DeltaComputePool,
    pub seen_trade_ids: std::collections::HashSet<u64>,
    pub recent_trade_ids: std::collections::VecDeque<u64>,
    pub state: LiquidityEngineState,
    pub policy: LiquidityWatchPolicy,
    pub run_id: String,
    pub config_hash: String,
    pub depth_recorder: DepthTapeRecorder,
    pub wall_recorder: Option<Arc<LiquidityWallRecorderV2>>,
    pub maintenance: StorageMaintenance,
    pub observers: LiquidityComputeObservers,
    pub publisher: WallPublicationWorker,
    pub behavior_tx: watch::Sender<DepthBehaviorPublicationV1>,
}

impl DepthAnalysisState {
    pub fn reset(&mut self) {
        self.delta = DeltaAttributionState::default();
        self.seen_trade_ids.clear();
        self.recent_trade_ids.clear();
        if let Some(engine) = self.state.wall_v2.as_mut() {
            engine.reset_after_reconnect(Utc::now().timestamp_millis());
        }
        self.state.trade_buffer = trading_core::rolling_buffer::RollingBuffer::new(20_000);
        self.state.depth_behavior_windows =
            trading_core::liquidity_microstructure::DepthBehaviorWindowAccumulator::new(
                self.policy.state.depth_behavior_window_secs.clone(),
            );
        self.state.latest_depth_behavior = None;
        self.state.depth_behavior_health = Default::default();
        self.behavior_tx.send_replace(Default::default());
        self.publisher.reset();
    }

    pub fn trade(&mut self, sample: AggTradeSample, live: bool) {
        let event_id = sample
            .aggregate_trade_id
            .map(|id| format!("aggTrade:{}:{id}", self.policy.driver.futures_pair));
        let _trade = DiagnosticStage::start("trade.observe", event_id.as_deref());
        if !self.observe_trade_evidence(&sample) {
            return;
        }
        if live && self.delta.coverage.observe(&sample) {
            self.invalidate_behavior(sample.ts.timestamp_millis(), "AGG_TRADE_ID_GAP");
            if let Some(engine) = self.state.wall_v2.as_mut() {
                engine.reset_after_reconnect(sample.local_received_at.timestamp_millis());
                if let Some(id) = sample.aggregate_trade_id {
                    engine.observe_trade(ExecutionEvidenceV1 {
                        aggregate_trade_id: id,
                        first_trade_id: sample.first_trade_id,
                        last_trade_id: sample.last_trade_id,
                        price: sample.price,
                        quantity: sample.quantity,
                        trade_time_ms: sample.ts.timestamp_millis(),
                        is_buyer_maker: !sample.aggressive_buy,
                    });
                }
            }
        }
        if self.state.trade_buffer.len() >= 20_000 {
            if let Some(oldest) = self.state.trade_buffer.iter().next() {
                self.delta
                    .coverage
                    .evict_through(oldest.ts.timestamp_millis());
            }
        }
        if live && let Some(recorder) = self.wall_recorder.as_ref() {
            if let Err(error) = recorder.try_record_trade(AggTradeEvidenceRowV1 {
                schema_version: "agg_trade_evidence.v1".into(),
                aggregate_trade_id: sample.aggregate_trade_id,
                first_trade_id: sample.first_trade_id,
                last_trade_id: sample.last_trade_id,
                symbol: self.policy.driver.futures_pair.clone(),
                price: sample.price,
                quantity: sample.quantity,
                trade_time_ms: sample.ts.timestamp_millis(),
                is_buyer_maker: !sample.aggressive_buy,
                exchange_event_time_ms: sample
                    .exchange_event_time
                    .unwrap_or(sample.ts)
                    .timestamp_millis(),
                local_received_at_ms: sample.local_received_at.timestamp_millis(),
            }) {
                tracing::warn!("Wall trade persistence failed: {error:#}");
            }
        }
        self.state.trade_buffer.push(sample);
    }

    pub fn recovered_trades(&mut self, samples: Vec<AggTradeSample>) {
        let _recovered = DiagnosticStage::start("trade.recovered", None);
        let unique = samples
            .into_iter()
            .filter(|sample| self.observe_trade_evidence(sample))
            .collect::<Vec<_>>();
        self.state
            .trade_buffer
            .merge_by_key(unique, |sample| (sample.aggregate_trade_id, sample.ts));
    }

    fn observe_trade_evidence(&mut self, sample: &AggTradeSample) -> bool {
        // Live IDs can also be seen by REST recovery. Do not count them twice.
        if let Some(id) = sample.aggregate_trade_id {
            if !self.seen_trade_ids.insert(id) {
                return false;
            }
            self.recent_trade_ids.push_back(id);
            while self.recent_trade_ids.len() > 20_000 {
                if let Some(old) = self.recent_trade_ids.pop_front() {
                    self.seen_trade_ids.remove(&old);
                }
            }
        }
        if let (Some(engine), Some(id)) = (self.state.wall_v2.as_mut(), sample.aggregate_trade_id) {
            engine.observe_trade(ExecutionEvidenceV1 {
                aggregate_trade_id: id,
                first_trade_id: sample.first_trade_id,
                last_trade_id: sample.last_trade_id,
                price: sample.price,
                quantity: sample.quantity,
                trade_time_ms: sample.ts.timestamp_millis(),
                is_buyer_maker: !sample.aggressive_buy,
            });
        }
        true
    }

    pub fn depth(&mut self, input: DepthAnalysisInput, generation: &Generation) {
        let _depth = DiagnosticStage::start("depth.complete", Some(&input.metadata.observation_id));
        let input_stage = DiagnosticStage::start("depth.input_prepare", None);
        let now_ms = Utc::now().timestamp_millis();
        let received_ms = input.metadata.received_time_ms;
        let Some(_) = DateTime::from_timestamp_millis(received_ms) else {
            return;
        };
        let (Some(bid), Some(ask)) = (input.bids.first(), input.asks.first()) else {
            return;
        };
        let mid = (bid.price + ask.price) / 2.0;
        let symbol = self.policy.driver.futures_pair.clone();
        let exchange_interval_end_ms = input
            .metadata
            .transaction_time_ms
            .or(input.metadata.exchange_event_time_ms)
            .unwrap_or_else(|| input.since.timestamp_millis());
        self.update_trade_connection(input.trade_connection_ms, exchange_interval_end_ms);
        drop(input_stage);
        let operation = self.observers.depth_analysis().begin(
            ComputeOperation::new("liquidity.depth_analysis")
                .with_symbol(&symbol)
                .with_protocol_version("depth.v3")
                .with_event_id(&input.metadata.observation_id),
        );
        let analysis_cpu = ThreadCpuTimer::start();
        self.state.latest_book_ticker = input.book_ticker.clone();
        let wall_work = self.observers.wall_analysis().begin(
            ComputeOperation::new("liquidity.wall_observe_depth")
                .with_symbol(&symbol)
                .with_event_id(&input.metadata.observation_id),
        );
        let wall_cpu = ThreadCpuTimer::start();
        let wall_stage = DiagnosticStage::start("wall.complete", None);
        if let Some(engine) = self.state.wall_v2.as_mut() {
            if let Some(through) = self.delta.coverage.through_ms() {
                engine.certify_trade_progress(through);
            }
            engine.observe_depth_with_coverage_at(
                WallDepthFrameV2 {
                    observed_at_ms: received_ms,
                    update_id: input.metadata.final_update_id,
                    mid_price: mid,
                    bids: input
                        .bids
                        .iter()
                        .map(|level| (level.price, level.quantity))
                        .collect(),
                    asks: input
                        .asks
                        .iter()
                        .map(|level| (level.price, level.quantity))
                        .collect(),
                    depth_sequence_continuous: true,
                    depth_age_ms: 0,
                    book_ticker_age_ms: input.book_ticker.as_ref().map_or(i64::MAX, |event| {
                        received_ms.saturating_sub(event.local_received_at.timestamp_millis())
                    }),
                    agg_trade_age_ms: self.state.trade_buffer.last().map_or(i64::MAX, |trade| {
                        received_ms.saturating_sub(trade.local_received_at.timestamp_millis())
                    }),
                    agg_trade_stream_healthy: input.trade_stream_healthy,
                },
                now_ms,
                input.aggregate_depth_event_at_ms,
                input.snapshot_depth_coverage,
            );
        }
        drop(wall_stage);
        let wall_output_stage = DiagnosticStage::start("wall.diagnostic_output", None);
        wall_work.complete(
            ComputeOutput::new("wall_depth_analysis.v1")
                .with_quality("thread_cpu_us", wall_cpu.elapsed_us())
                .with_quality(
                    "phases",
                    serde_json::json!(
                        self.state
                            .wall_v2
                            .as_ref()
                            .map(|engine| engine.last_compute_timings())
                    ),
                )
                .with_quality("bid_levels", input.bids.len())
                .with_quality("ask_levels", input.asks.len())
                .with_quality(
                    "decoded_receipt_to_compute_start_ms",
                    now_ms.saturating_sub(received_ms),
                ),
        );
        drop(wall_output_stage);
        let fresh = now_ms >= received_ms
            && now_ms.saturating_sub(received_ms)
                <= self
                    .policy
                    .wall_v2
                    .as_ref()
                    .map_or(1_000, |policy| policy.source_freshness_ms);
        let snapshot_ms = Utc::now().timestamp_millis();
        let (bid_coverage_bps, ask_coverage_bps) = self
            .state
            .wall_v2
            .as_ref()
            .map_or((0.0, 0.0), |engine| engine.trustworthy_coverage_bps());
        let context_stage = DiagnosticStage::start("depth.context_enqueue", None);
        generation.admit(|| {
            if let Some(recorder) = self.wall_recorder.as_ref() {
                if let Err(error) = recorder.try_record_depth(DepthContextRowV1 {
                    schema_version: "depth_context.v1".into(),
                    observation_id: input.metadata.observation_id.clone(),
                    symbol: input.metadata.symbol.clone(),
                    exchange_event_time_ms: input
                        .metadata
                        .exchange_event_time_ms
                        .unwrap_or_default(),
                    transaction_time_ms: input.metadata.transaction_time_ms,
                    local_received_at_ms: received_ms,
                    first_update_id: input.metadata.first_update_id,
                    final_update_id: input.metadata.final_update_id,
                    previous_final_update_id: input.metadata.previous_final_update_id,
                    best_bid: bid.price,
                    best_ask: ask.price,
                    mid_price: mid,
                    spread_bps: 10_000.0 * (ask.price - bid.price) / mid,
                    bid_coverage_bps,
                    ask_coverage_bps,
                    sequence_continuous: true,
                    config_hash: self.config_hash.clone(),
                }) {
                    tracing::warn!("Wall context persistence failed: {error:#}");
                }
            }
        });
        drop(context_stage);
        let snapshot_stage = DiagnosticStage::start("depth.snapshot", None);
        let mut next = compute_wall_v2_snapshot(
            &self.observers,
            &self.state,
            &symbol,
            &self.run_id,
            &self.config_hash,
            snapshot_ms,
            None,
        );
        // Bind the producer's as-of ingestion receipt to this ordered worker's
        // actually applied trade, never to an independently polled v1 snapshot.
        next.trade_input = input.trade_transport.clone().map(|transport| {
            trading_core::liquidity_wall_v2::WallTradeInputV1 {
                schema_version: "wall_trade_input.v1".into(),
                applied_trade_id: self
                    .state
                    .trade_buffer
                    .last()
                    .and_then(|t| t.aggregate_trade_id),
                transport,
            }
        });
        drop(snapshot_stage);
        let publication_stage = DiagnosticStage::start("depth.publication_enqueue", None);
        let derivation = self
            .state
            .wall_v2
            .as_ref()
            .and_then(|engine| engine.topology_derivation_context());
        self.publisher.enqueue(next, derivation, generation);
        drop(publication_stage);
        let output_stage = DiagnosticStage::start("depth.diagnostic_output", None);
        operation.complete(
            ComputeOutput::new("depth_analysis.v1")
                .with_quality("thread_cpu_us", analysis_cpu.elapsed_us())
                .with_quality("receipt_interval_complete", input.receipt_interval_complete)
                .with_quality("trade_frontier_ms", input.consumed_trade_through_ms)
                .with_quality("received_time_ms", received_ms)
                .with_quality("final_update_id", input.metadata.final_update_id),
        );
        drop(output_stage);
        if !fresh || !input.trade_stream_healthy {
            self.invalidate_and_reject_delta(
                &input,
                generation,
                if fresh {
                    "TRADE_STREAM_UNAVAILABLE"
                } else {
                    "DEPTH_ANALYSIS_STALE"
                },
            );
        } else {
            if !input.receipt_interval_complete {
                self.invalidate_behavior(exchange_interval_end_ms, "RECEIPT_INTERVAL_INCOMPLETE");
            }
            self.enqueue_delta(input, generation);
        }
        self.tick(generation);
    }
    #[cfg(test)]
    pub fn finish(self) {
        // Legacy unit fixtures deliberately retain recorder clones; production
        // uses finish_checked and sends its result to LiquidityRuntime.
        let _ = self.finish_checked();
    }

    pub fn finish_checked(mut self) -> anyhow::Result<()> {
        let started = std::time::Instant::now();
        let mut clean =
            shutdown_stage("delta_compute", || self.delta_compute.close_and_join()).is_ok();
        clean &= shutdown_stage("delta_commit", || {
            if let Some(generation) = self.delta.last_generation.clone() {
                self.commit_ready_delta_results(&generation);
            }
            Ok(())
        })
        .is_ok();
        clean &= shutdown_stage("wall_publication", || self.publisher.shutdown()).is_ok();
        clean &= shutdown_stage("depth_recorder", || self.depth_recorder.shutdown()).is_ok();
        if let Some(recorder) = self.wall_recorder {
            match Arc::try_unwrap(recorder) {
                Ok(recorder) => {
                    match shutdown_stage("wall_checkpoint", || recorder.shutdown_checkpoint()) {
                        Ok(stats) => {
                            clean &= stats.last_error.is_none();
                            tracing::info!(
                                module = "liquidity-shutdown", event_code = "wall.checkpoint.saved",
                                topology_rows = stats.topology_rows_checkpointed,
                                lifecycle_rows = stats.lifecycle_rows_checkpointed,
                                last_write_error = ?stats.last_error,
                                "Durable staging retained; archive publication deferred to startup recovery"
                            );
                        }
                        Err(_) => clean = false,
                    }
                }
                Err(_) => {
                    clean = false;
                    tracing::error!("Wall recorder still shared after publication drain");
                }
            }
        }
        tracing::info!(
            module = "liquidity-shutdown",
            event_code = "shutdown.analysis.completed",
            elapsed_ms = started.elapsed().as_secs_f64() * 1000.0,
            clean,
            "Ordered analysis shutdown finished"
        );
        anyhow::ensure!(
            clean,
            "liquidity analysis checkpoint failed; inspect shutdown stage trace"
        );
        Ok(())
    }
}

fn shutdown_stage<T>(stage: &str, action: impl FnOnce() -> anyhow::Result<T>) -> anyhow::Result<T> {
    let started = std::time::Instant::now();
    tracing::info!(
        module = "liquidity-shutdown",
        event_code = "shutdown.stage.started",
        stage,
        "Shutdown stage started"
    );
    let result = action();
    let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
    match &result {
        Ok(_) => tracing::info!(
            module = "liquidity-shutdown",
            event_code = "shutdown.stage.completed",
            stage,
            elapsed_ms,
            "Shutdown stage completed"
        ),
        Err(error) => {
            tracing::error!(module = "liquidity-shutdown", event_code = "shutdown.stage.failed", stage, elapsed_ms, error = %format!("{error:#}"), "Shutdown stage failed; inspect retained staging")
        }
    }
    result
}
