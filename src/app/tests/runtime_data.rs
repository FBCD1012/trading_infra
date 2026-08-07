use super::helpers::*;

#[tokio::test]
async fn bootstrap_does_not_wait_for_market_rest_seeds() {
    let config = isolated_test_config("bootstrap_without_rest_seed_wait");
    let mut app = tokio::time::timeout(
        Duration::from_millis(500),
        App::bootstrap(config, StrategyLiquidityLink::disabled(), true),
    )
    .await
    .expect("bootstrap must not wait for Binance REST")
    .expect("bootstrap should enter warming-up mode");

    assert!(app.futures_1m.is_empty());
    assert!(app.spot_1m.is_empty());
    app.shutdown_runtime_services().await.unwrap();
}

#[tokio::test]
async fn runtime_service_shutdown_drains_recorder_and_maintenance_worker() {
    let mut app = test_app_with_live_window(live_window_at(100.0));
    let (maintenance, maintenance_worker) = crate::storage::StorageMaintenance::start(8);
    app.runtime_recorder = RuntimeRecorder::new_async(&app.config, maintenance.clone());
    app.storage_maintenance = Some(maintenance);
    app.storage_maintenance_task = Some(maintenance_worker);

    app.shutdown_runtime_services()
        .await
        .expect("graceful runtime shutdown");

    assert!(app.storage_maintenance.is_none());
    assert!(app.storage_maintenance_task.is_none());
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
fn initialize_live_window_does_not_reuse_a_prior_event_open() {
    let config = Config::default();
    let mut buffer = RollingBuffer::new(10);
    buffer.push(candle(0, 100.0, 101.0));
    buffer.push(candle(11 * 60_000, 110.0, 111.0));
    let now = Utc
        .timestamp_millis_opt(12 * 60_000)
        .single()
        .expect("valid ts");

    let (live_window, warming_up) = initialize_live_window(&config, &buffer, now);

    assert!(warming_up);
    assert_eq!(live_window.current_price, 111.0);
    assert_eq!(live_window.window_open, 0.0);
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
fn realtime_price_update_keeps_microstructure_enriched_market_regime() {
    let mut app = test_app_with_live_window(live_window_at(100.0));
    app.futures_1m = RollingBuffer::new(16);
    for index in 0..12 {
        app.futures_1m.push(candle(
            index * 60_000,
            100.0 + index as f64,
            101.0 + index as f64,
        ));
    }
    let mut snapshot = high_confidence_liquidity_snapshot_with_entry_at(113.0);
    snapshot
        .snapshot
        .monitor
        .as_mut()
        .expect("payload monitor")
        .depth_pressure = DepthPressure::BuyStrengthening;
    snapshot
        .snapshot
        .liquidity_map
        .monitor
        .as_mut()
        .expect("map monitor")
        .depth_pressure = DepthPressure::BuyStrengthening;

    app.apply_realtime_price_update(super::super::liquidity_events::RealtimeLiquidityUpdate {
        price: 113.0,
        price_source: CurrentPriceSource::AggTradeLast,
        generated_at: snapshot.generated_at,
        snapshot,
    });

    assert!(
        app.latest_market_regime
            .reasons
            .iter()
            .any(|reason| reason == "盘口顺向"),
        "heartbeat regime must retain realtime order-book enrichment"
    );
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
fn realtime_alpha_fallback_interval_follows_config_with_bounds() {
    let mut config = Config::default();

    assert_eq!(realtime_alpha_fallback_interval_ms(&config), 500);

    config.alpha.evaluation_interval_ms = 10;
    assert_eq!(realtime_alpha_fallback_interval_ms(&config), 100);

    config.alpha.evaluation_interval_ms = 10_000;
    assert_eq!(realtime_alpha_fallback_interval_ms(&config), 5_000);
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
        reason.contains(
            "K线背景提示：合约1m 98/99，现货1m 12/60，预计约48分钟；仅提示，不阻断实时盘口/Alpha/样本收集"
        )
    }));
}
