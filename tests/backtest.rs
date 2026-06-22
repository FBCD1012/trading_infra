use trading_system::{
    backtest::{
        BacktestCacheKey, BacktestEntryMode, BacktestInput, BacktestSeriesCache,
        planned_recent_backtest_fetches, resolve_backtest_oi_history, run_backtest_on_candles,
        run_backtest_on_candles_with_entry_mode, should_fetch_backtest_oi_history,
    },
    config::Config,
    types::{Candle, MarketDirection, MarketGrade, OiPoint},
};

fn candle(idx: usize, open: f64, close: f64) -> Candle {
    let high = open.max(close) + 2.0;
    let low = open.min(close) - 2.0;
    Candle {
        open_time: idx as i64 * 60_000,
        close_time: idx as i64 * 60_000 + 59_999,
        open,
        high,
        low,
        close,
        volume: 100.0,
        is_closed: true,
    }
}

fn trend_1m(len: usize, start: f64, step: f64) -> Vec<Candle> {
    (0..len)
        .map(|idx| {
            let open = start + idx as f64 * step;
            candle(idx, open, open + step * 0.8)
        })
        .collect()
}

fn trend_5m(len: usize, start: f64, step: f64) -> Vec<Candle> {
    let offset = len as i64;
    (0..len)
        .map(|idx| {
            let minute_idx = idx as i64 - offset;
            let open = start + idx as f64 * step * 5.0;
            Candle {
                open_time: minute_idx * 5 * 60_000,
                close_time: minute_idx * 5 * 60_000 + 5 * 60_000 - 1,
                open,
                high: open + step.abs() * 6.0 + 2.0,
                low: open - 2.0,
                close: open + step * 4.0,
                volume: 500.0,
                is_closed: true,
            }
        })
        .collect()
}

fn flat_oi(len: usize) -> Vec<OiPoint> {
    (0..len)
        .map(|idx| OiPoint {
            ts: idx as i64 * 5 * 60_000,
            open_interest: 10_000.0,
        })
        .collect()
}

#[test]
fn backtest_reuses_strategy_scoring_and_summarizes_a_long_samples() {
    let mut config = Config::default();
    config.scan_minutes = vec![0, 3, 5, 8];
    let futures_1m = trend_1m(220, 60_000.0, 8.0);
    let futures_5m = trend_5m(80, 60_000.0, 8.0);
    let spot_1m = trend_1m(220, 60_000.0, 7.8);
    let oi_points = flat_oi(80);

    let report = run_backtest_on_candles(
        &config,
        BacktestInput {
            futures_1m: &futures_1m,
            futures_5m: &futures_5m,
            spot_1m: &spot_1m,
            oi_points: &oi_points,
            horizons_minutes: vec![1, 3, 5, 10],
        },
    );

    assert!(report.total_signals > 0);
    assert!(
        report
            .signals
            .iter()
            .any(|sample| sample.grade <= MarketGrade::B
                && sample.direction == MarketDirection::Long)
    );
    let ten_minute = report
        .summary_for(MarketGrade::APlus, 10)
        .expect("strong synthetic trend should produce A+ 10m stats");
    assert_eq!(
        ten_minute.samples,
        report.count_by_grade(MarketGrade::APlus)
    );
    assert!(ten_minute.directional_win_rate > 0.9);
    assert!(ten_minute.avg_favorable_bps > 0.0);
}

#[test]
fn backtest_tracks_short_direction_outcomes() {
    let mut config = Config::default();
    config.scan_minutes = vec![0, 3, 5, 8];
    let futures_1m = trend_1m(220, 66_000.0, -8.0);
    let futures_5m = trend_5m(80, 66_000.0, -8.0);
    let spot_1m = trend_1m(220, 66_000.0, -7.8);
    let oi_points = flat_oi(80);

    let report = run_backtest_on_candles(
        &config,
        BacktestInput {
            futures_1m: &futures_1m,
            futures_5m: &futures_5m,
            spot_1m: &spot_1m,
            oi_points: &oi_points,
            horizons_minutes: vec![10],
        },
    );

    assert!(report.total_signals > 0);
    assert!(
        report
            .signals
            .iter()
            .any(|sample| sample.direction == MarketDirection::Short)
    );
    let short_ten_minute = report
        .summaries
        .iter()
        .find(|summary| summary.horizon_minutes == 10 && summary.samples > 0)
        .expect("short trend should produce 10m stats");
    assert!(short_ten_minute.directional_win_rate > 0.9);
    assert!(short_ten_minute.avg_favorable_bps > 0.0);
}

#[test]
fn large_recent_backtest_plan_does_not_clamp_to_single_request_limit() {
    let config = Config::default();

    let plan = planned_recent_backtest_fetches(&config, 10_000, &[1, 3, 5, 10]);

    assert_eq!(plan.futures_1m_limit, 10_000);
    assert_eq!(plan.spot_1m_limit, 10_000);
    assert!(plan.futures_5m_limit >= 2_000);
}

#[test]
fn large_recent_backtest_plan_supports_two_million_samples() {
    let config = Config::default();

    let plan = planned_recent_backtest_fetches(&config, 2_000_000, &[5, 8, 10]);

    assert_eq!(plan.futures_1m_limit, 2_000_000);
    assert_eq!(plan.spot_1m_limit, 2_000_000);
    assert!(plan.futures_5m_limit >= 400_000);
}

#[test]
fn backtest_cache_round_trips_and_trims_recent_candles() {
    let unique = format!(
        "trading-system-cache-test-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock should be valid")
            .as_nanos()
    );
    let root = std::env::temp_dir().join(unique);
    let cache = BacktestSeriesCache::new(&root);
    let key = BacktestCacheKey::new("futures", "BTCUSDT", Some("PERPETUAL"), "1m");
    let candles = trend_1m(5, 60_000.0, 10.0);

    cache
        .store_recent_candles(&key, &candles, 3)
        .expect("cache write should work");
    let loaded = cache
        .load_recent_candles(&key, 2)
        .expect("cache read should work")
        .expect("cache file should exist");

    assert_eq!(loaded.len(), 2);
    assert_eq!(loaded[0].open_time, candles[3].open_time);
    assert_eq!(loaded[1].open_time, candles[4].open_time);
}

#[test]
fn backtest_oi_cache_round_trips_and_trims_recent_points() {
    let unique = format!(
        "trading-system-oi-cache-test-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock should be valid")
            .as_nanos()
    );
    let root = std::env::temp_dir().join(unique);
    let cache = BacktestSeriesCache::new(&root);
    let key = BacktestCacheKey::new("oi", "BTCUSDT", Some("PERPETUAL"), "5m");
    let points = flat_oi(5);

    cache
        .store_recent_oi_points(&key, &points, 3)
        .expect("oi cache write should work");
    let loaded = cache
        .load_recent_oi_points(&key, 2)
        .expect("oi cache read should work")
        .expect("oi cache file should exist");

    assert_eq!(loaded.len(), 2);
    assert_eq!(loaded[0].ts, points[3].ts);
    assert_eq!(loaded[1].ts, points[4].ts);
}

#[test]
fn resolve_backtest_oi_history_prefers_cached_points_after_fetch_failure() {
    let cached = flat_oi(4);
    let (points, note) = resolve_backtest_oi_history(
        Err(anyhow::anyhow!(
            "connection closed before message completed"
        )),
        Some(cached.clone()),
    );

    assert_eq!(points, cached);
    let note = note.expect("fallback note");
    assert!(note.contains("回退到缓存OI序列"));
    assert!(note.contains("connection closed before message completed"));
}

#[test]
fn cached_oi_history_skips_network_fetch_when_not_refreshing() {
    let cached = flat_oi(500);

    assert!(!should_fetch_backtest_oi_history(Some(&cached), false, 500));
    assert!(should_fetch_backtest_oi_history(Some(&cached), true, 500));
    assert!(should_fetch_backtest_oi_history(
        Some(&cached[..499]),
        false,
        500
    ));
    assert!(should_fetch_backtest_oi_history(None, false, 500));
}

#[test]
fn structure_entry_mode_only_counts_samples_after_entry_zone_is_touched() {
    let mut config = Config::default();
    config.scan_minutes = vec![0, 3, 5, 8];
    let mut futures_1m = trend_1m(260, 60_000.0, 8.0);
    for idx in (140..220).step_by(10) {
        let pullback = futures_1m[idx].close - 80.0;
        futures_1m[idx].low = pullback;
        futures_1m[idx].close = pullback + 10.0;
    }
    let futures_5m = trend_5m(100, 60_000.0, 8.0);
    let spot_1m = trend_1m(260, 60_000.0, 7.8);
    let oi_points = flat_oi(100);
    let input = BacktestInput {
        futures_1m: &futures_1m,
        futures_5m: &futures_5m,
        spot_1m: &spot_1m,
        oi_points: &oi_points,
        horizons_minutes: vec![10],
    };

    let scan_report = run_backtest_on_candles(&config, input.clone());
    let structure_report =
        run_backtest_on_candles_with_entry_mode(&config, input, BacktestEntryMode::StructureEntry);

    assert!(scan_report.total_signals >= structure_report.total_signals);
    assert!(structure_report.total_signals > 0);
    assert!(
        structure_report
            .signals
            .iter()
            .all(
                |signal| signal.entry_mode == BacktestEntryMode::StructureEntry
                    && signal.entry_triggered
                    && signal.structure_entry_zone.is_some()
            )
    );
}
