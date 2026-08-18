use std::path::Path;

use chrono::{DateTime, Utc};

use crate::{
    app::display::{cn_direction, format_local_time},
    liquidity::service::contracts::LiquidityApiSnapshotV1,
    types::MarketDirection,
};
use trading_infra::storage::managed_csv::{CsvHeaderPolicy, append_csv_row};

use super::{directional_bps, event::AlphaLiquidityEvent, point::LiquidityTapePoint};

pub(super) struct TapeCsvRow {
    event_id: String,
    alpha: String,
    direction: String,
    signal_time: String,
    point_time: String,
    relative_sec: i64,
    phase: String,
    price: f64,
    entry_distance_bps: f64,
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
    liq_long_10m: f64,
    liq_short_10m: f64,
    liq_net_10m: f64,
    liq_events_10m: usize,
    vp_10m_poc: Option<f64>,
    vp_10m_position: String,
    vp_10m_delta: Option<f64>,
}

impl TapeCsvRow {
    pub(super) fn from_event_point(
        event: &AlphaLiquidityEvent,
        point: &LiquidityTapePoint,
    ) -> Self {
        let relative_sec = (point.ts.timestamp_millis() - event.signal_ts) / 1_000;
        Self {
            event_id: event.event_id.clone(),
            alpha: event.alpha.clone(),
            direction: cn_direction(event.direction).to_string(),
            signal_time: format_local_time_ms(event.signal_ts),
            point_time: format_local_time(point.ts),
            relative_sec,
            phase: if relative_sec < 0 { "pre" } else { "post" }.to_string(),
            price: point.price,
            entry_distance_bps: directional_bps(event.direction, event.entry_price, point.price),
            price_source: point.price_source.clone(),
            data_confidence: format!("{:?}", point.data_confidence),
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
            liq_long_10m: point.liq_long_10m,
            liq_short_10m: point.liq_short_10m,
            liq_net_10m: point.liq_net_10m,
            liq_events_10m: point.liq_events_10m,
            vp_10m_poc: point.vp_10m_poc,
            vp_10m_position: point.vp_10m_position.clone(),
            vp_10m_delta: point.vp_10m_delta,
        }
    }
}

pub(super) struct SummaryCsvRow {
    event_id: String,
    alpha: String,
    direction: String,
    signal_time: String,
    entry_price: f64,
    pre_points: usize,
    post_points: usize,
    first_price: Option<f64>,
    last_price: Option<f64>,
    total_move_bps: Option<f64>,
    max_favorable_bps: f64,
    max_adverse_bps: f64,
    cvd_delta_60s_start: Option<f64>,
    cvd_delta_60s_last: Option<f64>,
    cvd_delta_60s_change: Option<f64>,
    depth_start: String,
    depth_last: String,
    liq_net_10m_start: Option<f64>,
    liq_net_10m_last: Option<f64>,
    liq_net_10m_change: Option<f64>,
}

impl SummaryCsvRow {
    pub(super) fn from_event(event: &AlphaLiquidityEvent) -> Self {
        Self {
            event_id: event.event_id.clone(),
            alpha: event.alpha.clone(),
            direction: cn_direction(event.direction).to_string(),
            signal_time: format_local_time_ms(event.signal_ts),
            entry_price: event.entry_price,
            pre_points: event.pre_points,
            post_points: event.post_points,
            first_price: event.first_price,
            last_price: event.last_price,
            total_move_bps: event
                .last_price
                .map(|price| directional_bps(event.direction, event.entry_price, price)),
            max_favorable_bps: event.max_favorable_bps,
            max_adverse_bps: event.max_adverse_bps,
            cvd_delta_60s_start: event.cvd_start,
            cvd_delta_60s_last: event.cvd_last,
            cvd_delta_60s_change: match (event.cvd_start, event.cvd_last) {
                (Some(start), Some(last)) => Some(last - start),
                _ => None,
            },
            depth_start: event.depth_start.clone(),
            depth_last: event.depth_last.clone(),
            liq_net_10m_start: event.liq_net_start,
            liq_net_10m_last: event.liq_net_last,
            liq_net_10m_change: match (event.liq_net_start, event.liq_net_last) {
                (Some(start), Some(last)) => Some(last - start),
                _ => None,
            },
        }
    }
}

pub(super) struct TimeWindowCsvRow {
    event_id: String,
    alpha: String,
    direction: String,
    signal_time: String,
    window_secs: u64,
    buy_qty: f64,
    sell_qty: f64,
    net_qty: f64,
    aggressor_imbalance: f64,
    price_change_bps: Option<f64>,
    impact_efficiency: Option<f64>,
    price_volume_relation: String,
    flow_state: String,
    flow_decay_score: f64,
}

impl TimeWindowCsvRow {
    pub(super) fn from_signal_snapshot(
        event_id: &str,
        alpha: &str,
        direction: MarketDirection,
        snapshot: &LiquidityApiSnapshotV1,
    ) -> Vec<Self> {
        let payload = &snapshot.snapshot;
        let monitor = payload
            .liquidity_map
            .monitor
            .as_ref()
            .or(payload.monitor.as_ref());
        let Some(flow) = monitor.and_then(|monitor| monitor.trade_flow.as_ref()) else {
            return Vec::new();
        };

        flow.flow_windows
            .iter()
            .map(|window| Self {
                event_id: event_id.to_string(),
                alpha: alpha.to_string(),
                direction: cn_direction(direction).to_string(),
                signal_time: format_local_time(snapshot.generated_at),
                window_secs: window.window_secs,
                buy_qty: window.buy_qty,
                sell_qty: window.sell_qty,
                net_qty: window.net_qty,
                aggressor_imbalance: window.aggressor_imbalance,
                price_change_bps: window.price_change_bps,
                impact_efficiency: window.impact_efficiency,
                price_volume_relation: format!("{:?}", window.price_volume_relation),
                flow_state: format!("{:?}", flow.multi_window_flow_state),
                flow_decay_score: flow.flow_decay_score,
            })
            .collect()
    }
}

pub(super) struct ShadowQueueCsvRow {
    pub(super) event_id: String,
    pub(super) alpha: String,
    pub(super) direction: String,
    pub(super) signal_time: String,
    pub(super) point_time: String,
    pub(super) horizon_sec: i64,
    pub(super) mode: String,
    pub(super) side: String,
    pub(super) intended_price: f64,
    pub(super) remaining_queue_ahead_qty: f64,
    pub(super) filled_qty: f64,
    pub(super) fill_model: String,
    pub(super) estimated_fill_time_ms: Option<i64>,
    pub(super) fill_rate: f64,
    pub(super) missed_move_rate: f64,
    pub(super) markout_bps: Option<f64>,
    pub(super) toxic_fill: bool,
}

pub(super) fn append_tape_csv(path: &Path, row: &TapeCsvRow) -> anyhow::Result<()> {
    const HEADER: &str = "event_id,alpha,direction,signal_time,point_time,relative_sec,phase,price,entry_distance_bps,price_source,data_confidence,execution_grade,cvd_trend,cvd_delta_10s,cvd_delta_60s,flow_state,flow_decay_score,price_change_10s_bps,price_change_30s_bps,price_change_60s_bps,price_change_180s_bps,price_change_300s_bps,price_change_600s_bps,depth_pressure,max_latency_ms,orderbook_age_ms,liq_long_10m,liq_short_10m,liq_net_10m,liq_events_10m,vp_10m_poc,vp_10m_position,vp_10m_delta";
    let fields = vec![
        row.event_id.clone(),
        row.alpha.clone(),
        row.direction.clone(),
        row.signal_time.clone(),
        row.point_time.clone(),
        row.relative_sec.to_string(),
        row.phase.clone(),
        format!("{:.2}", row.price),
        format!("{:.4}", row.entry_distance_bps),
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
        format!("{:.2}", row.liq_long_10m),
        format!("{:.2}", row.liq_short_10m),
        format!("{:.2}", row.liq_net_10m),
        row.liq_events_10m.to_string(),
        optional_f64(row.vp_10m_poc),
        row.vp_10m_position.clone(),
        optional_f64(row.vp_10m_delta),
    ];
    append_csv_row(path, HEADER, &fields, CsvHeaderPolicy::WriteIfMissing)
}

pub(super) fn append_summary_csv(path: &Path, row: &SummaryCsvRow) -> anyhow::Result<()> {
    const HEADER: &str = "event_id,alpha,direction,signal_time,entry_price,pre_points,post_points,first_price,last_price,total_move_bps,max_favorable_bps,max_adverse_bps,cvd_delta_60s_start,cvd_delta_60s_last,cvd_delta_60s_change,depth_start,depth_last,liq_net_10m_start,liq_net_10m_last,liq_net_10m_change";
    let fields = vec![
        row.event_id.clone(),
        row.alpha.clone(),
        row.direction.clone(),
        row.signal_time.clone(),
        format!("{:.2}", row.entry_price),
        row.pre_points.to_string(),
        row.post_points.to_string(),
        optional_f64(row.first_price),
        optional_f64(row.last_price),
        optional_f64(row.total_move_bps),
        format!("{:.4}", row.max_favorable_bps),
        format!("{:.4}", row.max_adverse_bps),
        optional_f64(row.cvd_delta_60s_start),
        optional_f64(row.cvd_delta_60s_last),
        optional_f64(row.cvd_delta_60s_change),
        row.depth_start.clone(),
        row.depth_last.clone(),
        optional_f64(row.liq_net_10m_start),
        optional_f64(row.liq_net_10m_last),
        optional_f64(row.liq_net_10m_change),
    ];
    append_csv_row(path, HEADER, &fields, CsvHeaderPolicy::WriteIfMissing)
}

pub(super) fn append_time_window_csv(path: &Path, row: &TimeWindowCsvRow) -> anyhow::Result<()> {
    const HEADER: &str = "event_id,alpha,direction,signal_time,window_secs,buy_qty,sell_qty,net_qty,aggressor_imbalance,price_change_bps,impact_efficiency,price_volume_relation,flow_state,flow_decay_score";
    let fields = vec![
        row.event_id.clone(),
        row.alpha.clone(),
        row.direction.clone(),
        row.signal_time.clone(),
        row.window_secs.to_string(),
        format!("{:.6}", row.buy_qty),
        format!("{:.6}", row.sell_qty),
        format!("{:.6}", row.net_qty),
        format!("{:.6}", row.aggressor_imbalance),
        optional_f64(row.price_change_bps),
        optional_f64(row.impact_efficiency),
        row.price_volume_relation.clone(),
        row.flow_state.clone(),
        format!("{:.6}", row.flow_decay_score),
    ];
    append_csv_row(path, HEADER, &fields, CsvHeaderPolicy::WriteIfMissing)
}

pub(super) fn append_shadow_queue_csv(path: &Path, row: &ShadowQueueCsvRow) -> anyhow::Result<()> {
    const HEADER: &str = "event_id,alpha,direction,signal_time,point_time,horizon_sec,mode,estimated_fill_time_ms,fill_rate,missed_move_rate,markout_bps,toxic_fill,side,intended_price,remaining_queue_ahead_qty,filled_qty,fill_model";
    let fields = vec![
        row.event_id.clone(),
        row.alpha.clone(),
        row.direction.clone(),
        row.signal_time.clone(),
        row.point_time.clone(),
        row.horizon_sec.to_string(),
        row.mode.clone(),
        optional_i64(row.estimated_fill_time_ms),
        format!("{:.6}", row.fill_rate),
        format!("{:.6}", row.missed_move_rate),
        optional_f64(row.markout_bps),
        row.toxic_fill.to_string(),
        row.side.clone(),
        format!("{:.2}", row.intended_price),
        format!("{:.6}", row.remaining_queue_ahead_qty),
        format!("{:.6}", row.filled_qty),
        row.fill_model.clone(),
    ];
    append_csv_row(path, HEADER, &fields, CsvHeaderPolicy::WriteIfMissing)
}

fn optional_f64(value: Option<f64>) -> String {
    value.map(|value| format!("{value:.6}")).unwrap_or_default()
}

fn optional_i64(value: Option<i64>) -> String {
    value.map(|value| value.to_string()).unwrap_or_default()
}

pub(super) fn format_local_time_ms(ts_ms: i64) -> String {
    DateTime::<Utc>::from_timestamp_millis(ts_ms)
        .map(format_local_time)
        .unwrap_or_else(|| "未知".to_string())
}
