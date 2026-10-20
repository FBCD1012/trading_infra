use super::{LiquidityEngineSnapshot, build_api_events};
use crate::config::Config;
use crate::liquidity::{
    domain::types::{
        AbsorptionSignal, CurrentPriceSource, DataConfidence, DepthPressure, LiquidityMap,
        LiquiditySide, LiquiditySource, LiquidityStatus, MonitorSnapshot, OrderBookStatus,
        SpoofRisk, WallEventSummary, WallQuality,
    },
    microstructure::{DepthBehaviorSnapshotV1, DepthBehaviorWindowRow},
    service::contracts::{
        FeedLatencySnapshot, HighSignalDisplayMode, HighSignalSnapshot, HighSignalType,
        LiquidityApiEventPayloadV1, LiquidityEventKind, LiquidityFeedKind,
        LiquidityLatencySnapshot, MarketClockSnapshot,
    },
};
use chrono::{Duration, Utc};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration as StdDuration,
};

#[tokio::test]
async fn liquidity_watch_does_not_wait_for_remote_bootstrap() {
    let previous_futures_rest = std::env::var("BINANCE_FUTURES_REST").ok();
    unsafe {
        std::env::set_var("BINANCE_FUTURES_REST", "http://127.0.0.1:9");
    }

    let mut config = Config::default();
    let tape_root = std::env::temp_dir().join(format!(
        "liquidity-watch-market-tape-test-{}-{}",
        std::process::id(),
        Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    config.market_tape.root = tape_root.to_string_lossy().into_owned();
    config.market_tape.minimum_free_disk_gib = 0;
    let result =
        tokio::time::timeout(StdDuration::from_millis(500), super::watch(config, 500)).await;

    unsafe {
        if let Some(value) = previous_futures_rest {
            std::env::set_var("BINANCE_FUTURES_REST", value);
        } else {
            std::env::remove_var("BINANCE_FUTURES_REST");
        }
    }

    let handle = result
        .expect("liquidity watch must not block on REST bootstrap")
        .expect("liquidity watch should start in degraded mode");
    handle
        .shutdown()
        .await
        .expect("degraded liquidity watch should shut down cleanly");
    std::fs::remove_dir_all(tape_root).unwrap();
}

#[test]
fn liquidity_watch_policy_carries_path_risk_v2_feature_tape_configuration() {
    let mut config = Config::default();
    config.liquidity.path_risk_v2_feature_tape_enabled = true;
    config.liquidity.path_risk_v2_feature_tape_csv_path = "logs/test-path-v2.csv".into();
    config.liquidity.path_risk_v2_feature_tape_state_path = "logs/test-path-v2.json".into();
    config.liquidity.path_risk_v2_settlement_tape_csv_path = "logs/test-path-v2-settle.csv".into();
    config.liquidity.path_risk_v2_max_observation_age_ms = 1_500;

    let policy = super::watch_policy_from_config(&config);
    let tape = policy.path_risk_v2_feature_tape.expect("enabled tape");
    assert_eq!(
        tape.feature_path,
        std::path::PathBuf::from("logs/test-path-v2.csv")
    );
    assert_eq!(
        tape.state_path,
        std::path::PathBuf::from("logs/test-path-v2.json")
    );
    assert_eq!(
        tape.settlement_path,
        std::path::PathBuf::from("logs/test-path-v2-settle.csv")
    );
    assert_eq!(tape.max_observation_age_ms, 1_500);

    config.liquidity.path_risk_v2_feature_tape_enabled = false;
    assert!(
        super::watch_policy_from_config(&config)
            .path_risk_v2_feature_tape
            .is_none()
    );
}

#[tokio::test]
async fn liquidity_task_set_notifies_drain_task_and_joins_every_owner() {
    let (shutdown_tx, mut shutdown_rx) = tokio::sync::watch::channel(false);
    let drained = Arc::new(AtomicBool::new(false));
    let drained_by_task = Arc::clone(&drained);
    let drain_task = tokio::spawn(async move {
        shutdown_rx.changed().await.unwrap();
        drained_by_task.store(true, Ordering::SeqCst);
    });
    let abort_task = tokio::spawn(std::future::pending::<()>());
    let tasks = super::LiquidityTaskSet::new(shutdown_tx, vec![abort_task], vec![drain_task]);

    tasks.shutdown().await.unwrap();

    assert!(drained.load(Ordering::SeqCst));
}

#[tokio::test]
async fn liquidity_task_set_joins_remaining_drains_after_one_task_fails() {
    let (shutdown_tx, mut shutdown_rx) = tokio::sync::watch::channel(false);
    let second_drained = Arc::new(AtomicBool::new(false));
    let second_drained_by_task = Arc::clone(&second_drained);
    let failed_task = tokio::spawn(async move {
        panic!("injected liquidity drain failure");
    });
    let remaining_task = tokio::spawn(async move {
        shutdown_rx.changed().await.unwrap();
        tokio::time::sleep(StdDuration::from_millis(50)).await;
        second_drained_by_task.store(true, Ordering::SeqCst);
    });
    let tasks =
        super::LiquidityTaskSet::new(shutdown_tx, Vec::new(), vec![failed_task, remaining_task]);

    assert!(tasks.shutdown().await.is_err());
    assert!(
        second_drained.load(Ordering::SeqCst),
        "one failed task must not skip the remaining drain joins"
    );
}

fn base_map() -> LiquidityMap {
    LiquidityMap {
        status: LiquidityStatus::Ready,
        orderbook_status: OrderBookStatus::Ready,
        current_price: 100_000.0,
        current_price_source: CurrentPriceSource::AggTradeLast,
        range_high: Some(100_100.0),
        range_low: Some(99_900.0),
        window_open: 100_000.0,
        window_high: Some(100_080.0),
        window_low: Some(99_960.0),
        orderbook_summary: None,
        above: Vec::new(),
        below: Vec::new(),
        structure_profiles: Vec::new(),
        monitor: Some(MonitorSnapshot {
            data_confidence: DataConfidence::High,
            orderbook_age_ms: Some(100),
            trade_flow: None,
            tick_volume_profile: None,
            volume_profiles: Vec::new(),
            liquidation_flow: None,
            estimated_liquidation_map: None,
            retail_crowding: None,
            depth_bands: Vec::new(),
            depth_pressure: DepthPressure::Unavailable,
            wall_events: Vec::new(),
        }),
    }
}

fn high_signal() -> HighSignalSnapshot {
    HighSignalSnapshot {
        signal_type: HighSignalType::AbovePressure,
        signal_label: "上方压制".to_string(),
        structure_price: 100_050.0,
        distance_bps: 5.0,
        strength: 80,
        level_side: LiquiditySide::Above,
        level_sources: vec![LiquiditySource::RangeHigh],
        same_side_notional_5bps: 12_000_000.0,
        opposite_side_notional_5bps: 3_000_000.0,
        wall_notional: 5_000_000.0,
        wall_quality: Some(WallQuality::Confirmed),
        wall_persistence_secs: 35,
        signal_price: 100_000.0,
        captured_at: Utc::now(),
        signal_age_ms: Some(0),
        data_latency_ms: Some(80),
        is_execution_grade: true,
        message: "high signal".to_string(),
    }
}

fn snapshot(map: LiquidityMap, high_signal: Option<HighSignalSnapshot>) -> LiquidityEngineSnapshot {
    let now = Utc::now();
    LiquidityEngineSnapshot {
        generated_at: now,
        symbol: "BTCUSDT".to_string(),
        refresh_ms: 500,
        map,
        high_signal,
        pinned_high_signal: None,
        latency: LiquidityLatencySnapshot {
            depth: None,
            agg_trade: Some(FeedLatencySnapshot {
                feed: LiquidityFeedKind::AggTrade,
                exchange_event_time: Some(now - Duration::milliseconds(80)),
                transaction_time: Some(now - Duration::milliseconds(85)),
                local_received_at: Some(now - Duration::milliseconds(5)),
                engine_processed_at: now,
                emitted_at: now,
                feed_latency_ms: Some(75),
                engine_latency_ms: Some(5),
                total_latency_ms: Some(80),
                timing_v2: None,
            }),
            book_ticker: None,
            freshest: None,
            max_total_latency_ms: Some(80),
            max_orderbook_age_ms: Some(100),
            is_execution_grade: true,
        },
        market_clock: MarketClockSnapshot {
            latest_exchange_event_time: Some(now - Duration::milliseconds(80)),
            latest_transaction_time: Some(now - Duration::milliseconds(85)),
            latest_local_received_at: Some(now - Duration::milliseconds(5)),
            engine_processed_at: now,
            emitted_at: now,
        },
        closed_kline_health: Default::default(),
        signal_age_ms: Some(0),
        is_execution_grade: true,
        book_ticker: None,
        recent_agg_trades: Vec::new(),
        depth_behavior: None,
        depth_behavior_health: Default::default(),
        open_interest: crate::open_interest::OpenInterestSnapshotV1::default(),
        ten_minute_pricing: None,
    }
}

#[test]
fn api_snapshot_contains_required_top_level_fields() {
    let snapshot = snapshot(base_map(), Some(high_signal()));
    let api = snapshot.to_api_snapshot();

    assert_eq!(api.schema_version, "v1");
    assert_eq!(api.symbol, "BTCUSDT");
    assert_eq!(api.refresh_ms, 500);
    assert_eq!(api.snapshot.orderbook_status, OrderBookStatus::Ready);
    assert_eq!(api.snapshot.data_confidence, DataConfidence::High);
    assert!(api.snapshot.latency.is_execution_grade);
    assert!(
        api.snapshot
            .market_clock
            .latest_exchange_event_time
            .is_some()
    );
    assert_eq!(api.snapshot.signal_age_ms, Some(0));
    assert!(api.snapshot.is_execution_grade);
    assert!(api.snapshot.high_signal.is_some());
    assert_eq!(
        api.snapshot.high_signal_display_mode,
        HighSignalDisplayMode::Live
    );
    assert!(api.snapshot.pinned_high_signal.is_none());
    assert_eq!(
        api.snapshot.open_interest,
        crate::open_interest::OpenInterestSnapshotV1::default()
    );
}

#[test]
fn api_snapshot_exposes_optional_depth_behavior_summary() {
    let mut engine = snapshot(base_map(), None);
    let behavior = DepthBehaviorSnapshotV1::from_window(&DepthBehaviorWindowRow {
        window_start_ms: 1_700_000_000_000,
        window_secs: 5,
        row_count: 3,
        bid_pulling_count: 1,
        ask_pulling_count: 0,
        bid_refill_count: 0,
        ask_refill_count: 1,
        execute_count: 1,
        cancel_qty_est: 4.0,
        add_qty: 1.5,
        execute_qty_est: 2.0,
        max_churn_score: 0.4,
        max_vacuum_score: 0.4,
        bid_add_then_cancel_qty: 4.0,
        ask_add_then_cancel_qty: 0.0,
        bid_cancel_then_refill_qty: 0.0,
        ask_cancel_then_refill_qty: 0.0,
        bid_add_then_cancel_share: 0.4,
        ask_add_then_cancel_share: 0.0,
        bid_cancel_then_refill_share: 0.0,
        ask_cancel_then_refill_share: 0.0,
    });
    engine.depth_behavior = Some(behavior.clone());

    let api = engine.to_api_snapshot();

    assert_eq!(api.snapshot.depth_behavior, Some(behavior));
}

#[test]
fn api_snapshot_accepts_recorded_v1_payload_without_open_interest() {
    let api = snapshot(base_map(), None).to_api_snapshot();
    let mut value = serde_json::to_value(api).expect("snapshot serializes");
    value["snapshot"]
        .as_object_mut()
        .expect("snapshot object")
        .remove("open_interest");
    value["snapshot"]
        .as_object_mut()
        .expect("snapshot object")
        .remove("depth_behavior");
    value["snapshot"]
        .as_object_mut()
        .expect("snapshot object")
        .remove("depth_behavior_health");

    let restored: crate::liquidity::service::LiquidityApiSnapshotV1 =
        serde_json::from_value(value).expect("legacy v1 snapshot remains readable");

    assert_eq!(
        restored.snapshot.open_interest,
        crate::open_interest::OpenInterestSnapshotV1::default()
    );
    assert_eq!(restored.snapshot.depth_behavior, None);
    assert_eq!(
        restored.snapshot.depth_behavior_health,
        trading_core::liquidity_microstructure::DepthBehaviorHealthV1::default()
    );
}

#[test]
fn api_snapshot_marks_slow_data_as_not_execution_grade() {
    let mut snapshot = snapshot(base_map(), None);
    snapshot.latency.is_execution_grade = false;
    snapshot.latency.max_total_latency_ms = Some(900);
    snapshot.is_execution_grade = false;
    snapshot.signal_age_ms = None;
    let api = snapshot.to_api_snapshot();

    assert!(!api.snapshot.latency.is_execution_grade);
    assert!(!api.snapshot.is_execution_grade);
    assert_eq!(api.snapshot.high_signal, None);
    assert_eq!(
        api.snapshot.high_signal_display_mode,
        HighSignalDisplayMode::None
    );
    assert_eq!(api.snapshot.latency.max_total_latency_ms, Some(900));
}

#[test]
fn initial_watch_events_start_with_snapshot_updated_and_high_signal_changed() {
    let current = snapshot(base_map(), Some(high_signal()));
    let events = build_api_events(None, &current);

    assert_eq!(events[0].kind, LiquidityEventKind::SnapshotUpdated);
    assert!(
        events
            .iter()
            .any(|event| event.kind == LiquidityEventKind::HighSignalChanged)
    );
}

#[test]
fn emits_orderbook_status_and_wall_quality_changes_only_when_diff_detected() {
    let mut previous_map = base_map();
    previous_map.orderbook_status = OrderBookStatus::Ready;
    previous_map
        .monitor
        .as_mut()
        .expect("monitor")
        .wall_events
        .push(WallEventSummary {
            price: 100_020.0,
            side: LiquiditySide::Above,
            notional_usdt: 8_000_000.0,
            persistence_secs: 10,
            reliable: false,
            quality: WallQuality::Weak,
            spoof_risk: SpoofRisk::Medium,
            absorption_signal: AbsorptionSignal::None,
            spoof_score: 20,
            absorption_score: 0,
            trade_confirmation_qty: 0.0,
            refill_ratio: 0.0,
            reasons: vec!["初始墙".to_string()],
        });

    let mut current_map = previous_map.clone();
    current_map.orderbook_status = OrderBookStatus::Stale;
    current_map
        .monitor
        .as_mut()
        .expect("monitor")
        .data_confidence = DataConfidence::Low;
    current_map.monitor.as_mut().expect("monitor").wall_events[0].quality = WallQuality::Absorbing;
    current_map.monitor.as_mut().expect("monitor").wall_events[0].absorption_signal =
        AbsorptionSignal::Strong;

    let previous = snapshot(previous_map, None);
    let mut current = snapshot(current_map, None);
    current.latency.max_total_latency_ms = Some(81);
    let events = build_api_events(Some(&previous), &current);

    assert!(
        events
            .iter()
            .any(|event| event.kind == LiquidityEventKind::OrderbookStatusChanged)
    );
    assert!(
        events
            .iter()
            .any(|event| event.kind == LiquidityEventKind::WallQualityChanged)
    );
    assert!(
        events
            .iter()
            .any(|event| event.kind == LiquidityEventKind::LatencyUpdated)
    );

    let wall_event = events
        .iter()
        .find(|event| event.kind == LiquidityEventKind::WallQualityChanged)
        .expect("wall change");
    match &wall_event.payload {
        LiquidityApiEventPayloadV1::WallQualityChanged { change } => {
            assert_eq!(change.current.quality, WallQuality::Absorbing);
        }
        _ => panic!("expected wall quality change payload"),
    }
}

#[test]
fn emits_execution_signal_invalidated_when_latency_gate_blocks_previous_high() {
    let previous = snapshot(base_map(), Some(high_signal()));
    let mut current = snapshot(base_map(), None);
    current.latency.is_execution_grade = false;
    current.is_execution_grade = false;
    current.latency.max_total_latency_ms = Some(900);

    let events = build_api_events(Some(&previous), &current);

    assert!(
        events
            .iter()
            .any(|event| event.kind == LiquidityEventKind::ExecutionSignalInvalidated)
    );
}

#[test]
fn depth_resync_delay_uses_capped_exponential_backoff() {
    assert_eq!(super::depth_resync_delay_for_failure(0), StdDuration::ZERO);
    assert_eq!(
        super::depth_resync_delay_for_failure(1),
        StdDuration::from_secs(1)
    );
    assert_eq!(
        super::depth_resync_delay_for_failure(2),
        StdDuration::from_secs(2)
    );
    assert_eq!(
        super::depth_resync_delay_for_failure(3),
        StdDuration::from_secs(5)
    );
    assert_eq!(
        super::depth_resync_delay_for_failure(4),
        StdDuration::from_secs(5)
    );
    assert_eq!(
        super::depth_resync_delay_for_failure(20),
        StdDuration::from_secs(5)
    );
}

#[test]
fn book_ticker_rest_fallback_timeout_uses_network_tolerant_config() {
    let config = crate::config::Config::default();
    let policy = super::driver_policy::policy_from_config(&config);

    assert_eq!(
        super::book_ticker_rest_fallback_timeout(&policy),
        StdDuration::from_millis(3_000)
    );
}

#[test]
fn agg_trade_rest_fallback_timeout_uses_network_tolerant_config() {
    let config = crate::config::Config::default();
    let policy = super::driver_policy::policy_from_config(&config);

    assert_eq!(
        super::agg_trade_rest_fallback_timeout(&policy),
        StdDuration::from_millis(3_000)
    );
}

#[test]
fn depth_delta_tape_rows_use_recent_trades_to_split_execute_and_cancel() {
    let now = Utc::now();
    let mut trades = crate::buffer::rolling::RollingBuffer::new(16);
    trades.push(crate::liquidity::monitor::AggTradeSample {
        aggregate_trade_id: None,
        first_trade_id: None,
        last_trade_id: None,
        ts: now - chrono::Duration::milliseconds(200),
        price: 100.0,
        quantity: 1.5,
        aggressive_buy: false,
        exchange_event_time: Some(now - chrono::Duration::milliseconds(200)),
        transaction_time: Some(now - chrono::Duration::milliseconds(200)),
        local_received_at: now - chrono::Duration::milliseconds(200),
        committed_frame: None,
    });

    let rows = super::build_depth_delta_tape_rows(
        now.timestamp_millis(),
        &crate::liquidity::microstructure::DepthDeltaTapeMetadata {
            schema_version: "depth.v3".to_string(),
            observation_id: "depth:BTCUSDT:2".to_string(),
            symbol: "BTCUSDT".to_string(),
            exchange_event_time_ms: Some(now.timestamp_millis()),
            transaction_time_ms: Some(now.timestamp_millis()),
            received_time_ms: now.timestamp_millis(),
            first_update_id: 2,
            final_update_id: 2,
            previous_final_update_id: Some(1),
        },
        &[crate::liquidity::orderbook::OrderBookLevel {
            price: 100.0,
            quantity: 10.0,
        }],
        &[],
        &[crate::liquidity::orderbook::OrderBookLevel {
            price: 100.0,
            quantity: 6.0,
        }],
        &[],
        &trades,
        now - chrono::Duration::seconds(1),
        now,
    );

    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].behavior, "BidPullingWithExecution");
    assert_eq!(rows[0].execute_qty_est, 1.5);
    assert_eq!(rows[0].cancel_qty_est, 2.5);
    assert_eq!(rows[0].schema_version, "depth.v3");
    assert_eq!(rows[0].observation_id, "depth:BTCUSDT:2");
    assert_eq!(rows[0].first_update_id, 2);
    assert_eq!(rows[0].final_update_id, 2);
    assert_eq!(rows[0].previous_final_update_id, Some(1));
}

#[test]
fn agg_trade_websocket_idle_timeout_is_not_the_execution_latency_gate() {
    let config = crate::config::Config::default();
    let policy = super::driver_policy::policy_from_config(&config);

    assert_eq!(
        super::agg_trade_websocket_idle_timeout(&policy),
        StdDuration::from_secs(30)
    );
    assert_eq!(config.liquidity.max_signal_latency_ms, 2_000);
    assert_eq!(policy.agg_trade_rest_fallback_stale_ms, 2_000);
}

#[test]
fn configured_liquidation_timeout_drives_stream_reconnect() {
    let mut config = crate::config::Config::default();
    config.liquidity.liquidation_ws_idle_timeout_ms = 12_345;
    let policy = super::driver_policy::policy_from_config(&config);

    assert_eq!(
        super::liquidation_websocket_idle_timeout(&policy),
        StdDuration::from_millis(12_345)
    );
}

#[test]
fn liquidity_websocket_idle_timeouts_are_not_the_execution_latency_gate() {
    let config = crate::config::Config::default();
    let policy = super::driver_policy::policy_from_config(&config);

    assert_eq!(
        super::depth_websocket_idle_timeout(&policy),
        StdDuration::from_secs(30)
    );
    assert_eq!(
        super::book_ticker_websocket_idle_timeout(&policy),
        StdDuration::from_secs(30)
    );
    assert_eq!(config.liquidity.max_signal_latency_ms, 2_000);
}

#[test]
fn rest_fallback_trigger_uses_recovery_stale_threshold_not_execution_latency_gate() {
    let config = crate::config::Config::default();
    let policy = super::driver_policy::policy_from_config(&config);
    let now = Utc::now();
    let recent_trade = crate::liquidity::monitor::AggTradeSample {
        aggregate_trade_id: None,
        first_trade_id: None,
        last_trade_id: None,
        ts: now - Duration::seconds(1),
        price: 100.0,
        quantity: 1.0,
        aggressive_buy: true,
        exchange_event_time: Some(now - Duration::seconds(1)),
        transaction_time: Some(now - Duration::seconds(1)),
        local_received_at: now - Duration::seconds(1),
        committed_frame: None,
    };
    let fresh_trade = crate::liquidity::monitor::AggTradeSample {
        local_received_at: now - Duration::seconds(1),
        ..recent_trade.clone()
    };
    let stale_trade = crate::liquidity::monitor::AggTradeSample {
        local_received_at: now - Duration::seconds(3),
        ..recent_trade.clone()
    };
    let recent_book_ticker = crate::exchange::binance_ws::BookTickerEvent {
        event_time: now.timestamp_millis(),
        transaction_time: now.timestamp_millis(),
        update_id: 1,
        symbol: "BTCUSDT".to_string(),
        bid_price: "100.0".to_string(),
        bid_qty: "1.0".to_string(),
        ask_price: "100.1".to_string(),
        ask_qty: "1.0".to_string(),
        local_received_at: now - Duration::seconds(3),
    };
    let stale_book_ticker = crate::exchange::binance_ws::BookTickerEvent {
        local_received_at: now - Duration::seconds(31),
        ..recent_book_ticker.clone()
    };

    assert!(!super::agg_trade_needs_rest_fallback(
        &policy,
        Some(&fresh_trade),
        now
    ));
    assert!(super::agg_trade_needs_rest_fallback(
        &policy,
        Some(&stale_trade),
        now
    ));
    assert!(!super::book_ticker_needs_rest_fallback(
        &policy,
        Some(&recent_book_ticker),
        now
    ));
    assert!(super::book_ticker_needs_rest_fallback(
        &policy,
        Some(&stale_book_ticker),
        now
    ));
}

#[test]
fn agg_trade_rest_recovery_continues_while_id_gap_is_open_even_when_feed_is_fresh() {
    let config = crate::config::Config::default();
    let policy = super::driver_policy::policy_from_config(&config);
    let now = Utc::now();
    let fresh_trade = crate::liquidity::monitor::AggTradeSample {
        aggregate_trade_id: Some(105),
        first_trade_id: Some(105),
        last_trade_id: Some(105),
        ts: now,
        price: 100.0,
        quantity: 1.0,
        aggressive_buy: true,
        exchange_event_time: Some(now),
        transaction_time: Some(now),
        local_received_at: now,
        committed_frame: None,
    };
    let mut cursor = super::AggTradeRecoveryCursor::default();
    cursor.observe_live_id(100);
    cursor.observe_live_id(105);

    assert!(super::agg_trade_recovery_needed(
        &policy,
        Some(&fresh_trade),
        now,
        &cursor,
    ));
}

#[test]
fn rest_fallback_retry_delay_backs_off_and_cools_down_rate_limits() {
    assert_eq!(
        super::rest_fallback_retry_delay_for_failures(0),
        StdDuration::from_secs(1)
    );
    assert_eq!(
        super::rest_fallback_retry_delay_for_failures(1),
        StdDuration::from_secs(5)
    );
    assert_eq!(
        super::rest_fallback_retry_delay_for_failures(2),
        StdDuration::from_secs(15)
    );
    assert_eq!(
        super::rest_fallback_retry_delay_after_error(
            "agg trade REST fallback failed: HTTP status client error (429 Too Many Requests)",
            1,
        ),
        StdDuration::from_secs(60)
    );
    assert_eq!(
        super::rest_fallback_retry_delay_after_error(
            "open interest request failed: HTTP status client error (418 I'm a teapot)",
            1,
        ),
        StdDuration::from_secs(60)
    );
}

#[test]
fn liquidity_book_ticker_uses_public_routed_endpoint() {
    let config = crate::config::Config::default();
    let policy = super::driver_policy::policy_from_config(&config);
    let urls = super::build_liquidity_stream_urls(&policy);

    assert!(urls.trade.contains("/market/stream?"));
    assert!(urls.book_ticker.contains("/public/ws/"));
    assert!(urls.book_ticker.contains("btcusdt@bookTicker"));
}

#[test]
fn futures_seed_retry_delay_is_bounded_and_backing_off() {
    assert_eq!(
        super::futures_seed_retry_delay(0),
        StdDuration::from_secs(1)
    );
    assert_eq!(
        super::futures_seed_retry_delay(1),
        StdDuration::from_secs(5)
    );
    assert_eq!(
        super::futures_seed_retry_delay(2),
        StdDuration::from_secs(15)
    );
    assert_eq!(
        super::futures_seed_retry_delay(20),
        StdDuration::from_secs(60)
    );
}

#[test]
fn aggregate_trade_rest_recovery_requires_an_observed_sequence_gap() {
    let config = crate::config::Config::default();
    let policy = super::driver_policy::policy_from_config(&config);
    let now = Utc::now();
    let stale = crate::liquidity::monitor::AggTradeSample {
        aggregate_trade_id: Some(100),
        first_trade_id: Some(100),
        last_trade_id: Some(100),
        ts: now - Duration::seconds(60),
        price: 100.0,
        quantity: 1.0,
        aggressive_buy: true,
        exchange_event_time: Some(now - Duration::seconds(60)),
        transaction_time: Some(now - Duration::seconds(60)),
        local_received_at: now - Duration::seconds(60),
        committed_frame: None,
    };
    let mut cursor = super::AggTradeRecoveryCursor::default();
    cursor.observe_live_id(100);

    assert!(!super::agg_trade_recovery_needed(
        &policy,
        Some(&stale),
        now,
        &cursor,
    ));

    cursor.observe_live_id(102);
    assert!(super::agg_trade_recovery_needed(
        &policy,
        Some(&stale),
        now,
        &cursor,
    ));
}

#[test]
fn book_ticker_rest_waits_one_websocket_idle_window_on_cold_start() {
    let config = crate::config::Config::default();
    let policy = super::driver_policy::policy_from_config(&config);

    assert_eq!(
        super::book_ticker_initial_rest_retry_delay(&policy),
        super::book_ticker_websocket_idle_timeout(&policy),
    );
}
