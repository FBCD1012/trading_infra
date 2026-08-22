use crate::{
    feature_facts::{
        Candle, DynamicStructureSnapshot, DynamicStructureState, MarketDirection,
        SupertrendSnapshot,
    },
    features::trend::build_supertrend_snapshot,
};

pub fn build_dynamic_structure_snapshot(
    candles: &[Candle],
    supertrend_1m: &SupertrendSnapshot,
) -> DynamicStructureSnapshot {
    if candles.len() < 8 || !supertrend_1m.ready {
        return DynamicStructureSnapshot::default();
    }

    let close = candles.last().map(|candle| candle.close).unwrap_or(0.0);
    if close <= f64::EPSILON {
        return DynamicStructureSnapshot::default();
    }

    let price_push_3m_bps = close_return_bps(candles, 3).unwrap_or(0.0);
    let price_push_5m_bps = close_return_bps(candles, 5).unwrap_or(0.0);
    let lower_low_count_5 =
        adjacent_count(candles, 6, |previous, current| current.low < previous.low);
    let higher_high_count_5 =
        adjacent_count(candles, 6, |previous, current| current.high > previous.high);
    let stall_bars_3 = stall_count(candles, supertrend_1m.direction, 4);
    let supertrend_distance_bps = supertrend_1m.distance_bps;
    let supertrend_distance_delta_3m_bps = supertrend_distance_delta_bps(candles, supertrend_1m, 3);

    let state = classify_dynamic_state(
        supertrend_1m.direction,
        price_push_3m_bps,
        price_push_5m_bps,
        supertrend_distance_delta_3m_bps,
        lower_low_count_5,
        higher_high_count_5,
        stall_bars_3,
    );

    DynamicStructureSnapshot {
        ready: true,
        direction: supertrend_1m.direction,
        state,
        price_push_3m_bps,
        price_push_5m_bps,
        supertrend_distance_bps,
        supertrend_distance_delta_3m_bps,
        lower_low_count_5,
        higher_high_count_5,
        stall_bars_3,
    }
}

fn close_return_bps(candles: &[Candle], lookback: usize) -> Option<f64> {
    if candles.len() <= lookback {
        return None;
    }
    let close = candles.last()?.close;
    let past = candles.get(candles.len() - 1 - lookback)?.close;
    if close.abs() <= f64::EPSILON || past <= f64::EPSILON {
        return None;
    }
    Some((close - past) / close * 10_000.0)
}

fn adjacent_count(
    candles: &[Candle],
    lookback: usize,
    predicate: impl Fn(&Candle, &Candle) -> bool,
) -> usize {
    let sample = &candles[candles.len().saturating_sub(lookback)..];
    sample
        .windows(2)
        .filter(|pair| predicate(&pair[0], &pair[1]))
        .count()
}

fn stall_count(candles: &[Candle], direction: MarketDirection, lookback: usize) -> usize {
    let sample = &candles[candles.len().saturating_sub(lookback)..];
    sample
        .windows(2)
        .filter(|pair| match direction {
            MarketDirection::Short => pair[1].close >= pair[0].close,
            MarketDirection::Long => pair[1].close <= pair[0].close,
            MarketDirection::Range => false,
        })
        .count()
}

fn supertrend_distance_delta_bps(
    candles: &[Candle],
    current: &SupertrendSnapshot,
    lookback: usize,
) -> Option<f64> {
    if candles.len() <= lookback {
        return None;
    }
    let previous = build_supertrend_snapshot(&candles[..candles.len() - lookback], 10, 3.0);
    Some(current.distance_bps? - previous.distance_bps?)
}

fn classify_dynamic_state(
    direction: MarketDirection,
    price_push_3m_bps: f64,
    price_push_5m_bps: f64,
    st_distance_delta_3m_bps: Option<f64>,
    lower_low_count_5: usize,
    higher_high_count_5: usize,
    stall_bars_3: usize,
) -> DynamicStructureState {
    let st_delta = st_distance_delta_3m_bps.unwrap_or(0.0);
    match direction {
        MarketDirection::Short => {
            let accelerating = price_push_3m_bps <= -6.0
                && price_push_5m_bps <= -10.0
                && lower_low_count_5 >= 2
                && st_delta >= -2.0
                && stall_bars_3 <= 1;
            if accelerating {
                DynamicStructureState::ShortAcceleration
            } else if price_push_3m_bps >= 0.0 || stall_bars_3 >= 2 || st_delta < -6.0 {
                DynamicStructureState::ShortExhaustion
            } else {
                DynamicStructureState::Neutral
            }
        }
        MarketDirection::Long => {
            let accelerating = price_push_3m_bps >= 6.0
                && price_push_5m_bps >= 10.0
                && higher_high_count_5 >= 2
                && st_delta >= -2.0
                && stall_bars_3 <= 1;
            if accelerating {
                DynamicStructureState::LongAcceleration
            } else if price_push_3m_bps <= 0.0 || stall_bars_3 >= 2 || st_delta < -6.0 {
                DynamicStructureState::LongExhaustion
            } else {
                DynamicStructureState::Neutral
            }
        }
        MarketDirection::Range => DynamicStructureState::Neutral,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candle(idx: i64, open: f64, high: f64, low: f64, close: f64) -> Candle {
        Candle {
            open_time: idx * 60_000,
            close_time: (idx + 1) * 60_000,
            open,
            high,
            low,
            close,
            volume: 100.0,
            is_closed: true,
        }
    }

    #[test]
    fn detects_short_acceleration_when_price_pushes_lower() {
        let candles = vec![
            candle(0, 101.0, 102.0, 100.0, 101.0),
            candle(1, 101.0, 101.5, 99.5, 100.0),
            candle(2, 100.0, 100.5, 98.8, 99.2),
            candle(3, 99.2, 99.4, 98.0, 98.5),
            candle(4, 98.5, 98.8, 97.2, 97.8),
            candle(5, 97.8, 98.0, 96.8, 97.1),
            candle(6, 97.1, 97.3, 96.1, 96.5),
            candle(7, 96.5, 96.8, 95.5, 95.9),
        ];
        let supertrend = SupertrendSnapshot {
            ready: true,
            direction: MarketDirection::Short,
            line: Some(100.0),
            flip_age: Some(7),
            distance_bps: Some(40.0),
        };

        let snapshot = build_dynamic_structure_snapshot(&candles, &supertrend);

        assert!(snapshot.ready);
        assert_eq!(snapshot.state, DynamicStructureState::ShortAcceleration);
        assert!(snapshot.price_push_3m_bps < 0.0);
        assert!(snapshot.lower_low_count_5 >= 2);
    }

    #[test]
    fn detects_short_exhaustion_when_price_stalls() {
        let candles = vec![
            candle(0, 101.0, 102.0, 100.0, 101.0),
            candle(1, 101.0, 101.5, 99.5, 100.0),
            candle(2, 100.0, 100.5, 98.8, 99.2),
            candle(3, 99.2, 99.4, 98.0, 98.5),
            candle(4, 98.5, 98.8, 97.2, 97.8),
            candle(5, 97.8, 98.4, 97.0, 98.1),
            candle(6, 98.1, 98.6, 97.4, 98.3),
            candle(7, 98.3, 98.8, 97.6, 98.4),
        ];
        let supertrend = SupertrendSnapshot {
            ready: true,
            direction: MarketDirection::Short,
            line: Some(100.0),
            flip_age: Some(7),
            distance_bps: Some(15.0),
        };

        let snapshot = build_dynamic_structure_snapshot(&candles, &supertrend);

        assert_eq!(snapshot.state, DynamicStructureState::ShortExhaustion);
        assert!(snapshot.stall_bars_3 >= 2);
    }
}
