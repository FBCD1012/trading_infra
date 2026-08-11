#![allow(unused_imports)]

pub(super) use super::super::paper::{
    disabled_pending_alpha_paper_settlements_path, pending_alpha_paper_settlements_path,
};
pub(super) use super::super::retail_crowding;
pub(super) use super::super::retail_crowding::{
    RetailCrowdingDisplayEvent, RetailCrowdingDisplayTracker,
};
pub(super) use super::super::{
    AlphaEventLiquidityTape, AlphaPaperSettlementCsvRow, App, RuntimeRecorder, WarmupStatus,
    alpha_paper_outcome, alpha_paper_registration_blockers, alpha_registration_freshness_blockers,
    append_alpha_paper_settlement_csv, append_polymarket_status_cn, append_warmup_progress_reason,
    apply_liquidity_snapshot_to_decision, apply_realtime_fallback_snapshot_to_decision,
    closed_recent_seed, concise_error, due_scan_key, fetch_open_interest_with_retries,
    format_alpha_paper_terminal_settlement, format_estimated_liquidation_map_compact,
    format_legacy_scan_decision_cn, format_pending_alpha_paper_restore_summary,
    format_quiet_runtime_startup, format_quiet_settlement_startup_summary,
    format_quiet_startup_summary, format_retail_crowding_event_compact, format_scan_decision_cn,
    format_scan_reasons, format_stable_retail_crowding_compact, format_strategy_heartbeat_cn,
    futures_1m_warmup_required, high_confidence_snapshot_can_feed_strategy, initialize_live_window,
    liquidity_readiness_diagnostics, liquidity_readiness_diagnostics_with_decision,
    liquidity_snapshot_can_feed_strategy, load_pending_alpha_paper_settlements,
    mark_waiting_for_high_confidence, market_stream_reconnect_delay_for_attempt,
    market_stream_urls, microstructure_samples, push_closed_candle,
    quiet_heartbeat_first_tick_delay_secs, quiet_heartbeat_interval_secs, quiet_ticks_enabled,
    realtime_alpha_fallback_interval_ms, should_emit_realtime_display, spot_1m_warmup_required,
    style_terminal_pulse, update_live_window_realtime_price, wait_for_high_confidence_snapshot,
};
pub(super) use crate::{
    buffer::rolling::RollingBuffer,
    config::Config,
    exchange::binance_rest::BinanceRestClient,
    liquidity::{
        domain::types::{
            AbsorptionSignal, CurrentPriceSource, DataConfidence, DepthPressure, LiquidityMap,
            LiquiditySide, LiquidityStatus, MonitorSnapshot, OrderBookStatus, SpoofRisk,
            WallEventSummary, WallQuality,
        },
        service::contracts::{
            FeedLatencySnapshot, HighSignalDisplayMode, LiquidityApiSnapshotV1, LiquidityFeedKind,
            LiquidityLatencySnapshot, LiquiditySnapshotPayloadV1, MarketClockSnapshot,
        },
    },
    state::classifier::HealthStatus,
    state::classifier::HysteresisState,
    strategy::liquidity_link::StrategyLiquidityLink,
    types::{
        AlertSeverity, Candle, DataHealth, FeatureSnapshot, FundingPoint, KlineStructureBias,
        KlineStructureSetup, KlineStructureSnapshot, LiveWindowState, MarketAdvice, MarketDecision,
        MarketDirection, MarketGrade, MarketRegime, MarketRegimeSnapshot, MarketState, OiPoint,
        OiState,
    },
};
pub(super) use anyhow::Context as _;
pub(super) use chrono::{TimeZone, Utc};
pub(super) use std::collections::VecDeque;
pub(super) use std::fs;
pub(super) use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
pub(super) use std::time::Duration;

static TEST_STORAGE_SEQUENCE: AtomicUsize = AtomicUsize::new(0);

pub(super) fn isolated_test_config(test_name: &str) -> Config {
    let sequence = TEST_STORAGE_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!(
        "trading_system_tests_{}_{}_{}",
        std::process::id(),
        test_name,
        sequence
    ));
    let output = |relative: &str| root.join(relative).to_string_lossy().into_owned();
    let mut config = Config::default();

    config.governance.state_path = output("artifacts/governance/state.json");
    config.settlement.database_path = output("logs/settlement_control_v1.sqlite3");
    config.replay.raw_dir = output("logs/replay/raw");
    config.replay.strategy_dir = output("logs/replay/strategy");
    config.slo.artifacts_dir = output("artifacts/slo");
    config.risk_reporting.artifacts_dir = output("artifacts/risk_reports");
    config.daily_report.artifacts_dir = output("artifacts/daily_reports");
    config.research_outputs.artifacts_dir = output("artifacts/research_runs");
    config.research_outputs.alpha_context_edge_report_template =
        output("artifacts/research_runs/alpha_strategy_test_{timestamp}.json");
    config.research_outputs.microstructure_edge_report_template =
        output("artifacts/research_runs/microstructure_edge_{timestamp}.json");
    config.research_outputs.three_state_backtest_report_template =
        output("artifacts/research_runs/three_state_backtest_{timestamp}.json.gz");
    config.research_outputs.ten_minute_pricing_report_template =
        output("artifacts/research_runs/ten_minute_pricing_{timestamp}.json.gz");
    config.research_outputs.forward_edge_report_template = output(
        "artifacts/research_runs/microstructure_edge_forward_{window_start}_{window_end}.json",
    );
    config.research_outputs.forward_edge_state_path =
        output("artifacts/research_runs/microstructure_edge_forward.state");
    config.liquidity.wall_state_path = output("logs/liquidity_wall_state.json");
    config.alert.decision_log_path = output("logs/decisions.jsonl");
    config.alert.liquidity_readiness_log_path = output("logs/liquidity_readiness.jsonl");
    config.alert.alpha_shadow_log_path = output("logs/alpha_shadow.jsonl");
    config.alert.alpha_context_markouts_csv_path = output("logs/alpha_context_markouts_v4.csv");
    config.alert.alpha_paper_settlement_csv_path =
        output("logs/alpha_paper_settlements_microstructure_v4.csv");
    config.alert.alpha_event_liquidity_tape_csv_path =
        output("logs/alpha_event_liquidity_tape_microstructure_v2.csv");
    config.alert.alpha_event_liquidity_summary_csv_path =
        output("logs/alpha_event_liquidity_summary_microstructure_v2.csv");
    config.alert.microstructure_time_windows_csv_path =
        output("logs/microstructure_time_windows_v2.csv");
    config.alert.depth_delta_tape_csv_path = output("logs/depth_delta_tape_v3.csv");
    config.alert.shadow_queue_orders_csv_path = output("logs/shadow_queue_orders_v3.csv");
    config.alert.microstructure_state_samples_csv_path =
        output("logs/microstructure_state_samples_v4.csv");
    config.alert.depth_behavior_windows_csv_path = output("logs/depth_behavior_windows_v3.csv");
    config.alert.microstructure_markouts_csv_path = output("logs/microstructure_markouts_v4.csv");
    config.cross_market_probability.enabled = false;
    config.cross_market_probability.signals_csv_path =
        output("logs/cross_market_probability_signals_v4.csv");
    config.cross_market_probability.pending_path =
        output("logs/cross_market_probability_pending_v1.json");
    config.polymarket.latest_quotes_path = output("logs/polymarket_probability_quotes_v1.json");
    config.polymarket.resolved_assets_path = output("logs/polymarket_probability_assets_v1.json");
    config.ten_minute_pricing.samples_path = output("logs/ten_minute_pricing_samples_v1.csv");
    config.ten_minute_pricing.markouts_path = output("logs/ten_minute_pricing_markouts_v1.csv");
    config.ten_minute_pricing.pending_path = output("logs/ten_minute_pricing_pending_v1.json");
    config.ten_minute_m0_probability.internal_model_path =
        output("logs/ten_minute_m0_internal_model_v1.json");
    config.ten_minute_m0_probability.poly_model_path =
        output("logs/ten_minute_m0_poly_challenger_v1.json");
    config.ten_minute_m0_probability.validation_state_path =
        output("logs/ten_minute_m0_validation_v1.json");
    config.ten_minute_m0_probability.predictions_path =
        output("logs/ten_minute_m0_predictions_v1.csv");
    config.ten_minute_m0_probability.runtime_state_path =
        output("logs/ten_minute_m0_runtime_v1.json");
    config.poly_two_leg_research.samples_path = output("logs/poly_two_leg_samples_v2.csv");
    config.poly_two_leg_research.markouts_path = output("logs/poly_two_leg_markouts_v2.csv");
    config.poly_two_leg_research.pending_path = output("logs/poly_two_leg_pending_v2.json");
    config
}

pub(super) fn candle(open_time: i64, open: f64, close: f64) -> Candle {
    Candle {
        open_time,
        close_time: open_time + 60_000,
        open,
        high: open.max(close),
        low: open.min(close),
        close,
        volume: 1.0,
        is_closed: true,
    }
}

pub(super) fn candle_with_close_time(open_time: i64, close_time: i64) -> Candle {
    Candle {
        open_time,
        close_time,
        open: 100.0,
        high: 101.0,
        low: 99.0,
        close: 100.5,
        volume: 1.0,
        is_closed: true,
    }
}

pub(super) fn feed_latency(feed: LiquidityFeedKind) -> FeedLatencySnapshot {
    let now = Utc::now();
    FeedLatencySnapshot {
        feed,
        exchange_event_time: Some(now),
        transaction_time: Some(now),
        local_received_at: Some(now),
        engine_processed_at: now,
        emitted_at: now,
        feed_latency_ms: Some(0),
        engine_latency_ms: Some(0),
        total_latency_ms: Some(50),
    }
}

pub(super) fn format_legacy_decision_cn_for_test(decision: &MarketDecision) -> String {
    let reasons = format_scan_reasons(decision, decision.grade.shows_key_levels());
    format_legacy_scan_decision_cn(decision, &reasons)
}

pub(super) fn confirmed_wall(price: f64, side: LiquiditySide) -> WallEventSummary {
    WallEventSummary {
        price,
        side,
        notional_usdt: 12_000_000.0,
        persistence_secs: 35,
        reliable: true,
        quality: WallQuality::Absorbing,
        spoof_risk: SpoofRisk::Low,
        absorption_signal: AbsorptionSignal::Strong,
        spoof_score: 0,
        absorption_score: 80,
        trade_confirmation_qty: 20.0,
        refill_ratio: 0.8,
        reasons: vec!["confirmed wall".to_string()],
    }
}

pub(super) fn high_confidence_liquidity_snapshot_with_entry() -> LiquidityApiSnapshotV1 {
    high_confidence_liquidity_snapshot_with_entry_at(99_120.0)
}

pub(super) fn high_confidence_liquidity_snapshot_with_entry_at(
    current_price: f64,
) -> LiquidityApiSnapshotV1 {
    let now = Utc::now();
    let map = LiquidityMap {
        status: LiquidityStatus::Ready,
        orderbook_status: OrderBookStatus::Ready,
        current_price,
        current_price_source: CurrentPriceSource::AggTradeLast,
        range_high: Some(99_700.0),
        range_low: Some(99_000.0),
        window_open: 99_500.0,
        window_high: Some(99_700.0),
        window_low: Some(99_000.0),
        orderbook_summary: None,
        above: Vec::new(),
        below: Vec::new(),
        structure_profiles: Vec::new(),
        monitor: Some(MonitorSnapshot {
            data_confidence: DataConfidence::High,
            orderbook_age_ms: Some(50),
            trade_flow: None,
            tick_volume_profile: None,
            volume_profiles: Vec::new(),
            liquidation_flow: None,
            estimated_liquidation_map: None,
            retail_crowding: None,
            depth_bands: Vec::new(),
            depth_pressure: DepthPressure::Mixed,
            wall_events: vec![
                confirmed_wall(99_000.0, LiquiditySide::Below),
                confirmed_wall(99_700.0, LiquiditySide::Above),
            ],
        }),
    };
    LiquidityApiSnapshotV1 {
        schema_version: "v1".to_string(),
        generated_at: now,
        symbol: "BTCUSDT".to_string(),
        refresh_ms: 500,
        snapshot: LiquiditySnapshotPayloadV1 {
            monitor: map.monitor.clone(),
            high_signal: None,
            pinned_high_signal: None,
            high_signal_display_mode: HighSignalDisplayMode::None,
            orderbook_status: map.orderbook_status,
            data_confidence: DataConfidence::High,
            liquidity_map: map,
            latency: LiquidityLatencySnapshot {
                depth: Some(feed_latency(LiquidityFeedKind::Depth)),
                agg_trade: Some(feed_latency(LiquidityFeedKind::AggTrade)),
                book_ticker: Some(feed_latency(LiquidityFeedKind::BookTicker)),
                freshest: Some(feed_latency(LiquidityFeedKind::AggTrade)),
                max_total_latency_ms: Some(50),
                max_orderbook_age_ms: Some(50),
                is_execution_grade: true,
            },
            market_clock: MarketClockSnapshot {
                latest_exchange_event_time: Some(now),
                latest_transaction_time: Some(now),
                latest_local_received_at: Some(now),
                engine_processed_at: now,
                emitted_at: now,
            },
            recent_agg_trades: Vec::new(),
            depth_behavior: None,
            open_interest: crate::open_interest::OpenInterestSnapshotV1::default(),
            signal_age_ms: Some(0),
            is_execution_grade: true,
        },
    }
}

pub(super) fn b_grade_decision() -> MarketDecision {
    MarketDecision {
        ts: 1,
        window_start: 0,
        scan_minute: 3,
        data_health: DataHealth::Ready,
        grade: MarketGrade::B,
        state: MarketState::TrendDown,
        direction: MarketDirection::Short,
        advice: MarketAdvice::SmallSize,
        severity: AlertSeverity::Info,
        score: 60,
        oi_state: OiState::Healthy,
        reasons: vec!["fakeout rate is high".into()],
        alpha_decision: None,
        alpha_candidates: Vec::new(),
        alpha_window_event: None,
        alpha_triggered_now: Vec::new(),
        market_structure_context: None,
        liquidity_context: None,
        features: FeatureSnapshot::default(),
    }
}

pub(super) fn a_minus_decision_with_35k_bias(bias: KlineStructureBias) -> MarketDecision {
    MarketDecision {
        ts: 1,
        window_start: 0,
        scan_minute: 3,
        data_health: DataHealth::Ready,
        grade: MarketGrade::AMinus,
        state: match bias {
            KlineStructureBias::Long => MarketState::TrendUp,
            KlineStructureBias::Short => MarketState::TrendDown,
            KlineStructureBias::Range => MarketState::Chop,
        },
        direction: match bias {
            KlineStructureBias::Long => MarketDirection::Long,
            KlineStructureBias::Short => MarketDirection::Short,
            KlineStructureBias::Range => MarketDirection::Range,
        },
        advice: MarketAdvice::SmallSize,
        severity: AlertSeverity::Info,
        score: 75,
        oi_state: OiState::Healthy,
        reasons: vec!["35K structure bias long".into()],
        alpha_decision: None,
        alpha_candidates: Vec::new(),
        alpha_window_event: None,
        alpha_triggered_now: Vec::new(),
        market_structure_context: None,
        liquidity_context: None,
        features: FeatureSnapshot {
            kline_structure: KlineStructureSnapshot {
                ready: true,
                bias,
                setup: match bias {
                    KlineStructureBias::Long => KlineStructureSetup::LongSweepReclaim,
                    KlineStructureBias::Short => KlineStructureSetup::ShortSweepRejection,
                    KlineStructureBias::Range => KlineStructureSetup::None,
                },
                range_high_35: Some(99_700.0),
                range_low_35: Some(99_000.0),
                mid_35: Some(99_350.0),
                position_in_range: Some(0.65),
                quality_score: 75,
                sweep_reclaim: bias != KlineStructureBias::Range,
            },
            ..FeatureSnapshot::default()
        },
    }
}

pub(super) fn d_grade_decision() -> MarketDecision {
    MarketDecision {
        ts: 1,
        window_start: 0,
        scan_minute: 8,
        data_health: DataHealth::Ready,
        grade: MarketGrade::D,
        state: MarketState::LiquiditySweep,
        direction: MarketDirection::Range,
        advice: MarketAdvice::NoTrade,
        severity: AlertSeverity::Danger,
        score: 35,
        oi_state: OiState::Healthy,
        reasons: vec![
            "10m/5m trend alignment is weak".into(),
            "fakeout rate is high".into(),
        ],
        alpha_decision: None,
        alpha_candidates: Vec::new(),
        alpha_window_event: None,
        alpha_triggered_now: Vec::new(),
        market_structure_context: None,
        liquidity_context: None,
        features: FeatureSnapshot::default(),
    }
}

pub(super) fn live_window_at(price: f64) -> LiveWindowState {
    let now = Utc::now();
    LiveWindowState {
        window_open: price,
        current_price: price,
        window_ret: 0.0,
        window_cross_count: 0,
        minute_in_window: 3,
        last_update: now,
        price_last_update: now,
        price_source: Default::default(),
        liquidity_last_update: None,
    }
}

pub(super) fn test_app_with_live_window(live_window: LiveWindowState) -> App {
    let config = isolated_test_config("app");
    let alpha_registration_ready_since =
        Some(Utc::now() - chrono::Duration::seconds(config.alpha.registration_warmup_secs as i64));
    let runtime_recorder = RuntimeRecorder::new(&config);
    let alpha_event_tape = AlphaEventLiquidityTape::new(&config);
    let alpha_context_samples =
        super::super::alpha_context_samples::AlphaContextSampleCollector::new(&config);
    let microstructure_sample_collector =
        microstructure_samples::MicrostructureSampleCollector::new(&config);
    let polymarket_research_context =
        super::super::polymarket_context::PolymarketResearchContextCollector::new(&config);
    let cross_market_probability =
        super::super::cross_market_probability::CrossMarketProbabilityCollector::new(&config);
    let ten_minute_pricing =
        super::super::ten_minute_pricing::TenMinutePricingCollector::new(&config);
    let ten_minute_m0_probability =
        super::super::ten_minute_m0_probability::M0ProbabilityRuntime::new(
            &config.ten_minute_m0_probability,
        );
    let poly_two_leg_samples =
        super::super::poly_two_leg_samples::PolyTwoLegSampleCollector::new(&config);
    let settlement_kernel = crate::settlement::SettlementKernel::new(
        crate::settlement::SqliteSettlementStore::open(
            &config.settlement.database_path,
            config.settlement.busy_timeout_ms,
        )
        .unwrap(),
    );
    let mut adapter_registry = crate::settlement::AdapterRegistry::new();
    let ten_minute_mode = config
        .settlement
        .mode(crate::config::SettlementLane::TenMinutePricing);
    if ten_minute_mode != crate::config::SettlementLaneMode::Legacy {
        adapter_registry
            .register(Box::new(
                super::super::ten_minute_pricing_settlement::TenMinutePricingSettlementAdapter::new(
                    std::path::PathBuf::from(&config.ten_minute_pricing.markouts_path),
                    ten_minute_mode,
                ),
            ))
            .unwrap();
    }
    let poly_two_leg_mode = config
        .settlement
        .mode(crate::config::SettlementLane::PolyTwoLeg);
    if poly_two_leg_mode != crate::config::SettlementLaneMode::Legacy {
        adapter_registry
            .register(Box::new(
                super::super::poly_two_leg_settlement::PolyTwoLegSettlementAdapter::new(
                    &config,
                    poly_two_leg_mode,
                ),
            ))
            .unwrap();
    }
    let alpha_context_mode = config
        .settlement
        .mode(crate::config::SettlementLane::AlphaContext);
    if alpha_context_mode != crate::config::SettlementLaneMode::Legacy {
        adapter_registry
            .register(Box::new(
                super::super::alpha_context_settlement::AlphaContextSettlementAdapter::new(
                    std::path::PathBuf::from(&config.alert.alpha_context_markouts_csv_path),
                    crate::storage::StorageRetention {
                        max_file_bytes: config.storage.max_file_bytes,
                        max_archives: config.storage.max_archives,
                    },
                    alpha_context_mode,
                ),
            ))
            .unwrap();
    }
    let alpha_paper_mode = config
        .settlement
        .mode(crate::config::SettlementLane::AlphaPaper);
    if alpha_paper_mode != crate::config::SettlementLaneMode::Legacy {
        adapter_registry
            .register(Box::new(
                super::super::paper_settlement::AlphaPaperSettlementAdapter::new(
                    &config,
                    alpha_paper_mode,
                ),
            ))
            .unwrap();
    }
    let microstructure_mode = config
        .settlement
        .mode(crate::config::SettlementLane::Microstructure);
    if microstructure_mode != crate::config::SettlementLaneMode::Legacy {
        adapter_registry
            .register(Box::new(
                super::super::microstructure_settlement::MicrostructureSettlementAdapter::new(
                    &config,
                    microstructure_mode,
                ),
            ))
            .unwrap();
    }
    let settlement_dispatcher = crate::settlement::SettlementDispatcher::new(
        crate::settlement::SqliteSettlementStore::open(
            &config.settlement.database_path,
            config.settlement.busy_timeout_ms,
        )
        .unwrap(),
        adapter_registry,
        config.settlement.delivery_retry_base_ms,
        config.settlement.delivery_retry_max_ms,
    );
    let (alpha_paper_settled, alpha_paper_wins) =
        super::super::paper_settlement::load_alpha_paper_counters(&config);
    App {
        runtime_recorder,
        config,
        rest: BinanceRestClient::new(),
        futures_1m: RollingBuffer::new(4),
        futures_5m: RollingBuffer::new(4),
        futures_15m: RollingBuffer::new(4),
        spot_1m: RollingBuffer::new(4),
        oi_points: RollingBuffer::new(4),
        funding_points: Vec::new(),
        liquidity_link: StrategyLiquidityLink::disabled(),
        live_window,
        health: HealthStatus {
            futures_last_update: Utc::now(),
            spot_last_update: Utc::now(),
            oi_last_update: None,
            warming_up: false,
            ws_reconnecting: false,
        },
        hysteresis: HysteresisState::new(),
        last_scan_key: None,
        last_idle_display_minute: None,
        pending_alpha_paper_settlements: Vec::new(),
        alpha_paper_kernel_registrations: Vec::new(),
        alpha_registration_ready_since,
        storage_maintenance: None,
        storage_maintenance_task: None,
        settlement_maintenance_task: None,
        alpha_event_tape,
        alpha_window_events: Default::default(),
        alpha_context_samples,
        microstructure_sample_collector,
        polymarket_research_context,
        cross_market_probability,
        ten_minute_pricing,
        ten_minute_m0_probability,
        poly_two_leg_samples,
        alpha_paper_settled,
        alpha_paper_wins,
        latest_estimated_liquidation_map: None,
        latest_market_regime: Default::default(),
        latest_heartbeat_decision: None,
        latest_retail_crowding: None,
        retail_crowding_display: Default::default(),
        long_liquidation_zone_tracker: Default::default(),
        short_liquidation_zone_tracker: Default::default(),
        quiet_startup: false,
        settlement_kernel,
        settlement_dispatcher,
    }
}

pub(super) fn retail_crowding_snapshot(
    dominant_side: crate::observation::retail_crowding::RetailCrowdingSide,
    long_score: u32,
    short_score: u32,
) -> crate::observation::retail_crowding::RetailCrowdingSnapshot {
    use crate::observation::retail_crowding::{
        RetailCrowdingSnapshot, RetailDirectionalCrowding, RetailPriceZone,
    };
    let direction = |score, entry, liquidation| RetailDirectionalCrowding {
        score,
        entry_zone: Some(RetailPriceZone {
            price_low: entry,
            price_high: entry + 50.0,
            source: "test_entry".to_string(),
        }),
        liquidation_zone: Some(RetailPriceZone {
            price_low: liquidation,
            price_high: liquidation + 50.0,
            source: "test_liquidation".to_string(),
        }),
        liquidation_amount_low_usdt: Some(800_000_000.0),
        liquidation_amount_high_usdt: Some(900_000_000.0),
    };
    RetailCrowdingSnapshot {
        generated_at_ms: Utc::now().timestamp_millis(),
        confidence: crate::liquidation_map::EstimatedLiquidationConfidence::High,
        dominant_side,
        long: direction(long_score, 59_800.0, 58_500.0),
        short: direction(short_score, 60_200.0, 61_500.0),
        reasons: Vec::new(),
    }
}

pub(super) fn estimated_map_at(
    current_price: f64,
    open_interest_base: f64,
) -> crate::liquidation_map::EstimatedLiquidationMap {
    crate::liquidation_map::estimate_liquidation_map(&crate::liquidation_map::LiquidationMapInput {
        generated_at_ms: 1_000,
        current_price,
        open_interest_base,
        oi_age_ms: Some(100),
        funding_rate: Some(0.0001),
        basis_rate: 0.0,
        oi_change: 0.01,
        window_return: 0.002,
        cvd_trend: Some(crate::types::CvdTrend::Up),
        depth_pressure: Some(DepthPressure::BuyStrengthening),
        anchors: vec![
            crate::liquidation_map::EntryPriceAnchor::new(current_price - 100.0, 0.5, "test_low"),
            crate::liquidation_map::EntryPriceAnchor::new(current_price + 100.0, 0.5, "test_high"),
        ],
        band_size_bps: 10.0,
    })
}

pub(super) fn test_alpha_decision(
    direction: MarketDirection,
    liquidity_confirmed: bool,
    liquidity_blockers: Vec<String>,
) -> crate::alpha::AlphaDecision {
    crate::alpha::AlphaDecision {
        signal: crate::alpha::AlphaSignal {
            rule_id: if direction == MarketDirection::Short {
                crate::alpha::AlphaRuleId::R2sHq
            } else {
                crate::alpha::AlphaRuleId::R2lHqPbDeep
            },
            rule_label: if direction == MarketDirection::Short {
                crate::alpha::AlphaRuleId::R2sHq.label().to_string()
            } else {
                crate::alpha::AlphaRuleId::R2lHqPbDeep.label().to_string()
            },
            direction,
            score: 92,
            expectancy_grade: crate::alpha::AlphaExpectancyGrade::S,
            win_rate: 0.71,
            expectancy_r: 0.30,
            min_liquidity_score: 60,
            matched: true,
            reasons: vec!["test alpha".to_string()],
        },
        liquidity: Some(crate::alpha::AlphaLiquidityConfirmation {
            confirmed: liquidity_confirmed,
            score: if liquidity_confirmed { 90 } else { 55 },
            data_confidence: DataConfidence::High,
            execution_grade: true,
            cvd_trend: None,
            depth_pressure: None,
            supportive_wall_quality: None,
            blockers: liquidity_blockers.clone(),
            notes: Vec::new(),
        }),
        plan: None,
        shadow_only: true,
        execution_allowed: false,
        blockers: liquidity_blockers,
    }
}

pub(super) fn liquidity_snapshot(
    current_price: f64,
    data_confidence: DataConfidence,
    orderbook_status: OrderBookStatus,
    is_execution_grade: bool,
) -> LiquidityApiSnapshotV1 {
    let now = Utc::now();
    let map = LiquidityMap {
        status: LiquidityStatus::CandleOnly,
        orderbook_status,
        current_price,
        current_price_source: CurrentPriceSource::AggTradeLast,
        range_high: Some(current_price + 80.0),
        range_low: Some(current_price - 40.0),
        window_open: current_price,
        window_high: Some(current_price + 20.0),
        window_low: Some(current_price - 10.0),
        orderbook_summary: None,
        above: Vec::new(),
        below: Vec::new(),
        structure_profiles: Vec::new(),
        monitor: Some(MonitorSnapshot {
            data_confidence,
            orderbook_age_ms: Some(1_450),
            trade_flow: None,
            tick_volume_profile: None,
            volume_profiles: Vec::new(),
            liquidation_flow: None,
            estimated_liquidation_map: None,
            retail_crowding: None,
            depth_bands: Vec::new(),
            depth_pressure: DepthPressure::Mixed,
            wall_events: Vec::new(),
        }),
    };
    LiquidityApiSnapshotV1 {
        schema_version: "v1".to_string(),
        generated_at: now,
        symbol: "BTCUSDT".to_string(),
        refresh_ms: 500,
        snapshot: LiquiditySnapshotPayloadV1 {
            monitor: map.monitor.clone(),
            high_signal: None,
            pinned_high_signal: None,
            high_signal_display_mode: HighSignalDisplayMode::None,
            orderbook_status,
            data_confidence,
            liquidity_map: map,
            latency: LiquidityLatencySnapshot {
                depth: None,
                agg_trade: None,
                book_ticker: None,
                freshest: None,
                max_total_latency_ms: Some(450),
                max_orderbook_age_ms: Some(1_450),
                is_execution_grade,
            },
            market_clock: MarketClockSnapshot {
                latest_exchange_event_time: Some(now),
                latest_transaction_time: Some(now),
                latest_local_received_at: Some(now),
                engine_processed_at: now,
                emitted_at: now,
            },
            recent_agg_trades: Vec::new(),
            depth_behavior: None,
            open_interest: crate::open_interest::OpenInterestSnapshotV1::default(),
            signal_age_ms: None,
            is_execution_grade,
        },
    }
}
