use chrono::{DateTime, Utc};

use crate::liquidity::{
    domain::types::{CvdTrend, DataConfidence, DepthPressure, VolumeProfilePosition},
    service::contracts::{AggTradeSnapshot, LiquidityApiSnapshotV1},
};

#[derive(Debug, Clone)]
pub(super) struct LiquidityTapePoint {
    pub(super) ts: DateTime<Utc>,
    pub(super) price: f64,
    pub(super) price_source: String,
    pub(super) data_confidence: DataConfidence,
    pub(super) execution_grade: bool,
    pub(super) cvd_trend: String,
    pub(super) cvd_delta_10s: Option<f64>,
    pub(super) cvd_delta_60s: Option<f64>,
    pub(super) flow_state: String,
    pub(super) flow_decay_score: Option<f64>,
    pub(super) price_change_10s_bps: Option<f64>,
    pub(super) price_change_30s_bps: Option<f64>,
    pub(super) price_change_60s_bps: Option<f64>,
    pub(super) price_change_180s_bps: Option<f64>,
    pub(super) price_change_300s_bps: Option<f64>,
    pub(super) price_change_600s_bps: Option<f64>,
    pub(super) depth_pressure: String,
    pub(super) max_latency_ms: Option<i64>,
    pub(super) orderbook_age_ms: Option<i64>,
    pub(super) liq_long_10m: f64,
    pub(super) liq_short_10m: f64,
    pub(super) liq_net_10m: f64,
    pub(super) liq_events_10m: usize,
    pub(super) vp_10m_poc: Option<f64>,
    pub(super) vp_10m_position: String,
    pub(super) vp_10m_delta: Option<f64>,
    pub(super) recent_agg_trades: Vec<AggTradeSnapshot>,
}

impl LiquidityTapePoint {
    pub(super) fn from_snapshot(snapshot: &LiquidityApiSnapshotV1) -> Self {
        let payload = &snapshot.snapshot;
        let monitor = payload
            .liquidity_map
            .monitor
            .as_ref()
            .or(payload.monitor.as_ref());
        let trade_flow = monitor.and_then(|monitor| monitor.trade_flow.as_ref());
        let liquidation = monitor.and_then(|monitor| monitor.liquidation_flow.as_ref());
        let vp_10m = monitor.and_then(|monitor| {
            monitor
                .volume_profiles
                .iter()
                .find(|profile| profile.window_secs == 600)
                .or_else(|| monitor.volume_profiles.first())
        });
        Self {
            ts: snapshot.generated_at,
            price: payload.liquidity_map.current_price,
            price_source: format!("{:?}", payload.liquidity_map.current_price_source),
            data_confidence: payload.data_confidence,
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
            liq_long_10m: liquidation
                .map(|flow| flow.window_10m.long_liq_usdt)
                .unwrap_or_default(),
            liq_short_10m: liquidation
                .map(|flow| flow.window_10m.short_liq_usdt)
                .unwrap_or_default(),
            liq_net_10m: liquidation
                .map(|flow| flow.window_10m.net_long_minus_short_usdt)
                .unwrap_or_default(),
            liq_events_10m: liquidation
                .map(|flow| flow.window_10m.event_count)
                .unwrap_or_default(),
            vp_10m_poc: vp_10m.and_then(|profile| profile.poc_price),
            vp_10m_position: vp_10m
                .map(|profile| format!("{:?}", profile.current_position))
                .unwrap_or_else(|| format!("{:?}", VolumeProfilePosition::Unknown)),
            vp_10m_delta: vp_10m.map(|profile| profile.delta_volume),
            recent_agg_trades: payload.recent_agg_trades.clone(),
        }
    }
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
