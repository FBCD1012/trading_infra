use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
};

use chrono::{TimeZone, Utc};

use super::{
    csv_writer::{CsvHeaderPolicy, append_csv_row},
    logging::env_flag_enabled,
};
use crate::{
    config::Config,
    liquidity::{
        domain::types::{CvdTrend, DepthPressure, VolumeProfilePosition},
        service::contracts::LiquidityApiSnapshotV1,
    },
};

const SETTLEMENT_HORIZON_SECS: u64 = 600;

#[derive(Debug, Clone)]
pub(super) struct MicrostructureSampleCollector {
    enabled: bool,
    path: PathBuf,
    markout_path: PathBuf,
    interval_ms: i64,
    cycle_ms: i64,
    markout_horizons_secs: Vec<u64>,
    pending_markouts: VecDeque<PendingMicrostructureMarkout>,
    last_periodic_ts: Option<i64>,
    last_flow_state: Option<String>,
    last_depth_pressure: Option<String>,
}

#[derive(Debug, Clone)]
struct MicrostructureSamplePoint {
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
    max_latency_ms: Option<i64>,
    orderbook_age_ms: Option<i64>,
    vp_10m_poc: Option<f64>,
    vp_10m_position: String,
    vp_10m_delta: Option<f64>,
}

#[derive(Debug, Clone)]
struct MicrostructureSampleRow {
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
    max_latency_ms: Option<i64>,
    orderbook_age_ms: Option<i64>,
    vp_10m_poc: Option<f64>,
    vp_10m_position: String,
    vp_10m_delta: Option<f64>,
    event_tags: String,
}

#[derive(Debug, Clone)]
struct PendingMicrostructureMarkout {
    sample_id: String,
    sample_time: String,
    sample_ts_ms: i64,
    price: f64,
    sample_type: String,
    flow_state: String,
    cvd_trend: String,
    depth_pressure: String,
    data_confidence: String,
    execution_grade: bool,
    next_horizon_index: usize,
}

#[derive(Debug, Clone)]
struct MicrostructureMarkoutRow {
    sample_id: String,
    sample_time: String,
    markout_time: String,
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
    data_confidence: String,
    execution_grade: bool,
}

impl MicrostructureSampleCollector {
    pub(super) fn new(config: &Config) -> Self {
        let path = PathBuf::from(&config.alert.microstructure_state_samples_csv_path);
        let markout_path = PathBuf::from(&config.alert.microstructure_markouts_csv_path);
        let mut markout_horizons_secs = config.microstructure_samples.markout_horizons_secs.clone();
        markout_horizons_secs.sort_unstable();
        markout_horizons_secs.dedup();
        Self {
            enabled: config.microstructure_samples.enabled
                && !env_flag_enabled("DISABLE_MICROSTRUCTURE_SAMPLES")
                && !config
                    .alert
                    .microstructure_state_samples_csv_path
                    .trim()
                    .is_empty(),
            path,
            markout_path,
            interval_ms: (config.microstructure_samples.interval_secs.max(1) * 1_000) as i64,
            cycle_ms: (config.microstructure_samples.cycle_hours.max(1) * 60 * 60 * 1_000) as i64,
            markout_horizons_secs,
            pending_markouts: VecDeque::new(),
            last_periodic_ts: None,
            last_flow_state: None,
            last_depth_pressure: None,
        }
    }

    pub(super) fn observe_snapshot(&mut self, snapshot: &LiquidityApiSnapshotV1) {
        if !self.enabled {
            return;
        }
        let point = MicrostructureSamplePoint::from_snapshot(snapshot);
        self.emit_due_markouts(&point);
        let mut rows = Vec::new();
        if self.periodic_due(point.ts_ms) {
            rows.push(MicrostructureSampleRow::from_point(
                &point,
                self.cycle_ms,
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
                sample_type_for_tags(&event_tags),
                event_tags.join("|"),
            ));
        }
        self.last_flow_state = Some(point.flow_state.clone());
        self.last_depth_pressure = Some(point.depth_pressure.clone());

        for row in rows {
            let _ = append_microstructure_sample_csv(&self.path, &row);
            self.pending_markouts
                .push_back(PendingMicrostructureMarkout::from_sample_row(
                    &row,
                    point.ts_ms,
                ));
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

    fn emit_due_markouts(&mut self, point: &MicrostructureSamplePoint) {
        if self.markout_horizons_secs.is_empty() {
            return;
        }
        let mut rows = Vec::new();
        for pending in &mut self.pending_markouts {
            while pending.next_horizon_index < self.markout_horizons_secs.len() {
                let horizon_sec = self.markout_horizons_secs[pending.next_horizon_index];
                let due_ms = pending.sample_ts_ms + (horizon_sec as i64) * 1_000;
                if point.ts_ms < due_ms {
                    break;
                }
                rows.push(MicrostructureMarkoutRow::from_pending(
                    pending,
                    point,
                    horizon_sec,
                ));
                pending.next_horizon_index += 1;
            }
        }
        self.pending_markouts
            .retain(|pending| pending.next_horizon_index < self.markout_horizons_secs.len());
        for row in rows {
            let _ = append_microstructure_markout_csv(&self.markout_path, &row);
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
        Self {
            ts_ms: snapshot.generated_at.timestamp_millis(),
            sample_time: snapshot.generated_at.to_rfc3339(),
            price: payload.liquidity_map.current_price,
            price_source: format!("{:?}", payload.liquidity_map.current_price_source),
            data_confidence: format!("{:?}", payload.data_confidence),
            execution_grade: payload.is_execution_grade && payload.latency.is_execution_grade,
            cvd_trend: trade_flow
                .map(|flow| format!("{:?}", flow.cvd_trend))
                .unwrap_or_else(|| format!("{:?}", CvdTrend::Unavailable)),
            cvd_delta_10s: trade_flow.map(|flow| flow.cvd_delta_10s),
            cvd_delta_60s: trade_flow.map(|flow| flow.cvd_delta_60s),
            flow_state: trade_flow
                .map(|flow| format!("{:?}", flow.multi_window_flow_state))
                .unwrap_or_else(|| "Unavailable".to_string()),
            flow_decay_score: trade_flow.map(|flow| flow.flow_decay_score),
            price_change_10s_bps: trade_flow.and_then(|flow| flow.price_change_10s_bps),
            price_change_30s_bps: trade_flow.and_then(|flow| flow_window_price_change(flow, 30)),
            price_change_60s_bps: trade_flow.and_then(|flow| flow.price_change_60s_bps),
            price_change_180s_bps: trade_flow.and_then(|flow| flow_window_price_change(flow, 180)),
            price_change_300s_bps: trade_flow.and_then(|flow| flow_window_price_change(flow, 300)),
            price_change_600s_bps: trade_flow.and_then(|flow| flow_window_price_change(flow, 600)),
            depth_pressure: monitor
                .map(|monitor| format!("{:?}", monitor.depth_pressure))
                .unwrap_or_else(|| format!("{:?}", DepthPressure::Unavailable)),
            max_latency_ms: payload.latency.max_total_latency_ms,
            orderbook_age_ms: payload.latency.max_orderbook_age_ms,
            vp_10m_poc: vp_10m.and_then(|profile| profile.poc_price),
            vp_10m_position: vp_10m
                .map(|profile| format!("{:?}", profile.current_position))
                .unwrap_or_else(|| format!("{:?}", VolumeProfilePosition::Unknown)),
            vp_10m_delta: vp_10m.map(|profile| profile.delta_volume),
        }
    }
}

impl MicrostructureSampleRow {
    fn from_point(
        point: &MicrostructureSamplePoint,
        cycle_ms: i64,
        sample_type: &str,
        event_tags: String,
    ) -> Self {
        let cycle_start_ms = (point.ts_ms / cycle_ms) * cycle_ms;
        let cycle_end_ms = cycle_start_ms + cycle_ms;
        let cycle_id = format_time_ms(cycle_start_ms);
        Self {
            sample_id: format!("{}:{}:{}", cycle_id, point.ts_ms, sample_type),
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
            max_latency_ms: point.max_latency_ms,
            orderbook_age_ms: point.orderbook_age_ms,
            vp_10m_poc: point.vp_10m_poc,
            vp_10m_position: point.vp_10m_position.clone(),
            vp_10m_delta: point.vp_10m_delta,
            event_tags,
        }
    }
}

impl PendingMicrostructureMarkout {
    fn from_sample_row(row: &MicrostructureSampleRow, sample_ts_ms: i64) -> Self {
        Self {
            sample_id: row.sample_id.clone(),
            sample_time: row.sample_time.clone(),
            sample_ts_ms,
            price: row.price,
            sample_type: row.sample_type.clone(),
            flow_state: row.flow_state.clone(),
            cvd_trend: row.cvd_trend.clone(),
            depth_pressure: row.depth_pressure.clone(),
            data_confidence: row.data_confidence.clone(),
            execution_grade: row.execution_grade,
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
        let signed_cvd_markout_bps = match pending.cvd_trend.as_str() {
            "Up" => Some(raw_markout_bps),
            "Down" => Some(-raw_markout_bps),
            _ => None,
        };
        Self {
            sample_id: pending.sample_id.clone(),
            sample_time: pending.sample_time.clone(),
            markout_time: point.sample_time.clone(),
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
            data_confidence: pending.data_confidence.clone(),
            execution_grade: pending.execution_grade,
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
    const HEADER: &str = "sample_id,cycle_id,cycle_start_time,cycle_end_time,sample_time,sample_type,price,price_source,data_confidence,execution_grade,cvd_trend,cvd_delta_10s,cvd_delta_60s,flow_state,flow_decay_score,price_change_10s_bps,price_change_30s_bps,price_change_60s_bps,price_change_180s_bps,price_change_300s_bps,price_change_600s_bps,depth_pressure,max_latency_ms,orderbook_age_ms,vp_10m_poc,vp_10m_position,vp_10m_delta,event_tags";
    let fields = vec![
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
        optional_i64(row.max_latency_ms),
        optional_i64(row.orderbook_age_ms),
        optional_f64(row.vp_10m_poc),
        row.vp_10m_position.clone(),
        optional_f64(row.vp_10m_delta),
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
    const HEADER: &str = "sample_id,sample_time,markout_time,horizon_sec,signal_role,is_settlement_signal,settlement_horizon_sec,price,future_price,raw_markout_bps,signed_cvd_markout_bps,reversal_markout_bps,sample_type,flow_state,cvd_trend,depth_pressure,data_confidence,execution_grade";
    let fields = vec![
        row.sample_id.clone(),
        row.sample_time.clone(),
        row.markout_time.clone(),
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
        row.data_confidence.clone(),
        row.execution_grade.to_string(),
    ];
    append_csv_row(
        path,
        HEADER,
        &fields,
        CsvHeaderPolicy::RotateDotLegacyOnMismatch,
    )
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
