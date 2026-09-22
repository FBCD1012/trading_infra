//! Delayed attribution uses exchange time and a contiguous, consumed live tape.
//! A quiet socket or an empty receive queue is not evidence of completeness.
use super::*;
use crate::liquidity_depth_delta::build_depth_delta_tape_rows_exchange_time;
use std::collections::VecDeque;
use trading_infra::observability::compute::{ComputeIntervalTimer, DiagnosticStage};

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
}

impl DepthAnalysisState {
    pub(super) fn invalidate_behavior(&mut self, at: i64) {
        self.state.latest_depth_behavior = None;
        self.state.depth_behavior_windows =
            trading_core::liquidity_microstructure::DepthBehaviorWindowAccumulator::new(
                self.policy.state.depth_behavior_window_secs.clone(),
            );
        self.delta.valid_from_ms = None;
        self.delta.invalid_through_ms =
            Some(self.delta.invalid_through_ms.unwrap_or(i64::MIN).max(at));
        // Pending earlier intervals cannot rebuild windows before this gap.
        self.delta.pending.clear();
        self.delta.behavior_invalidated = true;
    }
    pub(super) fn update_trade_connection(&mut self, connection: Option<i64>, at: i64) {
        if self.delta.coverage.connection(connection) {
            self.invalidate_behavior(at);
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
        self.invalidate_behavior(input.metadata.received_time_ms);
        generation.admit(|| {
            self.behavior_tx.send_replace(None);
        });
    }
    pub(super) fn enqueue_delta(&mut self, input: DepthAnalysisInput, generation: &Generation) {
        if self
            .delta
            .invalid_through_ms
            .is_some_and(|boundary| input.since.timestamp_millis() < boundary)
        {
            self.reject_delta(&input, generation, "BEHAVIOR_INTERVAL_CROSSES_GAP");
            return;
        }
        if self.delta.pending.len() >= 64 {
            if let Some((old, epoch)) = self.delta.pending.pop_front() {
                self.reject_delta(&old, &epoch, "TRADE_ATTRIBUTION_QUEUE_FULL");
            }
        }
        self.delta.pending.push_back((input, generation.clone()));
    }
    pub fn tick(&mut self, generation: &Generation) {
        let _tick = DiagnosticStage::start("delta.tick", None);
        if self.delta.behavior_invalidated {
            generation.admit(|| {
                self.behavior_tx.send_replace(None);
            });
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
                self.reject_delta(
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
            self.complete_delta(input, &epoch);
        }
    }
    fn complete_delta(&mut self, input: DepthAnalysisInput, generation: &Generation) {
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
        let row_timer = ComputeIntervalTimer::start();
        let row_stage = DiagnosticStage::start("delta.row_build", None);
        let rows = build_depth_delta_tape_rows_exchange_time(
            input.metadata.received_time_ms,
            &input.metadata,
            &input.old_bids,
            &input.old_asks,
            &input.bids,
            &input.asks,
            &self.state.trade_buffer,
            input.execution_since_ms.expect("covered start"),
            input
                .metadata
                .transaction_time_ms
                .or(input.metadata.exchange_event_time_ms)
                .expect("covered end"),
        );
        let row_build = row_timer.finish();
        drop(row_stage);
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
            self.behavior_tx.send_replace(behavior);
            behavior_publish = Some(publish_timer.finish());
        });
        let total = total_timer.finish();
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
                    "row_build": row_build, "behavior_windows": behavior_windows,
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
