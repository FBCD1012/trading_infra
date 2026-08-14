use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
};

use chrono::{TimeZone, Timelike, Utc};
use serde::{Deserialize, Serialize};
use tracing::warn;

use super::{
    csv_writer::{CsvHeaderPolicy, append_csv_row},
    logging::env_flag_enabled,
    polymarket_context::ResearchSampleRef,
};
use crate::{
    config::{Config, SettlementLane, SettlementLaneMode},
    event_contract::SETTLEMENT_HORIZON_SECS,
    liquidity::{
        domain::types::{CvdTrend, DepthPressure, MultiWindowFlowState, VolumeProfilePosition},
        service::contracts::LiquidityApiSnapshotV1,
    },
    research::three_state::{ThreeStateInput, classify_three_state},
};

#[path = "microstructure_samples/csv.rs"]
mod csv;
#[path = "microstructure_samples/pending.rs"]
mod pending;
#[path = "microstructure_samples/rows.rs"]
mod rows;

pub(super) use csv::{MICROSTRUCTURE_MARKOUT_HEADER, microstructure_markout_fields};
use csv::{append_microstructure_markout_csv, append_microstructure_sample_csv};
use pending::*;
use rows::*;

const MICROSTRUCTURE_SCHEMA_VERSION: &str = "microstructure.v3";
const MICROSTRUCTURE_FEATURE_VERSION: &str = "flow6w-depth-behavior-v2";
const EVENT_CLUSTER_GAP_MS: i64 = 15_000;
const TEN_MINUTE_WINDOW_MS: i64 = 600_000;
const MODEL_BOUNDARY_LEAD_MS: i64 = 2_000;
const MODEL_BOUNDARY_CAPTURE_INTERVAL_MS: i64 = 500;
const MODEL_BOUNDARY_OFFSETS_MS: [i64; 2] = [120_000, 180_000];

#[derive(Debug)]
pub(super) struct MicrostructureSampleCollector {
    enabled: bool,
    mode: SettlementLaneMode,
    run_id: String,
    path: PathBuf,
    markout_path: PathBuf,
    interval_ms: i64,
    cycle_ms: i64,
    markout_horizons_secs: Vec<u64>,
    max_markout_lag_ms: i64,
    pending_markouts: VecDeque<PendingMicrostructureMarkout>,
    pending_path: PathBuf,
    pending_checkpoint_interval_ms: i64,
    pending_checkpoint_max_mutations: usize,
    pending_dirty: bool,
    pending_mutations_since_checkpoint: usize,
    last_pending_checkpoint_ts: Option<i64>,
    slo_dir: PathBuf,
    retention: crate::storage::StorageRetention,
    log_budget_bytes: u64,
    storage_maintenance: Option<crate::storage::StorageMaintenance>,
    shadow_settlements: Vec<crate::settlement::SettlementCompatibilityContract>,
    last_periodic_ts: Option<i64>,
    last_model_boundary_capture_ts: Option<i64>,
    last_flow_state: Option<String>,
    last_depth_pressure: Option<String>,
    last_cluster_key: Option<String>,
    last_cluster_start_ts: Option<i64>,
}

#[derive(Debug, Clone)]
struct MicrostructureSamplePoint {
    schema_version: String,
    feature_version: String,
    ts_ms: i64,
    sample_time: String,
    price: f64,
    price_source: String,
    data_confidence: String,
    execution_grade: bool,
    cvd_trend: String,
    cvd_delta_10s: Option<f64>,
    cvd_delta_60s: Option<f64>,
    flow_state: String,
    flow_decay_score: Option<f64>,
    price_change_10s_bps: Option<f64>,
    price_change_30s_bps: Option<f64>,
    price_change_60s_bps: Option<f64>,
    price_change_180s_bps: Option<f64>,
    price_change_300s_bps: Option<f64>,
    price_change_600s_bps: Option<f64>,
    depth_pressure: String,
    exchange_event_time_ms: Option<i64>,
    transaction_time_ms: Option<i64>,
    received_time_ms: Option<i64>,
    engine_processed_time_ms: i64,
    emitted_time_ms: i64,
    depth_update_id: Option<u64>,
    depth_age_ms: Option<i64>,
    agg_trade_age_ms: Option<i64>,
    book_ticker_age_ms: Option<i64>,
    missing_feeds: String,
    missing_reason: String,
    max_latency_ms: Option<i64>,
    orderbook_age_ms: Option<i64>,
    vp_10m_poc: Option<f64>,
    vp_10m_position: String,
    vp_10m_delta: Option<f64>,
    research_action: String,
    research_direction: String,
    research_reason: String,
    depth_behavior: Option<crate::liquidity::microstructure::DepthBehaviorSnapshotV1>,
}

#[derive(Debug, Clone)]
struct MicrostructureSampleRow {
    schema_version: String,
    feature_version: String,
    run_id: String,
    observation_id: String,
    event_cluster_id: String,
    sample_id: String,
    cycle_id: String,
    cycle_start_time: String,
    cycle_end_time: String,
    sample_time: String,
    sample_type: String,
    price: f64,
    price_source: String,
    data_confidence: String,
    execution_grade: bool,
    cvd_trend: String,
    cvd_delta_10s: Option<f64>,
    cvd_delta_60s: Option<f64>,
    flow_state: String,
    flow_decay_score: Option<f64>,
    price_change_10s_bps: Option<f64>,
    price_change_30s_bps: Option<f64>,
    price_change_60s_bps: Option<f64>,
    price_change_180s_bps: Option<f64>,
    price_change_300s_bps: Option<f64>,
    price_change_600s_bps: Option<f64>,
    depth_pressure: String,
    exchange_event_time_ms: Option<i64>,
    transaction_time_ms: Option<i64>,
    received_time_ms: Option<i64>,
    engine_processed_time_ms: i64,
    emitted_time_ms: i64,
    depth_update_id: Option<u64>,
    depth_age_ms: Option<i64>,
    agg_trade_age_ms: Option<i64>,
    book_ticker_age_ms: Option<i64>,
    missing_feeds: String,
    missing_reason: String,
    max_latency_ms: Option<i64>,
    orderbook_age_ms: Option<i64>,
    vp_10m_poc: Option<f64>,
    vp_10m_position: String,
    vp_10m_delta: Option<f64>,
    research_action: String,
    research_direction: String,
    research_reason: String,
    event_tags: String,
    depth_behavior: Option<crate::liquidity::microstructure::DepthBehaviorSnapshotV1>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct PendingMicrostructureMarkout {
    #[serde(default)]
    schema_version: String,
    #[serde(default)]
    feature_version: String,
    #[serde(default)]
    run_id: String,
    #[serde(default)]
    observation_id: String,
    #[serde(default)]
    event_cluster_id: String,
    sample_id: String,
    sample_time: String,
    sample_ts_ms: i64,
    price: f64,
    sample_type: String,
    flow_state: String,
    cvd_trend: String,
    depth_pressure: String,
    #[serde(default)]
    exchange_event_time_ms: Option<i64>,
    #[serde(default)]
    transaction_time_ms: Option<i64>,
    #[serde(default)]
    received_time_ms: Option<i64>,
    #[serde(default)]
    engine_processed_time_ms: Option<i64>,
    #[serde(default)]
    emitted_time_ms: Option<i64>,
    #[serde(default)]
    depth_update_id: Option<u64>,
    #[serde(default)]
    depth_age_ms: Option<i64>,
    #[serde(default)]
    agg_trade_age_ms: Option<i64>,
    #[serde(default)]
    book_ticker_age_ms: Option<i64>,
    #[serde(default)]
    missing_feeds: String,
    #[serde(default)]
    missing_reason: String,
    data_confidence: String,
    execution_grade: bool,
    #[serde(default)]
    vp_10m_poc: Option<f64>,
    #[serde(default)]
    vp_10m_position: String,
    #[serde(default)]
    vp_10m_delta: Option<f64>,
    #[serde(default)]
    market_session: String,
    #[serde(default)]
    volatility_60s_bps: Option<f64>,
    #[serde(default)]
    sample_latency_ms: Option<i64>,
    #[serde(default)]
    sample_orderbook_age_ms: Option<i64>,
    #[serde(default)]
    research_action: String,
    #[serde(default)]
    research_direction: String,
    #[serde(default)]
    research_reason: String,
    #[serde(default)]
    next_horizon_index: usize,
}

#[derive(Debug, Clone)]
pub(super) struct MicrostructureMarkoutRow {
    schema_version: String,
    feature_version: String,
    run_id: String,
    observation_id: String,
    event_cluster_id: String,
    sample_id: String,
    sample_time: String,
    target_markout_time: String,
    actual_markout_time: String,
    markout_lag_ms: i64,
    horizon_sec: u64,
    price: f64,
    future_price: f64,
    raw_markout_bps: f64,
    signed_cvd_markout_bps: Option<f64>,
    reversal_markout_bps: Option<f64>,
    sample_type: String,
    flow_state: String,
    cvd_trend: String,
    depth_pressure: String,
    exchange_event_time_ms: Option<i64>,
    transaction_time_ms: Option<i64>,
    received_time_ms: Option<i64>,
    engine_processed_time_ms: Option<i64>,
    emitted_time_ms: Option<i64>,
    depth_update_id: Option<u64>,
    depth_age_ms: Option<i64>,
    agg_trade_age_ms: Option<i64>,
    book_ticker_age_ms: Option<i64>,
    missing_feeds: String,
    missing_reason: String,
    data_confidence: String,
    execution_grade: bool,
    vp_10m_poc: Option<f64>,
    vp_10m_position: String,
    vp_10m_delta: Option<f64>,
    market_session: String,
    volatility_60s_bps: Option<f64>,
    sample_latency_ms: Option<i64>,
    sample_orderbook_age_ms: Option<i64>,
    research_action: String,
    research_direction: String,
    research_reason: String,
}

impl MicrostructureSampleCollector {
    #[cfg(test)]
    pub(super) fn new(config: &Config) -> Self {
        Self::new_with_storage_maintenance(config, None)
    }

    pub(super) fn new_with_storage_maintenance(
        config: &Config,
        storage_maintenance: Option<crate::storage::StorageMaintenance>,
    ) -> Self {
        let path = PathBuf::from(&config.alert.microstructure_state_samples_csv_path);
        let markout_path = PathBuf::from(&config.alert.microstructure_markouts_csv_path);
        let mut markout_horizons_secs = config.microstructure_samples.markout_horizons_secs.clone();
        markout_horizons_secs.sort_unstable();
        markout_horizons_secs.dedup();
        let pending_path = pending_markouts_path(&markout_path);
        let mode = config.settlement.mode(SettlementLane::Microstructure);
        let mut pending_markouts = if mode == SettlementLaneMode::Kernel {
            VecDeque::new()
        } else {
            load_pending_markouts(&pending_path).unwrap_or_else(|err| {
                warn!("failed to restore pending microstructure markouts: {err:#}");
                VecDeque::new()
            })
        };
        if mode != SettlementLaneMode::Kernel {
            reconcile_settled_markout_horizons(
                &mut pending_markouts,
                &markout_horizons_secs,
                &markout_path,
                &pending_path,
            );
        }
        Self {
            enabled: config.microstructure_samples.enabled
                && !env_flag_enabled("DISABLE_MICROSTRUCTURE_SAMPLES")
                && !config
                    .alert
                    .microstructure_state_samples_csv_path
                    .trim()
                    .is_empty(),
            mode,
            run_id: format!(
                "run-{}-{}",
                Utc::now().timestamp_millis(),
                std::process::id()
            ),
            path,
            markout_path,
            interval_ms: (config.microstructure_samples.interval_secs.max(1) * 1_000) as i64,
            cycle_ms: (config.microstructure_samples.cycle_hours.max(1) * 60 * 60 * 1_000) as i64,
            markout_horizons_secs,
            max_markout_lag_ms: config.microstructure_samples.max_markout_lag_ms.max(0),
            pending_markouts,
            pending_path,
            pending_checkpoint_interval_ms: config
                .microstructure_samples
                .pending_checkpoint_interval_secs
                .max(1)
                .saturating_mul(1_000) as i64,
            pending_checkpoint_max_mutations: config
                .microstructure_samples
                .pending_checkpoint_max_mutations
                .max(1),
            pending_dirty: false,
            pending_mutations_since_checkpoint: 0,
            last_pending_checkpoint_ts: None,
            slo_dir: PathBuf::from(&config.slo.artifacts_dir),
            retention: crate::storage::StorageRetention {
                max_file_bytes: config.storage.max_file_bytes,
                max_archives: config.storage.max_archives,
            },
            log_budget_bytes: config.storage.research_budget_bytes.saturating_mul(3) / 4,
            storage_maintenance,
            shadow_settlements: Vec::new(),
            last_periodic_ts: None,
            last_model_boundary_capture_ts: None,
            last_flow_state: None,
            last_depth_pressure: None,
            last_cluster_key: None,
            last_cluster_start_ts: None,
        }
    }

    #[cfg(test)]
    pub(super) fn observe_snapshot(
        &mut self,
        snapshot: &LiquidityApiSnapshotV1,
    ) -> Vec<ResearchSampleRef> {
        self.observe_snapshot_inner(snapshot, None)
    }

    pub(super) fn observe_snapshot_with_kernel(
        &mut self,
        snapshot: &LiquidityApiSnapshotV1,
        kernel: &mut crate::settlement::SettlementKernel,
    ) -> Vec<ResearchSampleRef> {
        self.observe_snapshot_inner(snapshot, Some(kernel))
    }

    fn observe_snapshot_inner(
        &mut self,
        snapshot: &LiquidityApiSnapshotV1,
        mut kernel: Option<&mut crate::settlement::SettlementKernel>,
    ) -> Vec<ResearchSampleRef> {
        if !self.enabled {
            return Vec::new();
        }
        self.shadow_settlements.clear();
        let point = MicrostructureSamplePoint::from_snapshot(snapshot);
        let event_cluster_id = self.event_cluster_id(&point);
        let settlement_batch_changed =
            self.mode != SettlementLaneMode::Kernel && self.emit_due_markouts(&point);
        let mut pending_changed = settlement_batch_changed;
        let mut rows = Vec::new();
        if self.periodic_due(point.ts_ms) {
            rows.push(MicrostructureSampleRow::from_point(
                &point,
                self.cycle_ms,
                &self.run_id,
                &event_cluster_id,
                "periodic",
                "periodic".to_string(),
            ));
            self.last_periodic_ts = Some(point.ts_ms);
        }
        if self.model_boundary_capture_due(point.ts_ms) {
            rows.push(MicrostructureSampleRow::from_point(
                &point,
                self.cycle_ms,
                &self.run_id,
                &event_cluster_id,
                "model_boundary",
                "model_boundary".to_string(),
            ));
            self.last_model_boundary_capture_ts = Some(point.ts_ms);
        }

        let event_tags = self.event_tags(&point);
        if !event_tags.is_empty() {
            rows.push(MicrostructureSampleRow::from_point(
                &point,
                self.cycle_ms,
                &self.run_id,
                &event_cluster_id,
                sample_type_for_tags(&event_tags),
                event_tags.join("|"),
            ));
        }
        self.last_flow_state = Some(point.flow_state.clone());
        self.last_depth_pressure = Some(point.depth_pressure.clone());
        let mut sample_refs = Vec::new();

        for row in rows {
            match append_microstructure_sample_csv(&self.path, &row) {
                Ok(()) => {
                    self.schedule_storage_maintenance(&self.path);
                    if row.sample_type == "model_boundary" {
                        continue;
                    }
                    sample_refs.push(ResearchSampleRef {
                        source_kind: "microstructure".into(),
                        run_id: row.run_id.clone(),
                        observation_id: row.observation_id.clone(),
                        sample_id: row.sample_id.clone(),
                        sample_time: row.sample_time.clone(),
                        sample_ts_ms: point.ts_ms,
                        flow_state: row.flow_state.clone(),
                        cvd_trend: row.cvd_trend.clone(),
                        depth_pressure: row.depth_pressure.clone(),
                        vp_10m_position: row.vp_10m_position.clone(),
                        research_direction: row.research_direction.clone(),
                        execution_grade: row.execution_grade,
                        ..ResearchSampleRef::default()
                    });
                    let pending = PendingMicrostructureMarkout::from_sample_row(&row, point.ts_ms);
                    if self.mode != SettlementLaneMode::Legacy {
                        if let Some(kernel) = kernel.as_deref_mut() {
                            for &horizon_sec in &self.markout_horizons_secs {
                                match super::microstructure_settlement::task_draft(
                                    &pending,
                                    horizon_sec,
                                    self.max_markout_lag_ms,
                                )
                                .and_then(|draft| kernel.register(&draft, point.ts_ms).map(|_| ()))
                                {
                                    Ok(()) => {}
                                    Err(err) => {
                                        self.record_storage_failure("kernel_registration", &err)
                                    }
                                }
                            }
                        } else {
                            warn!(
                                "microstructure {:?} mode requires a settlement kernel",
                                self.mode
                            );
                        }
                    }
                    if self.mode != SettlementLaneMode::Kernel {
                        self.pending_markouts.push_back(pending);
                        pending_changed = true;
                    }
                }
                Err(err) => self.record_storage_failure("state_sample", &err),
            }
        }
        if pending_changed {
            self.pending_dirty = true;
            self.pending_mutations_since_checkpoint =
                self.pending_mutations_since_checkpoint.saturating_add(1);
        }
        if self.mode != SettlementLaneMode::Kernel {
            self.checkpoint_pending_markouts_if_due(point.ts_ms, settlement_batch_changed);
        }
        sample_refs
    }

    fn periodic_due(&self, ts_ms: i64) -> bool {
        self.last_periodic_ts
            .is_none_or(|last| ts_ms - last >= self.interval_ms)
    }

    fn model_boundary_capture_due(&self, ts_ms: i64) -> bool {
        let window_offset_ms = ts_ms.rem_euclid(TEN_MINUTE_WINDOW_MS);
        let inside_causal_capture_window = MODEL_BOUNDARY_OFFSETS_MS.iter().any(|boundary_ms| {
            (boundary_ms - MODEL_BOUNDARY_LEAD_MS..*boundary_ms).contains(&window_offset_ms)
        });
        inside_causal_capture_window
            && self
                .last_model_boundary_capture_ts
                .is_none_or(|last| ts_ms - last >= MODEL_BOUNDARY_CAPTURE_INTERVAL_MS)
    }

    fn event_tags(&self, point: &MicrostructureSamplePoint) -> Vec<String> {
        let mut tags = Vec::new();
        if let Some(previous) = self.last_flow_state.as_ref() {
            if previous != &point.flow_state && point.flow_state != "Unavailable" {
                tags.push(format!(
                    "flow_state_changed:{}->{}",
                    previous, point.flow_state
                ));
            }
        }
        if let Some(previous) = self.last_depth_pressure.as_ref() {
            if previous != &point.depth_pressure && point.depth_pressure != "Unavailable" {
                tags.push(format!(
                    "depth_pressure_changed:{}->{}",
                    previous, point.depth_pressure
                ));
            }
        }
        tags
    }

    fn event_cluster_id(&mut self, point: &MicrostructureSamplePoint) -> String {
        let key = format!(
            "{}|{}|{}|{}|{}",
            point.flow_state,
            point.cvd_trend,
            point.depth_pressure,
            point.vp_10m_position,
            point.research_action,
        );
        let same_cluster = self
            .last_cluster_key
            .as_ref()
            .is_some_and(|previous| previous == &key)
            && self
                .last_cluster_start_ts
                .is_some_and(|start| point.ts_ms.saturating_sub(start) <= EVENT_CLUSTER_GAP_MS);
        if !same_cluster {
            self.last_cluster_start_ts = Some(point.ts_ms);
            self.last_cluster_key = Some(key);
        }
        format!(
            "{}:cluster:{}",
            self.run_id,
            self.last_cluster_start_ts.unwrap_or(point.ts_ms)
        )
    }

    fn emit_due_markouts(&mut self, point: &MicrostructureSamplePoint) -> bool {
        if self.markout_horizons_secs.is_empty() {
            return false;
        }
        let mut changed = false;
        let mut dropped_late = 0_u64;
        for pending_index in 0..self.pending_markouts.len() {
            loop {
                let Some(pending) = self.pending_markouts.get(pending_index) else {
                    break;
                };
                let Some(&horizon_sec) = self.markout_horizons_secs.get(pending.next_horizon_index)
                else {
                    break;
                };
                let due_ms = pending.sample_ts_ms + (horizon_sec as i64) * 1_000;
                if point.ts_ms < due_ms {
                    break;
                }
                let lag_ms = point.ts_ms.saturating_sub(due_ms);
                if lag_ms > self.max_markout_lag_ms {
                    if self.mode == SettlementLaneMode::Shadow
                        && let Ok(settlement_id) = crate::settlement::SettlementId::new(
                            SettlementLane::Microstructure,
                            format!("{}:{horizon_sec}", pending.observation_id),
                        )
                    {
                        self.shadow_settlements.push(
                            crate::settlement::SettlementCompatibilityContract {
                                settlement_id,
                                price: point.price,
                                outcome: "INVALID_LATE".into(),
                                lag_ms,
                                mfe_bps: None,
                                mae_bps: None,
                            },
                        );
                    }
                    self.pending_markouts[pending_index].next_horizon_index += 1;
                    dropped_late += 1;
                    changed = true;
                    continue;
                }
                let row = MicrostructureMarkoutRow::from_pending(pending, point, horizon_sec);
                match append_microstructure_markout_csv(&self.markout_path, &row) {
                    Ok(()) => {
                        if self.mode == SettlementLaneMode::Shadow
                            && let Ok(settlement_id) = crate::settlement::SettlementId::new(
                                SettlementLane::Microstructure,
                                format!("{}:{horizon_sec}", pending.observation_id),
                            )
                        {
                            self.shadow_settlements.push(
                                crate::settlement::SettlementCompatibilityContract {
                                    settlement_id,
                                    price: point.price,
                                    outcome: "MARKOUT".into(),
                                    lag_ms,
                                    mfe_bps: None,
                                    mae_bps: None,
                                },
                            );
                        }
                        self.schedule_storage_maintenance(&self.markout_path);
                        self.pending_markouts[pending_index].next_horizon_index += 1;
                        changed = true;
                    }
                    Err(err) => {
                        self.record_storage_failure("markout", &err);
                        break;
                    }
                }
            }
        }
        self.pending_markouts
            .retain(|pending| pending.next_horizon_index < self.markout_horizons_secs.len());
        if dropped_late > 0 {
            self.record_markout_timeliness_drop(dropped_late);
        }
        changed
    }

    pub(super) fn take_shadow_settlements(
        &mut self,
    ) -> Vec<crate::settlement::SettlementCompatibilityContract> {
        std::mem::take(&mut self.shadow_settlements)
    }

    fn record_markout_timeliness_drop(&self, count: u64) {
        warn!(
            "dropped {count} microstructure markout horizon(s) after exceeding {}ms lag",
            self.max_markout_lag_ms
        );
        if let Err(err) = crate::slo::append_feed_observation_jsonl(
            &self.slo_dir,
            "microstructure_markout_timeliness",
            crate::slo::FeedObservation::dropped(count),
        ) {
            warn!("failed to append microstructure markout timeliness SLO: {err:#}");
        }
    }

    fn record_storage_failure(&self, operation: &str, err: &anyhow::Error) {
        warn!("microstructure {operation} write failed: {err:#}");
        if let Err(slo_err) = crate::slo::append_feed_observation_jsonl(
            &self.slo_dir,
            "microstructure_storage",
            crate::slo::FeedObservation::dropped(1),
        ) {
            warn!("failed to append microstructure storage SLO: {slo_err:#}");
        }
    }

    fn checkpoint_pending_markouts_if_due(&mut self, ts_ms: i64, force: bool) {
        if !self.pending_dirty
            || (!force
                && !pending_checkpoint_due(
                    self.last_pending_checkpoint_ts,
                    ts_ms,
                    self.pending_mutations_since_checkpoint,
                    self.pending_checkpoint_interval_ms,
                    self.pending_checkpoint_max_mutations,
                ))
        {
            return;
        }
        match persist_pending_markouts(&self.pending_path, &self.pending_markouts) {
            Ok(()) => {
                self.pending_dirty = false;
                self.pending_mutations_since_checkpoint = 0;
                self.last_pending_checkpoint_ts = Some(ts_ms);
            }
            Err(err) => self.record_storage_failure("pending_markout", &err),
        }
    }

    fn schedule_storage_maintenance(&self, path: &Path) {
        if let Some(maintenance) = &self.storage_maintenance {
            maintenance.enqueue(
                path.to_path_buf(),
                self.retention,
                PathBuf::from("logs"),
                self.log_budget_bytes,
                vec![self.path.clone(), self.markout_path.clone()],
                self.slo_dir.clone(),
            );
        }
    }
}

fn reconcile_settled_markout_horizons(
    pending: &mut VecDeque<PendingMicrostructureMarkout>,
    horizons: &[u64],
    markout_path: &Path,
    pending_path: &Path,
) {
    let settled = match super::settlement_reconciliation::load_csv_composite_ids(
        markout_path,
        &["observation_id", "horizon_sec"],
    ) {
        Ok(settled) => settled,
        Err(error) => {
            warn!(
                "failed to reconcile microstructure markouts {}: {error:#}",
                markout_path.display()
            );
            return;
        }
    };
    let before = pending
        .iter()
        .map(|sample| sample.next_horizon_index)
        .sum::<usize>();
    for sample in pending.iter_mut() {
        while let Some(horizon) = horizons.get(sample.next_horizon_index) {
            let key = format!("{}|{horizon}", sample.observation_id);
            if !settled.contains(&key) {
                break;
            }
            sample.next_horizon_index += 1;
        }
    }
    pending.retain(|sample| sample.next_horizon_index < horizons.len());
    let after = pending
        .iter()
        .map(|sample| sample.next_horizon_index)
        .sum::<usize>();
    if (before != after || pending.is_empty())
        && let Err(error) = persist_pending_markouts(pending_path, pending)
    {
        warn!("failed to persist reconciled microstructure pending state: {error:#}");
    }
}

impl Drop for MicrostructureSampleCollector {
    fn drop(&mut self) {
        if self.mode != SettlementLaneMode::Kernel
            && self.pending_dirty
            && let Err(err) = persist_pending_markouts(&self.pending_path, &self.pending_markouts)
        {
            self.record_storage_failure("pending_markout_shutdown", &err);
        }
    }
}

fn pending_checkpoint_due(
    last_checkpoint_ts: Option<i64>,
    now_ts: i64,
    mutations: usize,
    interval_ms: i64,
    max_mutations: usize,
) -> bool {
    last_checkpoint_ts.is_none_or(|last| now_ts.saturating_sub(last) >= interval_ms)
        || mutations >= max_mutations
}

fn market_session(ts_ms: i64) -> String {
    let hour = Utc
        .timestamp_millis_opt(ts_ms)
        .single()
        .map(|time| time.hour())
        .unwrap_or(0);
    match hour {
        0..=7 => "Asia",
        8..=15 => "Europe",
        _ => "US",
    }
    .to_string()
}

fn flow_window_price_change(
    flow: &crate::liquidity::domain::types::TradeFlowSummary,
    window_secs: u64,
) -> Option<f64> {
    flow.flow_windows
        .iter()
        .find(|window| window.window_secs == window_secs)
        .and_then(|window| window.price_change_bps)
}

fn format_time_ms(ts_ms: i64) -> String {
    Utc.timestamp_millis_opt(ts_ms)
        .single()
        .unwrap_or_else(Utc::now)
        .format("%Y%m%dT%H%M%S%.3fZ")
        .to_string()
}

fn optional_f64(value: Option<f64>) -> String {
    value
        .filter(|value| value.is_finite())
        .map(|value| format!("{value:.6}"))
        .unwrap_or_default()
}

fn optional_i64(value: Option<i64>) -> String {
    value.map(|value| value.to_string()).unwrap_or_default()
}

#[cfg(test)]
mod checkpoint_tests {
    use super::{format_time_ms, pending_checkpoint_due};

    #[test]
    fn format_time_preserves_milliseconds() {
        assert_eq!(format_time_ms(341), "19700101T000000.341Z");
        assert_eq!(format_time_ms(1_000), "19700101T000001.000Z");
    }

    #[test]
    fn pending_checkpoint_is_immediate_then_bounded_by_time_or_mutations() {
        assert!(pending_checkpoint_due(None, 1_000, 1, 30_000, 100));
        assert!(!pending_checkpoint_due(
            Some(1_000),
            20_000,
            99,
            30_000,
            100
        ));
        assert!(pending_checkpoint_due(
            Some(1_000),
            20_000,
            100,
            30_000,
            100
        ));
        assert!(pending_checkpoint_due(Some(1_000), 31_000, 1, 30_000, 100));
    }
}
