use crate::{
    buffer::rolling::RollingBuffer,
    config::Config,
    types::{
        Candle, FeatureSnapshot, KlineStructureBias, KlineStructureSetup, KlineStructureSnapshot,
        LiveWindowState, MarketDirection, OiPoint, PullbackSnapshot, SupertrendSnapshot,
    },
};

pub fn body_ratio(candle: &Candle) -> f64 {
    let range = candle.high - candle.low;
    if range <= f64::EPSILON {
        return 0.0;
    }
    (candle.close - candle.open).abs() / range
}

pub fn upper_shadow_ratio(candle: &Candle) -> f64 {
    let range = candle.high - candle.low;
    if range <= f64::EPSILON {
        return 0.0;
    }
    (candle.high - candle.open.max(candle.close)) / range
}

pub fn lower_shadow_ratio(candle: &Candle) -> f64 {
    let range = candle.high - candle.low;
    if range <= f64::EPSILON {
        return 0.0;
    }
    (candle.open.min(candle.close) - candle.low) / range
}

pub fn wick_noise(candles: &[Candle]) -> f64 {
    if candles.is_empty() {
        return 0.0;
    }
    candles
        .iter()
        .map(|c| upper_shadow_ratio(c) + lower_shadow_ratio(c))
        .sum::<f64>()
        / candles.len() as f64
}

pub fn ema(values: &[f64], period: usize) -> Option<f64> {
    if values.len() < period || period == 0 {
        return None;
    }
    let multiplier = 2.0 / (period as f64 + 1.0);
    let mut ema_value = values[..period].iter().sum::<f64>() / period as f64;
    for value in &values[period..] {
        ema_value = (value - ema_value) * multiplier + ema_value;
    }
    Some(ema_value)
}

pub fn ema_series(values: &[f64], period: usize) -> Vec<f64> {
    if values.len() < period || period == 0 {
        return Vec::new();
    }
    let multiplier = 2.0 / (period as f64 + 1.0);
    let mut ema_value = values[..period].iter().sum::<f64>() / period as f64;
    let mut series = vec![ema_value];
    for value in &values[period..] {
        ema_value = (value - ema_value) * multiplier + ema_value;
        series.push(ema_value);
    }
    series
}

pub fn slope(series: &[f64], window: usize) -> f64 {
    if series.len() <= window || window == 0 {
        return 0.0;
    }
    let current = series[series.len() - 1];
    let previous = series[series.len() - 1 - window];
    current - previous
}

pub fn rsi(values: &[f64], period: usize) -> f64 {
    if values.len() <= period || period == 0 {
        return 0.0;
    }
    let window = &values[values.len() - period - 1..];
    let mut gains = 0.0;
    let mut losses = 0.0;
    for pair in window.windows(2) {
        let change = pair[1] - pair[0];
        if change >= 0.0 {
            gains += change;
        } else {
            losses += change.abs();
        }
    }
    if losses <= f64::EPSILON {
        return 100.0;
    }
    let rs = gains / losses;
    100.0 - (100.0 / (1.0 + rs))
}

pub fn williams_r(candles: &[Candle], period: usize) -> f64 {
    if candles.len() < period || period == 0 {
        return 0.0;
    }
    let window = &candles[candles.len() - period..];
    let high = window.iter().map(|c| c.high).fold(f64::MIN, f64::max);
    let low = window.iter().map(|c| c.low).fold(f64::MAX, f64::min);
    let close = window.last().map(|c| c.close).unwrap_or(0.0);
    let range = high - low;
    if range <= f64::EPSILON {
        -50.0
    } else {
        ((high - close) / range) * -100.0
    }
}

pub fn atr(candles: &[Candle], period: usize) -> Option<f64> {
    if candles.len() <= period || period == 0 {
        return None;
    }
    let trs: Vec<f64> = candles
        .windows(2)
        .map(|window| {
            let prev_close = window[0].close;
            let candle = &window[1];
            let tr1 = candle.high - candle.low;
            let tr2 = (candle.high - prev_close).abs();
            let tr3 = (candle.low - prev_close).abs();
            tr1.max(tr2).max(tr3)
        })
        .collect();
    if trs.len() < period {
        return None;
    }
    Some(trs[trs.len() - period..].iter().sum::<f64>() / period as f64)
}

pub fn atr_spike(candles: &[Candle], period: usize, spike_window: usize) -> f64 {
    let current_atr = atr(candles, period).unwrap_or(0.0);
    if current_atr == 0.0 || candles.len() <= spike_window {
        return 0.0;
    }
    let mut atrs = Vec::new();
    for idx in period..candles.len() {
        if let Some(sample) = atr(&candles[..=idx], period) {
            atrs.push(sample);
        }
    }
    if atrs.len() < spike_window {
        return 0.0;
    }
    let baseline = atrs[atrs.len() - spike_window..].iter().sum::<f64>() / spike_window as f64;
    if baseline <= f64::EPSILON {
        0.0
    } else {
        current_atr / baseline
    }
}

pub fn build_supertrend_snapshot(
    candles: &[Candle],
    period: usize,
    multiplier: f64,
) -> SupertrendSnapshot {
    if candles.len() <= period || period == 0 || multiplier <= 0.0 {
        return SupertrendSnapshot::default();
    }

    let mut final_upper = 0.0;
    let mut final_lower = 0.0;
    let mut direction = MarketDirection::Range;
    let mut line = None;
    let mut flip_age = 0usize;

    for idx in period..candles.len() {
        let Some(atr_value) = atr(&candles[..=idx], period) else {
            continue;
        };
        let candle = &candles[idx];
        let hl2 = (candle.high + candle.low) / 2.0;
        let basic_upper = hl2 + multiplier * atr_value;
        let basic_lower = hl2 - multiplier * atr_value;

        if direction == MarketDirection::Range {
            final_upper = basic_upper;
            final_lower = basic_lower;
            direction = if candle.close >= candle.open {
                MarketDirection::Long
            } else {
                MarketDirection::Short
            };
            line = Some(if direction == MarketDirection::Long {
                final_lower
            } else {
                final_upper
            });
            continue;
        }

        let previous_close = candles[idx - 1].close;
        final_upper = if basic_upper < final_upper || previous_close > final_upper {
            basic_upper
        } else {
            final_upper
        };
        final_lower = if basic_lower > final_lower || previous_close < final_lower {
            basic_lower
        } else {
            final_lower
        };

        let previous_direction = direction;
        direction = match previous_direction {
            MarketDirection::Short if candle.close > final_upper => MarketDirection::Long,
            MarketDirection::Long if candle.close < final_lower => MarketDirection::Short,
            _ => previous_direction,
        };
        flip_age = if direction == previous_direction {
            flip_age + 1
        } else {
            0
        };
        line = Some(if direction == MarketDirection::Long {
            final_lower
        } else {
            final_upper
        });
    }

    let Some(line_value) = line else {
        return SupertrendSnapshot::default();
    };
    let close = candles.last().map(|candle| candle.close).unwrap_or(0.0);
    let distance_bps = if close.abs() <= f64::EPSILON {
        None
    } else {
        Some(match direction {
            MarketDirection::Long => (close - line_value) / close * 10_000.0,
            MarketDirection::Short => (line_value - close) / close * 10_000.0,
            MarketDirection::Range => 0.0,
        })
    };

    SupertrendSnapshot {
        ready: true,
        direction,
        line: Some(line_value),
        flip_age: Some(flip_age),
        distance_bps,
    }
}

pub fn build_pullback_snapshot(
    candles: &[Candle],
    ema7: f64,
    ema25: f64,
    ema99: f64,
    supertrend_line: Option<f64>,
    lookback: usize,
) -> PullbackSnapshot {
    if candles.is_empty()
        || lookback == 0
        || !ema7.is_finite()
        || !ema25.is_finite()
        || !ema99.is_finite()
        || ema7 <= 0.0
        || ema25 <= 0.0
        || ema99 <= 0.0
    {
        return PullbackSnapshot::default();
    }

    let ema_stack_direction = if ema7 > ema25 && ema25 > ema99 {
        MarketDirection::Long
    } else if ema7 < ema25 && ema25 < ema99 {
        MarketDirection::Short
    } else {
        MarketDirection::Range
    };
    let sample = &candles[candles.len().saturating_sub(lookback)..];
    let high = sample
        .iter()
        .map(|candle| candle.high)
        .fold(f64::MIN, f64::max);
    let low = sample
        .iter()
        .map(|candle| candle.low)
        .fold(f64::MAX, f64::min);
    let close = candles.last().map(|candle| candle.close).unwrap_or(0.0);
    let depth_bps = if close.abs() <= f64::EPSILON || high <= low {
        None
    } else {
        Some((high - low) / close * 10_000.0)
    };
    let touched_ema25 = sample
        .iter()
        .any(|candle| candle.low <= ema25 && candle.high >= ema25);
    let touched_supertrend = supertrend_line.is_some_and(|line| {
        line.is_finite()
            && line > 0.0
            && sample
                .iter()
                .any(|candle| candle.low <= line && candle.high >= line)
    });
    let last_touch_idx = sample.iter().rposition(|candle| {
        let touched_ema25 = candle.low <= ema25 && candle.high >= ema25;
        let touched_supertrend = supertrend_line.is_some_and(|line| {
            line.is_finite() && line > 0.0 && candle.low <= line && candle.high >= line
        });
        touched_ema25 || touched_supertrend
    });
    let reclaimed_ema7 = sample
        .iter()
        .any(|candle| candle.low <= ema7 && candle.close >= ema7)
        || close >= ema7;
    let confirmation_bars_after_touch = last_touch_idx
        .map(|idx| {
            sample[idx + 1..]
                .iter()
                .take_while(|candle| match ema_stack_direction {
                    MarketDirection::Long => candle.close >= ema7 && candle.close >= candle.open,
                    MarketDirection::Short => candle.close <= ema7 && candle.close <= candle.open,
                    MarketDirection::Range => false,
                })
                .count()
        })
        .unwrap_or(0);

    PullbackSnapshot {
        ready: true,
        ema_stack_direction,
        depth_bps,
        touched_ema25,
        touched_supertrend,
        reclaimed_ema7,
        confirmation_bars_after_touch,
    }
}

pub fn fakeout_rate(
    candles: &[Candle],
    range_window: usize,
    confirm_bars: usize,
    count_window: usize,
) -> f64 {
    if candles.len() < range_window + confirm_bars + 1 || count_window == 0 {
        return 0.0;
    }
    let start = range_window.max(candles.len().saturating_sub(count_window + confirm_bars));
    let mut breakout_count = 0usize;
    let mut fakeout_count = 0usize;
    for idx in start..candles.len().saturating_sub(confirm_bars) {
        let history = &candles[idx - range_window..idx];
        let range_high = history.iter().map(|c| c.high).fold(f64::MIN, f64::max);
        let range_low = history.iter().map(|c| c.low).fold(f64::MAX, f64::min);
        let candle = &candles[idx];
        if candle.high > range_high {
            breakout_count += 1;
            let confirmed = candles[idx + 1..=idx + confirm_bars]
                .iter()
                .any(|future| future.close < range_high);
            if confirmed {
                fakeout_count += 1;
            }
        } else if candle.low < range_low {
            breakout_count += 1;
            let confirmed = candles[idx + 1..=idx + confirm_bars]
                .iter()
                .any(|future| future.close > range_low);
            if confirmed {
                fakeout_count += 1;
            }
        }
    }
    if breakout_count == 0 {
        0.0
    } else {
        fakeout_count as f64 / breakout_count as f64
    }
}

fn ret_over_window(candles: &[Candle], window: usize) -> f64 {
    if candles.len() <= window {
        return 0.0;
    }
    let last = candles.last().map(|c| c.close).unwrap_or(0.0);
    let previous = candles[candles.len() - 1 - window].close;
    if previous.abs() <= f64::EPSILON {
        0.0
    } else {
        last / previous - 1.0
    }
}

fn oi_change(points: &[OiPoint], window: usize) -> f64 {
    if points.len() <= window {
        return 0.0;
    }
    let last = points.last().map(|p| p.open_interest).unwrap_or(0.0);
    let previous = points[points.len() - 1 - window].open_interest;
    if previous.abs() <= f64::EPSILON {
        0.0
    } else {
        last / previous - 1.0
    }
}

fn volume_ratio(candles: &[Candle], window: usize) -> f64 {
    if candles.len() < window || window == 0 {
        return 0.0;
    }
    let current = candles.last().map(|c| c.volume).unwrap_or(0.0);
    let baseline = candles[candles.len() - window..]
        .iter()
        .map(|c| c.volume)
        .sum::<f64>()
        / window as f64;
    if baseline <= f64::EPSILON {
        0.0
    } else {
        current / baseline
    }
}

pub fn build_kline_structure_snapshot(
    config: &Config,
    candles: &[Candle],
) -> KlineStructureSnapshot {
    let window = config.kline_structure.window;
    if window < 2 {
        return KlineStructureSnapshot::default();
    }

    let closed = candles
        .iter()
        .filter(|candle| candle.is_closed)
        .collect::<Vec<_>>();
    if closed.len() < window {
        return KlineStructureSnapshot::default();
    }

    let probe_bars = config
        .kline_structure
        .probe_bars
        .min(window.saturating_sub(1))
        .max(1);
    let sample = &closed[closed.len() - window..];
    let baseline_len = window - probe_bars;
    let baseline = &sample[..baseline_len];
    let probe = &sample[baseline_len..];

    let range_high = baseline
        .iter()
        .map(|candle| candle.high)
        .fold(f64::MIN, f64::max);
    let range_low = baseline
        .iter()
        .map(|candle| candle.low)
        .fold(f64::MAX, f64::min);
    let range = range_high - range_low;
    if range <= f64::EPSILON || !range_high.is_finite() || !range_low.is_finite() {
        return KlineStructureSnapshot::default();
    }

    let mid = (range_high + range_low) / 2.0;
    let last_close = sample.last().map(|candle| candle.close).unwrap_or(mid);
    let position = (last_close - range_low) / range;
    let sweep_bps = config.kline_structure.min_sweep_bps / 10_000.0;
    let lower_swept = probe
        .iter()
        .any(|candle| candle.low < range_low * (1.0 - sweep_bps));
    let upper_swept = probe
        .iter()
        .any(|candle| candle.high > range_high * (1.0 + sweep_bps));
    let lower_reclaimed = lower_swept && last_close > range_low;
    let upper_rejected = upper_swept && last_close < range_high;

    let (bias, setup, quality_score, sweep_reclaim) = if lower_reclaimed {
        (
            KlineStructureBias::Long,
            KlineStructureSetup::LongSweepReclaim,
            75,
            true,
        )
    } else if upper_rejected {
        (
            KlineStructureBias::Short,
            KlineStructureSetup::ShortSweepRejection,
            75,
            true,
        )
    } else if position >= 0.75 {
        (
            KlineStructureBias::Long,
            KlineStructureSetup::LongContinuation,
            60,
            false,
        )
    } else if position <= 0.25 {
        (
            KlineStructureBias::Short,
            KlineStructureSetup::ShortContinuation,
            60,
            false,
        )
    } else {
        (
            KlineStructureBias::Range,
            KlineStructureSetup::None,
            30,
            false,
        )
    };

    KlineStructureSnapshot {
        ready: true,
        bias,
        setup,
        range_high_35: Some(range_high),
        range_low_35: Some(range_low),
        mid_35: Some(mid),
        position_in_range: Some(position),
        quality_score,
        sweep_reclaim,
    }
}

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
    let pullback =
        build_pullback_snapshot(&futures_values, ema7, ema25, ema99, supertrend_1m.line, 8);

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
        futures_ret_5m: ret_over_window(&futures_values, 5),
        spot_ret_5m: ret_over_window(&spot_values, 5),
        futures_spot_spread: ret_over_window(&futures_values, 5) - ret_over_window(&spot_values, 5),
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
        supertrend_1m,
        supertrend_5m,
        pullback,
    }
}

#[cfg(test)]
mod tests {
    use chrono::Utc;

    use super::{
        atr_spike, body_ratio, build_feature_snapshot, build_kline_structure_snapshot,
        build_pullback_snapshot, build_supertrend_snapshot, fakeout_rate, rsi, wick_noise,
        williams_r,
    };
    use crate::{
        buffer::rolling::RollingBuffer,
        config::Config,
        types::{
            Candle, KlineStructureBias, KlineStructureSetup, LiveWindowState, MarketDirection,
            OiPoint,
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
                idx,
                100.0 + idx as f64,
                101.0 + idx as f64,
                99.0 + idx as f64,
                100.5 + idx as f64,
            ));
            futures_5m.push(candle(
                idx * 5,
                100.0 + idx as f64,
                101.0 + idx as f64,
                99.0 + idx as f64,
                100.5 + idx as f64,
            ));
            spot.push(candle(
                idx,
                100.0 + idx as f64,
                101.0 + idx as f64,
                99.2 + idx as f64,
                100.4 + idx as f64,
            ));
            oi.push(OiPoint {
                ts: idx,
                open_interest: 1_000_000.0 + idx as f64 * 1000.0,
            });
        }
        let now = Utc::now();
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
    }
}
