use std::collections::VecDeque;
use std::fs;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Duration;

use chrono::{TimeZone, Utc};

use super::retail_crowding::{RetailCrowdingDisplayEvent, RetailCrowdingDisplayTracker};

use super::{
    AlphaPaperSettlementCsvRow, App, WarmupStatus, alpha_paper_outcome,
    append_alpha_paper_settlement_csv, append_warmup_progress_reason,
    apply_liquidity_snapshot_to_decision, apply_realtime_fallback_snapshot_to_decision,
    closed_recent_seed, concise_error, due_scan_key, fetch_open_interest_with_retries,
    format_alpha_paper_terminal_summary, format_estimated_liquidation_map_compact,
    format_legacy_scan_decision_cn, format_retail_crowding_event_compact, format_scan_decision_cn,
    format_scan_reasons, format_stable_retail_crowding_compact, format_strategy_heartbeat_cn,
    futures_1m_warmup_required, high_confidence_snapshot_can_feed_strategy, initialize_live_window,
    liquidity_readiness_diagnostics, liquidity_readiness_diagnostics_with_decision,
    liquidity_snapshot_can_feed_strategy, mark_waiting_for_high_confidence,
    market_stream_reconnect_delay_for_attempt, market_stream_urls, push_closed_candle,
    quiet_heartbeat_first_tick_delay_secs, quiet_heartbeat_interval_secs, quiet_ticks_enabled,
    realtime_alpha_fallback_interval_ms, should_emit_realtime_display, spot_1m_warmup_required,
    style_terminal_pulse, update_live_window_realtime_price, wait_for_high_confidence_snapshot,
};

#[test]
fn terminal_pulse_style_is_optional_and_preserves_content() {
    let text = "[保活] 22:56:59 | 当前价=60586.20 | 数据=就绪\n[拥挤] 空73 > 多60";

    assert_eq!(style_terminal_pulse(text, false), text);
    let styled = style_terminal_pulse(text, true);
    assert!(styled.contains("\u{1b}["));
    assert!(styled.contains("当前价=60586.20"));
    assert!(styled.contains("数据=就绪"));
    assert!(styled.contains("\u{1b}[1;35m[拥挤]\u{1b}[0m"));
}

#[test]
fn first_heartbeat_waits_for_one_full_interval() {
    assert_eq!(quiet_heartbeat_first_tick_delay_secs(), 60);
}
use crate::{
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
        MarketDirection, MarketGrade, MarketState, OiPoint, OiState,
    },
};

fn candle(open_time: i64, open: f64, close: f64) -> Candle {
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

fn candle_with_close_time(open_time: i64, close_time: i64) -> Candle {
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

fn feed_latency(feed: LiquidityFeedKind) -> FeedLatencySnapshot {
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

fn format_legacy_decision_cn_for_test(decision: &MarketDecision) -> String {
    let reasons = format_scan_reasons(decision, decision.grade.shows_key_levels());
    format_legacy_scan_decision_cn(decision, &reasons)
}

#[tokio::test]
async fn open_interest_refresh_retries_transient_failures() {
    let attempts = Arc::new(AtomicUsize::new(0));
    let outcome = fetch_open_interest_with_retries(
        Duration::from_secs(1),
        &[Duration::ZERO, Duration::ZERO],
        || {
            let attempts = attempts.clone();
            async move {
                let attempt = attempts.fetch_add(1, Ordering::SeqCst) + 1;
                if attempt < 3 {
                    anyhow::bail!("temporary oi failure");
                }
                Ok(OiPoint {
                    ts: 1_000,
                    open_interest: 42.0,
                })
            }
        },
    )
    .await;

    assert_eq!(attempts.load(Ordering::SeqCst), 3);
    assert_eq!(outcome.attempts, 3);
    assert!(outcome.error.is_none());
    assert_eq!(outcome.point.expect("OI point").open_interest, 42.0);
}

fn confirmed_wall(price: f64, side: LiquiditySide) -> WallEventSummary {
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

fn high_confidence_liquidity_snapshot_with_entry() -> LiquidityApiSnapshotV1 {
    high_confidence_liquidity_snapshot_with_entry_at(99_120.0)
}

fn high_confidence_liquidity_snapshot_with_entry_at(current_price: f64) -> LiquidityApiSnapshotV1 {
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
            signal_age_ms: Some(0),
            is_execution_grade: true,
        },
    }
}

fn b_grade_decision() -> MarketDecision {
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
        market_structure_context: None,
        liquidity_context: None,
        features: FeatureSnapshot::default(),
    }
}

fn a_minus_decision_with_35k_bias(bias: KlineStructureBias) -> MarketDecision {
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

fn d_grade_decision() -> MarketDecision {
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
        market_structure_context: None,
        liquidity_context: None,
        features: FeatureSnapshot::default(),
    }
}

fn live_window_at(price: f64) -> LiveWindowState {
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

fn test_app_with_live_window(live_window: LiveWindowState) -> App {
    App {
        config: Config::default(),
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
        alpha_event_tape: super::AlphaEventLiquidityTape::new(&Config::default()),
        alpha_paper_settled: 0,
        alpha_paper_wins: 0,
        latest_estimated_liquidation_map: None,
        latest_retail_crowding: None,
        retail_crowding_display: Default::default(),
        long_liquidation_zone_tracker: Default::default(),
        short_liquidation_zone_tracker: Default::default(),
        quiet_startup: false,
    }
}

#[test]
fn estimated_liquidation_map_is_attached_to_both_monitor_contracts() {
    let now = Utc::now();
    let mut app = test_app_with_live_window(live_window_at(60_000.0));
    app.oi_points.push(OiPoint {
        ts: now.timestamp_millis(),
        open_interest: 80_000.0,
    });
    app.funding_points.push(FundingPoint {
        ts: now.timestamp_millis(),
        funding_rate: 0.0001,
    });
    let mut features = FeatureSnapshot::default();
    features.ts = now.timestamp_millis();
    features.kline_structure.ready = true;
    features.kline_structure.range_low_35 = Some(59_500.0);
    features.kline_structure.mid_35 = Some(60_000.0);
    features.kline_structure.range_high_35 = Some(60_500.0);
    let mut snapshot = high_confidence_liquidity_snapshot_with_entry_at(60_000.0);

    app.attach_estimated_liquidation_map(&features, &mut snapshot);

    let top_level = snapshot
        .snapshot
        .monitor
        .as_ref()
        .and_then(|monitor| monitor.estimated_liquidation_map.as_ref())
        .expect("top-level monitor map");
    let nested = snapshot
        .snapshot
        .liquidity_map
        .monitor
        .as_ref()
        .and_then(|monitor| monitor.estimated_liquidation_map.as_ref())
        .expect("liquidity-map monitor map");
    assert!(top_level.ready);
    assert_eq!(top_level, nested);
    assert!(
        top_level
            .bands
            .iter()
            .any(|band| { band.price_high < 60_000.0 && band.long_liquidation_usdt > 0.0 })
    );
    assert!(
        top_level
            .bands
            .iter()
            .any(|band| { band.price_low > 60_000.0 && band.short_liquidation_usdt > 0.0 })
    );
}

#[test]
fn estimated_liquidation_map_display_shows_strongest_band_on_each_side() {
    let map = crate::liquidation_map::estimate_liquidation_map(
        &crate::liquidation_map::LiquidationMapInput {
            generated_at_ms: 1_000,
            current_price: 60_000.0,
            open_interest_base: 80_000.0,
            oi_age_ms: Some(100),
            funding_rate: Some(0.0001),
            basis_rate: 0.0,
            oi_change: 0.01,
            window_return: 0.002,
            cvd_trend: Some(crate::types::CvdTrend::Up),
            depth_pressure: Some(DepthPressure::BuyStrengthening),
            anchors: vec![
                crate::liquidation_map::EntryPriceAnchor::new(59_900.0, 0.5, "test_low"),
                crate::liquidation_map::EntryPriceAnchor::new(60_100.0, 0.5, "test_high"),
            ],
            band_size_bps: 10.0,
        },
    );

    let text = format_estimated_liquidation_map_compact(&map);

    assert!(text.contains("未来清算估算=置信度High"));
    assert!(text.contains("下方多头"));
    assert!(text.contains("上方空头"));
    assert!(text.contains("≈"));
}

#[test]
fn stable_liquidation_display_shows_raw_to_ema_amount_range() {
    let previous = estimated_map_at(60_000.0, 80_000.0);
    let mut raw = estimated_map_at(60_000.0, 160_000.0);
    raw.generated_at_ms += 500;
    let stable =
        crate::liquidation_map::stabilize_liquidation_map(Some(&previous), &raw, 500, 30_000);

    let text = format_estimated_liquidation_map_compact(&stable);

    assert!(text.contains("稳定"));
    assert!(text.contains('~'));
    assert!(text.contains("下方多头"));
    assert!(text.contains("上方空头"));
}

fn retail_crowding_snapshot(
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

#[test]
fn stable_retail_crowding_waits_for_twenty_seconds() {
    use crate::observation::retail_crowding::RetailCrowdingSide;
    let now = Utc::now();
    let snapshot = retail_crowding_snapshot(RetailCrowdingSide::Short, 50, 78);
    let mut tracker = RetailCrowdingDisplayTracker::default();

    assert!(tracker.observe(&snapshot, 60_000.0, now).is_none());
    assert!(
        tracker
            .observe(&snapshot, 60_000.0, now + chrono::Duration::seconds(19))
            .is_none()
    );
    assert!(matches!(
        tracker.observe(&snapshot, 60_000.0, now + chrono::Duration::seconds(20)),
        Some(RetailCrowdingDisplayEvent::Stable { .. })
    ));
}

#[test]
fn stable_retail_crowding_rejects_small_score_lead() {
    use crate::observation::retail_crowding::RetailCrowdingSide;
    let now = Utc::now();
    let snapshot = retail_crowding_snapshot(RetailCrowdingSide::Short, 62, 68);
    let mut tracker = RetailCrowdingDisplayTracker::default();

    assert!(tracker.observe(&snapshot, 60_000.0, now).is_none());
    assert!(
        tracker
            .observe(&snapshot, 60_000.0, now + chrono::Duration::seconds(30))
            .is_none()
    );
    assert!(tracker.stable().is_none());
}

#[test]
fn stable_retail_crowding_ignores_score_noise_but_emits_bucket_move() {
    use crate::observation::retail_crowding::RetailCrowdingSide;
    let now = Utc::now();
    let initial = retail_crowding_snapshot(RetailCrowdingSide::Short, 45, 78);
    let mut tracker = RetailCrowdingDisplayTracker::default();
    tracker.observe(&initial, 60_000.0, now);
    assert!(matches!(
        tracker.observe(&initial, 60_000.0, now + chrono::Duration::seconds(20)),
        Some(RetailCrowdingDisplayEvent::Stable { .. })
    ));

    let noisy = retail_crowding_snapshot(RetailCrowdingSide::Short, 48, 84);
    assert!(
        tracker
            .observe(&noisy, 60_000.0, now + chrono::Duration::seconds(21))
            .is_none()
    );

    let mut moved = noisy;
    let zone = moved.short.entry_zone.as_mut().unwrap();
    zone.price_low += 50.0;
    zone.price_high += 50.0;
    assert!(matches!(
        tracker.observe(&moved, 60_000.0, now + chrono::Duration::seconds(22)),
        Some(RetailCrowdingDisplayEvent::Stable { .. })
    ));
}

#[test]
fn stable_retail_crowding_requires_persistent_direction_reversal() {
    use crate::observation::retail_crowding::RetailCrowdingSide;
    let now = Utc::now();
    let short = retail_crowding_snapshot(RetailCrowdingSide::Short, 45, 78);
    let long = retail_crowding_snapshot(RetailCrowdingSide::Long, 82, 50);
    let mut tracker = RetailCrowdingDisplayTracker::default();
    tracker.observe(&short, 60_000.0, now);
    tracker.observe(&short, 60_000.0, now + chrono::Duration::seconds(20));

    assert!(
        tracker
            .observe(&long, 60_000.0, now + chrono::Duration::seconds(21))
            .is_none()
    );
    assert!(
        tracker
            .observe(&long, 60_000.0, now + chrono::Duration::seconds(30))
            .is_none()
    );
    assert!(matches!(
        tracker.observe(&long, 60_000.0, now + chrono::Duration::seconds(31)),
        Some(RetailCrowdingDisplayEvent::Invalid { .. })
    ));
    assert!(
        tracker
            .observe(&long, 60_000.0, now + chrono::Duration::seconds(40))
            .is_none()
    );
    assert!(matches!(
        tracker.observe(&long, 60_000.0, now + chrono::Duration::seconds(41)),
        Some(RetailCrowdingDisplayEvent::Stable { .. })
    ));
}

#[test]
fn stable_retail_crowding_invalidates_when_advantage_disappears() {
    use crate::observation::retail_crowding::RetailCrowdingSide;
    let now = Utc::now();
    let short = retail_crowding_snapshot(RetailCrowdingSide::Short, 45, 78);
    let balanced = retail_crowding_snapshot(RetailCrowdingSide::Balanced, 66, 70);
    let mut tracker = RetailCrowdingDisplayTracker::default();
    tracker.observe(&short, 60_000.0, now);
    tracker.observe(&short, 60_000.0, now + chrono::Duration::seconds(20));

    assert!(
        tracker
            .observe(&balanced, 60_000.0, now + chrono::Duration::seconds(21))
            .is_none()
    );
    assert!(matches!(
        tracker.observe(&balanced, 60_000.0, now + chrono::Duration::seconds(31)),
        Some(RetailCrowdingDisplayEvent::Invalid { .. })
    ));
    assert!(tracker.stable().is_none());
}

#[test]
fn stable_retail_crowding_invalidates_once_on_price_shock() {
    use crate::observation::retail_crowding::RetailCrowdingSide;
    let now = Utc::now();
    let snapshot = retail_crowding_snapshot(RetailCrowdingSide::Short, 45, 78);
    let mut tracker = RetailCrowdingDisplayTracker::default();
    tracker.observe(&snapshot, 60_000.0, now);
    tracker.observe(&snapshot, 60_000.0, now + chrono::Duration::seconds(20));

    assert!(matches!(
        tracker.observe(&snapshot, 60_220.0, now + chrono::Duration::seconds(21)),
        Some(RetailCrowdingDisplayEvent::Shock { .. })
    ));
    assert!(tracker.stable().is_none());
    assert!(
        tracker
            .observe(&snapshot, 60_220.0, now + chrono::Duration::seconds(22))
            .is_none()
    );
}

#[test]
fn stable_retail_crowding_display_is_one_line_and_directional() {
    use crate::observation::retail_crowding::RetailCrowdingSide;
    let now = Utc.with_ymd_and_hms(2026, 6, 29, 1, 49, 20).unwrap();
    let snapshot = retail_crowding_snapshot(RetailCrowdingSide::Short, 45, 78);
    let event = RetailCrowdingDisplayEvent::Stable {
        snapshot,
        stable_since: now - chrono::Duration::seconds(24),
    };

    let text = format_retail_crowding_event_compact(&event, now);

    assert_eq!(text.lines().count(), 1);
    assert!(text.contains("[拥挤] 09:49"));
    assert!(text.contains("空78 > 多45"));
    assert!(text.contains("空入≈60225"));
    assert!(text.contains("上清≈61525"));
    assert!(text.contains("稳定24s"));
}

#[test]
fn retail_crowding_shock_display_is_one_line() {
    let now = Utc.with_ymd_and_hms(2026, 6, 29, 1, 50, 0).unwrap();
    let event = RetailCrowdingDisplayEvent::Shock { at: now };

    let text = format_retail_crowding_event_compact(&event, now);

    assert_eq!(text, "[拥挤] 09:50 | 瞬时冲击，原状态暂停参考");
}

#[test]
fn retail_crowding_invalid_display_is_one_line() {
    let now = Utc.with_ymd_and_hms(2026, 6, 29, 1, 50, 0).unwrap();
    let event = RetailCrowdingDisplayEvent::Invalid { at: now };

    let text = format_retail_crowding_event_compact(&event, now);

    assert_eq!(text, "[拥挤] 09:50 | 多空优势消失，暂停参考");
}

#[test]
fn stable_retail_crowding_heartbeat_uses_same_compact_line() {
    use crate::observation::retail_crowding::RetailCrowdingSide;
    let now = Utc.with_ymd_and_hms(2026, 6, 29, 1, 49, 20).unwrap();
    let stable = super::retail_crowding::StableRetailCrowding {
        snapshot: retail_crowding_snapshot(RetailCrowdingSide::Long, 82, 50),
        since: now - chrono::Duration::seconds(30),
    };

    let text = format_stable_retail_crowding_compact(&stable, now);

    assert_eq!(text.lines().count(), 1);
    assert!(text.contains("多82 > 空50"));
    assert!(text.contains("多入≈59825"));
    assert!(text.contains("下清≈58525"));
    assert!(text.contains("稳定30s"));
}

#[test]
fn stable_retail_crowding_can_update_silently_for_heartbeat_only() {
    use crate::observation::retail_crowding::RetailCrowdingSide;
    let now = Utc.with_ymd_and_hms(2026, 6, 29, 1, 49, 0).unwrap();
    let snapshot = retail_crowding_snapshot(RetailCrowdingSide::Long, 82, 50);
    let mut tracker = RetailCrowdingDisplayTracker::default();

    tracker.observe_silently(&snapshot, 60_000.0, now);
    tracker.observe_silently(&snapshot, 60_002.0, now + chrono::Duration::seconds(21));

    assert!(tracker.stable().is_some());
    let text = format_stable_retail_crowding_compact(
        tracker.stable().expect("stable crowding"),
        now + chrono::Duration::seconds(60),
    );
    assert!(text.contains("[拥挤] 09:50"));
    assert!(text.contains("多82 > 空50"));
}

fn estimated_map_at(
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

#[test]
fn realtime_liquidity_refresh_caches_estimated_map_without_alpha_hit() {
    let now = Utc::now();
    let mut app = test_app_with_live_window(live_window_at(60_000.0));
    app.oi_points.push(OiPoint {
        ts: now.timestamp_millis(),
        open_interest: 80_000.0,
    });
    let mut snapshot = high_confidence_liquidity_snapshot_with_entry_at(60_000.0);

    app.refresh_estimated_liquidation_map(&FeatureSnapshot::default(), &mut snapshot);

    assert!(
        app.latest_estimated_liquidation_map
            .as_ref()
            .is_some_and(|map| map.ready)
    );
    assert!(
        app.latest_estimated_liquidation_map
            .as_ref()
            .is_some_and(|map| map.stabilized && !map.raw_bands.is_empty())
    );
    assert!(app.latest_retail_crowding.is_some());
    assert!(
        snapshot
            .snapshot
            .monitor
            .as_ref()
            .and_then(|monitor| monitor.retail_crowding.as_ref())
            .is_some()
    );
}

#[test]
fn heartbeat_does_not_duplicate_estimated_liquidation_bands() {
    let config = Config::default();
    let now = Utc::now();
    let live_window = live_window_at(60_000.0);
    let health = HealthStatus {
        futures_last_update: now,
        spot_last_update: now,
        oi_last_update: Some(now),
        warming_up: false,
        ws_reconnecting: false,
    };
    let map = estimated_map_at(60_000.0, 80_000.0);

    let text = format_strategy_heartbeat_cn(&config, &live_window, &health, now, None, Some(&map));

    assert!(!text.contains("清算估算"));
    assert!(!text.contains("下方多头"));
    assert!(!text.contains("上方空头"));
}

#[test]
fn dominant_liquidation_zone_switches_only_after_sustained_lead() {
    let now = Utc::now();
    let mut app = test_app_with_live_window(live_window_at(60_000.0));
    let mut map = estimated_map_at(60_000.0, 80_000.0);
    let mut long_indices = map
        .bands
        .iter()
        .enumerate()
        .filter(|(_, band)| band.price_high <= map.current_price)
        .map(|(index, _)| index)
        .take(2)
        .collect::<Vec<_>>();
    assert_eq!(long_indices.len(), 2);
    let incumbent_index = long_indices.remove(0);
    let challenger_index = long_indices.remove(0);
    for band in &mut map.bands {
        band.long_liquidation_usdt = 1.0;
        band.total_liquidation_usdt = band.long_liquidation_usdt + band.short_liquidation_usdt;
    }
    map.bands[incumbent_index].long_liquidation_usdt = 100.0;
    map.bands[incumbent_index].total_liquidation_usdt = 100.0;
    map.bands[challenger_index].long_liquidation_usdt = 90.0;
    map.bands[challenger_index].total_liquidation_usdt = 90.0;
    let incumbent_price = map.bands[incumbent_index].price_low;
    let challenger_price = map.bands[challenger_index].price_low;

    app.apply_liquidation_zone_hysteresis(&mut map, now);
    assert_eq!(map.selected_long_price_low, Some(incumbent_price));

    map.bands[challenger_index].long_liquidation_usdt = 120.0;
    map.bands[challenger_index].total_liquidation_usdt = 120.0;
    app.apply_liquidation_zone_hysteresis(&mut map, now + chrono::Duration::seconds(5));
    assert_eq!(map.selected_long_price_low, Some(incumbent_price));

    app.apply_liquidation_zone_hysteresis(&mut map, now + chrono::Duration::seconds(16));
    assert_eq!(map.selected_long_price_low, Some(challenger_price));
}

#[test]
fn dominant_liquidation_zone_drops_incumbent_after_price_crosses_it() {
    let now = Utc::now();
    let mut app = test_app_with_live_window(live_window_at(60_000.0));
    let mut map = estimated_map_at(60_000.0, 80_000.0);
    let long_indices = map
        .bands
        .iter()
        .enumerate()
        .filter(|(_, band)| band.price_high <= map.current_price)
        .map(|(index, _)| index)
        .collect::<Vec<_>>();
    let incumbent_index = *long_indices.last().expect("nearby long band");
    let replacement_index = long_indices[0];
    for band in &mut map.bands {
        band.long_liquidation_usdt = 1.0;
        band.total_liquidation_usdt = 1.0 + band.short_liquidation_usdt;
    }
    map.bands[incumbent_index].long_liquidation_usdt = 100.0;
    map.bands[incumbent_index].total_liquidation_usdt = 100.0;
    map.bands[replacement_index].long_liquidation_usdt = 90.0;
    map.bands[replacement_index].total_liquidation_usdt = 90.0;
    let incumbent_price = map.bands[incumbent_index].price_low;
    let replacement_price = map.bands[replacement_index].price_low;

    app.apply_liquidation_zone_hysteresis(&mut map, now);
    assert_eq!(map.selected_long_price_low, Some(incumbent_price));

    map.current_price = (incumbent_price + map.bands[replacement_index].price_high) * 0.5;
    app.apply_liquidation_zone_hysteresis(&mut map, now + chrono::Duration::seconds(1));
    assert_eq!(map.selected_long_price_low, Some(replacement_price));
}

fn test_alpha_decision(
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
            risk_bps: 13.0,
            payout_r: 0.8,
            max_hold_minutes: 10,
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

#[test]
fn alpha_paper_outcome_uses_ten_minute_event_direction() {
    let long_win = alpha_paper_outcome(MarketDirection::Long, 100.0, 101.0);
    assert_eq!(long_win.label, "WIN");
    assert!(long_win.win);
    assert!((long_win.return_bps - 100.0).abs() < 1e-9);

    let short_win = alpha_paper_outcome(MarketDirection::Short, 100.0, 99.0);
    assert_eq!(short_win.label, "WIN");
    assert!(short_win.win);
    assert!((short_win.return_bps - 100.0).abs() < 1e-9);

    let long_loss = alpha_paper_outcome(MarketDirection::Long, 100.0, 99.0);
    assert_eq!(long_loss.label, "LOSS");
    assert!(!long_loss.win);
    assert!((long_loss.return_bps + 100.0).abs() < 1e-9);
}

#[test]
fn append_alpha_paper_settlement_csv_writes_header_and_cumulative_stats() {
    let path = std::env::temp_dir().join(format!(
        "alpha_paper_settlements_{}_{}.csv",
        std::process::id(),
        Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    let row = AlphaPaperSettlementCsvRow {
            signal_time: "10:00:00".to_string(),
            settle_time: "10:10:00".to_string(),
            alpha: "R2S-HQ".to_string(),
            direction: "偏空".to_string(),
            grade: "A".to_string(),
            score: 88,
            entry_price: 100.0,
            settle_price: 99.0,
            return_bps: 100.0,
            outcome: "WIN".to_string(),
            win: true,
            scan_minute: 3,
            expectancy_r: 0.24,
            win_rate_at_signal: 0.69,
            risk_bps: 12.0,
            payout_r: 0.8,
            max_hold_minutes: 10,
            kline_time: "10:00:00".to_string(),
            liquidity_time: "10:00:00".to_string(),
            liquidity_age_ms_at_signal: Some(120),
            period: "10m".to_string(),
            period_start_time: "10:00:00".to_string(),
            period_end_time: "10:10:00".to_string(),
            entry_reason: "R2S-HQ;35K structure bias short;CVD down".to_string(),
            decision_reasons: "35K structure bias short | fakeout rate is high".to_string(),
            signal_reasons: "short pullback confirmed".to_string(),
            alpha_blockers: "supportive wall confirmation missing".to_string(),
            liquidity_confirmed: false,
            liquidity_blockers: "supportive wall confirmation missing".to_string(),
            data_health: "Ready".to_string(),
            kline_structure: "Short:ShortContinuation".to_string(),
            kline_quality_score: 60,
            kline_position_in_range: Some(-0.24),
            supertrend_1m: "Short".to_string(),
            supertrend_5m: "Short".to_string(),
            pullback_summary: "ema_stack=Short depth=35.50 touchEMA25=true touchST=true reclaimEMA7=false confirmBars=1".to_string(),
            liquidity_summary: "conf=High exec=true cvd=Down depth=SellStrengthening".to_string(),
            feature_snapshot_json: "{\"fakeout_rate\":0.5}".to_string(),
            alpha_candidates_json: "[{\"rule_label\":\"R2S-HQ\"}]".to_string(),
            liquidity_snapshot_json: "{\"generated_at\":\"2026-06-18T10:00:00Z\"}".to_string(),
            cumulative_samples: 1,
            cumulative_wins: 1,
            cumulative_win_rate: 1.0,
        };

    append_alpha_paper_settlement_csv(path.clone(), &row).expect("append csv");
    let contents = fs::read_to_string(&path).expect("read csv");
    let _ = fs::remove_file(&path);

    assert!(contents.contains("signal_time,settle_time,alpha"));
    assert!(contents.contains("period,period_start_time,period_end_time"));
    assert!(contents.contains("entry_reason,decision_reasons,signal_reasons"));
    assert!(
        contents.contains("feature_snapshot_json,alpha_candidates_json,liquidity_snapshot_json")
    );
    assert!(contents.contains("R2S-HQ,偏空,A,88"));
    assert!(contents.contains("R2S-HQ;35K structure bias short;CVD down"));
    assert!(contents.contains("10m,10:00:00,10:10:00"));
    assert!(contents.contains(",1,1,1.000000"));
}

#[test]
fn append_alpha_paper_settlement_csv_rotates_incompatible_legacy_header() {
    let path = std::env::temp_dir().join(format!(
        "alpha_paper_legacy_{}_{}.csv",
        std::process::id(),
        Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    fs::write(&path, "old_header\nold_value\n").expect("write legacy csv");
    let row = AlphaPaperSettlementCsvRow {
        signal_time: "10:00:00".to_string(),
        settle_time: "10:10:00".to_string(),
        alpha: "R2S-HQ".to_string(),
        direction: "偏空".to_string(),
        grade: "A".to_string(),
        score: 88,
        entry_price: 100.0,
        settle_price: 99.0,
        return_bps: 100.0,
        outcome: "WIN".to_string(),
        win: true,
        scan_minute: 3,
        expectancy_r: 0.24,
        win_rate_at_signal: 0.69,
        risk_bps: 12.0,
        payout_r: 0.8,
        max_hold_minutes: 10,
        kline_time: "10:00:00".to_string(),
        liquidity_time: "10:00:00".to_string(),
        liquidity_age_ms_at_signal: Some(120),
        period: "10m".to_string(),
        period_start_time: "10:00:00".to_string(),
        period_end_time: "10:10:00".to_string(),
        entry_reason: "reason".to_string(),
        decision_reasons: "decision".to_string(),
        signal_reasons: "signal".to_string(),
        alpha_blockers: "-".to_string(),
        liquidity_confirmed: true,
        liquidity_blockers: "-".to_string(),
        data_health: "Ready".to_string(),
        kline_structure: "Short:ShortContinuation".to_string(),
        kline_quality_score: 60,
        kline_position_in_range: Some(-0.24),
        supertrend_1m: "Short".to_string(),
        supertrend_5m: "Short".to_string(),
        pullback_summary: "pullback".to_string(),
        liquidity_summary: "liquidity".to_string(),
        feature_snapshot_json: "{}".to_string(),
        alpha_candidates_json: "[]".to_string(),
        liquidity_snapshot_json: "{}".to_string(),
        cumulative_samples: 1,
        cumulative_wins: 1,
        cumulative_win_rate: 1.0,
    };

    append_alpha_paper_settlement_csv(path.clone(), &row).expect("append csv");
    let contents = fs::read_to_string(&path).expect("read csv");
    let _ = fs::remove_file(&path);

    assert!(contents.starts_with("signal_time,settle_time,alpha"));
    assert!(!contents.contains("old_header"));
}

fn liquidity_snapshot(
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
            signal_age_ms: None,
            is_execution_grade,
        },
    }
}

#[test]
fn initialize_live_window_uses_futures_seed_when_available() {
    let config = Config::default();
    let mut buffer = RollingBuffer::new(10);
    buffer.push(candle(0, 100.0, 101.0));
    buffer.push(candle(60_000, 101.0, 102.0));
    let now = Utc
        .timestamp_millis_opt(120_000)
        .single()
        .expect("valid ts");

    let (live_window, warming_up) = initialize_live_window(&config, &buffer, now);

    assert!(!warming_up);
    assert_eq!(live_window.current_price, 102.0);
    assert_eq!(live_window.window_open, 100.0);
}

#[test]
fn initialize_live_window_falls_back_when_seed_is_empty() {
    let config = Config::default();
    let buffer = RollingBuffer::new(10);
    let now = Utc
        .timestamp_millis_opt(120_000)
        .single()
        .expect("valid ts");

    let (live_window, warming_up) = initialize_live_window(&config, &buffer, now);

    assert!(warming_up);
    assert_eq!(live_window.current_price, 0.0);
    assert_eq!(live_window.window_open, 0.0);
    assert_eq!(live_window.minute_in_window, 2);
}

#[test]
fn due_scan_key_triggers_on_realtime_bucket() {
    let config = Config::default();
    let now = Utc
        .timestamp_millis_opt(13 * 60_000 + 2_000)
        .single()
        .expect("valid ts");

    let key = due_scan_key(&config, None, now, 4);

    assert_eq!(key, Some(((13 * 60_000 + 2_000) / 500, 4)));
}

#[test]
fn due_scan_key_debounces_within_500ms_and_reopens_next_bucket() {
    let config = Config::default();
    let first = Utc
        .timestamp_millis_opt(13 * 60_000 + 2_100)
        .single()
        .expect("valid ts");
    let same_bucket = Utc
        .timestamp_millis_opt(13 * 60_000 + 2_450)
        .single()
        .expect("valid ts");
    let next_bucket = Utc
        .timestamp_millis_opt(13 * 60_000 + 2_600)
        .single()
        .expect("valid ts");

    let key = due_scan_key(&config, None, first, 3).expect("first event should trigger");

    assert_eq!(due_scan_key(&config, Some(key), same_bucket, 3), None);
    assert!(due_scan_key(&config, Some(key), next_bucket, 3).is_some());
}

#[test]
fn realtime_alpha_uses_one_second_fallback_when_events_are_quiet() {
    assert_eq!(realtime_alpha_fallback_interval_ms(), 1_000);
}

#[test]
fn due_scan_key_triggers_any_minute_and_deduplicates_bucket() {
    let config = Config::default();
    let now = Utc
        .timestamp_millis_opt(13 * 60_000 + 2_000)
        .single()
        .expect("valid ts");
    let key = due_scan_key(&config, None, now, 4).expect("realtime scan should trigger");

    assert_eq!(due_scan_key(&config, Some(key), now, 4), None);
}

#[test]
fn due_scan_key_allows_next_realtime_bucket_in_same_minute() {
    let config = Config::default();
    let first_tick = Utc
        .timestamp_millis_opt(13 * 60_000 + 5_000)
        .single()
        .expect("valid ts");
    let later_same_minute = Utc
        .timestamp_millis_opt(13 * 60_000 + 45_000)
        .single()
        .expect("valid ts");

    let key = due_scan_key(&config, None, first_tick, 3).expect("scan should trigger");

    assert!(due_scan_key(&config, Some(key), later_same_minute, 3).is_some());
}

#[test]
fn market_stream_reconnect_starts_immediately_and_caps_short() {
    assert_eq!(market_stream_reconnect_delay_for_attempt(1), Duration::ZERO);
    assert_eq!(
        market_stream_reconnect_delay_for_attempt(2),
        Duration::from_secs(1)
    );
    assert_eq!(
        market_stream_reconnect_delay_for_attempt(3),
        Duration::from_secs(2)
    );
    assert_eq!(
        market_stream_reconnect_delay_for_attempt(4),
        Duration::from_secs(5)
    );
    assert_eq!(
        market_stream_reconnect_delay_for_attempt(20),
        Duration::from_secs(5)
    );
}

#[test]
fn spot_market_stream_defaults_to_443_and_market_data_fallback() {
    let streams = vec!["btcusdt@kline_1m".to_string()];
    let urls = market_stream_urls(
        None,
        &[
            "wss://stream.binance.com:443",
            "wss://data-stream.binance.vision",
        ],
        &streams,
    );

    assert_eq!(
        urls,
        vec![
            "wss://stream.binance.com:443/stream?streams=btcusdt@kline_1m".to_string(),
            "wss://data-stream.binance.vision/stream?streams=btcusdt@kline_1m".to_string(),
        ]
    );
}

#[test]
fn explicit_spot_market_stream_env_base_disables_fallback_rotation() {
    let streams = vec!["btcusdt@kline_1m".to_string()];
    let urls = market_stream_urls(
        Some("wss://stream.binance.com:9443".to_string()),
        &[
            "wss://stream.binance.com:443",
            "wss://data-stream.binance.vision",
        ],
        &streams,
    );

    assert_eq!(
        urls,
        vec!["wss://stream.binance.com:9443/stream?streams=btcusdt@kline_1m".to_string()]
    );
}

#[test]
fn quiet_ticks_can_be_enabled_by_environment() {
    unsafe {
        std::env::set_var("QUIET_TICKS", "1");
    }
    assert!(quiet_ticks_enabled());
    unsafe {
        std::env::remove_var("QUIET_TICKS");
    }
    assert!(!quiet_ticks_enabled());
}

#[test]
fn heartbeat_cn_reports_live_status_without_legacy_scan_hint() {
    let config = Config::default();
    let now = Utc
        .timestamp_millis_opt(12 * 60_000)
        .single()
        .expect("valid ts");
    let live_window = LiveWindowState {
        window_open: 63_600.0,
        current_price: 63_700.0,
        window_ret: 0.0015,
        window_cross_count: 1,
        minute_in_window: 2,
        last_update: now - chrono::Duration::milliseconds(246),
        price_last_update: now,
        price_source: Default::default(),
        liquidity_last_update: None,
    };
    let health = HealthStatus {
        futures_last_update: now,
        spot_last_update: now,
        oi_last_update: Some(now),
        warming_up: false,
        ws_reconnecting: false,
    };

    let text = format_strategy_heartbeat_cn(&config, &live_window, &health, now, None, None);

    assert!(text.contains("[保活]"));
    assert!(text.contains("策略运行中"));
    assert!(text.contains("第2分钟"));
    assert!(text.contains("当前价=63700.00"));
    assert!(text.contains("数据=就绪"));
    assert!(text.contains("实时Alpha"));
    assert!(text.contains("价格源=不可用"));
    assert!(text.contains("K线age=246ms"));
    assert!(text.contains("价格age=0ms"));
    assert!(text.contains("盘口age=无"));
    assert!(!text.contains("行情age="));
    assert!(!text.contains("旧扫描点"));
    assert!(!text.contains("老扫描点"));
    assert!(!text.contains("下个"));
}

#[test]
fn quiet_runtime_heartbeat_is_one_minute() {
    assert_eq!(quiet_heartbeat_interval_secs(), 60);
}

#[test]
fn heartbeat_cn_reports_warmup_progress_and_estimated_minutes() {
    let config = Config::default();
    let now = Utc
        .timestamp_millis_opt(12 * 60_000)
        .single()
        .expect("valid ts");
    let live_window = LiveWindowState {
        window_open: 63_600.0,
        current_price: 63_700.0,
        window_ret: 0.0015,
        window_cross_count: 1,
        minute_in_window: 2,
        last_update: now,
        price_last_update: now,
        price_source: Default::default(),
        liquidity_last_update: None,
    };
    let health = HealthStatus {
        futures_last_update: now,
        spot_last_update: now,
        oi_last_update: Some(now),
        warming_up: true,
        ws_reconnecting: false,
    };
    let warmup = WarmupStatus {
        futures_1m_have: 20,
        futures_1m_required: futures_1m_warmup_required(&config),
        spot_1m_have: 40,
        spot_1m_required: spot_1m_warmup_required(&config),
    };

    let text =
        format_strategy_heartbeat_cn(&config, &live_window, &health, now, Some(&warmup), None);

    assert!(text.contains("数据=就绪"));
    assert!(text.contains("样本=合约1m 20/99, 现货1m 40/60, 预计约79分钟;不阻断"));
}

#[test]
fn realtime_price_updates_from_liquidity_snapshot_independently_of_kline_clock() {
    let kline_time = Utc
        .timestamp_millis_opt(12 * 60_000)
        .single()
        .expect("valid ts");
    let mut live_window = LiveWindowState {
        window_open: 62_000.0,
        current_price: 62_100.0,
        window_ret: 62_100.0 / 62_000.0 - 1.0,
        window_cross_count: 0,
        minute_in_window: 2,
        last_update: kline_time,
        price_last_update: kline_time,
        price_source: Default::default(),
        liquidity_last_update: None,
    };
    let mut snapshot = high_confidence_liquidity_snapshot_with_entry_at(62_468.9);
    let snapshot_time = kline_time + chrono::Duration::seconds(60);
    snapshot.generated_at = snapshot_time;

    update_live_window_realtime_price(&mut live_window, &snapshot);

    assert_eq!(live_window.last_update, kline_time);
    assert_eq!(live_window.price_last_update, snapshot_time);
    assert_eq!(live_window.price_source, CurrentPriceSource::AggTradeLast);
    assert_eq!(live_window.liquidity_last_update, Some(snapshot_time));
    assert_eq!(live_window.current_price, 62_468.9);
}

#[test]
fn alpha_registration_freshness_blocks_stale_price_or_liquidity() {
    let now = Utc::now();
    let fresh = LiveWindowState {
        window_open: 62_000.0,
        current_price: 62_100.0,
        window_ret: 0.0,
        window_cross_count: 0,
        minute_in_window: 2,
        last_update: now - chrono::Duration::seconds(30),
        price_last_update: now,
        price_source: CurrentPriceSource::AggTradeLast,
        liquidity_last_update: Some(now),
    };
    assert!(super::alpha_registration_freshness_blockers(&fresh).is_empty());

    let stale_price = LiveWindowState {
        price_last_update: now - chrono::Duration::seconds(3),
        ..fresh.clone()
    };
    assert!(
        super::alpha_registration_freshness_blockers(&stale_price)
            .iter()
            .any(|reason| reason.contains("价格age="))
    );

    let stale_liquidity = LiveWindowState {
        liquidity_last_update: Some(now - chrono::Duration::seconds(3)),
        ..fresh
    };
    assert!(
        super::alpha_registration_freshness_blockers(&stale_liquidity)
            .iter()
            .any(|reason| reason.contains("盘口age="))
    );
}

#[test]
fn alpha_paper_registration_requires_confirmed_liquidity_and_blocks_long_chase() {
    let now = Utc::now();
    let mut live_window = LiveWindowState {
        window_open: 62_000.0,
        current_price: 62_100.0,
        window_ret: 0.0,
        window_cross_count: 0,
        minute_in_window: 2,
        last_update: now,
        price_last_update: now,
        price_source: CurrentPriceSource::AggTradeLast,
        liquidity_last_update: Some(now),
    };
    let mut decision = b_grade_decision();
    decision.features.kline_structure.position_in_range = Some(1.20);
    decision.alpha_decision = Some(test_alpha_decision(MarketDirection::Long, true, Vec::new()));

    let blockers = super::alpha_paper_registration_blockers(&decision, &live_window);
    assert!(
        blockers
            .iter()
            .any(|reason| reason.contains("禁止追高登记"))
    );

    decision.features.kline_structure.position_in_range = Some(0.55);
    decision.alpha_decision = Some(test_alpha_decision(
        MarketDirection::Long,
        false,
        vec!["CVD is counter to long alpha".to_string()],
    ));
    live_window.liquidity_last_update = Some(now);

    let blockers = super::alpha_paper_registration_blockers(&decision, &live_window);
    assert!(
        blockers
            .iter()
            .any(|reason| reason.contains("盘口确认未通过"))
    );

    decision.alpha_decision = Some(test_alpha_decision(MarketDirection::Long, true, Vec::new()));

    assert!(super::alpha_paper_registration_blockers(&decision, &live_window).is_empty());

    let alpha = decision.alpha_decision.as_mut().expect("alpha decision");
    alpha.signal.expectancy_grade = crate::alpha::AlphaExpectancyGrade::B;
    let blockers = super::alpha_paper_registration_blockers(&decision, &live_window);
    assert!(
        blockers
            .iter()
            .any(|reason| reason.contains("纸面登记仅接受A/S"))
    );
}

#[test]
fn alpha_paper_registration_locks_same_rule_direction_until_settlement() {
    let now = Utc::now();
    let live_window = LiveWindowState {
        window_open: 64_000.0,
        current_price: 64_000.0,
        window_ret: 0.0,
        window_cross_count: 0,
        minute_in_window: 2,
        last_update: now,
        price_last_update: now,
        price_source: CurrentPriceSource::AggTradeLast,
        liquidity_last_update: Some(now),
    };
    let mut app = test_app_with_live_window(live_window);
    let mut decision = b_grade_decision();
    decision.alpha_decision = Some(test_alpha_decision(
        MarketDirection::Short,
        true,
        Vec::new(),
    ));
    decision.features.kline_structure.position_in_range = Some(0.40);

    app.register_alpha_paper_sample(&decision);

    app.live_window.current_price = 63_920.0;
    app.live_window.price_last_update = now + chrono::Duration::minutes(1);
    app.live_window.liquidity_last_update = Some(app.live_window.price_last_update);
    app.register_alpha_paper_sample(&decision);

    assert_eq!(app.pending_alpha_paper_settlements.len(), 1);
    assert_eq!(app.pending_alpha_paper_settlements[0].entry_price, 64_000.0);
}

#[test]
fn alpha_paper_terminal_summary_stays_compact() {
    let text = format_alpha_paper_terminal_summary(9, 18, 0.5, "08:26:44");

    assert_eq!(text, "[纸面结算] 最新=08:26:44 | 累计=9/18 | 胜率=50.0%");
    assert!(!text.contains("入场="));
    assert!(!text.contains("本轮收益"));
    assert!(!text.contains("R2S"));
}

#[test]
fn warmup_required_matches_35k_strategy_inputs() {
    let config = Config::default();

    assert_eq!(futures_1m_warmup_required(&config), 99);
    assert_eq!(spot_1m_warmup_required(&config), 60);
    assert_eq!(
        WarmupStatus::from_lengths(&config, 99, 60),
        WarmupStatus {
            futures_1m_have: 99,
            futures_1m_required: 99,
            spot_1m_have: 60,
            spot_1m_required: 60,
        }
    );
}

#[test]
fn rest_seed_keeps_only_recent_closed_candles_for_fast_startup() {
    let now = Utc.timestamp_millis_opt(5 * 60_000).single().unwrap();
    let candles = vec![
        candle_with_close_time(0, 60_000),
        candle_with_close_time(60_000, 120_000),
        candle_with_close_time(120_000, 180_000),
        candle_with_close_time(180_000, 240_000),
        candle_with_close_time(240_000, 360_000),
    ];

    let seed = closed_recent_seed(candles, 3, now);

    assert_eq!(
        seed.iter()
            .map(|candle| candle.open_time)
            .collect::<Vec<_>>(),
        vec![60_000, 120_000, 180_000]
    );
}

#[test]
fn closed_stream_candle_replaces_same_open_time_instead_of_duplicating() {
    let mut buffer = RollingBuffer::new(4);
    push_closed_candle(&mut buffer, candle(0, 100.0, 101.0));
    push_closed_candle(&mut buffer, candle(60_000, 101.0, 102.0));
    push_closed_candle(&mut buffer, candle(60_000, 101.0, 103.0));
    push_closed_candle(&mut buffer, candle(120_000, 103.0, 104.0));

    let values = buffer.values();
    assert_eq!(values.len(), 3);
    assert_eq!(values[1].open_time, 60_000);
    assert_eq!(values[1].close, 103.0);
}

#[test]
fn append_warmup_progress_reason_lists_required_candles_and_remaining_time() {
    let mut decision = b_grade_decision();
    decision.data_health = DataHealth::Ready;
    let warmup = WarmupStatus {
        futures_1m_have: 98,
        futures_1m_required: 99,
        spot_1m_have: 12,
        spot_1m_required: 60,
    };

    append_warmup_progress_reason(&mut decision, Some(&warmup));

    assert!(decision.reasons.iter().any(|reason| {
        reason.contains("样本提示：合约1m 98/99，现货1m 12/60，预计约48分钟；不阻断实时Alpha")
    }));
}

#[test]
fn realtime_display_only_emits_a_tier_alpha_and_throttles_same_minute() {
    let mut config = Config::default();
    config.alpha.live = vec![crate::alpha::AlphaRuleId::R2lHqPbDeep.label().to_string()];
    let mut last_idle_minute = None;
    let mut first_idle = b_grade_decision();
    first_idle.ts = 121_000;
    let mut second_idle_same_minute = b_grade_decision();
    second_idle_same_minute.ts = 145_000;
    let mut next_minute_idle = b_grade_decision();
    next_minute_idle.ts = 180_000;
    let mut alpha_hit_same_minute = b_grade_decision();
    alpha_hit_same_minute.ts = 150_000;
    alpha_hit_same_minute.alpha_decision =
        Some(test_alpha_decision(MarketDirection::Long, true, Vec::new()));
    let mut b_tier_alpha = b_grade_decision();
    b_tier_alpha.ts = 240_000;
    b_tier_alpha.alpha_decision = Some(crate::alpha::AlphaDecision::from_signal(
        crate::alpha::AlphaSignal {
            rule_id: crate::alpha::AlphaRuleId::R2lPbDeep,
            rule_label: crate::alpha::AlphaRuleId::R2lPbDeep.label().to_string(),
            direction: MarketDirection::Long,
            score: 64,
            expectancy_grade: crate::alpha::AlphaExpectancyGrade::B,
            win_rate: 0.66,
            expectancy_r: 0.19,
            risk_bps: 12.0,
            payout_r: 0.8,
            max_hold_minutes: 10,
            min_liquidity_score: 60,
            matched: true,
            reasons: vec!["test b alpha".to_string()],
        },
    ));

    assert!(!should_emit_realtime_display(
        &config,
        &first_idle,
        &mut last_idle_minute
    ));
    assert!(!should_emit_realtime_display(
        &config,
        &second_idle_same_minute,
        &mut last_idle_minute
    ));
    assert!(should_emit_realtime_display(
        &config,
        &alpha_hit_same_minute,
        &mut last_idle_minute
    ));
    assert!(!should_emit_realtime_display(
        &config,
        &alpha_hit_same_minute,
        &mut last_idle_minute
    ));
    assert!(!should_emit_realtime_display(
        &config,
        &next_minute_idle,
        &mut last_idle_minute
    ));
    assert!(!should_emit_realtime_display(
        &config,
        &b_tier_alpha,
        &mut last_idle_minute
    ));

    let alpha_text = format_scan_decision_cn(&alpha_hit_same_minute);
    assert!(alpha_text.contains("机会\n  周期=10m | 方向=偏多"));
    assert!(alpha_text.contains("时间\n  捕获="));
    assert!(alpha_text.contains("延迟 捕获→确认="));
    assert!(alpha_text.contains("质量=S(92/100)"));
    assert!(alpha_text.contains("期望=+0.300R"));
    assert!(alpha_text.contains("执行\n  false"));
    assert!(alpha_text.contains("位置\n"));
    assert!(alpha_text.contains("盘口诊断=无快照"));
    assert!(!alpha_text.contains("实时胜率"));
    assert!(!alpha_text.contains("回测基准"));
    assert!(!alpha_text.contains("原因："));
}

#[test]
fn realtime_display_hides_paper_and_unconfirmed_live_alpha() {
    let mut config = Config::default();
    config.alpha.live = vec![crate::alpha::AlphaRuleId::R2sHq.label().to_string()];
    config.alpha.paper = vec![crate::alpha::AlphaRuleId::R2sStFar.label().to_string()];
    let mut last_display_minute = None;

    let mut paper = b_grade_decision();
    let mut paper_alpha = test_alpha_decision(MarketDirection::Short, true, Vec::new());
    paper_alpha.signal.rule_id = crate::alpha::AlphaRuleId::R2sStFar;
    paper_alpha.signal.rule_label = crate::alpha::AlphaRuleId::R2sStFar.label().to_string();
    paper.alpha_decision = Some(paper_alpha);

    let mut unconfirmed_live = b_grade_decision();
    unconfirmed_live.alpha_decision = Some(test_alpha_decision(
        MarketDirection::Short,
        false,
        vec!["CVD反向".to_string()],
    ));

    assert!(!should_emit_realtime_display(
        &config,
        &paper,
        &mut last_display_minute,
    ));
    assert!(!should_emit_realtime_display(
        &config,
        &unconfirmed_live,
        &mut last_display_minute,
    ));
}

#[test]
fn realtime_alpha_path_does_not_generate_legacy_structure_without_alpha_match() {
    let config = Config::default();
    let mut decision = b_grade_decision();
    decision.alpha_candidates.clear();
    let live_window = LiveWindowState {
        window_open: 64_500.0,
        current_price: 64_520.0,
        window_ret: 0.0003,
        window_cross_count: 1,
        minute_in_window: 2,
        last_update: Utc::now(),
        price_last_update: Utc::now(),
        price_source: Default::default(),
        liquidity_last_update: None,
    };

    apply_liquidity_snapshot_to_decision(
        &config,
        &live_window,
        &mut decision,
        DataHealth::Ready,
        high_confidence_liquidity_snapshot_with_entry(),
    );

    assert!(decision.alpha_decision.is_none());
    assert!(decision.market_structure_context.is_none());
    let text = format_scan_decision_cn(&decision);
    assert!(text.contains("Alpha未命中"));
    assert!(!text.contains("[扫描结果]"));
    assert!(!text.contains("候选位置"));
    assert!(!text.contains("交易模板"));
}

#[test]
fn scan_decision_cn_is_visible_without_tracing_logs() {
    let text = format_scan_decision_cn(&MarketDecision {
        ts: 1,
        window_start: 0,
        scan_minute: 3,
        data_health: DataHealth::Ready,
        grade: MarketGrade::C,
        state: MarketState::Chop,
        direction: MarketDirection::Range,
        advice: MarketAdvice::NoTrade,
        severity: AlertSeverity::Warning,
        score: 40,
        oi_state: OiState::Healthy,
        reasons: vec!["盘口低可信，只允许观察".into()],
        alpha_decision: None,
        alpha_candidates: Vec::new(),
        market_structure_context: None,
        liquidity_context: None,
        features: FeatureSnapshot::default(),
    });

    assert!(text.contains("[实时观察] 第3分钟"));
    assert!(text.contains("Alpha未命中"));
    assert!(text.contains("行情噪音存在，持续过滤中"));
    assert!(text.contains("执行=false"));
    assert!(!text.contains("10分钟结论"));
    assert!(!text.contains("主策略="));
    assert!(!text.contains("原因："));
    assert!(!text.contains("盘口低可信，只允许观察"));
}

#[test]
fn scan_decision_cn_hides_key_levels_below_b_grade() {
    let mut decision = MarketDecision {
        ts: 1,
        window_start: 0,
        scan_minute: 5,
        data_health: DataHealth::Ready,
        grade: MarketGrade::C,
        state: MarketState::Chop,
        direction: MarketDirection::Range,
        advice: MarketAdvice::NoTrade,
        severity: AlertSeverity::Warning,
        score: 45,
        oi_state: OiState::Healthy,
        reasons: vec!["质量不足".into()],
        alpha_decision: None,
        alpha_candidates: Vec::new(),
        market_structure_context: Some(crate::market_structure::MarketStructureContext {
            setup_type: crate::market_structure::SetupType::UpperSweepFailureShort,
            phase: crate::market_structure::MarketStructurePhase::ObserveTrigger,
            trigger_level: Some(63_500.0),
            confirmation_level: Some(63_450.0),
            entry_zone: Some(crate::market_structure::PriceZone {
                low: 63_400.0,
                high: 63_450.0,
            }),
            invalidation_level: Some(63_560.0),
            first_target: Some(63_200.0),
            safety_buffer_grade: crate::market_structure::SafetyBufferGrade::C,
            liquidity_reason: "只观察".to_string(),
            execution_allowed: false,
        }),
        liquidity_context: Some(high_confidence_liquidity_snapshot_with_entry()),
        features: FeatureSnapshot::default(),
    };
    decision
        .liquidity_context
        .as_mut()
        .and_then(|snapshot| snapshot.snapshot.liquidity_map.monitor.as_mut())
        .expect("monitor")
        .trade_flow = Some(crate::liquidity::domain::types::TradeFlowSummary {
        price_change_10s_bps: Some(1.0),
        price_change_60s_bps: Some(3.0),
        cvd_delta_10s: 2.0,
        cvd_delta_60s: 5.0,
        cvd_trend: crate::liquidity::domain::types::CvdTrend::Up,
        price_volume_relation: crate::liquidity::domain::types::PriceVolumeRelation::Consistent,
        window_10s: crate::liquidity::domain::types::TradeWindowFlow {
            aggressive_buy_qty: 3.0,
            aggressive_sell_qty: 1.0,
            net_qty: 2.0,
        },
        window_60s: crate::liquidity::domain::types::TradeWindowFlow {
            aggressive_buy_qty: 8.0,
            aggressive_sell_qty: 3.0,
            net_qty: 5.0,
        },
    });

    let text = format_scan_decision_cn(&decision);

    assert!(text.contains("[实时观察]"));
    assert!(text.contains("Alpha未命中"));
    assert!(text.contains("行情噪音存在，持续过滤中"));
    assert!(text.contains("执行=false"));
    assert!(!text.contains("10分钟结论"));
    assert!(!text.contains("结构观察："));
    assert!(!text.contains("交易位置："));
    assert!(!text.contains("候选位置："));
    assert!(!text.contains("触发位=63500.00"));
    assert!(!text.contains("盘口诊断="));
    assert!(!text.contains("旧结构="));
    assert!(!text.contains("原因："));
}

#[test]
fn c_grade_waiting_for_high_confidence_reports_grade_gate_first() {
    let text = format_legacy_decision_cn_for_test(&MarketDecision {
        ts: 1,
        window_start: 0,
        scan_minute: 3,
        data_health: DataHealth::Ready,
        grade: MarketGrade::C,
        state: MarketState::Chop,
        direction: MarketDirection::Range,
        advice: MarketAdvice::NoTrade,
        severity: AlertSeverity::Warning,
        score: 45,
        oi_state: OiState::Healthy,
        reasons: vec![
            "10m window up but 1m momentum is retracing".into(),
            "高可信盘口未就绪，跳过执行级分析".into(),
        ],
        alpha_decision: None,
        alpha_candidates: Vec::new(),
        market_structure_context: None,
        liquidity_context: None,
        features: FeatureSnapshot::default(),
    });

    assert!(text.contains("结构阶段=等级不足，未进入结构判断"));
    assert!(text.contains("卡点=等级不足"));
    assert!(text.contains("关键位点=仅A/B展示"));
    assert!(!text.contains("结构阶段=未接入"));
    assert!(!text.contains("结构阶段=等待高可信盘口"));
    assert!(!text.contains("关键位点=等待高可信盘口"));
    assert!(!text.contains("高可信盘口未就绪"));
}

#[test]
fn low_grade_decision_does_not_add_high_confidence_wait_reason() {
    let mut decision = d_grade_decision();

    mark_waiting_for_high_confidence(&mut decision);

    assert!(
        !decision
            .reasons
            .iter()
            .any(|reason| reason.contains("高可信盘口未就绪"))
    );
    let text = format_legacy_decision_cn_for_test(&decision);
    assert!(text.contains("结构阶段=等级不足，未进入结构判断"));
    assert!(!text.contains("未接入"));
}

#[test]
fn low_grade_realtime_liquidity_does_not_generate_structure_position() {
    let config = Config::default();
    let mut decision = d_grade_decision();
    let live_window = live_window_at(63_577.0);
    let snapshot = liquidity_snapshot(
        63_577.0,
        DataConfidence::Medium,
        OrderBookStatus::Ready,
        false,
    );

    apply_liquidity_snapshot_to_decision(
        &config,
        &live_window,
        &mut decision,
        DataHealth::Ready,
        snapshot,
    );

    assert!(decision.market_structure_context.is_none());
    assert!(decision.liquidity_context.is_some());
    assert!(
        !decision
            .reasons
            .iter()
            .any(|reason| reason.contains("候选位置已生成"))
    );
    assert!(
        !decision
            .reasons
            .iter()
            .any(|reason| reason.contains("结构观察"))
    );

    let text = format_legacy_decision_cn_for_test(&decision);
    assert!(text.contains("结构阶段=等级不足，未进入结构判断"));
    assert!(text.contains("关键位点=仅A/B展示"));
    assert!(text.contains("执行=false"));
    assert!(!text.contains("未接入"));
    assert!(!text.contains("结构观察："));
    assert!(!text.contains("候选位置："));
    assert!(!text.contains("候选位置已生成"));
}

#[test]
fn low_confidence_liquidity_cannot_feed_strategy_structure() {
    assert!(!liquidity_snapshot_can_feed_strategy(
        DataConfidence::Low,
        OrderBookStatus::Ready,
        true,
        DataHealth::Ready,
    ));
    assert!(!liquidity_snapshot_can_feed_strategy(
        DataConfidence::High,
        OrderBookStatus::Stale,
        true,
        DataHealth::Ready,
    ));
    assert!(!liquidity_snapshot_can_feed_strategy(
        DataConfidence::High,
        OrderBookStatus::Ready,
        false,
        DataHealth::Ready,
    ));
    assert!(!liquidity_snapshot_can_feed_strategy(
        DataConfidence::Medium,
        OrderBookStatus::Ready,
        true,
        DataHealth::Ready,
    ));
}

#[test]
fn high_confidence_requires_high_data_execution_grade_and_all_feeds() {
    let config = Config::default();
    let high = high_confidence_liquidity_snapshot_with_entry();

    assert!(high_confidence_snapshot_can_feed_strategy(
        &config,
        &high,
        DataHealth::Ready
    ));

    let mut missing_book_ticker = high.clone();
    missing_book_ticker.snapshot.latency.book_ticker = None;
    assert!(!high_confidence_snapshot_can_feed_strategy(
        &config,
        &missing_book_ticker,
        DataHealth::Ready
    ));

    let mut medium = high;
    medium.snapshot.data_confidence = DataConfidence::Medium;
    assert!(!high_confidence_snapshot_can_feed_strategy(
        &config,
        &medium,
        DataHealth::Ready
    ));
}

#[test]
fn high_confidence_requires_each_feed_total_latency() {
    let config = Config::default();
    let mut snapshot = high_confidence_liquidity_snapshot_with_entry();
    snapshot
        .snapshot
        .latency
        .depth
        .as_mut()
        .expect("depth feed")
        .total_latency_ms = None;

    assert!(!high_confidence_snapshot_can_feed_strategy(
        &config,
        &snapshot,
        DataHealth::Ready
    ));

    let diagnostics = liquidity_readiness_diagnostics(
        &config,
        DataHealth::Ready,
        Duration::ZERO,
        1,
        Some(&snapshot),
        None,
    );

    assert!(diagnostics.missing_feeds.contains(&"depth".to_string()));
    assert!(
        diagnostics
            .blockers
            .contains(&"missing_feed:depth".to_string())
    );

    let mut stale_depth = high_confidence_liquidity_snapshot_with_entry();
    stale_depth
        .snapshot
        .latency
        .depth
        .as_mut()
        .expect("depth feed")
        .total_latency_ms = Some(config.liquidity.max_signal_latency_ms + 1);
    assert!(!high_confidence_snapshot_can_feed_strategy(
        &config,
        &stale_depth,
        DataHealth::Ready
    ));
}

#[test]
fn b_grade_non_execution_liquidity_no_longer_generates_legacy_candidate_position() {
    let config = Config::default();
    let mut decision = b_grade_decision();
    let snapshot = liquidity_snapshot(
        63_577.0,
        DataConfidence::Medium,
        OrderBookStatus::Ready,
        false,
    );

    apply_liquidity_snapshot_to_decision(
        &config,
        &live_window_at(63_577.0),
        &mut decision,
        DataHealth::Ready,
        snapshot,
    );

    assert!(decision.alpha_decision.is_none());
    assert!(decision.market_structure_context.is_none());
    assert_eq!(decision.advice, MarketAdvice::SmallSize);

    let text = format_scan_decision_cn(&decision);
    assert!(text.contains("Alpha未命中"));
    assert!(!text.contains("候选位置：触发位="));
    assert!(!text.contains("[扫描结果]"));
}

#[test]
fn liquidity_readiness_diagnostics_include_scan_decision_context() {
    let config = Config::default();
    let snapshot = liquidity_snapshot(63_577.0, DataConfidence::Low, OrderBookStatus::Stale, false);
    let mut decision = b_grade_decision();
    decision.reasons = vec![
        "1m/5m trend alignment is weak".to_string(),
        "fakeout rate is high".to_string(),
    ];
    mark_waiting_for_high_confidence(&mut decision);

    let diagnostics = liquidity_readiness_diagnostics_with_decision(
        liquidity_readiness_diagnostics(
            &config,
            DataHealth::WarmingUp,
            Duration::from_secs(5),
            50,
            Some(&snapshot),
            None,
        ),
        &decision,
    );

    assert_eq!(diagnostics.scan_minute, Some(3));
    assert_eq!(diagnostics.grade, Some(MarketGrade::B));
    assert_eq!(diagnostics.score, Some(60));
    assert!(
        diagnostics
            .blockers
            .contains(&"orderbook_not_ready:Stale".to_string())
    );
    assert!(
        diagnostics
            .decision_reasons
            .contains(&"1m/5m trend alignment is weak".to_string())
    );
    assert!(
        diagnostics
            .decision_reasons
            .contains(&"高可信盘口未就绪，跳过执行级分析".to_string())
    );
}

#[test]
fn b_grade_low_confidence_liquidity_does_not_generate_legacy_candidate() {
    let config = Config::default();
    let mut decision = b_grade_decision();
    let live_window = live_window_at(63_577.0);
    let liquidity_snapshot =
        liquidity_snapshot(63_577.0, DataConfidence::Low, OrderBookStatus::Stale, false);

    apply_liquidity_snapshot_to_decision(
        &config,
        &live_window,
        &mut decision,
        DataHealth::Ready,
        liquidity_snapshot,
    );

    let text = format_scan_decision_cn(&decision);

    assert_eq!(decision.advice, MarketAdvice::SmallSize);
    assert!(decision.alpha_decision.is_none());
    assert!(decision.market_structure_context.is_none());
    assert!(text.contains("Alpha未命中"));
    assert!(!text.contains("候选位置：触发位="));
    assert!(!text.contains("盘口缺depth/aggTrade/bookTicker"));
}

#[test]
fn high_confidence_liquidity_with_warming_data_does_not_output_legacy_candidate_position() {
    let config = Config::default();
    let mut decision = b_grade_decision();
    decision.data_health = DataHealth::WarmingUp;
    let live_window = live_window_at(63_577.0);
    let liquidity_snapshot = high_confidence_liquidity_snapshot_with_entry();

    apply_liquidity_snapshot_to_decision(
        &config,
        &live_window,
        &mut decision,
        DataHealth::WarmingUp,
        liquidity_snapshot,
    );

    let text = format_scan_decision_cn(&decision);

    assert_eq!(decision.advice, MarketAdvice::SmallSize);
    assert!(decision.alpha_decision.is_none());
    assert!(decision.market_structure_context.is_none());
    assert!(text.contains("Alpha未命中"));
    assert!(!text.contains("候选位置：触发位="));
    assert!(!text.contains("缺失数据：策略K线/现货确认预热"));
}

#[test]
fn high_confidence_liquidity_with_stale_data_reports_market_data_expired() {
    let config = Config::default();
    let mut decision = b_grade_decision();
    decision.data_health = DataHealth::Stale;
    let live_window = live_window_at(63_577.0);
    let liquidity_snapshot = high_confidence_liquidity_snapshot_with_entry();

    apply_liquidity_snapshot_to_decision(
        &config,
        &live_window,
        &mut decision,
        DataHealth::Stale,
        liquidity_snapshot,
    );

    let text = format_scan_decision_cn(&decision);

    assert_eq!(decision.advice, MarketAdvice::SmallSize);
    assert!(decision.market_structure_context.is_none());
    assert!(text.contains("Alpha未命中"));
    assert!(!text.contains("结构阶段=等待策略数据就绪"));
    assert!(!text.contains("缺失数据：策略行情过期"));
}

#[test]
fn realtime_mode_disables_observation_latch_by_default() {
    let config = Config::default();
    assert_eq!(config.liquidity.observation_latch_secs, 0);
}

#[test]
fn realtime_fallback_snapshot_does_not_generate_legacy_candidate_without_alpha() {
    let config = Config::default();
    let mut decision = b_grade_decision();
    let live_window = live_window_at(63_577.0);
    let current_snapshot =
        liquidity_snapshot(63_577.0, DataConfidence::Low, OrderBookStatus::Ready, false);

    assert!(!apply_realtime_fallback_snapshot_to_decision(
        &config,
        &live_window,
        &mut decision,
        DataHealth::Ready,
        Some(current_snapshot),
    ));

    assert!(decision.alpha_decision.is_none());
    assert!(decision.market_structure_context.is_none());
    let text = format_scan_decision_cn(&decision);
    assert!(text.contains("Alpha未命中"));
    assert!(!text.contains("候选位置：触发位="));
    assert!(!text.contains("第一目标="));
}

#[test]
fn readiness_diagnostics_separate_liquidity_readiness_from_data_health() {
    let config = Config::default();
    let snapshot = high_confidence_liquidity_snapshot_with_entry();

    let diagnostics = liquidity_readiness_diagnostics(
        &config,
        DataHealth::WarmingUp,
        Duration::from_secs(5),
        50,
        Some(&snapshot),
        None,
    );

    assert!(diagnostics.high_confidence_ready);
    assert!(
        diagnostics
            .blockers
            .contains(&"data_health_not_ready:WarmingUp".to_string())
    );
    assert!(diagnostics.missing_feeds.is_empty());
    assert_eq!(diagnostics.data_confidence, Some(DataConfidence::High));
    assert_eq!(diagnostics.orderbook_status, Some(OrderBookStatus::Ready));
    assert_eq!(diagnostics.snapshot_execution_grade, Some(true));
    assert_eq!(diagnostics.latency_execution_grade, Some(true));
}

#[test]
fn readiness_diagnostics_marks_stale_book_ticker_as_missing_feed() {
    let config = Config::default();
    let mut snapshot = high_confidence_liquidity_snapshot_with_entry();
    snapshot.snapshot.is_execution_grade = false;
    snapshot.snapshot.latency.is_execution_grade = false;
    let stale_latency = config.liquidity.max_signal_latency_ms + 1;
    snapshot.snapshot.latency.max_total_latency_ms = Some(stale_latency);
    snapshot
        .snapshot
        .latency
        .book_ticker
        .as_mut()
        .expect("book ticker feed")
        .total_latency_ms = Some(stale_latency);

    let diagnostics = liquidity_readiness_diagnostics(
        &config,
        DataHealth::Ready,
        Duration::from_secs(5),
        50,
        Some(&snapshot),
        None,
    );

    assert!(!diagnostics.high_confidence_ready);
    assert!(
        diagnostics
            .missing_feeds
            .contains(&"book_ticker".to_string())
    );
    assert!(
        diagnostics
            .blockers
            .contains(&"missing_feed:book_ticker".to_string())
    );
    assert!(diagnostics.blockers.contains(&format!(
        "max_total_latency_exceeded:{}>{}",
        stale_latency, config.liquidity.max_signal_latency_ms
    )));
}

#[tokio::test]
async fn waiting_for_high_confidence_skips_continuous_low_snapshots() {
    let config = Config::default();
    let low = liquidity_snapshot(63_577.0, DataConfidence::Low, OrderBookStatus::Stale, false);
    let mut snapshots = VecDeque::from([low.clone(), low]);

    let result = wait_for_high_confidence_snapshot(
        &config,
        DataHealth::Ready,
        Duration::from_millis(1),
        Duration::from_millis(1),
        || std::future::ready(Ok(snapshots.pop_front())),
    )
    .await
    .expect("wait should not error");

    assert!(result.snapshot.is_none());
    assert!(result.last_snapshot.is_some());
    assert!(!result.diagnostics.high_confidence_ready);
    assert_eq!(result.diagnostics.poll_count, 1);
    assert!(
        result
            .diagnostics
            .blockers
            .contains(&"data_confidence_not_high:Low".to_string())
    );
    assert!(
        result
            .diagnostics
            .blockers
            .contains(&"orderbook_not_ready:Stale".to_string())
    );
}

#[tokio::test]
async fn waiting_for_high_confidence_uses_second_ready_snapshot() {
    let config = Config::default();
    let low = liquidity_snapshot(63_577.0, DataConfidence::Low, OrderBookStatus::Stale, false);
    let high = high_confidence_liquidity_snapshot_with_entry();
    let mut snapshots = VecDeque::from([low, high]);

    let result = wait_for_high_confidence_snapshot(
        &config,
        DataHealth::Ready,
        Duration::from_millis(50),
        Duration::from_millis(1),
        || std::future::ready(Ok(snapshots.pop_front())),
    )
    .await
    .expect("wait should not error");
    assert!(result.diagnostics.high_confidence_ready);
    let snapshot = result.snapshot.expect("second snapshot should be accepted");

    let mut decision = b_grade_decision();
    let live_window = live_window_at(99_120.0);
    apply_liquidity_snapshot_to_decision(
        &config,
        &live_window,
        &mut decision,
        DataHealth::Ready,
        snapshot,
    );

    assert!(decision.alpha_decision.is_none());
    assert!(decision.market_structure_context.is_none());
}

#[tokio::test]
async fn waiting_for_high_confidence_times_out_stuck_fetch() {
    let config = Config::default();
    let started = std::time::Instant::now();

    let result = wait_for_high_confidence_snapshot(
        &config,
        DataHealth::Ready,
        Duration::from_millis(5),
        Duration::from_millis(1),
        || async {
            tokio::time::sleep(Duration::from_secs(60)).await;
            Ok(None)
        },
    )
    .await
    .expect("stuck fetch should be treated as not ready");

    assert!(result.snapshot.is_none());
    assert!(started.elapsed() < Duration::from_millis(250));
    assert!(
        result
            .diagnostics
            .blockers
            .iter()
            .any(|blocker| blocker.contains("liquidity_fetch_timeout"))
    );
}

#[test]
fn b_grade_high_confidence_entry_no_longer_uses_legacy_candidate_execution() {
    let config = Config::default();
    let mut decision = b_grade_decision();
    decision.features.kline_structure = KlineStructureSnapshot {
        ready: true,
        bias: KlineStructureBias::Long,
        setup: KlineStructureSetup::LongSweepReclaim,
        range_high_35: Some(99_700.0),
        range_low_35: Some(99_000.0),
        mid_35: Some(99_350.0),
        position_in_range: Some(0.65),
        quality_score: 75,
        sweep_reclaim: true,
    };

    apply_liquidity_snapshot_to_decision(
        &config,
        &live_window_at(99_030.0),
        &mut decision,
        DataHealth::Ready,
        high_confidence_liquidity_snapshot_with_entry_at(99_030.0),
    );

    assert!(decision.alpha_decision.is_none());
    assert!(decision.market_structure_context.is_none());
    assert!(
        !decision
            .reasons
            .iter()
            .any(|reason| reason.contains("B级仅候选"))
    );
    let text = format_scan_decision_cn(&decision);
    assert!(text.contains("Alpha未命中"));
    assert!(!text.contains("候选位置：触发位="));
}

#[test]
fn a_minus_high_confidence_entry_can_execute_when_structure_agrees() {
    let config = Config::default();
    let mut decision = a_minus_decision_with_35k_bias(KlineStructureBias::Long);

    apply_liquidity_snapshot_to_decision(
        &config,
        &live_window_at(99_030.0),
        &mut decision,
        DataHealth::Ready,
        high_confidence_liquidity_snapshot_with_entry_at(99_030.0),
    );

    assert!(decision.alpha_decision.is_none());
    assert!(decision.market_structure_context.is_none());
    assert_eq!(decision.advice, MarketAdvice::SmallSize);
    let text = format_scan_decision_cn(&decision);
    assert!(text.contains("Alpha未命中"));
    assert!(!text.contains("执行结论=可执行"));
    assert!(!text.contains("交易位置：触发位="));
}

#[test]
fn a_minus_high_confidence_entry_blocks_when_35k_structure_conflicts() {
    let config = Config::default();
    let mut decision = a_minus_decision_with_35k_bias(KlineStructureBias::Long);
    decision.features.kline_structure.bias = KlineStructureBias::Short;
    decision.features.kline_structure.setup = KlineStructureSetup::ShortSweepRejection;
    decision.reasons = vec!["35K structure bias short".into()];

    apply_liquidity_snapshot_to_decision(
        &config,
        &live_window_at(99_120.0),
        &mut decision,
        DataHealth::Ready,
        high_confidence_liquidity_snapshot_with_entry(),
    );

    assert!(decision.alpha_decision.is_none());
    assert!(decision.market_structure_context.is_none());
    assert_eq!(decision.advice, MarketAdvice::SmallSize);
    let text = format_scan_decision_cn(&decision);
    assert!(text.contains("Alpha未命中"));
    assert!(!text.contains("35K结构冲突"));
    assert!(!text.contains("候选位置：触发位="));
}

#[test]
fn short_decision_never_displays_long_candidate_target_above_price() {
    let config = Config::default();
    let mut decision = a_minus_decision_with_35k_bias(KlineStructureBias::Short);

    apply_liquidity_snapshot_to_decision(
        &config,
        &live_window_at(99_120.0),
        &mut decision,
        DataHealth::Ready,
        high_confidence_liquidity_snapshot_with_entry(),
    );

    assert!(decision.alpha_decision.is_none());
    assert!(decision.market_structure_context.is_none());
    let text = format_scan_decision_cn(&decision);
    assert!(text.contains("Alpha未命中"));
    assert!(!text.contains("第一目标="));
}

#[test]
fn scan_decision_cn_shows_trade_location_fields() {
    let text = format_legacy_decision_cn_for_test(&MarketDecision {
        ts: 1,
        window_start: 0,
        scan_minute: 5,
        data_health: DataHealth::Ready,
        grade: MarketGrade::A,
        state: MarketState::LiquiditySweep,
        direction: MarketDirection::Long,
        advice: MarketAdvice::AllowTrade,
        severity: AlertSeverity::Info,
        score: 82,
        oi_state: OiState::Healthy,
        reasons: vec!["下沿扫流动性失败，重新站回区间".into()],
        alpha_decision: None,
        alpha_candidates: Vec::new(),
        market_structure_context: Some(crate::market_structure::MarketStructureContext {
            setup_type: crate::market_structure::SetupType::LowerSweepFailureLong,
            phase: crate::market_structure::MarketStructurePhase::EntryWindowOpen,
            trigger_level: Some(63_250.0),
            confirmation_level: Some(63_280.0),
            entry_zone: Some(crate::market_structure::PriceZone {
                low: 63_280.0,
                high: 63_340.0,
            }),
            invalidation_level: Some(63_210.0),
            first_target: Some(63_470.0),
            safety_buffer_grade: crate::market_structure::SafetyBufferGrade::A,
            liquidity_reason: "下方卖侧流动性已扫，买墙吸收确认".to_string(),
            execution_allowed: true,
        }),
        liquidity_context: None,
        features: FeatureSnapshot::default(),
    });

    assert!(text.contains("交易模板=下扫失败做多"));
    assert!(text.contains("触发位=63250.00"));
    assert!(text.contains("确认位=63280.00"));
    assert!(text.contains("开仓区=63280.00-63340.00"));
    assert!(text.contains("失效位=63210.00"));
    assert!(text.contains("第一目标=63470.00"));
    assert!(text.contains("流动性=下方卖侧流动性已扫，买墙吸收确认"));
}

#[test]
fn scan_decision_cn_reports_safety_buffer_before_generic_candidate_blocker() {
    let text = format_legacy_decision_cn_for_test(&MarketDecision {
        ts: 1,
        window_start: 0,
        scan_minute: 0,
        data_health: DataHealth::Ready,
        grade: MarketGrade::AMinus,
        state: MarketState::TrendDown,
        direction: MarketDirection::Short,
        advice: MarketAdvice::NoTrade,
        severity: AlertSeverity::Warning,
        score: 75,
        oi_state: OiState::Healthy,
        reasons: vec!["10m window down with 5m confirmation".into()],
        alpha_decision: None,
        alpha_candidates: Vec::new(),
        market_structure_context: Some(crate::market_structure::MarketStructureContext {
            setup_type: crate::market_structure::SetupType::UpperSweepFailureShort,
            phase: crate::market_structure::MarketStructurePhase::ObserveTrigger,
            trigger_level: Some(63_857.50),
            confirmation_level: Some(63_825.62),
            entry_zone: Some(crate::market_structure::PriceZone {
                low: 63_761.85,
                high: 63_857.50,
            }),
            invalidation_level: Some(63_908.51),
            first_target: Some(63_730.00),
            safety_buffer_grade: crate::market_structure::SafetyBufferGrade::C,
            liquidity_reason: "候选位置：关键位未完成成交/盘口确认，只生成计划，不开放执行"
                .to_string(),
            execution_allowed: false,
        }),
        liquidity_context: None,
        features: FeatureSnapshot::default(),
    });

    assert!(text.contains("交易模板=上扫失败做空 | 安全垫=C | 执行=false"));
    assert!(text.contains("卡点=安全垫不足"));
    assert!(!text.contains("卡点=候选计划，等待成交/盘口确认"));
}

#[test]
fn scan_decision_cn_displays_a_minus_label_and_key_levels() {
    let text = format_legacy_decision_cn_for_test(&MarketDecision {
        ts: 1,
        window_start: 0,
        scan_minute: 0,
        data_health: DataHealth::Ready,
        grade: MarketGrade::AMinus,
        state: MarketState::TrendUp,
        direction: MarketDirection::Long,
        advice: MarketAdvice::SmallSize,
        severity: AlertSeverity::Info,
        score: 75,
        oi_state: OiState::Healthy,
        reasons: vec!["A- 小仓试探；等待执行确认".into()],
        alpha_decision: None,
        alpha_candidates: Vec::new(),
        market_structure_context: Some(crate::market_structure::MarketStructureContext {
            setup_type: crate::market_structure::SetupType::None,
            phase: crate::market_structure::MarketStructurePhase::ObserveTrigger,
            trigger_level: Some(64_450.10),
            confirmation_level: None,
            entry_zone: None,
            invalidation_level: None,
            first_target: None,
            safety_buffer_grade: crate::market_structure::SafetyBufferGrade::C,
            liquidity_reason: "关键位未完成确认，触发只观察".to_string(),
            execution_allowed: false,
        }),
        liquidity_context: None,
        features: FeatureSnapshot::default(),
    });

    assert!(text.contains("等级=A-"));
    assert!(text.contains("卡点=只到触发位，确认位/开仓区未形成"));
    assert!(text.contains("观察位置：触发位=64450.10"));
    assert!(text.contains("执行位置=未生成"));
    assert!(!text.contains("交易位置：触发位=64450.10"));
    assert!(text.contains("执行=false"));
}

#[test]
fn scan_decision_cn_marks_unformed_b_grade_levels_explicitly() {
    let text = format_legacy_decision_cn_for_test(&MarketDecision {
        ts: 1,
        window_start: 0,
        scan_minute: 5,
        data_health: DataHealth::Ready,
        grade: MarketGrade::B,
        state: MarketState::TrendDown,
        direction: MarketDirection::Short,
        advice: MarketAdvice::NoTrade,
        severity: AlertSeverity::Warning,
        score: 60,
        oi_state: OiState::Healthy,
        reasons: vec!["fakeout rate is high".into()],
        alpha_decision: None,
        alpha_candidates: Vec::new(),
        market_structure_context: Some(crate::market_structure::MarketStructureContext {
            setup_type: crate::market_structure::SetupType::None,
            phase: crate::market_structure::MarketStructurePhase::ObserveTrigger,
            trigger_level: Some(63_594.90),
            confirmation_level: None,
            entry_zone: None,
            invalidation_level: None,
            first_target: None,
            safety_buffer_grade: crate::market_structure::SafetyBufferGrade::C,
            liquidity_reason: "关键位未完成确认，触发只观察".to_string(),
            execution_allowed: false,
        }),
        liquidity_context: None,
        features: FeatureSnapshot::default(),
    });

    assert!(text.contains("观察位置：触发位=63594.90"));
    assert!(text.contains("执行位置=未生成"));
    assert!(!text.contains("交易位置：触发位=63594.90"));
    assert!(text.contains("卡点=只到触发位，确认位/开仓区未形成"));
    assert!(text.contains("确认位=等待确认"));
    assert!(text.contains("开仓区=未开放"));
    assert!(text.contains("失效位=未形成"));
    assert!(text.contains("第一目标=未形成"));
}

#[test]
fn realtime_alpha_display_hides_legacy_candidate_positions_when_alpha_misses() {
    let mut decision = b_grade_decision();
    decision.market_structure_context = Some(crate::market_structure::MarketStructureContext {
        setup_type: crate::market_structure::SetupType::LowerSweepFailureLong,
        phase: crate::market_structure::MarketStructurePhase::ObserveTrigger,
        trigger_level: Some(64_502.90),
        confirmation_level: Some(64_535.15),
        entry_zone: Some(crate::market_structure::PriceZone {
            low: 64_502.90,
            high: 64_599.66,
        }),
        invalidation_level: Some(64_451.30),
        first_target: Some(64_577.00),
        safety_buffer_grade: crate::market_structure::SafetyBufferGrade::C,
        liquidity_reason: "候选位置：关键位未完成成交/盘口确认，只生成计划，不开放执行".to_string(),
        execution_allowed: false,
    });
    decision.liquidity_context = Some(high_confidence_liquidity_snapshot_with_entry());

    let text = format_scan_decision_cn(&decision);

    assert!(text.contains("[实时观察]"));
    assert!(text.contains("Alpha未命中"));
    assert!(text.contains("行情噪音存在，持续过滤中"));
    assert!(!text.contains("背景评分="));
    assert!(!text.contains("旧结构="));
    assert!(!text.contains("盘口诊断="));
    assert!(!text.contains("候选位置：触发位="));
    assert!(!text.contains("交易模板="));
    assert!(!text.contains("开仓区=64502.90-64599.66"));
}

#[test]
fn concise_error_strips_rustls_documentation_urls() {
    let err = anyhow::anyhow!(
        "websocket read failed: IO error: peer closed connection: https://docs.rs/rustls/latest/rustls/manual"
    );

    let text = concise_error(&err);

    assert!(text.contains("websocket read failed"));
    assert!(!text.contains("https://docs.rs"));
}

#[test]
fn concise_error_keeps_underlying_connection_cause() {
    let err = anyhow::anyhow!("connection refused")
        .context("transport error")
        .context("failed to connect websocket");

    let text = concise_error(&err);

    assert!(text.contains("failed to connect websocket"));
    assert!(text.contains("transport error"));
    assert!(text.contains("connection refused"));
}
