use crate::{
    config::Config,
    types::{Candle, KlineStructureBias, KlineStructureSetup, KlineStructureSnapshot},
};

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
