//! Delayed attribution uses exchange time and a contiguous, consumed live tape.
//! A quiet socket or an empty receive queue is not evidence of completeness.
use super::*;
use crate::{
    liquidity_delta_compute_pool::SubmitError,
    liquidity_depth_delta::build_depth_delta_tape_rows_exchange_time_slice,
};
use std::collections::VecDeque;
use trading_core::liquidity_microstructure::{
    DepthBehaviorAvailabilityV1, DepthBehaviorPublicationV1, DepthBehaviorSnapshotV1,
};
use trading_infra::observability::compute::{
    ComputeIntervalMeasurement, ComputeIntervalTimer, DiagnosticStage,
};

pub(crate) struct DeltaComputeRequest {
    pub input: DepthAnalysisInput,
    pub trades: Vec<AggTradeSample>,
}

pub(crate) struct DeltaComputeOutput {
    pub input: DepthAnalysisInput,
    pub rows: Vec<trading_core::liquidity_microstructure::DepthDeltaTapeRow>,
}

pub(crate) fn start_delta_compute_pool(
    notify: impl Fn() + Send + Sync + 'static,
) -> std::io::Result<DeltaComputePool> {
    DeltaComputePool::start(
        "liquidity-delta-compute",
        2,
        64,
        |request: DeltaComputeRequest| {
            let input = request.input;
            let rows = build_depth_delta_tape_rows_exchange_time_slice(
                input.metadata.received_time_ms,
                &input.metadata,
                &input.old_bids,
                &input.old_asks,
                &input.bids,
                &input.asks,
                &request.trades,
                input.execution_since_ms.expect("covered start"),
                input
                    .metadata
                    .transaction_time_ms
                    .or(input.metadata.exchange_event_time_ms)
                    .expect("covered end"),
            );
            Ok(DeltaComputeOutput { input, rows })
        },
        notify,
    )
}

#[derive(Default)]
pub(crate) struct TradeCoverage {
    live: VecDeque<(u64, i64, i64)>,
    floor: Option<i64>,
    through: Option<i64>,
    connection: Option<i64>,
}
impl TradeCoverage {
    pub fn observe(&mut self, sample: &AggTradeSample) -> bool {
        let Some(id) = sample.aggregate_trade_id else {
            self.floor = None;
            self.through = None;
            self.live.clear();
            return true;
        };
        let t = sample.ts.timestamp_millis();
        let gap = self
            .live
            .back()
            .is_some_and(|&(last, time, _)| last.checked_add(1) != Some(id) || t < time);
        if gap {
            self.live.clear();
            self.floor = None;
            self.through = None;
        }
        self.floor.get_or_insert(t);
        self.through = Some(t);
        self.live
            .push_back((id, t, sample.local_received_at.timestamp_millis()));
        while self.live.len() > 20_000 {
            let (_, old, _) = self.live.pop_front().expect("nonempty");
            self.evict_through(old);
        }
        gap
    }
    pub fn evict_through(&mut self, t: i64) {
        if let Some(floor) = self.floor.as_mut() {
            *floor = (*floor).max(t.saturating_add(1));
        }
    }
    pub fn through_ms(&self) -> Option<i64> {
        self.through
    }
    fn covers(&self, start: i64, end: i64) -> bool {
        // Strictly beyond end excludes a partially consumed millisecond bucket.
        start < end
            && self.floor.is_some_and(|floor| floor <= start)
            && self.through.is_some_and(|through| through > end)
    }
    fn connection(&mut self, connection: Option<i64>) -> bool {
        if self.connection == connection {
            return false;
        }
        self.connection = connection;
        if let Some(at) = connection {
            self.live.retain(|&(_, _, received)| received >= at);
            self.floor = self.live.front().map(|&(_, time, _)| time);
            self.through = self.live.back().map(|&(_, time, _)| time);
        } else {
            self.live.clear();
            self.floor = None;
            self.through = None;
        }
        true
    }
}

#[derive(Default)]
pub(crate) struct DeltaAttributionState {
    pub coverage: TradeCoverage,
    pending: VecDeque<(DepthAnalysisInput, Generation)>,
    valid_from_ms: Option<i64>,
    invalid_through_ms: Option<i64>,
    behavior_invalidated: bool,
    health: trading_core::liquidity_microstructure::DepthBehaviorHealthV1,
    pub last_generation: Option<Generation>,
}

impl DeltaAttributionState {
    fn mark_primary_gap(&mut self, at: i64) {
        self.invalid_through_ms = Some(self.invalid_through_ms.unwrap_or(i64::MIN).max(at));
    }

    fn interval_crosses_gap(&self, exchange_start_ms: Option<i64>) -> bool {
        exchange_start_ms
            .zip(self.invalid_through_ms)
            .is_some_and(|(start, boundary)| start < boundary)
    }

    fn record_invalidation(&mut self, reason: &str, at: i64) {
        self.mark_primary_gap(at);
        self.health.status = DepthBehaviorAvailabilityV1::Degraded;
        self.health.ready = false;
        self.health.last_rejection_reason = Some(reason.to_string());
        self.health.invalid_through_ms = self.invalid_through_ms;
        self.health.last_rejected_at_ms = Some(at);
    }

    fn record_rejection(&mut self, reason: &str, at: i64, primary_gap: bool) {
        if primary_gap {
            self.mark_primary_gap(at);
        }
        self.health.status = DepthBehaviorAvailabilityV1::Degraded;
        self.health.ready = false;
        self.health.rejected_intervals = self.health.rejected_intervals.saturating_add(1);
        self.health.consecutive_rejections = self.health.consecutive_rejections.saturating_add(1);
        self.health.last_rejection_reason = Some(reason.to_string());
        self.health.invalid_through_ms = self.invalid_through_ms;
        self.health.last_rejected_at_ms = Some(at);
    }

    fn record_accepted(&mut self, at: i64, snapshot_ready: bool) {
        self.health.status = if snapshot_ready {
            DepthBehaviorAvailabilityV1::Healthy
        } else {
            DepthBehaviorAvailabilityV1::WarmingUp
        };
        self.health.ready = snapshot_ready;
        self.health.accepted_intervals = self.health.accepted_intervals.saturating_add(1);
        self.health.consecutive_rejections = 0;
        self.health.invalid_through_ms = self.invalid_through_ms;
        self.health.last_accepted_at_ms = Some(at);
    }
}

impl DepthAnalysisState {
    fn behavior_publication(&mut self) -> DepthBehaviorPublicationV1 {
        self.delta.health.pending_intervals = self
            .delta
            .pending
            .len()
            .saturating_add(self.delta_compute.in_flight());
        self.state.depth_behavior_health = self.delta.health.clone();
        DepthBehaviorPublicationV1 {
            snapshot: self.state.latest_depth_behavior.clone(),
            health: self.state.depth_behavior_health.clone(),
        }
    }

    fn publish_behavior(&mut self, generation: &Generation) {
        let publication = self.behavior_publication();
        generation.admit(|| {
            self.behavior_tx.send_replace(publication);
        });
    }

    pub(super) fn invalidate_behavior(&mut self, at: i64, reason: &str) {
        self.state.latest_depth_behavior = None;
        self.state.depth_behavior_windows =
            trading_core::liquidity_microstructure::DepthBehaviorWindowAccumulator::new(
                self.policy.state.depth_behavior_window_secs.clone(),
            );
        self.delta.valid_from_ms = None;
        self.delta.record_invalidation(reason, at);
        // Pending earlier intervals cannot rebuild windows before this gap.
        self.delta.pending.clear();
        self.delta.behavior_invalidated = true;
    }
    pub(super) fn update_trade_connection(&mut self, connection: Option<i64>, at: i64) {
        if self.delta.coverage.connection(connection) {
            self.invalidate_behavior(at, "AGG_TRADE_CONNECTION_CHANGED");
            self.delta.pending.clear();
            if let Some(engine) = self.state.wall_v2.as_mut() {
                engine.reset_after_reconnect(at);
                for sample in self.state.trade_buffer.iter().filter(|sample| {
                    connection
                        .is_some_and(|epoch| sample.local_received_at.timestamp_millis() >= epoch)
                }) {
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
        }
    }
    pub(super) fn reject_delta(
        &mut self,
        input: &DepthAnalysisInput,
        generation: &Generation,
        reason: &str,
    ) {
        self.observers
            .depth_delta()
            .begin(
                ComputeOperation::new("liquidity.depth_delta")
                    .with_symbol(&self.policy.driver.futures_pair)
                    .with_event_id(&input.metadata.observation_id),
            )
            .reject(
                reason,
                "no cancellation or behavior inferred without consumed trade coverage",
            );
        let exchange_interval_end_ms = input
            .metadata
            .transaction_time_ms
            .or(input.metadata.exchange_event_time_ms)
            .unwrap_or_else(|| input.since.timestamp_millis());
        self.delta
            .record_rejection(reason, exchange_interval_end_ms, false);
        self.publish_behavior(generation);
    }

    pub(super) fn invalidate_and_reject_delta(
        &mut self,
        input: &DepthAnalysisInput,
        generation: &Generation,
        reason: &str,
    ) {
        let exchange_interval_end_ms = input
            .metadata
            .transaction_time_ms
            .or(input.metadata.exchange_event_time_ms)
            .unwrap_or_else(|| input.since.timestamp_millis());
        self.invalidate_behavior(exchange_interval_end_ms, reason);
        self.delta
            .record_rejection(reason, exchange_interval_end_ms, false);
        self.observers
            .depth_delta()
            .begin(
                ComputeOperation::new("liquidity.depth_delta")
                    .with_symbol(&self.policy.driver.futures_pair)
                    .with_event_id(&input.metadata.observation_id),
            )
            .reject(
                reason,
                "no cancellation or behavior inferred without consumed trade coverage",
            );
        self.publish_behavior(generation);
    }
    pub(super) fn enqueue_delta(&mut self, input: DepthAnalysisInput, generation: &Generation) {
        if self.delta.interval_crosses_gap(input.execution_since_ms) {
            self.reject_delta(&input, generation, "BEHAVIOR_INTERVAL_CROSSES_GAP");
            return;
        }
        if self.delta.pending.len() >= 64 {
            if let Some((old, epoch)) = self.delta.pending.pop_front() {
                self.invalidate_and_reject_delta(&old, &epoch, "TRADE_ATTRIBUTION_QUEUE_FULL");
            }
        }
        self.delta.pending.push_back((input, generation.clone()));
    }
    pub fn tick(&mut self, generation: &Generation) {
        let _tick = DiagnosticStage::start("delta.tick", None);
        self.delta.last_generation = Some(generation.clone());
        self.commit_ready_delta_results(generation);
        if self.delta.behavior_invalidated {
            self.publish_behavior(generation);
            self.delta.behavior_invalidated = false;
        }
        while let Some((input, _)) = self.delta.pending.front() {
            let end = input
                .metadata
                .transaction_time_ms
                .or(input.metadata.exchange_event_time_ms);
            let covered = input
                .execution_since_ms
                .zip(end)
                .is_some_and(|(start, end)| self.delta.coverage.covers(start, end));
            let missing_start = input.execution_since_ms.is_none() || end.is_none();
            let lost_history = input
                .execution_since_ms
                .zip(self.delta.coverage.floor)
                .is_some_and(|(start, floor)| floor > start);
            let expired = Utc::now()
                .timestamp_millis()
                .saturating_sub(input.metadata.received_time_ms)
                > 2_000;
            if !covered && !missing_start && !lost_history && !expired {
                break;
            }
            let (input, epoch) = self.delta.pending.pop_front().expect("front exists");
            if !covered {
                self.invalidate_and_reject_delta(
                    &input,
                    &epoch,
                    if missing_start {
                        "DEPTH_INTERVAL_START_UNKNOWN"
                    } else if lost_history {
                        "TRADE_HISTORY_INCOMPLETE"
                    } else {
                        "TRADE_FRONTIER_TIMEOUT"
                    },
                );
                continue;
            }
            let start_ms = input.execution_since_ms.expect("covered start");
            let end_ms = input
                .metadata
                .transaction_time_ms
                .or(input.metadata.exchange_event_time_ms)
                .expect("covered end");
            let trades = self
                .state
                .trade_buffer
                .iter()
                .rev()
                .skip_while(|trade| trade.ts.timestamp_millis() > end_ms)
                .take_while(|trade| trade.ts.timestamp_millis() > start_ms)
                .cloned()
                .collect::<Vec<_>>();
            let event_id = input.metadata.observation_id.clone();
            match self.delta_compute.try_submit(
                epoch.epoch(),
                event_id.clone(),
                DeltaComputeRequest { input, trades },
            ) {
                Ok(sequence) => tracing::debug!(
                    event_code = "delta.compute.submitted",
                    sequence,
                    generation = epoch.epoch(),
                    event_id,
                    in_flight = self.delta_compute.in_flight(),
                    "depth delta row construction submitted"
                ),
                Err(SubmitError::Saturated { input }) => {
                    self.delta.pending.push_front((input.input, epoch));
                    break;
                }
                Err(SubmitError::Closed { input }) => {
                    self.invalidate_and_reject_delta(
                        &input.input,
                        &epoch,
                        "DELTA_COMPUTE_POOL_CLOSED",
                    );
                    break;
                }
            }
        }
    }

    pub(super) fn commit_ready_delta_results(&mut self, generation: &Generation) {
        let batch = self.delta_compute.drain_ready(generation.epoch());
        if !batch.stale.is_empty() {
            tracing::debug!(
                event_code = "delta.compute.stale",
                stale = batch.stale.len(),
                generation = generation.epoch(),
                "discarded obsolete depth delta computations"
            );
        }
        for completion in batch.stale {
            let total_age_us = completion.total_age_us();
            if let Ok(output) = completion.output {
                self.observers
                    .depth_delta()
                    .begin(
                        ComputeOperation::new("liquidity.depth_delta")
                            .with_symbol(&self.policy.driver.futures_pair)
                            .with_event_id(&output.input.metadata.observation_id),
                    )
                    .reject_measured(
                        "ANALYSIS_GENERATION_OBSOLETE",
                        "computed facts did not enter persistence or publication",
                        ComputeOutput::new("depth.v3").with_quality(
                            "phases",
                            serde_json::json!({
                                "row_build": {
                                    "wall_us": completion.wall_us,
                                    "thread_cpu_us": completion.thread_cpu_us,
                                },
                                "recorder_enqueue": serde_json::Value::Null,
                                "behavior_publish": serde_json::Value::Null,
                            }),
                        ),
                        ComputeIntervalMeasurement {
                            wall_us: total_age_us,
                            thread_cpu_us: completion.thread_cpu_us,
                        },
                    );
            }
        }
        for completion in batch.committed {
            let sequence = completion.sequence;
            let completion_generation = completion.generation;
            let event_id = completion.event_id.clone();
            let queue_wait_us = completion.queue_wait_us;
            let wall_us = completion.wall_us;
            let thread_cpu_us = completion.thread_cpu_us;
            let total_age_us = completion.total_age_us();
            let reorder_wait_us = completion.reorder_wait_us();
            match completion.output {
                Ok(output)
                    if self
                        .delta
                        .interval_crosses_gap(output.input.execution_since_ms) =>
                {
                    let rejected_at_ms = output
                        .input
                        .metadata
                        .transaction_time_ms
                        .or(output.input.metadata.exchange_event_time_ms)
                        .unwrap_or(output.input.metadata.received_time_ms);
                    self.observers
                        .depth_delta()
                        .begin(
                            ComputeOperation::new("liquidity.depth_delta")
                                .with_symbol(&self.policy.driver.futures_pair)
                                .with_event_id(&output.input.metadata.observation_id),
                        )
                        .reject_measured(
                            "BEHAVIOR_INTERVAL_CROSSES_GAP",
                            "completed attribution predates a newer rejected interval",
                            ComputeOutput::new("depth.v3").with_quality(
                                "phases",
                                serde_json::json!({
                                    "row_build": {
                                        "wall_us": wall_us,
                                        "thread_cpu_us": thread_cpu_us,
                                    },
                                    "recorder_enqueue": serde_json::Value::Null,
                                    "behavior_publish": serde_json::Value::Null,
                                }),
                            ),
                            ComputeIntervalMeasurement {
                                wall_us: total_age_us,
                                thread_cpu_us,
                            },
                        );
                    self.delta.record_rejection(
                        "BEHAVIOR_INTERVAL_CROSSES_GAP",
                        rejected_at_ms,
                        false,
                    );
                    self.publish_behavior(generation);
                }
                Ok(output) => self.complete_delta(
                    output,
                    generation,
                    sequence,
                    completion_generation,
                    event_id,
                    queue_wait_us,
                    wall_us,
                    thread_cpu_us,
                    total_age_us,
                    reorder_wait_us,
                ),
                Err(error) => {
                    generation.invalidate();
                    tracing::error!(
                        event_code = "delta.compute.failed",
                        sequence,
                        event_id,
                        error,
                        "depth delta compute worker failed"
                    );
                }
            }
        }
    }

    fn complete_delta(
        &mut self,
        output: DeltaComputeOutput,
        generation: &Generation,
        sequence: u64,
        completion_generation: u64,
        event_id: String,
        queue_wait_us: u64,
        compute_wall_us: u64,
        compute_cpu_us: Option<u64>,
        total_age_us: u64,
        reorder_wait_us: u64,
    ) {
        let DeltaComputeOutput { input, rows } = output;
        let _delta = DiagnosticStage::start(
            "delta.attribution_task",
            Some(&input.metadata.observation_id),
        );
        let operation = self.observers.depth_delta().begin(
            ComputeOperation::new("liquidity.depth_delta")
                .with_symbol(&self.policy.driver.futures_pair)
                .with_event_id(&input.metadata.observation_id),
        );
        let operation_stage = DiagnosticStage::start("delta.operation", None);
        let total_timer = ComputeIntervalTimer::start();
        let row_build = ComputeIntervalMeasurement {
            wall_us: compute_wall_us,
            thread_cpu_us: compute_cpu_us,
        };
        tracing::debug!(
            event_code = "delta.compute.completed",
            sequence,
            generation = completion_generation,
            event_id,
            queue_wait_us,
            compute_wall_us,
            compute_cpu_us,
            total_age_us,
            reorder_wait_us,
            "depth delta row construction completed"
        );
        let behavior_timer = ComputeIntervalTimer::start();
        let behavior_stage = DiagnosticStage::start("delta.behavior_windows", None);
        let count = rows.len();
        let valid_from = *self
            .delta
            .valid_from_ms
            .get_or_insert(input.since.timestamp_millis());
        let behavior_rows = self
            .state
            .depth_behavior_windows
            .observe(input.metadata.received_time_ms, &rows)
            .into_iter()
            .filter(|row| row.window_start_ms >= valid_from)
            .collect::<Vec<_>>();
        if let Some(latest) = behavior_rows.iter().max_by_key(|row| {
            (
                row.window_start_ms
                    .saturating_add((row.window_secs as i64).saturating_mul(1000)),
                u64::MAX - row.window_secs,
            )
        }) {
            self.state.latest_depth_behavior = Some(DepthBehaviorSnapshotV1::from_window(latest));
        }
        let behavior = self.state.latest_depth_behavior.clone();
        let accepted_at = input
            .metadata
            .transaction_time_ms
            .or(input.metadata.exchange_event_time_ms)
            .unwrap_or(input.metadata.received_time_ms);
        self.delta.record_accepted(accepted_at, behavior.is_some());
        self.state.depth_behavior_health = self.delta.health.clone();
        let publication = DepthBehaviorPublicationV1 {
            snapshot: behavior.clone(),
            health: self.state.depth_behavior_health.clone(),
        };
        let behavior_windows = behavior_timer.finish();
        drop(behavior_stage);
        let (mut recorder_enqueue, mut behavior_publish) = (None, None);
        let mut recorder_accepted = None;
        let accepted = generation.admit(|| {
            if !rows.is_empty() || !behavior_rows.is_empty() {
                let recorder_timer = ComputeIntervalTimer::start();
                let _enqueue = DiagnosticStage::start("delta.recorder_enqueue", None);
                recorder_accepted = Some(self.depth_recorder.try_record(rows, behavior_rows));
                recorder_enqueue = Some(recorder_timer.finish());
            }
            let publish_timer = ComputeIntervalTimer::start();
            let _publish = DiagnosticStage::start("delta.behavior_publish", None);
            self.behavior_tx.send_replace(publication);
            behavior_publish = Some(publish_timer.finish());
        });
        let commit = total_timer.finish();
        let total = ComputeIntervalMeasurement {
            wall_us: total_age_us.saturating_add(commit.wall_us),
            thread_cpu_us: compute_cpu_us
                .zip(commit.thread_cpu_us)
                .map(|(compute, commit)| compute.saturating_add(commit)),
        };
        let output_stage = DiagnosticStage::start("delta.diagnostic_output", None);
        let output = ComputeOutput::new("depth.v3")
            .with_quality("changed_rows", count)
            .with_quality(
                "consumed_exchange_trade_frontier_ms",
                self.delta.coverage.through_ms(),
            )
            .with_quality("recorder_accepted", recorder_accepted)
            .with_quality(
                "phases",
                serde_json::json!({
                    "row_build": row_build, "commit": commit, "behavior_windows": behavior_windows,
                    "recorder_enqueue": recorder_enqueue, "behavior_publish": behavior_publish,
                }),
            );
        drop(output_stage);
        drop(operation_stage);
        if accepted {
            operation.complete_measured(output, total);
            let paths = vec![
                self.policy.depth_delta_tape_path.clone(),
                self.policy.depth_behavior_windows_path.clone(),
            ];
            for path in &paths {
                let _maintenance = DiagnosticStage::start("delta.maintenance_enqueue", None);
                self.maintenance.enqueue(
                    path.clone(),
                    self.policy.storage_retention,
                    "logs".into(),
                    self.policy.research_budget_bytes.saturating_mul(3) / 4,
                    paths.clone(),
                    self.policy.slo_artifacts_dir.clone(),
                );
            }
        } else {
            operation.reject_measured(
                "ANALYSIS_GENERATION_OBSOLETE",
                "computed facts did not enter persistence or publication",
                output,
                total,
            );
        }
    }
}

#[cfg(test)]
mod gap_boundary_tests {
    use super::DeltaAttributionState;
    use trading_core::liquidity_microstructure::DepthBehaviorAvailabilityV1;

    #[test]
    fn overlapping_interval_does_not_advance_primary_gap_boundary() {
        let mut state = DeltaAttributionState::default();
        state.mark_primary_gap(200);

        assert!(state.interval_crosses_gap(Some(150)));
        assert_eq!(state.invalid_through_ms, Some(200));
        assert!(!state.interval_crosses_gap(Some(200)));
        assert_eq!(state.invalid_through_ms, Some(200));
    }

    #[test]
    fn gap_comparison_requires_exchange_interval_start() {
        let mut state = DeltaAttributionState::default();
        state.mark_primary_gap(200);

        assert!(state.interval_crosses_gap(Some(199)));
        assert!(!state.interval_crosses_gap(Some(250)));
        assert!(!state.interval_crosses_gap(None));
    }

    #[test]
    fn behavior_health_degrades_on_rejection_and_recovers_after_ready_snapshot() {
        let mut state = DeltaAttributionState::default();
        assert_eq!(state.health.status, DepthBehaviorAvailabilityV1::WarmingUp);

        state.record_rejection("TRADE_FRONTIER_TIMEOUT", 200, true);
        assert_eq!(state.health.status, DepthBehaviorAvailabilityV1::Degraded);
        assert!(!state.health.ready);
        assert_eq!(state.health.rejected_intervals, 1);
        assert_eq!(state.health.consecutive_rejections, 1);
        assert_eq!(
            state.health.last_rejection_reason.as_deref(),
            Some("TRADE_FRONTIER_TIMEOUT")
        );
        assert_eq!(state.health.invalid_through_ms, Some(200));

        state.record_accepted(250, false);
        assert_eq!(state.health.status, DepthBehaviorAvailabilityV1::WarmingUp);
        assert!(!state.health.ready);
        assert_eq!(state.health.accepted_intervals, 1);
        assert_eq!(state.health.consecutive_rejections, 0);

        state.record_accepted(300, true);
        assert_eq!(state.health.status, DepthBehaviorAvailabilityV1::Healthy);
        assert!(state.health.ready);
        assert_eq!(state.health.accepted_intervals, 2);
    }
}
