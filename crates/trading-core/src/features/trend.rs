use crate::{
    feature_facts::{Candle, MarketDirection, PullbackSnapshot, SupertrendSnapshot},
    features::indicators::atr,
};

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
