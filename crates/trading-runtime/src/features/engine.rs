use crate::{
    buffer::rolling::RollingBuffer,
    config::Config,
    features::indicators::{oi_change, ret_over_window, volume_ratio},
    features::ten_minute_pricing::build_ten_minute_base_features,
    types::{Candle, FeatureSnapshot, LiveWindowState, OiPoint},
};

pub use crate::features::dynamic_structure::build_dynamic_structure_snapshot;
pub use crate::features::indicators::{
    atr, atr_spike, body_ratio, ema, ema_series, fakeout_rate, lower_shadow_ratio, rsi, slope,
    upper_shadow_ratio, wick_noise, williams_r,
};
pub use crate::features::kline_structure::build_kline_structure_snapshot;
pub use crate::features::regime::{
    build_market_regime_snapshot, enrich_market_regime_with_microstructure,
};
pub use crate::features::staircase::build_staircase_snapshot;
pub use crate::features::trend::{build_pullback_snapshot, build_supertrend_snapshot};
pub use crate::features::wave::build_wave_structure_snapshot;

pub fn build_feature_snapshot(
    config: &Config,
    futures_1m: &RollingBuffer<Candle>,
    futures_5m: &RollingBuffer<Candle>,
    spot_1m: &RollingBuffer<Candle>,
    oi_points: &RollingBuffer<OiPoint>,
    live_window: &LiveWindowState,
) -> FeatureSnapshot {
    let futures_values = futures_1m.values();
    let futures_values_5m = futures_5m.values();
    let spot_values = spot_1m.values();
    let oi_values = oi_points.values();
    let closes: Vec<f64> = futures_values.iter().map(|c| c.close).collect();
    let closes_5m: Vec<f64> = futures_values_5m.iter().map(|c| c.close).collect();
    let body_window = config.candle_quality.window.min(futures_values.len());
    let body_slice = &futures_values[futures_values.len().saturating_sub(body_window)..];
    let body_ratio_avg = if body_slice.is_empty() {
        0.0
    } else {
        body_slice.iter().map(body_ratio).sum::<f64>() / body_slice.len() as f64
    };
    let wick_noise = wick_noise(body_slice);
    let ema7_series = ema_series(&closes, 7);
    let ema25_series = ema_series(&closes, 25);
    let ema99_series = ema_series(&closes, 99);
    let ema20_series = ema_series(&closes, config.ema.fast);
    let ema60_series = ema_series(&closes, config.ema.slow);
    let ema20_series_5m = ema_series(&closes_5m, config.ema.fast);
    let ema60_series_5m = ema_series(&closes_5m, config.ema.slow);
    let ema7 = ema7_series.last().copied().unwrap_or(0.0);
    let ema25 = ema25_series.last().copied().unwrap_or(0.0);
    let ema99 = ema99_series.last().copied().unwrap_or(0.0);
    let ema20 = ema20_series.last().copied().unwrap_or(0.0);
    let ema60 = ema60_series.last().copied().unwrap_or(0.0);
    let ema20_5m = ema20_series_5m.last().copied().unwrap_or(0.0);
    let ema60_5m = ema60_series_5m.last().copied().unwrap_or(0.0);

    let atr = atr(&futures_values, config.atr.period).unwrap_or(0.0);
    let supertrend_1m = build_supertrend_snapshot(&futures_values, 10, 3.0);
    let supertrend_5m = build_supertrend_snapshot(&futures_values_5m, 10, 3.0);
    let dynamic_structure = build_dynamic_structure_snapshot(&futures_values, &supertrend_1m);
    let pullback =
        build_pullback_snapshot(&futures_values, ema7, ema25, ema99, supertrend_1m.line, 8);
    let futures_ret_5m = ret_over_window(&futures_values, 5);
    let spot_ret_5m = ret_over_window(&spot_values, 5);
    let wave_structure = build_wave_structure_snapshot(
        &futures_values,
        &supertrend_1m,
        &supertrend_5m,
        ema7,
        ema25,
        ema99,
        futures_ret_5m,
        spot_ret_5m,
    );
    let staircase = build_staircase_snapshot(&futures_values, &supertrend_1m);
    let market_regime = build_market_regime_snapshot(
        &futures_values,
        &supertrend_1m,
        atr_spike(&futures_values, config.atr.period, config.atr.spike_window),
        fakeout_rate(
            &futures_values,
            config.fakeout.range_window,
            config.fakeout.confirm_bars,
            config.fakeout.count_window,
        ),
        wick_noise,
        Some(live_window.window_ret * 10_000.0),
        None,
        None,
    );

    FeatureSnapshot {
        ts: futures_values.last().map(|c| c.close_time).unwrap_or(0),
        minute_in_window: live_window.minute_in_window,
        body_ratio_avg,
        wick_noise,
        fakeout_rate: fakeout_rate(
            &futures_values,
            config.fakeout.range_window,
            config.fakeout.confirm_bars,
            config.fakeout.count_window,
        ),
        ema7,
        ema25,
        ema99,
        ema7_slope: slope(&ema7_series, config.ema.slope_window),
        ema25_slope: slope(&ema25_series, config.ema.slope_window),
        ema20,
        ema60,
        ema20_slope: slope(&ema20_series, config.ema.slope_window),
        ema60_slope: slope(&ema60_series, config.ema.slope_window),
        ema20_5m,
        ema60_5m,
        ema20_slope_5m: slope(&ema20_series_5m, config.ema.slope_window),
        ema60_slope_5m: slope(&ema60_series_5m, config.ema.slope_window),
        atr,
        atr_spike: atr_spike(&futures_values, config.atr.period, config.atr.spike_window),
        futures_ret_5m,
        spot_ret_5m,
        futures_spot_spread: futures_ret_5m - spot_ret_5m,
        rsi6: rsi(&closes, 6),
        williams_r14: williams_r(&futures_values, 14),
        oi_change_5m: oi_change(&oi_values, config.oi.change_window),
        oi_accel: {
            let current = oi_change(&oi_values, config.oi.change_window);
            let previous = oi_change(&oi_values, config.oi.accel_window);
            current - previous
        },
        window_ret: live_window.window_ret,
        window_cross_count: live_window.window_cross_count,
        futures_volume_ratio: volume_ratio(&futures_values, 60),
        spot_volume_ratio: volume_ratio(&spot_values, 60),
        kline_structure: build_kline_structure_snapshot(config, &futures_values),
        wave_structure,
        staircase,
        supertrend_1m,
        supertrend_5m,
        dynamic_structure,
        pullback,
        market_regime,
        microstructure: Default::default(),
        ten_minute_pricing: build_ten_minute_base_features(
            &futures_values,
            &spot_values,
            &oi_values,
            live_window,
            live_window.price_last_update.timestamp_millis(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use chrono::{TimeZone, Utc};

    use super::{
        atr_spike, body_ratio, build_feature_snapshot, build_kline_structure_snapshot,
        build_market_regime_snapshot, build_pullback_snapshot, build_supertrend_snapshot,
        build_wave_structure_snapshot, fakeout_rate, rsi, wick_noise, williams_r,
    };
    use crate::{
        buffer::rolling::RollingBuffer,
        config::Config,
        types::{
            Candle, KlineStructureBias, KlineStructureSetup, LiveWindowState, MarketDirection,
            MarketRegime, OiPoint, SupertrendSnapshot, WavePattern,
        },
    };

    fn candle(open_time: i64, open: f64, high: f64, low: f64, close: f64) -> Candle {
        Candle {
            open_time,
            close_time: open_time + 60_000,
            open,
            high,
            low,
            close,
            volume: 100.0,
            is_closed: true,
        }
    }

    #[test]
    fn computes_body_ratio_and_wick_noise() {
        let c = candle(0, 100.0, 110.0, 95.0, 108.0);
        assert!(body_ratio(&c) > 0.5);
        assert!(wick_noise(&[c]) < 0.6);
    }

    #[test]
    fn detects_fakeout_rate() {
        let candles = vec![
            candle(0, 100.0, 101.0, 99.0, 100.0),
            candle(1, 100.0, 101.0, 99.0, 100.0),
            candle(2, 100.0, 101.0, 99.0, 100.0),
            candle(3, 100.0, 101.0, 99.0, 100.0),
            candle(4, 100.0, 101.0, 99.0, 100.0),
            candle(5, 100.0, 103.0, 99.0, 101.0),
            candle(6, 101.0, 102.0, 99.0, 99.5),
            candle(7, 99.5, 100.0, 98.0, 99.0),
        ];
        let rate = fakeout_rate(&candles, 5, 2, 5);
        assert!(rate > 0.0);
    }

    #[test]
    fn market_regime_detects_downside_breakdown_with_chinese_label() {
        let closes = [
            100.0, 99.9, 100.1, 100.0, 99.8, 99.9, 100.0, 99.7, 99.9, 99.8, 99.6, 99.4, 99.0, 98.5,
            97.9, 97.1,
        ];
        let candles = closes
            .iter()
            .enumerate()
            .map(|(idx, close)| {
                candle(
                    idx as i64 * 60_000,
                    close + 0.2,
                    close + 0.4,
                    close - 0.6,
                    *close,
                )
            })
            .collect::<Vec<_>>();
        let supertrend = SupertrendSnapshot {
            ready: true,
            direction: MarketDirection::Short,
            line: Some(99.2),
            flip_age: Some(3),
            distance_bps: Some(42.0),
        };

        let snapshot =
            build_market_regime_snapshot(&candles, &supertrend, 1.2, 0.2, 0.3, None, None, None);

        assert_eq!(snapshot.regime, MarketRegime::Breakdown);
        assert_eq!(snapshot.label_cn(), "向下破位");
        assert_eq!(snapshot.direction, MarketDirection::Short);
        assert!(snapshot.confidence >= 70);
        assert!(
            snapshot
                .reasons
                .iter()
                .any(|reason| reason.contains("CUSUM向下"))
        );
    }

    #[test]
    fn market_regime_rejects_bullish_breakout_when_live_window_is_falling() {
        let closes = [
            100.0, 100.0, 100.0, 100.0, 100.0, 100.30, 100.28, 100.26, 100.24,
        ];
        let candles = closes
            .iter()
            .enumerate()
            .map(|(idx, close)| {
                candle(
                    idx as i64 * 60_000,
                    close - 0.02,
                    close + 0.04,
                    close - 0.04,
                    *close,
                )
            })
            .collect::<Vec<_>>();
        let stale_long_supertrend = SupertrendSnapshot {
            ready: true,
            direction: MarketDirection::Long,
            line: Some(100.0),
            flip_age: Some(12),
            distance_bps: Some(24.0),
        };

        let snapshot = build_market_regime_snapshot(
            &candles,
            &stale_long_supertrend,
            1.1,
            0.2,
            0.2,
            Some(-6.2),
            None,
            None,
        );

        assert_eq!(snapshot.regime, MarketRegime::Range);
        assert_eq!(snapshot.direction, MarketDirection::Range);
        assert!(snapshot.confidence <= 55);
        assert!(
            snapshot
                .reasons
                .iter()
                .any(|reason| reason.contains("事件窗口与背景冲突"))
        );
    }

    #[test]
    fn market_regime_detects_range_high_vol_noise_and_pullback() {
        let range_candles = (0..36)
            .map(|idx| {
                let close = 100.0 + if idx % 2 == 0 { 0.04 } else { -0.04 };
                candle(
                    idx as i64 * 60_000,
                    close - 0.02,
                    close + 0.02,
                    close - 0.08,
                    close,
                )
            })
            .collect::<Vec<_>>();
        let flat_supertrend = SupertrendSnapshot {
            ready: true,
            direction: MarketDirection::Range,
            line: Some(100.0),
            flip_age: Some(10),
            distance_bps: Some(5.0),
        };
        let range = build_market_regime_snapshot(
            &range_candles,
            &flat_supertrend,
            1.0,
            0.2,
            0.2,
            None,
            None,
            None,
        );
        assert_eq!(range.regime, MarketRegime::Range);
        assert_eq!(range.label_cn(), "震荡");

        let noise = build_market_regime_snapshot(
            &range_candles,
            &flat_supertrend,
            2.5,
            0.8,
            0.8,
            None,
            None,
            None,
        );
        assert_eq!(noise.regime, MarketRegime::HighVolNoise);
        assert_eq!(noise.label_cn(), "高波动噪音");

        let pullback_candles = [
            100.0, 99.5, 99.0, 98.4, 97.9, 97.3, 96.8, 96.2, 95.8, 96.2, 96.5,
        ]
        .iter()
        .enumerate()
        .map(|(idx, close)| {
            candle(
                idx as i64 * 60_000,
                close + 0.1,
                close + 0.2,
                close - 0.3,
                *close,
            )
        })
        .collect::<Vec<_>>();
        let short_supertrend = SupertrendSnapshot {
            ready: true,
            direction: MarketDirection::Short,
            line: Some(96.7),
            flip_age: Some(7),
            distance_bps: Some(12.0),
        };
        let pullback = build_market_regime_snapshot(
            &pullback_candles,
            &short_supertrend,
            1.1,
            0.3,
            0.3,
            None,
            None,
            None,
        );
        assert_eq!(pullback.regime, MarketRegime::Pullback);
        assert_eq!(pullback.label_cn(), "破位回抽");
    }

    #[test]
    fn detects_three_push_pullback_long_wave() {
        let closes = [
            100.0, 101.0, 102.0, 103.0, 104.0, 105.0, 106.0, 107.0, 108.0, 109.0, 110.0, 111.0,
            112.0, 113.0, 114.0, 115.0, 116.0, 117.0, 118.0, 119.0, 120.0, 121.0, 122.0, 123.0,
            124.0, 125.0, 126.0, 127.0, 128.0, 129.0, 128.0, 127.0, 126.5, 126.0, 125.5, 125.0,
            124.5, 124.0, 123.8, 124.2,
        ];
        let candles = closes
            .iter()
            .enumerate()
            .map(|(idx, close)| {
                candle(
                    idx as i64 * 60_000,
                    close - 0.3,
                    close + 0.5,
                    close - 0.5,
                    *close,
                )
            })
            .collect::<Vec<_>>();
        let supertrend = SupertrendSnapshot {
            ready: true,
            direction: MarketDirection::Long,
            line: Some(120.0),
            flip_age: Some(5),
            distance_bps: Some(20.0),
        };

        let snapshot = build_wave_structure_snapshot(
            &candles,
            &supertrend,
            &supertrend,
            124.5,
            123.0,
            120.0,
            0.001,
            0.0005,
        );

        assert!(snapshot.ready);
        assert_eq!(snapshot.pattern, WavePattern::ThreePushPullbackLong);
        assert_eq!(snapshot.direction, MarketDirection::Long);
        assert!(snapshot.sentiment_score >= 65);
    }

    #[test]
    fn detects_three_push_pullback_short_wave() {
        let closes = [
            130.0, 129.0, 128.0, 127.0, 126.0, 125.0, 124.0, 123.0, 122.0, 121.0, 120.0, 119.0,
            118.0, 117.0, 116.0, 115.0, 114.0, 113.0, 112.0, 111.0, 110.0, 109.0, 108.0, 107.0,
            106.0, 105.0, 104.0, 103.0, 102.0, 101.0, 102.0, 103.0, 103.5, 104.0, 104.5, 105.0,
            105.5, 106.0, 106.2, 105.8,
        ];
        let candles = closes
            .iter()
            .enumerate()
            .map(|(idx, close)| {
                candle(
                    idx as i64 * 60_000,
                    close + 0.3,
                    close + 0.5,
                    close - 0.5,
                    *close,
                )
            })
            .collect::<Vec<_>>();
        let supertrend = SupertrendSnapshot {
            ready: true,
            direction: MarketDirection::Short,
            line: Some(108.0),
            flip_age: Some(5),
            distance_bps: Some(20.0),
        };

        let snapshot = build_wave_structure_snapshot(
            &candles,
            &supertrend,
            &supertrend,
            105.0,
            107.0,
            110.0,
            -0.001,
            -0.0005,
        );

        assert!(snapshot.ready);
        assert_eq!(snapshot.pattern, WavePattern::ThreePushPullbackShort);
        assert_eq!(snapshot.direction, MarketDirection::Short);
        assert!(snapshot.sentiment_score >= 65);
    }

    #[test]
    fn computes_supertrend_snapshot_for_uptrend() {
        let candles = (0..40)
            .map(|idx| {
                let base = 100.0 + idx as f64;
                candle(idx, base, base + 1.2, base - 0.8, base + 0.8)
            })
            .collect::<Vec<_>>();

        let snapshot = build_supertrend_snapshot(&candles, 10, 3.0);

        assert!(snapshot.ready);
        assert_eq!(snapshot.direction, MarketDirection::Long);
        assert!(
            snapshot
                .line
                .is_some_and(|line| line < candles.last().unwrap().close)
        );
        assert!(snapshot.flip_age.is_some_and(|age| age > 0));
        assert!(
            snapshot
                .distance_bps
                .is_some_and(|distance_bps| distance_bps > 0.0)
        );
    }

    #[test]
    fn computes_long_pullback_retest_snapshot() {
        let candles = vec![
            candle(0, 100.0, 101.0, 99.8, 100.8),
            candle(1, 100.8, 103.0, 100.6, 102.5),
            candle(2, 102.5, 104.0, 101.9, 102.2),
            candle(3, 102.2, 103.8, 102.4, 103.4),
            candle(4, 103.4, 104.4, 103.3, 104.1),
        ];

        let snapshot = build_pullback_snapshot(&candles, 103.0, 102.0, 100.0, Some(101.9), 5);

        assert!(snapshot.ready);
        assert_eq!(snapshot.ema_stack_direction, MarketDirection::Long);
        assert!(snapshot.depth_bps.is_some_and(|depth| depth > 150.0));
        assert!(snapshot.touched_ema25);
        assert!(snapshot.touched_supertrend);
        assert!(snapshot.reclaimed_ema7);
        assert_eq!(snapshot.confirmation_bars_after_touch, 2);
    }

    #[test]
    fn detects_35k_lower_sweep_reclaim() {
        let config = Config::default();
        let mut candles: Vec<Candle> = (0..32)
            .map(|idx| candle(idx, 100.0, 101.0, 99.0, 100.2))
            .collect();
        candles.push(candle(32, 100.2, 100.6, 98.5, 99.2));
        candles.push(candle(33, 99.2, 100.9, 99.0, 100.6));
        candles.push(candle(34, 100.6, 101.4, 100.4, 101.2));

        let snapshot = build_kline_structure_snapshot(&config, &candles);

        assert!(snapshot.ready);
        assert_eq!(snapshot.bias, KlineStructureBias::Long);
        assert_eq!(snapshot.setup, KlineStructureSetup::LongSweepReclaim);
        assert_eq!(snapshot.range_high_35, Some(101.0));
        assert_eq!(snapshot.range_low_35, Some(99.0));
        assert_eq!(snapshot.mid_35, Some(100.0));
        assert!(snapshot.position_in_range.is_some_and(|value| value > 1.0));
        assert!(snapshot.quality_score >= config.kline_structure.min_quality_for_b);
        assert!(snapshot.sweep_reclaim);
    }

    #[test]
    fn detects_35k_upper_sweep_rejection() {
        let config = Config::default();
        let mut candles: Vec<Candle> = (0..32)
            .map(|idx| candle(idx, 100.0, 101.0, 99.0, 99.8))
            .collect();
        candles.push(candle(32, 99.8, 101.5, 99.6, 100.8));
        candles.push(candle(33, 100.8, 101.0, 99.2, 99.4));
        candles.push(candle(34, 99.4, 99.6, 98.7, 98.9));

        let snapshot = build_kline_structure_snapshot(&config, &candles);

        assert!(snapshot.ready);
        assert_eq!(snapshot.bias, KlineStructureBias::Short);
        assert_eq!(snapshot.setup, KlineStructureSetup::ShortSweepRejection);
        assert_eq!(snapshot.range_high_35, Some(101.0));
        assert_eq!(snapshot.range_low_35, Some(99.0));
        assert!(snapshot.position_in_range.is_some_and(|value| value < 0.0));
        assert!(snapshot.quality_score >= config.kline_structure.min_quality_for_b);
        assert!(snapshot.sweep_reclaim);
    }

    #[test]
    fn middle_35k_range_without_sweep_stays_range_none() {
        let config = Config::default();
        let candles: Vec<Candle> = (0..35)
            .map(|idx| candle(idx, 100.0, 101.0, 99.0, 100.0))
            .collect();

        let snapshot = build_kline_structure_snapshot(&config, &candles);

        assert!(snapshot.ready);
        assert_eq!(snapshot.bias, KlineStructureBias::Range);
        assert_eq!(snapshot.setup, KlineStructureSetup::None);
        assert!(!snapshot.sweep_reclaim);
    }

    #[test]
    fn fewer_than_35k_is_not_ready() {
        let config = Config::default();
        let candles: Vec<Candle> = (0..34)
            .map(|idx| candle(idx, 100.0, 101.0, 99.0, 100.0))
            .collect();

        let snapshot = build_kline_structure_snapshot(&config, &candles);

        assert!(!snapshot.ready);
        assert_eq!(snapshot.bias, KlineStructureBias::Range);
        assert_eq!(snapshot.setup, KlineStructureSetup::None);
        assert_eq!(snapshot.range_high_35, None);
        assert_eq!(snapshot.range_low_35, None);
    }

    #[test]
    fn computes_atr_spike() {
        let candles: Vec<Candle> = (0..90)
            .map(|idx| {
                if idx < 80 {
                    candle(
                        idx,
                        100.0 + idx as f64,
                        101.0 + idx as f64,
                        99.5 + idx as f64,
                        100.5 + idx as f64,
                    )
                } else {
                    candle(
                        idx,
                        100.0 + idx as f64,
                        110.0 + idx as f64,
                        90.0 + idx as f64,
                        105.0 + idx as f64,
                    )
                }
            })
            .collect();
        assert!(atr_spike(&candles, 14, 20) > 1.0);
    }

    #[test]
    fn computes_short_cycle_momentum_indicators_from_candles() {
        let candles: Vec<Candle> = (0..20)
            .map(|idx| {
                let base = 100.0 + idx as f64;
                candle(idx, base, base + 2.0, base - 1.0, base + 1.5)
            })
            .collect();
        let closes: Vec<f64> = candles.iter().map(|c| c.close).collect();

        assert!(rsi(&closes, 6) > 70.0);
        assert!(williams_r(&candles, 14) > -20.0);
    }

    #[test]
    fn builds_feature_snapshot_from_buffers() {
        let config = Config::default();
        let mut futures = RollingBuffer::new(400);
        let mut futures_5m = RollingBuffer::new(400);
        let mut spot = RollingBuffer::new(400);
        let mut oi = RollingBuffer::new(400);
        for idx in 0..120 {
            futures.push(candle(
                idx * 60_000,
                100.0 + idx as f64,
                101.0 + idx as f64,
                99.0 + idx as f64,
                100.5 + idx as f64,
            ));
            futures_5m.push(candle(
                idx * 300_000,
                100.0 + idx as f64,
                101.0 + idx as f64,
                99.0 + idx as f64,
                100.5 + idx as f64,
            ));
            spot.push(candle(
                idx * 60_000,
                100.0 + idx as f64,
                101.0 + idx as f64,
                99.2 + idx as f64,
                100.4 + idx as f64,
            ));
            oi.push(OiPoint {
                ts: idx * 300_000,
                open_interest: 1_000_000.0 + idx as f64 * 1000.0,
            });
        }
        let now = Utc.timestamp_millis_opt(120 * 60_000).unwrap();
        let live = LiveWindowState {
            window_open: 200.0,
            current_price: 205.0,
            window_ret: 0.025,
            window_cross_count: 1,
            minute_in_window: 5,
            last_update: now,
            price_last_update: now,
            price_source: Default::default(),
            liquidity_last_update: None,
        };
        let snapshot = build_feature_snapshot(&config, &futures, &futures_5m, &spot, &oi, &live);
        assert_eq!(snapshot.minute_in_window, 5);
        assert!(snapshot.ema20 > 0.0);
        assert!(snapshot.ema20_5m > 0.0);
        assert!(snapshot.ema7 > 0.0);
        assert!(snapshot.ema25 > 0.0);
        assert!(snapshot.ema99 > 0.0);
        assert!(snapshot.rsi6 > 0.0);
        assert!(snapshot.williams_r14 < 0.0);
        assert!(snapshot.futures_volume_ratio > 0.0);
        assert!(snapshot.body_ratio_avg > 0.0);
        assert!(snapshot.ten_minute_pricing.ready);
        assert_eq!(snapshot.ten_minute_pricing.strike_price, Some(200.0));
        assert_eq!(snapshot.ten_minute_pricing.current_price, Some(205.0));
        assert_eq!(
            snapshot.ten_minute_pricing.generated_at_ms,
            live.price_last_update.timestamp_millis()
        );
    }

    #[test]
    fn ten_minute_pricing_is_independent_of_legacy_indicator_parameters() {
        let mut futures = RollingBuffer::new(400);
        let mut futures_5m = RollingBuffer::new(400);
        let mut spot = RollingBuffer::new(400);
        let mut oi = RollingBuffer::new(400);
        for idx in 0..120 {
            let base = 100.0 + idx as f64 * 0.1;
            futures.push(candle(idx, base, base + 0.3, base - 0.2, base + 0.1));
            futures_5m.push(candle(idx * 5, base, base + 0.3, base - 0.2, base + 0.1));
            spot.push(candle(idx, base, base + 0.2, base - 0.2, base + 0.08));
            oi.push(OiPoint {
                ts: (idx + 1) * 60_000,
                open_interest: 1_000_000.0 + idx as f64 * 100.0,
            });
        }
        let timestamp = Utc.timestamp_millis_opt(120 * 60_000).unwrap();
        let live = LiveWindowState {
            window_open: 111.0,
            current_price: 112.0,
            window_ret: 112.0 / 111.0 - 1.0,
            window_cross_count: 2,
            minute_in_window: 5,
            last_update: timestamp,
            price_last_update: timestamp,
            price_source: Default::default(),
            liquidity_last_update: None,
        };
        let default_config = Config::default();
        let mut altered_legacy_config = Config::default();
        altered_legacy_config.ema.fast = 5;
        altered_legacy_config.ema.slow = 30;
        altered_legacy_config.atr.period = 5;
        altered_legacy_config.fakeout.range_window = 8;

        let left =
            build_feature_snapshot(&default_config, &futures, &futures_5m, &spot, &oi, &live);
        let right = build_feature_snapshot(
            &altered_legacy_config,
            &futures,
            &futures_5m,
            &spot,
            &oi,
            &live,
        );

        assert_eq!(left.ten_minute_pricing, right.ten_minute_pricing);
    }
}
