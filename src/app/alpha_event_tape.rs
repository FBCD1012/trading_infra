use std::{
    collections::VecDeque,
    fs::OpenOptions,
    io::Write,
    path::{Path, PathBuf},
};

use anyhow::Context;
use chrono::{DateTime, Utc};

use super::{
    display::{cn_direction, format_local_time},
    logging::env_flag_enabled,
};
use crate::{
    config::Config,
    liquidity::{
        domain::types::{CvdTrend, DataConfidence, DepthPressure, VolumeProfilePosition},
        service::contracts::LiquidityApiSnapshotV1,
    },
    types::{MarketDecision, MarketDirection},
};

const PRE_WINDOW_MS: i64 = 5 * 60_000;
const POST_WINDOW_MS: i64 = 5 * 60_000;
const HISTORY_RETENTION_MS: i64 = PRE_WINDOW_MS + 60_000;

#[derive(Debug, Clone)]
pub(super) struct AlphaEventLiquidityTape {
    enabled: bool,
    tape_path: PathBuf,
    summary_path: PathBuf,
    history: VecDeque<LiquidityTapePoint>,
    active_events: Vec<AlphaLiquidityEvent>,
}

#[derive(Debug, Clone)]
struct AlphaLiquidityEvent {
    event_id: String,
    signal_ts: i64,
    end_ts: i64,
    alpha: String,
    direction: MarketDirection,
    entry_price: f64,
    pre_points: usize,
    post_points: usize,
    first_price: Option<f64>,
    last_price: Option<f64>,
    max_favorable_bps: f64,
    max_adverse_bps: f64,
    cvd_start: Option<f64>,
    cvd_last: Option<f64>,
    depth_start: String,
    depth_last: String,
    liq_net_start: Option<f64>,
    liq_net_last: Option<f64>,
}

#[derive(Debug, Clone)]
struct LiquidityTapePoint {
    ts: DateTime<Utc>,
    price: f64,
    price_source: String,
    data_confidence: DataConfidence,
    execution_grade: bool,
    cvd_trend: String,
    cvd_delta_60s: Option<f64>,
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

impl AlphaEventLiquidityTape {
    pub(super) fn new(config: &Config) -> Self {
        Self {
            enabled: should_write_alpha_event_tape(config),
            tape_path: PathBuf::from(&config.alert.alpha_event_liquidity_tape_csv_path),
            summary_path: PathBuf::from(&config.alert.alpha_event_liquidity_summary_csv_path),
            history: VecDeque::new(),
            active_events: Vec::new(),
        }
    }

    pub(super) fn observe_snapshot(&mut self, snapshot: &LiquidityApiSnapshotV1) {
        if !self.enabled {
            return;
        }
        let point = LiquidityTapePoint::from_snapshot(snapshot);
        self.prune_history(point.ts.timestamp_millis());
        self.history.push_back(point.clone());
        let mut tape_rows = Vec::new();
        for event in &mut self.active_events {
            if event.contains(point.ts) {
                event.observe(&point);
                tape_rows.push(TapeCsvRow::from_event_point(event, &point));
            }
        }
        for row in tape_rows {
            let _ = append_tape_csv(&self.tape_path, &row);
        }
        self.flush_completed(Utc::now());
    }

    pub(super) fn on_alpha_signal(&mut self, decision: &MarketDecision) {
        if !self.enabled {
            return;
        }
        let Some(alpha) = decision.alpha_decision.as_ref() else {
            return;
        };
        let entry_price = alpha
            .plan
            .as_ref()
            .map(|plan| plan.entry_price)
            .unwrap_or_else(|| {
                decision
                    .liquidity_context
                    .as_ref()
                    .map(|snapshot| snapshot.snapshot.liquidity_map.current_price)
                    .unwrap_or_default()
            });
        if entry_price <= 0.0 {
            return;
        }
        let signal_ts = decision
            .liquidity_context
            .as_ref()
            .map(|snapshot| snapshot.generated_at.timestamp_millis())
            .unwrap_or(decision.ts);
        let event_id = format!(
            "{}:{}:{}",
            signal_ts,
            alpha.signal.rule_label,
            cn_direction(alpha.signal.direction)
        );
        if self
            .active_events
            .iter()
            .any(|event| event.event_id == event_id)
        {
            return;
        }
        let mut event = AlphaLiquidityEvent::new(
            event_id,
            signal_ts,
            alpha.signal.rule_label.clone(),
            alpha.signal.direction,
            entry_price,
        );
        let pre_points = self
            .history
            .iter()
            .filter(|point| event.contains(point.ts))
            .cloned()
            .collect::<Vec<_>>();
        let pre_rows = pre_points
            .iter()
            .map(|point| {
                event.observe(point);
                TapeCsvRow::from_event_point(&event, point)
            })
            .collect::<Vec<_>>();
        for row in pre_rows {
            let _ = append_tape_csv(&self.tape_path, &row);
        }
        self.active_events.push(event);
    }

    pub(super) fn flush_completed(&mut self, now: DateTime<Utc>) {
        if !self.enabled {
            return;
        }
        let now_ts = now.timestamp_millis();
        let mut active = Vec::with_capacity(self.active_events.len());
        let mut completed = Vec::new();
        for event in self.active_events.drain(..) {
            if now_ts >= event.end_ts {
                completed.push(event);
            } else {
                active.push(event);
            }
        }
        self.active_events = active;
        for event in completed {
            let _ = append_summary_csv(&self.summary_path, &SummaryCsvRow::from_event(&event));
        }
    }

    fn prune_history(&mut self, now_ts: i64) {
        while self
            .history
            .front()
            .is_some_and(|point| now_ts - point.ts.timestamp_millis() > HISTORY_RETENTION_MS)
        {
            self.history.pop_front();
        }
    }
}

impl AlphaLiquidityEvent {
    fn new(
        event_id: String,
        signal_ts: i64,
        alpha: String,
        direction: MarketDirection,
        entry_price: f64,
    ) -> Self {
        Self {
            event_id,
            signal_ts,
            end_ts: signal_ts + POST_WINDOW_MS,
            alpha,
            direction,
            entry_price,
            pre_points: 0,
            post_points: 0,
            first_price: None,
            last_price: None,
            max_favorable_bps: 0.0,
            max_adverse_bps: 0.0,
            cvd_start: None,
            cvd_last: None,
            depth_start: "-".to_string(),
            depth_last: "-".to_string(),
            liq_net_start: None,
            liq_net_last: None,
        }
    }

    fn contains(&self, ts: DateTime<Utc>) -> bool {
        let ts = ts.timestamp_millis();
        ts >= self.signal_ts - PRE_WINDOW_MS && ts <= self.end_ts
    }

    fn observe(&mut self, point: &LiquidityTapePoint) {
        if point.ts.timestamp_millis() < self.signal_ts {
            self.pre_points += 1;
        } else {
            self.post_points += 1;
        }
        if self.first_price.is_none() {
            self.first_price = Some(point.price);
            self.cvd_start = point.cvd_delta_60s;
            self.depth_start = point.depth_pressure.clone();
            self.liq_net_start = Some(point.liq_net_10m);
        }
        self.last_price = Some(point.price);
        self.cvd_last = point.cvd_delta_60s;
        self.depth_last = point.depth_pressure.clone();
        self.liq_net_last = Some(point.liq_net_10m);
        let directional_bps = directional_bps(self.direction, self.entry_price, point.price);
        self.max_favorable_bps = self.max_favorable_bps.max(directional_bps);
        self.max_adverse_bps = self.max_adverse_bps.min(directional_bps);
    }
}

impl LiquidityTapePoint {
    fn from_snapshot(snapshot: &LiquidityApiSnapshotV1) -> Self {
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
            cvd_delta_60s: trade_flow.map(|flow| flow.cvd_delta_60s),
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
        }
    }
}

struct TapeCsvRow {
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
    cvd_delta_60s: Option<f64>,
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
    fn from_event_point(event: &AlphaLiquidityEvent, point: &LiquidityTapePoint) -> Self {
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
            cvd_delta_60s: point.cvd_delta_60s,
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

struct SummaryCsvRow {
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
    fn from_event(event: &AlphaLiquidityEvent) -> Self {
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

fn should_write_alpha_event_tape(config: &Config) -> bool {
    !env_flag_enabled("DISABLE_ALPHA_EVENT_TAPE")
        && !config
            .alert
            .alpha_event_liquidity_tape_csv_path
            .trim()
            .is_empty()
        && !config
            .alert
            .alpha_event_liquidity_summary_csv_path
            .trim()
            .is_empty()
}

fn directional_bps(direction: MarketDirection, entry_price: f64, price: f64) -> f64 {
    if entry_price <= 0.0 {
        return 0.0;
    }
    let raw = price / entry_price - 1.0;
    match direction {
        MarketDirection::Long => raw * 10_000.0,
        MarketDirection::Short => -raw * 10_000.0,
        MarketDirection::Range => 0.0,
    }
}

fn append_tape_csv(path: &Path, row: &TapeCsvRow) -> anyhow::Result<()> {
    const HEADER: &str = "event_id,alpha,direction,signal_time,point_time,relative_sec,phase,price,entry_distance_bps,price_source,data_confidence,execution_grade,cvd_trend,cvd_delta_60s,depth_pressure,max_latency_ms,orderbook_age_ms,liq_long_10m,liq_short_10m,liq_net_10m,liq_events_10m,vp_10m_poc,vp_10m_position,vp_10m_delta";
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
        optional_f64(row.cvd_delta_60s),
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
    append_csv_line(path, HEADER, &fields)
}

fn append_summary_csv(path: &Path, row: &SummaryCsvRow) -> anyhow::Result<()> {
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
    append_csv_line(path, HEADER, &fields)
}

fn append_csv_line(path: &Path, header: &str, fields: &[String]) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    let needs_header = path.metadata().map(|meta| meta.len() == 0).unwrap_or(true);
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .with_context(|| format!("failed to open {}", path.display()))?;
    if needs_header {
        writeln!(file, "{header}")?;
    }
    writeln!(
        file,
        "{}",
        fields
            .iter()
            .map(|field| csv_escape(field))
            .collect::<Vec<_>>()
            .join(",")
    )?;
    Ok(())
}

fn optional_f64(value: Option<f64>) -> String {
    value.map(|value| format!("{value:.6}")).unwrap_or_default()
}

fn optional_i64(value: Option<i64>) -> String {
    value.map(|value| value.to_string()).unwrap_or_default()
}

fn format_local_time_ms(ts_ms: i64) -> String {
    DateTime::<Utc>::from_timestamp_millis(ts_ms)
        .map(format_local_time)
        .unwrap_or_else(|| "未知".to_string())
}

fn csv_escape(value: &str) -> String {
    if value.contains(',') || value.contains('"') || value.contains('\n') {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        alpha::{AlphaDecision, AlphaExpectancyGrade, AlphaPositionPlan, AlphaRuleId, AlphaSignal},
        liquidity::{
            domain::types::{LiquidityMap, LiquidityStatus, MonitorSnapshot, OrderBookStatus},
            service::contracts::{
                HighSignalDisplayMode, LiquidityLatencySnapshot, LiquiditySnapshotPayloadV1,
                MarketClockSnapshot,
            },
        },
        types::{
            AlertSeverity, DataHealth, FeatureSnapshot, MarketAdvice, MarketGrade, MarketState,
            OiState,
        },
    };

    #[test]
    fn event_tape_records_pre_and_post_liquidity_points() {
        let mut config = Config::default();
        let suffix = Utc::now().timestamp_nanos_opt().unwrap_or_default();
        config.alert.alpha_event_liquidity_tape_csv_path =
            format!("/tmp/alpha_event_tape_{suffix}.csv");
        config.alert.alpha_event_liquidity_summary_csv_path =
            format!("/tmp/alpha_event_summary_{suffix}.csv");
        let mut tape = AlphaEventLiquidityTape::new(&config);
        let signal_time = Utc::now();
        tape.observe_snapshot(&snapshot_at(
            signal_time - chrono::Duration::minutes(4),
            101.0,
        ));
        tape.observe_snapshot(&snapshot_at(
            signal_time - chrono::Duration::minutes(1),
            100.5,
        ));
        tape.on_alpha_signal(&decision_at(signal_time, 100.0));
        tape.observe_snapshot(&snapshot_at(
            signal_time + chrono::Duration::minutes(1),
            99.5,
        ));
        tape.flush_completed(signal_time + chrono::Duration::minutes(6));

        let tape_csv =
            std::fs::read_to_string(&config.alert.alpha_event_liquidity_tape_csv_path).unwrap();
        let summary_csv =
            std::fs::read_to_string(&config.alert.alpha_event_liquidity_summary_csv_path).unwrap();
        assert!(tape_csv.contains("relative_sec,phase"));
        assert!(tape_csv.contains(",pre,"));
        assert!(tape_csv.contains(",post,"));
        assert!(summary_csv.contains("pre_points,post_points"));
        assert!(summary_csv.contains("2,1"));
    }

    fn decision_at(time: DateTime<Utc>, entry_price: f64) -> MarketDecision {
        MarketDecision {
            ts: time.timestamp_millis(),
            window_start: time.timestamp_millis(),
            scan_minute: 3,
            data_health: DataHealth::Ready,
            grade: MarketGrade::A,
            state: MarketState::TrendDown,
            direction: MarketDirection::Short,
            advice: MarketAdvice::NoTrade,
            severity: AlertSeverity::Warning,
            score: 85,
            oi_state: OiState::Healthy,
            reasons: Vec::new(),
            alpha_decision: Some(AlphaDecision {
                signal: AlphaSignal {
                    rule_id: AlphaRuleId::R2sHq,
                    rule_label: AlphaRuleId::R2sHq.label().to_string(),
                    direction: MarketDirection::Short,
                    score: 88,
                    expectancy_grade: AlphaExpectancyGrade::A,
                    win_rate: 0.7,
                    expectancy_r: 0.28,
                    risk_bps: 8.0,
                    payout_r: 0.8,
                    max_hold_minutes: 5,
                    min_liquidity_score: 60,
                    matched: true,
                    reasons: Vec::new(),
                },
                liquidity: None,
                plan: Some(AlphaPositionPlan {
                    entry_price,
                    entry_zone_low: entry_price - 1.0,
                    entry_zone_high: entry_price + 1.0,
                    stop_loss: entry_price + 10.0,
                    take_profit: entry_price - 8.0,
                    max_hold_minutes: 5,
                }),
                shadow_only: true,
                execution_allowed: false,
                blockers: Vec::new(),
            }),
            alpha_candidates: Vec::new(),
            market_structure_context: None,
            liquidity_context: Some(snapshot_at(time, entry_price)),
            features: FeatureSnapshot {
                ts: time.timestamp_millis(),
                ..FeatureSnapshot::default()
            },
        }
    }

    fn snapshot_at(time: DateTime<Utc>, price: f64) -> LiquidityApiSnapshotV1 {
        let monitor = MonitorSnapshot {
            data_confidence: DataConfidence::High,
            orderbook_age_ms: Some(20),
            trade_flow: None,
            tick_volume_profile: None,
            volume_profiles: Vec::new(),
            liquidation_flow: None,
            estimated_liquidation_map: None,
            retail_crowding: None,
            depth_bands: Vec::new(),
            depth_pressure: DepthPressure::SellStrengthening,
            wall_events: Vec::new(),
        };
        let map = LiquidityMap {
            status: LiquidityStatus::Ready,
            orderbook_status: OrderBookStatus::Ready,
            current_price: price,
            current_price_source: crate::liquidity::domain::types::CurrentPriceSource::AggTradeLast,
            range_high: None,
            range_low: None,
            window_open: price,
            window_high: None,
            window_low: None,
            orderbook_summary: None,
            above: Vec::new(),
            below: Vec::new(),
            structure_profiles: Vec::new(),
            monitor: Some(monitor.clone()),
        };
        LiquidityApiSnapshotV1 {
            schema_version: "v1".to_string(),
            generated_at: time,
            symbol: "BTCUSDT".to_string(),
            refresh_ms: 500,
            snapshot: LiquiditySnapshotPayloadV1 {
                liquidity_map: map,
                monitor: Some(monitor),
                high_signal: None,
                pinned_high_signal: None,
                high_signal_display_mode: HighSignalDisplayMode::None,
                orderbook_status: OrderBookStatus::Ready,
                data_confidence: DataConfidence::High,
                latency: LiquidityLatencySnapshot {
                    depth: None,
                    agg_trade: None,
                    book_ticker: None,
                    freshest: None,
                    max_total_latency_ms: Some(50),
                    max_orderbook_age_ms: Some(20),
                    is_execution_grade: true,
                },
                market_clock: MarketClockSnapshot {
                    latest_exchange_event_time: Some(time),
                    latest_transaction_time: Some(time),
                    latest_local_received_at: Some(time),
                    engine_processed_at: time,
                    emitted_at: time,
                },
                signal_age_ms: Some(0),
                is_execution_grade: true,
            },
        }
    }
}
