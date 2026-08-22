use crate::feature_facts::{
    Candle, MarketDirection, StaircasePhase, StaircaseSnapshot, SupertrendSnapshot,
};

const WINDOW: usize = 48;
const MIN_CANDLES: usize = 12;
const PIVOT_RADIUS: usize = 2;
const MIN_STEP_BPS: f64 = 3.0;

#[derive(Debug, Clone, Copy)]
struct Pivot {
    index: usize,
    price: f64,
}

pub fn build_staircase_snapshot(
    candles: &[Candle],
    supertrend: &SupertrendSnapshot,
) -> StaircaseSnapshot {
    let mut current = build_staircase_snapshot_core(candles, supertrend);
    if candles.len() > MIN_CANDLES {
        let previous = build_staircase_snapshot_core(&candles[..candles.len() - 1], supertrend);
        current.phase_started = current.phase != previous.phase;
    }
    current
}

fn build_staircase_snapshot_core(
    candles: &[Candle],
    supertrend: &SupertrendSnapshot,
) -> StaircaseSnapshot {
    if candles.len() < MIN_CANDLES {
        return StaircaseSnapshot::default();
    }
    let start = candles.len().saturating_sub(WINDOW);
    let recent = &candles[start..];
    let (highs, lows) = local_close_pivots(recent);
    let rising_highs = longest_rising_count(&highs);
    let rising_low_count = longest_rising_count(&lows).saturating_sub(1);
    let push_count = rising_highs.min(rising_low_count + 1);
    let first_impulse_low = recent.iter().map(|candle| candle.low).reduce(f64::min);
    let latest_peak = recent.iter().map(|candle| candle.high).reduce(f64::max);
    let last_base = lows.last().copied();
    let last_base_low = last_base.map(|pivot| pivot.price);
    let last_base_high = highs.last().map(|pivot| pivot.price);
    let current_close = recent.last().map(|candle| candle.close).unwrap_or(0.0);
    let impulse_bps = match (first_impulse_low, latest_peak) {
        (Some(low), Some(peak)) if low > 0.0 => (peak / low - 1.0) * 10_000.0,
        _ => 0.0,
    };
    let pullback_retrace = match (first_impulse_low, latest_peak) {
        (Some(low), Some(peak)) if peak > low => {
            Some(((peak - current_close) / (peak - low)).max(0.0))
        }
        _ => None,
    };
    let base_bars = last_base
        .map(|pivot| recent.len().saturating_sub(1 + pivot.index))
        .unwrap_or(0);
    let peak_supertrend_distance_bps = latest_peak
        .zip(supertrend.line)
        .and_then(|(peak, line)| (line > 0.0).then_some((peak / line - 1.0) * 10_000.0));
    let breaks_base = last_base_low.is_some_and(|base| current_close < base);
    let breaks_supertrend = supertrend.line.is_some_and(|line| current_close < line)
        || supertrend.direction == MarketDirection::Short;
    let breakdown_confirmed = push_count >= 3 && breaks_base && breaks_supertrend;
    let breakdown_index = if breakdown_confirmed {
        last_base.and_then(|base| {
            let support = supertrend.line.unwrap_or(base.price);
            recent
                .iter()
                .enumerate()
                .skip(base.index + 1)
                .find(|(_, candle)| candle.close < base.price && candle.close < support)
                .map(|(index, _)| index)
        })
    } else {
        None
    };
    let breakdown_age_bars = breakdown_index.map(|index| recent.len().saturating_sub(index + 1));
    let trigger_index = breakdown_index.unwrap_or(recent.len().saturating_sub(1));
    let trigger_volume_ratio_20 = volume_ratio_at(recent, trigger_index, 20);
    let trigger_bar_return_bps = recent.get(trigger_index).map_or(0.0, |candle| {
        if candle.open > 0.0 {
            (candle.close / candle.open - 1.0) * 10_000.0
        } else {
            0.0
        }
    });
    let phase = if push_count < 3 {
        StaircasePhase::Building
    } else if breakdown_confirmed {
        StaircasePhase::Breakdown
    } else if supertrend.direction == MarketDirection::Long
        && !breaks_base
        && pullback_retrace.is_some_and(|value| value <= 0.18)
    {
        StaircasePhase::Continuation
    } else {
        StaircasePhase::Exhaustion
    };
    let quality_score = staircase_quality(
        push_count,
        rising_low_count,
        supertrend,
        pullback_retrace,
        base_bars,
    );

    StaircaseSnapshot {
        ready: true,
        phase,
        phase_started: false,
        push_count,
        rising_low_count,
        first_impulse_low,
        latest_peak,
        last_base_low,
        last_base_high,
        impulse_bps,
        pullback_retrace,
        base_bars,
        peak_supertrend_distance_bps,
        trigger_volume_ratio_20,
        trigger_bar_return_bps,
        breakdown_age_bars,
        breakdown_confirmed,
        quality_score,
    }
}

fn volume_ratio_at(candles: &[Candle], index: usize, window: usize) -> f64 {
    let Some(current) = candles.get(index) else {
        return 0.0;
    };
    let history_end = index;
    let history_start = history_end.saturating_sub(window);
    let history = &candles[history_start..history_end];
    if history.is_empty() {
        return 0.0;
    }
    let average = history.iter().map(|candle| candle.volume).sum::<f64>() / history.len() as f64;
    if average > 0.0 {
        current.volume / average
    } else {
        0.0
    }
}

fn local_close_pivots(candles: &[Candle]) -> (Vec<Pivot>, Vec<Pivot>) {
    let mut highs = Vec::new();
    let mut lows = Vec::new();
    if candles.len() <= PIVOT_RADIUS * 2 {
        return (highs, lows);
    }
    for index in PIVOT_RADIUS..candles.len() - PIVOT_RADIUS {
        let price = candles[index].close;
        let left = &candles[index - PIVOT_RADIUS..index];
        let right = &candles[index + 1..=index + PIVOT_RADIUS];
        if left.iter().all(|candle| price >= candle.close)
            && right.iter().all(|candle| price > candle.close)
        {
            highs.push(Pivot { index, price });
        }
        if left.iter().all(|candle| price <= candle.close)
            && right.iter().all(|candle| price < candle.close)
        {
            lows.push(Pivot { index, price });
        }
    }
    (highs, lows)
}

fn longest_rising_count(pivots: &[Pivot]) -> usize {
    if pivots.is_empty() {
        return 0;
    }
    let mut longest = 1;
    let mut current_run = 1;
    for pair in pivots.windows(2) {
        let rise_bps = if pair[0].price > 0.0 {
            (pair[1].price / pair[0].price - 1.0) * 10_000.0
        } else {
            0.0
        };
        if rise_bps >= MIN_STEP_BPS {
            current_run += 1;
            longest = longest.max(current_run);
        } else {
            current_run = 1;
        }
    }
    longest
}

fn staircase_quality(
    push_count: usize,
    rising_low_count: usize,
    supertrend: &SupertrendSnapshot,
    pullback_retrace: Option<f64>,
    base_bars: usize,
) -> u32 {
    let mut score = 20u32;
    score += (push_count.min(4) as u32) * 10;
    score += (rising_low_count.min(2) as u32) * 10;
    if supertrend.direction == MarketDirection::Long {
        score += 10;
    }
    if pullback_retrace.is_some_and(|value| (0.02..=0.35).contains(&value)) {
        score += 10;
    }
    if (1..=8).contains(&base_bars) {
        score += 10;
    }
    score.min(100)
}

#[cfg(test)]
mod tests {
    use super::build_staircase_snapshot;
    use crate::feature_facts::{Candle, MarketDirection, StaircasePhase, SupertrendSnapshot};

    fn candles(closes: &[f64]) -> Vec<Candle> {
        closes
            .iter()
            .enumerate()
            .map(|(index, close)| Candle {
                open_time: index as i64 * 60_000,
                close_time: (index as i64 + 1) * 60_000,
                open: close - 0.15,
                high: close + 0.35,
                low: close - 0.35,
                close: *close,
                volume: 100.0 + index as f64,
                is_closed: true,
            })
            .collect()
    }

    fn long_supertrend(line: f64, distance_bps: f64) -> SupertrendSnapshot {
        SupertrendSnapshot {
            ready: true,
            direction: MarketDirection::Long,
            line: Some(line),
            flip_age: Some(12),
            distance_bps: Some(distance_bps),
        }
    }

    fn rising_staircase() -> Vec<f64> {
        vec![
            100.0, 100.4, 101.0, 101.8, 102.5, 102.1, 102.0, 102.3, 103.0, 103.8, 104.7, 105.4,
            104.9, 104.7, 105.0, 105.8, 106.8, 107.7, 108.5, 107.9, 107.7, 108.0, 108.7, 109.4,
            110.2, 109.7, 109.5, 109.8,
        ]
    }

    #[test]
    fn detects_three_push_staircase_continuation() {
        let snapshot =
            build_staircase_snapshot(&candles(&rising_staircase()), &long_supertrend(108.8, 9.2));

        assert!(snapshot.ready);
        assert_eq!(snapshot.phase, StaircasePhase::Continuation);
        assert!(snapshot.push_count >= 3);
        assert!(snapshot.rising_low_count >= 2);
        assert!(snapshot.last_base_low.is_some());
        assert!(snapshot.quality_score >= 60);
    }

    #[test]
    fn detects_terminal_breakdown_after_rising_staircase() {
        let mut closes = rising_staircase();
        closes.extend([109.2, 108.4, 107.2, 106.4]);
        let snapshot = build_staircase_snapshot(&candles(&closes), &long_supertrend(107.5, 0.0));

        assert!(snapshot.ready);
        assert_eq!(snapshot.phase, StaircasePhase::Breakdown);
        assert!(snapshot.push_count >= 3);
        assert!(snapshot.breakdown_confirmed);
    }

    #[test]
    fn leaves_two_push_structure_in_building_phase() {
        let closes = vec![
            100.0, 100.5, 101.2, 102.0, 101.5, 101.3, 101.6, 102.2, 103.0, 103.8, 103.3, 103.1,
            103.4,
        ];
        let snapshot = build_staircase_snapshot(&candles(&closes), &long_supertrend(102.5, 8.0));

        assert!(snapshot.ready);
        assert_eq!(snapshot.phase, StaircasePhase::Building);
        assert!(snapshot.push_count < 3);
    }

    #[test]
    fn marks_deep_pullback_without_break_confirmation_as_exhaustion() {
        let mut closes = rising_staircase();
        closes.extend([109.0, 108.2, 107.8]);
        let snapshot = build_staircase_snapshot(&candles(&closes), &long_supertrend(107.0, 7.5));

        assert!(snapshot.ready);
        assert_eq!(snapshot.phase, StaircasePhase::Exhaustion);
        assert!(!snapshot.breakdown_confirmed);
    }
}
