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
};
use crate::{
    config::Config,
    liquidity::{
        domain::types::{CvdTrend, DepthPressure, MultiWindowFlowState, VolumeProfilePosition},
        service::contracts::LiquidityApiSnapshotV1,
    },
    research::three_state::{ThreeStateInput, classify_three_state},
};

const SETTLEMENT_HORIZON_SECS: u64 = 600;
const MICROSTRUCTURE_SCHEMA_VERSION: &str = "microstructure.v3";
const MICROSTRUCTURE_FEATURE_VERSION: &str = "flow6w-depth-v1";
const EVENT_CLUSTER_GAP_MS: i64 = 15_000;

#[derive(Debug, Clone)]
pub(super) struct MicrostructureSampleCollector {
    enabled: bool,
    run_id: String,
    path: PathBuf,
    markout_path: PathBuf,
    interval_ms: i64,
    cycle_ms: i64,
    markout_horizons_secs: Vec<u64>,
    max_markout_lag_ms: i64,
    pending_markouts: VecDeque<PendingMicrostructureMarkout>,
    pending_path: PathBuf,
    slo_dir: PathBuf,
    retention: crate::storage::StorageRetention,
    log_budget_bytes: u64,
    last_periodic_ts: Option<i64>,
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
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PendingMicrostructureMarkout {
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
    next_horizon_index: usize,
}

#[derive(Debug, Clone)]
struct MicrostructureMarkoutRow {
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
    pub(super) fn new(config: &Config) -> Self {
        let path = PathBuf::from(&config.alert.microstructure_state_samples_csv_path);
        let markout_path = PathBuf::from(&config.alert.microstructure_markouts_csv_path);
        let mut markout_horizons_secs = config.microstructure_samples.markout_horizons_secs.clone();
        markout_horizons_secs.sort_unstable();
        markout_horizons_secs.dedup();
        let pending_path = pending_markouts_path(&markout_path);
        let pending_markouts = load_pending_markouts(&pending_path).unwrap_or_else(|err| {
            warn!("failed to restore pending microstructure markouts: {err:#}");
            VecDeque::new()
        });
        Self {
            enabled: config.microstructure_samples.enabled
                && !env_flag_enabled("DISABLE_MICROSTRUCTURE_SAMPLES")
                && !config
                    .alert
                    .microstructure_state_samples_csv_path
                    .trim()
                    .is_empty(),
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
            slo_dir: PathBuf::from(&config.slo.artifacts_dir),
            retention: crate::storage::StorageRetention {
                max_file_bytes: config.storage.max_file_bytes,
                max_archives: config.storage.max_archives,
            },
            log_budget_bytes: config.storage.research_budget_bytes.saturating_mul(3) / 4,
            last_periodic_ts: None,
            last_flow_state: None,
            last_depth_pressure: None,
            last_cluster_key: None,
            last_cluster_start_ts: None,
        }
    }

    pub(super) fn observe_snapshot(&mut self, snapshot: &LiquidityApiSnapshotV1) {
        if !self.enabled {
            return;
        }
        let point = MicrostructureSamplePoint::from_snapshot(snapshot);
        let event_cluster_id = self.event_cluster_id(&point);
        let mut pending_changed = self.emit_due_markouts(&point);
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

        for row in rows {
            self.rotate_managed_file(&self.path);
            match append_microstructure_sample_csv(&self.path, &row) {
                Ok(()) => {
                    self.pending_markouts
                        .push_back(PendingMicrostructureMarkout::from_sample_row(
                            &row,
                            point.ts_ms,
                        ));
                    pending_changed = true;
                }
                Err(err) => self.record_storage_failure("state_sample", &err),
            }
        }
        if pending_changed
            && let Err(err) = persist_pending_markouts(&self.pending_path, &self.pending_markouts)
        {
            self.record_storage_failure("pending_markout", &err);
        }
    }

    fn periodic_due(&self, ts_ms: i64) -> bool {
        self.last_periodic_ts
            .is_none_or(|last| ts_ms - last >= self.interval_ms)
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
                    self.pending_markouts[pending_index].next_horizon_index += 1;
                    dropped_late += 1;
                    changed = true;
                    continue;
                }
                let row = MicrostructureMarkoutRow::from_pending(pending, point, horizon_sec);
                self.rotate_managed_file(&self.markout_path);
                match append_microstructure_markout_csv(&self.markout_path, &row) {
                    Ok(()) => {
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

    fn rotate_managed_file(&self, path: &Path) {
        match crate::storage::rotate_compressed_if_needed(path, self.retention) {
            Ok(Some(_)) => {
                let active = vec![self.path.clone(), self.markout_path.clone()];
                if let Err(err) = crate::storage::enforce_managed_storage_budget(
                    Path::new("logs"),
                    self.log_budget_bytes,
                    &active,
                ) {
                    self.record_storage_failure("budget", &err);
                }
            }
            Ok(None) => {}
            Err(err) => self.record_storage_failure("rotation", &err),
        }
    }
}

impl MicrostructureSamplePoint {
    fn from_snapshot(snapshot: &LiquidityApiSnapshotV1) -> Self {
        let payload = &snapshot.snapshot;
        let monitor = payload
            .liquidity_map
            .monitor
            .as_ref()
            .or(payload.monitor.as_ref());
        let trade_flow = monitor.and_then(|monitor| monitor.trade_flow.as_ref());
        let vp_10m = monitor.and_then(|monitor| {
            monitor
                .volume_profiles
                .iter()
                .find(|profile| profile.window_secs == 600)
                .or_else(|| monitor.volume_profiles.first())
        });
        let cvd_trend = trade_flow
            .map(|flow| flow.cvd_trend)
            .unwrap_or(CvdTrend::Unavailable);
        let flow_state = trade_flow
            .map(|flow| flow.multi_window_flow_state)
            .unwrap_or(MultiWindowFlowState::Unavailable);
        let depth_pressure = monitor
            .map(|monitor| monitor.depth_pressure)
            .unwrap_or(DepthPressure::Unavailable);
        let execution_grade = payload.is_execution_grade && payload.latency.is_execution_grade;
        let data_confidence = format!("{:?}", payload.data_confidence);
        let missing_feeds = [
            ("depth", payload.latency.depth.is_none()),
            ("agg_trade", payload.latency.agg_trade.is_none()),
            ("book_ticker", payload.latency.book_ticker.is_none()),
        ]
        .into_iter()
        .filter_map(|(feed, missing)| missing.then_some(feed))
        .collect::<Vec<_>>();
        let missing_feeds = missing_feeds.join("|");
        let missing_reason = if !missing_feeds.is_empty() {
            format!("missing_feed:{missing_feeds}")
        } else if !execution_grade {
            "execution_latency_or_orderbook_age".to_string()
        } else {
            "none".to_string()
        };
        let emitted_time_ms = snapshot.generated_at.timestamp_millis();
        let engine_processed_time_ms = payload.market_clock.engine_processed_at.timestamp_millis();
        let age_ms = |received_at: Option<chrono::DateTime<Utc>>| {
            received_at.map(|value| (snapshot.generated_at - value).num_milliseconds().max(0))
        };
        let depth_update_id = payload
            .liquidity_map
            .orderbook_summary
            .as_ref()
            .map(|summary| summary.last_update_id);
        let vp_position = vp_10m
            .map(|profile| profile.current_position)
            .unwrap_or(VolumeProfilePosition::Unknown);
        let decision = classify_three_state(ThreeStateInput {
            flow_state,
            cvd_trend,
            depth_pressure,
            data_ready: !matches!(data_confidence.as_str(), "Low" | "Unavailable"),
            execution_grade,
            latency_ms: payload.latency.max_total_latency_ms,
            orderbook_age_ms: payload.latency.max_orderbook_age_ms,
            price_change_60s_bps: trade_flow.and_then(|flow| flow.price_change_60s_bps),
            price_change_300s_bps: trade_flow.and_then(|flow| flow_window_price_change(flow, 300)),
            price_change_600s_bps: trade_flow.and_then(|flow| flow_window_price_change(flow, 600)),
            vp_position,
        });
        Self {
            schema_version: MICROSTRUCTURE_SCHEMA_VERSION.to_string(),
            feature_version: MICROSTRUCTURE_FEATURE_VERSION.to_string(),
            ts_ms: snapshot.generated_at.timestamp_millis(),
            sample_time: snapshot.generated_at.to_rfc3339(),
            price: payload.liquidity_map.current_price,
            price_source: format!("{:?}", payload.liquidity_map.current_price_source),
            data_confidence,
            execution_grade,
            cvd_trend: format!("{:?}", cvd_trend),
            cvd_delta_10s: trade_flow.map(|flow| flow.cvd_delta_10s),
            cvd_delta_60s: trade_flow.map(|flow| flow.cvd_delta_60s),
            flow_state: format!("{:?}", flow_state),
            flow_decay_score: trade_flow.map(|flow| flow.flow_decay_score),
            price_change_10s_bps: trade_flow.and_then(|flow| flow.price_change_10s_bps),
            price_change_30s_bps: trade_flow.and_then(|flow| flow_window_price_change(flow, 30)),
            price_change_60s_bps: trade_flow.and_then(|flow| flow.price_change_60s_bps),
            price_change_180s_bps: trade_flow.and_then(|flow| flow_window_price_change(flow, 180)),
            price_change_300s_bps: trade_flow.and_then(|flow| flow_window_price_change(flow, 300)),
            price_change_600s_bps: trade_flow.and_then(|flow| flow_window_price_change(flow, 600)),
            depth_pressure: format!("{:?}", depth_pressure),
            exchange_event_time_ms: payload
                .market_clock
                .latest_exchange_event_time
                .map(|value| value.timestamp_millis()),
            transaction_time_ms: payload
                .market_clock
                .latest_transaction_time
                .map(|value| value.timestamp_millis()),
            received_time_ms: payload
                .market_clock
                .latest_local_received_at
                .map(|value| value.timestamp_millis()),
            engine_processed_time_ms,
            emitted_time_ms,
            depth_update_id,
            depth_age_ms: age_ms(
                payload
                    .latency
                    .depth
                    .as_ref()
                    .and_then(|value| value.local_received_at),
            ),
            agg_trade_age_ms: age_ms(
                payload
                    .latency
                    .agg_trade
                    .as_ref()
                    .and_then(|value| value.local_received_at),
            ),
            book_ticker_age_ms: age_ms(
                payload
                    .latency
                    .book_ticker
                    .as_ref()
                    .and_then(|value| value.local_received_at),
            ),
            missing_feeds,
            missing_reason,
            max_latency_ms: payload.latency.max_total_latency_ms,
            orderbook_age_ms: payload.latency.max_orderbook_age_ms,
            vp_10m_poc: vp_10m.and_then(|profile| profile.poc_price),
            vp_10m_position: format!("{:?}", vp_position),
            vp_10m_delta: vp_10m.map(|profile| profile.delta_volume),
            research_action: decision.action.as_str().to_string(),
            research_direction: decision.direction.as_str().to_string(),
            research_reason: decision.reason.as_str().to_string(),
        }
    }
}

impl MicrostructureSampleRow {
    fn from_point(
        point: &MicrostructureSamplePoint,
        cycle_ms: i64,
        run_id: &str,
        event_cluster_id: &str,
        sample_type: &str,
        event_tags: String,
    ) -> Self {
        let cycle_start_ms = (point.ts_ms / cycle_ms) * cycle_ms;
        let cycle_end_ms = cycle_start_ms + cycle_ms;
        let cycle_id = format_time_ms(cycle_start_ms);
        let sample_id = format!("{}:{}:{}", cycle_id, point.ts_ms, sample_type);
        Self {
            schema_version: point.schema_version.clone(),
            feature_version: point.feature_version.clone(),
            run_id: run_id.to_string(),
            observation_id: format!("{run_id}:{sample_id}"),
            event_cluster_id: event_cluster_id.to_string(),
            sample_id,
            cycle_id,
            cycle_start_time: format_time_ms(cycle_start_ms),
            cycle_end_time: format_time_ms(cycle_end_ms),
            sample_time: point.sample_time.clone(),
            sample_type: sample_type.to_string(),
            price: point.price,
            price_source: point.price_source.clone(),
            data_confidence: point.data_confidence.clone(),
            execution_grade: point.execution_grade,
            cvd_trend: point.cvd_trend.clone(),
            cvd_delta_10s: point.cvd_delta_10s,
            cvd_delta_60s: point.cvd_delta_60s,
            flow_state: point.flow_state.clone(),
            flow_decay_score: point.flow_decay_score,
            price_change_10s_bps: point.price_change_10s_bps,
            price_change_30s_bps: point.price_change_30s_bps,
            price_change_60s_bps: point.price_change_60s_bps,
            price_change_180s_bps: point.price_change_180s_bps,
            price_change_300s_bps: point.price_change_300s_bps,
            price_change_600s_bps: point.price_change_600s_bps,
            depth_pressure: point.depth_pressure.clone(),
            exchange_event_time_ms: point.exchange_event_time_ms,
            transaction_time_ms: point.transaction_time_ms,
            received_time_ms: point.received_time_ms,
            engine_processed_time_ms: point.engine_processed_time_ms,
            emitted_time_ms: point.emitted_time_ms,
            depth_update_id: point.depth_update_id,
            depth_age_ms: point.depth_age_ms,
            agg_trade_age_ms: point.agg_trade_age_ms,
            book_ticker_age_ms: point.book_ticker_age_ms,
            missing_feeds: point.missing_feeds.clone(),
            missing_reason: point.missing_reason.clone(),
            max_latency_ms: point.max_latency_ms,
            orderbook_age_ms: point.orderbook_age_ms,
            vp_10m_poc: point.vp_10m_poc,
            vp_10m_position: point.vp_10m_position.clone(),
            vp_10m_delta: point.vp_10m_delta,
            research_action: point.research_action.clone(),
            research_direction: point.research_direction.clone(),
            research_reason: point.research_reason.clone(),
            event_tags,
        }
    }
}

impl PendingMicrostructureMarkout {
    fn from_sample_row(row: &MicrostructureSampleRow, sample_ts_ms: i64) -> Self {
        Self {
            schema_version: row.schema_version.clone(),
            feature_version: row.feature_version.clone(),
            run_id: row.run_id.clone(),
            observation_id: row.observation_id.clone(),
            event_cluster_id: row.event_cluster_id.clone(),
            sample_id: row.sample_id.clone(),
            sample_time: row.sample_time.clone(),
            sample_ts_ms,
            price: row.price,
            sample_type: row.sample_type.clone(),
            flow_state: row.flow_state.clone(),
            cvd_trend: row.cvd_trend.clone(),
            depth_pressure: row.depth_pressure.clone(),
            exchange_event_time_ms: row.exchange_event_time_ms,
            transaction_time_ms: row.transaction_time_ms,
            received_time_ms: row.received_time_ms,
            engine_processed_time_ms: Some(row.engine_processed_time_ms),
            emitted_time_ms: Some(row.emitted_time_ms),
            depth_update_id: row.depth_update_id,
            depth_age_ms: row.depth_age_ms,
            agg_trade_age_ms: row.agg_trade_age_ms,
            book_ticker_age_ms: row.book_ticker_age_ms,
            missing_feeds: row.missing_feeds.clone(),
            missing_reason: row.missing_reason.clone(),
            data_confidence: row.data_confidence.clone(),
            execution_grade: row.execution_grade,
            vp_10m_poc: row.vp_10m_poc,
            vp_10m_position: row.vp_10m_position.clone(),
            vp_10m_delta: row.vp_10m_delta,
            market_session: market_session(sample_ts_ms),
            volatility_60s_bps: row.price_change_60s_bps.map(f64::abs),
            sample_latency_ms: row.max_latency_ms,
            sample_orderbook_age_ms: row.orderbook_age_ms,
            research_action: row.research_action.clone(),
            research_direction: row.research_direction.clone(),
            research_reason: row.research_reason.clone(),
            next_horizon_index: 0,
        }
    }
}

impl MicrostructureMarkoutRow {
    fn from_pending(
        pending: &PendingMicrostructureMarkout,
        point: &MicrostructureSamplePoint,
        horizon_sec: u64,
    ) -> Self {
        let raw_markout_bps = (point.price / pending.price - 1.0) * 10_000.0;
        let target_markout_ts_ms = pending.sample_ts_ms + (horizon_sec as i64) * 1_000;
        let signed_cvd_markout_bps = match pending.cvd_trend.as_str() {
            "Up" => Some(raw_markout_bps),
            "Down" => Some(-raw_markout_bps),
            _ => None,
        };
        Self {
            schema_version: pending.schema_version.clone(),
            feature_version: pending.feature_version.clone(),
            run_id: pending.run_id.clone(),
            observation_id: pending.observation_id.clone(),
            event_cluster_id: if pending.event_cluster_id.is_empty() {
                format!("{}:cluster:{}", pending.run_id, pending.sample_ts_ms)
            } else {
                pending.event_cluster_id.clone()
            },
            sample_id: pending.sample_id.clone(),
            sample_time: pending.sample_time.clone(),
            target_markout_time: format_time_ms(target_markout_ts_ms),
            actual_markout_time: point.sample_time.clone(),
            markout_lag_ms: point.ts_ms.saturating_sub(target_markout_ts_ms).max(0),
            horizon_sec,
            price: pending.price,
            future_price: point.price,
            raw_markout_bps,
            signed_cvd_markout_bps,
            reversal_markout_bps: signed_cvd_markout_bps.map(|value| -value),
            sample_type: pending.sample_type.clone(),
            flow_state: pending.flow_state.clone(),
            cvd_trend: pending.cvd_trend.clone(),
            depth_pressure: pending.depth_pressure.clone(),
            exchange_event_time_ms: pending.exchange_event_time_ms,
            transaction_time_ms: pending.transaction_time_ms,
            received_time_ms: pending.received_time_ms,
            engine_processed_time_ms: pending.engine_processed_time_ms,
            emitted_time_ms: pending.emitted_time_ms,
            depth_update_id: pending.depth_update_id,
            depth_age_ms: pending.depth_age_ms,
            agg_trade_age_ms: pending.agg_trade_age_ms,
            book_ticker_age_ms: pending.book_ticker_age_ms,
            missing_feeds: pending.missing_feeds.clone(),
            missing_reason: pending.missing_reason.clone(),
            data_confidence: pending.data_confidence.clone(),
            execution_grade: pending.execution_grade,
            vp_10m_poc: pending.vp_10m_poc,
            vp_10m_position: pending.vp_10m_position.clone(),
            vp_10m_delta: pending.vp_10m_delta,
            market_session: pending.market_session.clone(),
            volatility_60s_bps: pending.volatility_60s_bps,
            sample_latency_ms: pending.sample_latency_ms,
            sample_orderbook_age_ms: pending.sample_orderbook_age_ms,
            research_action: pending.research_action.clone(),
            research_direction: pending.research_direction.clone(),
            research_reason: pending.research_reason.clone(),
        }
    }

    fn signal_role(&self) -> &'static str {
        if self.is_settlement_signal() {
            "SettlementSignal"
        } else {
            "PathSignal"
        }
    }

    fn is_settlement_signal(&self) -> bool {
        self.horizon_sec == SETTLEMENT_HORIZON_SECS
    }
}

fn sample_type_for_tags(tags: &[String]) -> &'static str {
    let has_flow = tags.iter().any(|tag| tag.starts_with("flow_state_changed"));
    let has_depth = tags
        .iter()
        .any(|tag| tag.starts_with("depth_pressure_changed"));
    match (has_flow, has_depth) {
        (true, false) => "flow_event",
        (false, true) => "depth_event",
        (true, true) => "microstructure_event",
        (false, false) => "event",
    }
}

fn append_microstructure_sample_csv(
    path: &Path,
    row: &MicrostructureSampleRow,
) -> anyhow::Result<()> {
    const HEADER: &str = "schema_version,feature_version,run_id,observation_id,event_cluster_id,sample_id,cycle_id,cycle_start_time,cycle_end_time,sample_time,sample_type,price,price_source,data_confidence,execution_grade,cvd_trend,cvd_delta_10s,cvd_delta_60s,flow_state,flow_decay_score,price_change_10s_bps,price_change_30s_bps,price_change_60s_bps,price_change_180s_bps,price_change_300s_bps,price_change_600s_bps,depth_pressure,exchange_event_time_ms,transaction_time_ms,received_time_ms,engine_processed_time_ms,emitted_time_ms,depth_update_id,depth_age_ms,agg_trade_age_ms,book_ticker_age_ms,missing_feeds,missing_reason,max_latency_ms,orderbook_age_ms,vp_10m_poc,vp_10m_position,vp_10m_delta,research_action,research_direction,research_reason,event_tags";
    let fields = vec![
        row.schema_version.clone(),
        row.feature_version.clone(),
        row.run_id.clone(),
        row.observation_id.clone(),
        row.event_cluster_id.clone(),
        row.sample_id.clone(),
        row.cycle_id.clone(),
        row.cycle_start_time.clone(),
        row.cycle_end_time.clone(),
        row.sample_time.clone(),
        row.sample_type.clone(),
        format!("{:.2}", row.price),
        row.price_source.clone(),
        row.data_confidence.clone(),
        row.execution_grade.to_string(),
        row.cvd_trend.clone(),
        optional_f64(row.cvd_delta_10s),
        optional_f64(row.cvd_delta_60s),
        row.flow_state.clone(),
        optional_f64(row.flow_decay_score),
        optional_f64(row.price_change_10s_bps),
        optional_f64(row.price_change_30s_bps),
        optional_f64(row.price_change_60s_bps),
        optional_f64(row.price_change_180s_bps),
        optional_f64(row.price_change_300s_bps),
        optional_f64(row.price_change_600s_bps),
        row.depth_pressure.clone(),
        optional_i64(row.exchange_event_time_ms),
        optional_i64(row.transaction_time_ms),
        optional_i64(row.received_time_ms),
        row.engine_processed_time_ms.to_string(),
        row.emitted_time_ms.to_string(),
        row.depth_update_id
            .map(|value| value.to_string())
            .unwrap_or_default(),
        optional_i64(row.depth_age_ms),
        optional_i64(row.agg_trade_age_ms),
        optional_i64(row.book_ticker_age_ms),
        row.missing_feeds.clone(),
        row.missing_reason.clone(),
        optional_i64(row.max_latency_ms),
        optional_i64(row.orderbook_age_ms),
        optional_f64(row.vp_10m_poc),
        row.vp_10m_position.clone(),
        optional_f64(row.vp_10m_delta),
        row.research_action.clone(),
        row.research_direction.clone(),
        row.research_reason.clone(),
        row.event_tags.clone(),
    ];
    append_csv_row(
        path,
        HEADER,
        &fields,
        CsvHeaderPolicy::RotateDotLegacyOnMismatch,
    )
}

fn append_microstructure_markout_csv(
    path: &Path,
    row: &MicrostructureMarkoutRow,
) -> anyhow::Result<()> {
    const HEADER: &str = "schema_version,feature_version,run_id,observation_id,event_cluster_id,sample_id,sample_time,target_markout_time,actual_markout_time,markout_lag_ms,horizon_sec,signal_role,is_settlement_signal,settlement_horizon_sec,price,future_price,raw_markout_bps,signed_cvd_markout_bps,reversal_markout_bps,sample_type,flow_state,cvd_trend,depth_pressure,exchange_event_time_ms,transaction_time_ms,received_time_ms,engine_processed_time_ms,emitted_time_ms,depth_update_id,depth_age_ms,agg_trade_age_ms,book_ticker_age_ms,missing_feeds,missing_reason,data_confidence,execution_grade,vp_10m_poc,vp_10m_position,vp_10m_delta,market_session,volatility_60s_bps,sample_latency_ms,sample_orderbook_age_ms,research_action,research_direction,research_reason";
    let fields = vec![
        row.schema_version.clone(),
        row.feature_version.clone(),
        row.run_id.clone(),
        row.observation_id.clone(),
        row.event_cluster_id.clone(),
        row.sample_id.clone(),
        row.sample_time.clone(),
        row.target_markout_time.clone(),
        row.actual_markout_time.clone(),
        row.markout_lag_ms.to_string(),
        row.horizon_sec.to_string(),
        row.signal_role().to_string(),
        row.is_settlement_signal().to_string(),
        SETTLEMENT_HORIZON_SECS.to_string(),
        format!("{:.2}", row.price),
        format!("{:.2}", row.future_price),
        format!("{:.4}", row.raw_markout_bps),
        optional_f64(row.signed_cvd_markout_bps),
        optional_f64(row.reversal_markout_bps),
        row.sample_type.clone(),
        row.flow_state.clone(),
        row.cvd_trend.clone(),
        row.depth_pressure.clone(),
        optional_i64(row.exchange_event_time_ms),
        optional_i64(row.transaction_time_ms),
        optional_i64(row.received_time_ms),
        row.engine_processed_time_ms
            .map(|value| value.to_string())
            .unwrap_or_default(),
        row.emitted_time_ms
            .map(|value| value.to_string())
            .unwrap_or_default(),
        row.depth_update_id
            .map(|value| value.to_string())
            .unwrap_or_default(),
        optional_i64(row.depth_age_ms),
        optional_i64(row.agg_trade_age_ms),
        optional_i64(row.book_ticker_age_ms),
        row.missing_feeds.clone(),
        row.missing_reason.clone(),
        row.data_confidence.clone(),
        row.execution_grade.to_string(),
        optional_f64(row.vp_10m_poc),
        row.vp_10m_position.clone(),
        optional_f64(row.vp_10m_delta),
        row.market_session.clone(),
        optional_f64(row.volatility_60s_bps),
        optional_i64(row.sample_latency_ms),
        optional_i64(row.sample_orderbook_age_ms),
        row.research_action.clone(),
        row.research_direction.clone(),
        row.research_reason.clone(),
    ];
    append_csv_row(
        path,
        HEADER,
        &fields,
        CsvHeaderPolicy::RotateDotLegacyOnMismatch,
    )
}

fn pending_markouts_path(markout_path: &Path) -> PathBuf {
    PathBuf::from(format!("{}.pending.json", markout_path.display()))
}

fn load_pending_markouts(path: &Path) -> anyhow::Result<VecDeque<PendingMicrostructureMarkout>> {
    if !path.exists() {
        return Ok(VecDeque::new());
    }
    let raw = std::fs::read_to_string(path)?;
    Ok(serde_json::from_str(&raw)?)
}

fn persist_pending_markouts(
    path: &Path,
    pending: &VecDeque<PendingMicrostructureMarkout>,
) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if pending.is_empty() {
        if path.exists() {
            std::fs::remove_file(path)?;
        }
        return Ok(());
    }
    let temporary = PathBuf::from(format!("{}.tmp", path.display()));
    std::fs::write(&temporary, serde_json::to_vec(pending)?)?;
    std::fs::rename(temporary, path)?;
    Ok(())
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
        .format("%Y%m%dT%H%M%SZ")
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
