use crate::types::{Candle, OiPoint};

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

pub(super) fn ret_over_window(candles: &[Candle], window: usize) -> f64 {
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

pub(super) fn oi_change(points: &[OiPoint], window: usize) -> f64 {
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

pub(super) fn volume_ratio(candles: &[Candle], window: usize) -> f64 {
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
