use std::{collections::VecDeque, path::PathBuf};

use chrono::{DateTime, Utc};
use tracing::warn;

use super::{display::cn_direction, logging::env_flag_enabled};
use crate::{
    config::Config,
    liquidity::service::contracts::LiquidityApiSnapshotV1,
    storage::{StorageRetention, rotate_compressed_if_needed},
    types::{MarketDecision, MarketDirection},
};

mod csv;
mod event;
mod point;
mod shadow_queue;

use csv::{
    SummaryCsvRow, TapeCsvRow, TimeWindowCsvRow, append_shadow_queue_csv, append_summary_csv,
    append_tape_csv, append_time_window_csv,
};
use event::AlphaLiquidityEvent;
use point::LiquidityTapePoint;
use shadow_queue::ShadowQueueEvent;

const PRE_WINDOW_MS: i64 = 5 * 60_000;
const POST_WINDOW_MS: i64 = 5 * 60_000;
const SHADOW_POST_WINDOW_MS: i64 = 10 * 60_000;
const HISTORY_RETENTION_MS: i64 = PRE_WINDOW_MS + 60_000;

#[derive(Debug, Clone)]
pub(super) struct AlphaEventLiquidityTape {
    enabled: bool,
    tape_path: PathBuf,
    summary_path: PathBuf,
    microstructure_windows_path: PathBuf,
    shadow_queue_path: PathBuf,
    retention: StorageRetention,
    history: VecDeque<LiquidityTapePoint>,
    active_events: Vec<AlphaLiquidityEvent>,
    active_shadow_events: Vec<ShadowQueueEvent>,
    storage_maintenance: Option<crate::storage::StorageMaintenance>,
    log_budget_bytes: u64,
    slo_dir: PathBuf,
}

impl AlphaEventLiquidityTape {
    #[cfg(test)]
    pub(super) fn new(config: &Config) -> Self {
        Self::new_with_storage_maintenance(config, None)
    }

    pub(super) fn new_with_storage_maintenance(
        config: &Config,
        storage_maintenance: Option<crate::storage::StorageMaintenance>,
    ) -> Self {
        Self {
            enabled: should_write_alpha_event_tape(config),
            tape_path: PathBuf::from(&config.alert.alpha_event_liquidity_tape_csv_path),
            summary_path: PathBuf::from(&config.alert.alpha_event_liquidity_summary_csv_path),
            microstructure_windows_path: PathBuf::from(
                &config.alert.microstructure_time_windows_csv_path,
            ),
            shadow_queue_path: PathBuf::from(&config.alert.shadow_queue_orders_csv_path),
            retention: StorageRetention {
                max_file_bytes: config.storage.max_file_bytes,
                max_archives: config.storage.max_archives,
            },
            history: VecDeque::new(),
            active_events: Vec::new(),
            active_shadow_events: Vec::new(),
            storage_maintenance,
            log_budget_bytes: config.storage.research_budget_bytes.saturating_mul(3) / 4,
            slo_dir: PathBuf::from(&config.slo.artifacts_dir),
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
        let mut shadow_rows = Vec::new();
        for event in &mut self.active_shadow_events {
            if event.contains(point.ts) {
                shadow_rows.extend(event.observe(&point));
            }
        }
        for row in tape_rows {
            self.append_then_schedule(&self.tape_path, || append_tape_csv(&self.tape_path, &row));
        }
        for row in shadow_rows {
            self.append_then_schedule(&self.shadow_queue_path, || {
                append_shadow_queue_csv(&self.shadow_queue_path, &row)
            });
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
        if let Some(snapshot) = decision.liquidity_context.as_ref() {
            for row in TimeWindowCsvRow::from_signal_snapshot(
                &event_id,
                &alpha.signal.rule_label,
                alpha.signal.direction,
                snapshot,
            ) {
                self.append_then_schedule(&self.microstructure_windows_path, || {
                    append_time_window_csv(&self.microstructure_windows_path, &row)
                });
            }
        }
        let shadow_event = ShadowQueueEvent::new(
            event_id.clone(),
            alpha.signal.rule_label.clone(),
            alpha.signal.direction,
            signal_ts,
            entry_price,
        );
        for row in shadow_event.initial_rows() {
            self.append_then_schedule(&self.shadow_queue_path, || {
                append_shadow_queue_csv(&self.shadow_queue_path, &row)
            });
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
            self.append_then_schedule(&self.tape_path, || append_tape_csv(&self.tape_path, &row));
        }
        self.active_events.push(event);
        self.active_shadow_events.push(shadow_event);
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
        self.active_shadow_events
            .retain(|event| now_ts < event.end_ts);
        for event in completed {
            let row = SummaryCsvRow::from_event(&event);
            self.append_then_schedule(&self.summary_path, || {
                append_summary_csv(&self.summary_path, &row)
            });
        }
    }

    fn append_then_schedule<F>(&self, path: &std::path::Path, append: F)
    where
        F: FnOnce() -> anyhow::Result<()>,
    {
        if let Err(err) = append() {
            warn!(
                "failed to append managed research log {}: {err:#}",
                path.display()
            );
            return;
        }
        self.schedule_storage_maintenance(path);
    }

    fn schedule_storage_maintenance(&self, path: &std::path::Path) {
        if let Some(maintenance) = &self.storage_maintenance {
            let budget_root = path
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("."));
            maintenance.enqueue(
                path.to_path_buf(),
                self.retention,
                budget_root,
                self.log_budget_bytes,
                vec![
                    self.tape_path.clone(),
                    self.summary_path.clone(),
                    self.microstructure_windows_path.clone(),
                    self.shadow_queue_path.clone(),
                ],
                self.slo_dir.clone(),
            );
            return;
        }
        if let Err(err) = rotate_compressed_if_needed(path, self.retention) {
            warn!(
                "failed to rotate managed research log {}: {err:#}",
                path.display()
            );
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        alpha::{AlphaDecision, AlphaExpectancyGrade, AlphaPositionPlan, AlphaRuleId, AlphaSignal},
        liquidity::{
            domain::types::{
                CvdTrend, DataConfidence, DepthPressure, FlowWindowSummary, LiquidityMap,
                LiquidityStatus, MonitorSnapshot, OrderBookStatus, PriceVolumeRelation,
                TradeFlowSummary, TradeWindowFlow,
            },
            microstructure::classify_multi_window_flow,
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
        tape.microstructure_windows_path =
            PathBuf::from(format!("/tmp/microstructure_time_windows_{suffix}.csv"));
        tape.shadow_queue_path = PathBuf::from(format!("/tmp/shadow_queue_orders_{suffix}.csv"));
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
        let window_csv = std::fs::read_to_string(&tape.microstructure_windows_path).unwrap();
        let shadow_csv = std::fs::read_to_string(&tape.shadow_queue_path).unwrap();
        assert!(tape_csv.contains("relative_sec,phase"));
        assert!(tape_csv.contains("flow_state,flow_decay_score"));
        assert!(tape_csv.contains(",pre,"));
        assert!(tape_csv.contains(",post,"));
        assert!(summary_csv.contains("pre_points,post_points"));
        assert!(summary_csv.contains("2,1"));
        assert!(window_csv.contains("window_secs,buy_qty,sell_qty"));
        assert!(window_csv.contains("ValidContinuation"));
        assert!(shadow_csv.contains("mode,estimated_fill_time_ms,fill_rate"));
        assert!(shadow_csv.contains("TakerBaseline"));
        assert!(shadow_csv.contains("QueueJoin"));
        assert!(shadow_csv.contains("QueueImprove"));
        assert!(shadow_csv.contains("Passive"));
        assert!(shadow_csv.contains("markout_bps"));
        assert!(shadow_csv.contains("remaining_queue_ahead_qty,filled_qty,fill_model"));
        assert!(shadow_csv.contains("AggTradeQueue"));
        assert!(shadow_csv.contains("ImmediateBaseline"));
    }

    #[tokio::test]
    async fn event_tape_schedules_rotation_on_background_storage_maintenance() {
        let root = std::env::temp_dir().join(format!(
            "alpha-event-maintenance-{}-{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        std::fs::create_dir_all(&root).expect("create test root");
        let mut config = Config::default();
        config.alert.alpha_event_liquidity_tape_csv_path =
            root.join("tape.csv").to_string_lossy().into_owned();
        config.alert.alpha_event_liquidity_summary_csv_path =
            root.join("summary.csv").to_string_lossy().into_owned();
        config.alert.microstructure_time_windows_csv_path =
            root.join("windows.csv").to_string_lossy().into_owned();
        config.alert.shadow_queue_orders_csv_path =
            root.join("shadow.csv").to_string_lossy().into_owned();
        config.storage.max_file_bytes = 1;
        config.storage.max_archives = 2;
        config.storage.research_budget_bytes = 10_000_000;
        config.slo.artifacts_dir = root.join("slo").to_string_lossy().into_owned();

        let (maintenance, worker) = crate::storage::StorageMaintenance::start(8);
        let mut tape = AlphaEventLiquidityTape::new_with_storage_maintenance(
            &config,
            Some(maintenance.clone()),
        );
        let signal_time = Utc::now();
        tape.observe_snapshot(&snapshot_at(
            signal_time - chrono::Duration::minutes(1),
            100.5,
        ));
        tape.on_alpha_signal(&decision_at(signal_time, 100.0));
        drop(tape);
        drop(maintenance);
        worker.await.expect("storage maintenance worker");

        assert!(root.join("tape.csv.1.gz").exists());
        assert!(!root.join("tape.csv.1").exists());
        std::fs::remove_dir_all(root).expect("remove test root");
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
                    min_liquidity_score: 60,
                    matched: true,
                    reasons: Vec::new(),
                },
                liquidity: None,
                plan: Some(AlphaPositionPlan {
                    entry_price,
                    entry_zone_low: entry_price - 1.0,
                    entry_zone_high: entry_price + 1.0,
                }),
                shadow_only: true,
                execution_allowed: false,
                blockers: Vec::new(),
            }),
            alpha_candidates: Vec::new(),
            alpha_window_event: None,
            alpha_triggered_now: Vec::new(),
            market_structure_context: None,
            liquidity_context: Some(snapshot_at(time, entry_price)),
            features: FeatureSnapshot {
                ts: time.timestamp_millis(),
                ..FeatureSnapshot::default()
            },
        }
    }

    fn snapshot_at(time: DateTime<Utc>, price: f64) -> LiquidityApiSnapshotV1 {
        let flow_windows = vec![
            FlowWindowSummary::new(10, 1.0, 20.0, 5.0, Some(2.0)),
            FlowWindowSummary::new(30, 0.85, 60.0, 15.0, Some(4.0)),
            FlowWindowSummary::new(60, 0.70, 100.0, 25.0, Some(7.0)),
            FlowWindowSummary::new(180, 0.45, 260.0, 80.0, Some(12.0)),
            FlowWindowSummary::new(300, 0.30, 410.0, 160.0, Some(16.0)),
            FlowWindowSummary::new(600, 0.20, 780.0, 340.0, Some(22.0)),
        ];
        let flow_profile = classify_multi_window_flow(flow_windows);
        let monitor = MonitorSnapshot {
            data_confidence: DataConfidence::High,
            orderbook_age_ms: Some(20),
            trade_flow: Some(TradeFlowSummary {
                price_change_10s_bps: Some(2.0),
                price_change_60s_bps: Some(7.0),
                realized_volatility_60s_bps: None,
                realized_volatility_180s_bps: None,
                realized_volatility_600s_bps: None,
                realized_volatility: Default::default(),
                window_10s: TradeWindowFlow {
                    aggressive_buy_qty: 20.0,
                    aggressive_sell_qty: 5.0,
                    net_qty: 15.0,
                },
                window_60s: TradeWindowFlow {
                    aggressive_buy_qty: 100.0,
                    aggressive_sell_qty: 25.0,
                    net_qty: 75.0,
                },
                cvd_delta_10s: 15.0,
                cvd_delta_60s: 75.0,
                cvd_trend: CvdTrend::Up,
                price_volume_relation: PriceVolumeRelation::Consistent,
                flow_windows: flow_profile.windows,
                flow_decay_score: flow_profile.flow_decay_score,
                multi_window_flow_state: flow_profile.state,
            }),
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
            agg_trade_transport: None,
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
                closed_kline_health: Default::default(),
                recent_agg_trades: Vec::new(),
                depth_behavior: None,
                depth_behavior_health: Default::default(),
                open_interest: crate::open_interest::OpenInterestSnapshotV1::default(),
                ten_minute_pricing: None,
                signal_age_ms: Some(0),
                is_execution_grade: true,
            },
        }
    }
}
