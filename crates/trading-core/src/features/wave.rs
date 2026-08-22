use crate::feature_facts::{
    Candle, MarketDirection, SupertrendSnapshot, WavePattern, WaveStructureSnapshot,
};

pub fn build_wave_structure_snapshot(
    candles: &[Candle],
    supertrend_1m: &SupertrendSnapshot,
    supertrend_5m: &SupertrendSnapshot,
    ema7: f64,
    ema25: f64,
    ema99: f64,
    futures_ret_5m: f64,
    spot_ret_5m: f64,
) -> WaveStructureSnapshot {
    const WINDOW: usize = 40;
    if candles.len() < WINDOW {
        return WaveStructureSnapshot::default();
    }
    let recent = &candles[candles.len() - WINDOW..];
    let chunk = WINDOW / 4;
    let c0 = recent.first().map(|c| c.close).unwrap_or(0.0);
    let c1_high = chunk_high_close(&recent[0..chunk]);
    let c2_high = chunk_high_close(&recent[chunk..chunk * 2]);
    let c3_high = chunk_high_close(&recent[chunk * 2..chunk * 3]);
    let c1_low = chunk_low_close(&recent[0..chunk]);
    let c2_low = chunk_low_close(&recent[chunk..chunk * 2]);
    let c3_low = chunk_low_close(&recent[chunk * 2..chunk * 3]);
    let last = recent.last().map(|c| c.close).unwrap_or(0.0);

    let long_impulse_bps = bps_change(c0, c3_high);
    let long_pullback_bps = bps_change(last, c3_high).max(0.0);
    let long_retrace = (long_impulse_bps > 0.0).then_some(long_pullback_bps / long_impulse_bps);
    let long_pattern = c0 > 0.0
        && c1_high < c2_high
        && c2_high < c3_high
        && c1_low < c2_low
        && c2_low <= c3_low
        && long_impulse_bps >= 40.0
        && long_pullback_bps >= 5.0
        && long_retrace.is_some_and(|value| (0.12..=0.70).contains(&value))
        && last >= c2_high * 0.995;

    let short_impulse_bps = bps_change(c3_low, c0);
    let short_pullback_bps = bps_change(c3_low, last).max(0.0);
    let short_retrace = (short_impulse_bps > 0.0).then_some(short_pullback_bps / short_impulse_bps);
    let short_pattern = c0 > 0.0
        && c1_low > c2_low
        && c2_low > c3_low
        && c1_high > c2_high
        && c2_high >= c3_high
        && short_impulse_bps >= 40.0
        && short_pullback_bps >= 5.0
        && short_retrace.is_some_and(|value| (0.12..=0.70).contains(&value))
        && last <= c2_low * 1.005;

    if long_pattern {
        return WaveStructureSnapshot {
            ready: true,
            pattern: WavePattern::ThreePushPullbackLong,
            direction: MarketDirection::Long,
            impulse_bps: long_impulse_bps,
            pullback_bps: long_pullback_bps,
            pullback_retrace: long_retrace,
            sentiment_score: wave_sentiment_score(
                MarketDirection::Long,
                supertrend_1m,
                supertrend_5m,
                ema7,
                ema25,
                ema99,
                futures_ret_5m,
                spot_ret_5m,
            ),
        };
    }
    if short_pattern {
        return WaveStructureSnapshot {
            ready: true,
            pattern: WavePattern::ThreePushPullbackShort,
            direction: MarketDirection::Short,
            impulse_bps: short_impulse_bps,
            pullback_bps: short_pullback_bps,
            pullback_retrace: short_retrace,
            sentiment_score: wave_sentiment_score(
                MarketDirection::Short,
                supertrend_1m,
                supertrend_5m,
                ema7,
                ema25,
                ema99,
                futures_ret_5m,
                spot_ret_5m,
            ),
        };
    }
    WaveStructureSnapshot::default()
}

fn chunk_high_close(candles: &[Candle]) -> f64 {
    candles.iter().map(|c| c.close).fold(f64::MIN, f64::max)
}

fn chunk_low_close(candles: &[Candle]) -> f64 {
    candles.iter().map(|c| c.close).fold(f64::MAX, f64::min)
}

fn bps_change(from: f64, to: f64) -> f64 {
    if from <= 0.0 {
        0.0
    } else {
        (to / from - 1.0) * 10_000.0
    }
}

fn wave_sentiment_score(
    direction: MarketDirection,
    supertrend_1m: &SupertrendSnapshot,
    supertrend_5m: &SupertrendSnapshot,
    ema7: f64,
    ema25: f64,
    ema99: f64,
    futures_ret_5m: f64,
    spot_ret_5m: f64,
) -> i32 {
    let mut score = 0;
    let ema_aligned = match direction {
        MarketDirection::Long => ema7 > ema25 && ema25 > ema99,
        MarketDirection::Short => ema7 < ema25 && ema25 < ema99,
        MarketDirection::Range => false,
    };
    if ema_aligned {
        score += 20;
    }
    if supertrend_1m.direction == direction {
        score += 20;
    }
    if supertrend_5m.direction == direction {
        score += 15;
    }
    match direction {
        MarketDirection::Long => {
            if futures_ret_5m > 0.0 {
                score += 15;
            }
            if spot_ret_5m >= -0.0005 {
                score += 10;
            }
        }
        MarketDirection::Short => {
            if futures_ret_5m < 0.0 {
                score += 15;
            }
            if spot_ret_5m <= 0.0005 {
                score += 10;
            }
        }
        MarketDirection::Range => {}
    }
    score
}
