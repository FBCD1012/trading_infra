use std::collections::BTreeMap;

use crate::{
    alpha::AlphaRuleId,
    backtest::BacktestSignalResult,
    types::{KlineStructureSetup, MarketDirection, MarketGrade, WavePattern},
};

use super::{
    SummaryAccumulator, TradeSimConfig, TradeSimRecommendation, TradeSimReport, TradeSimSummary,
};

pub fn mine_trade_contexts(
    report: &TradeSimReport,
    config: &TradeSimConfig,
) -> Vec<TradeSimSummary> {
    let mut groups: BTreeMap<String, SummaryAccumulator> = BTreeMap::new();
    for trade in &report.trades {
        for key in &trade.context_keys {
            groups.entry(key.clone()).or_default().push(trade);
        }
    }
    let mut summaries = groups
        .into_iter()
        .map(|(key, acc)| acc.into_summary(&key, config))
        .collect::<Vec<_>>();
    summaries.sort_by(|a, b| {
        recommendation_rank(a.recommendation)
            .cmp(&recommendation_rank(b.recommendation))
            .then_with(|| b.expectancy_r.total_cmp(&a.expectancy_r))
            .then_with(|| b.win_rate.total_cmp(&a.win_rate))
            .then_with(|| b.samples.cmp(&a.samples))
            .then_with(|| a.label.cmp(&b.label))
    });
    summaries
}

pub(super) fn rule_ids_for_signal(signal: &BacktestSignalResult) -> Vec<String> {
    let mut ids = Vec::new();
    if signal.wave_pattern == WavePattern::ThreePushPullbackLong
        && signal.wave_sentiment_score >= 65
    {
        ids.push(AlphaRuleId::E3rLong.label().to_string());
        if signal.session_bucket == "asia"
            && signal.ema_stack_direction == MarketDirection::Long
            && signal
                .pullback_depth_bps
                .is_some_and(|depth| depth > 12.0 && depth <= 35.0)
            && signal.pullback_touch_ema25
            && !signal.pullback_touch_supertrend_1m
            && signal.pullback_reclaim_ema7
            && signal.consecutive_direction_scans >= 3
            && signal.atr_bps.is_some_and(|atr| (6.0..14.0).contains(&atr))
        {
            ids.push(AlphaRuleId::E3rLongPbConfirm.label().to_string());
        }
    }
    if signal.wave_pattern == WavePattern::ThreePushPullbackShort
        && signal.wave_sentiment_score >= 65
    {
        ids.push(AlphaRuleId::E3rShort.label().to_string());
        if signal.session_bucket == "us"
            && signal.ema_stack_direction == MarketDirection::Short
            && signal
                .pullback_depth_bps
                .is_some_and(|depth| depth > 12.0 && depth <= 35.0)
            && signal.pullback_touch_ema25
            && !signal.pullback_touch_supertrend_1m
            && signal.pullback_reclaim_ema7
            && signal.consecutive_direction_scans >= 3
            && signal.atr_bps.is_some_and(|atr| (6.0..14.0).contains(&atr))
        {
            ids.push(AlphaRuleId::E3rShortPbConfirm.label().to_string());
        }
    }
    if signal.direction == MarketDirection::Short
        && signal.scan_minute == 3
        && signal.kline_setup == KlineStructureSetup::ShortSweepRejection
        && signal
            .position_in_range
            .is_some_and(|position| position >= 0.75)
    {
        ids.push("R1".to_string());
    }
    if signal.grade == MarketGrade::APlus && signal.scan_minute == 5 {
        ids.push("R2".to_string());
        if signal.direction == MarketDirection::Short {
            ids.push("R2S".to_string());
            if signal.fakeout_rate >= 0.5 && signal.wick_noise <= 0.45 {
                ids.push(AlphaRuleId::R2sHq.label().to_string());
            }
            if signal.supertrend_1m_direction == MarketDirection::Short
                && signal.supertrend_5m_direction == MarketDirection::Short
                && min_supertrend_distance_bps(signal).is_some_and(|distance| distance > 25.0)
            {
                ids.push(AlphaRuleId::R2sStFar.label().to_string());
            }
        } else if signal.direction == MarketDirection::Long {
            ids.push("R2L".to_string());
            if signal.fakeout_rate >= 0.5 && signal.wick_noise <= 0.45 {
                ids.push("R2L-HQ".to_string());
            }
            if signal.fakeout_rate >= 0.5
                && signal.wick_noise <= 0.45
                && signal.supertrend_1m_direction == MarketDirection::Long
                && signal.supertrend_5m_direction == MarketDirection::Long
                && signal
                    .position_in_range
                    .is_some_and(|position| position >= 0.75)
            {
                ids.push(AlphaRuleId::R2lHqStUpper.label().to_string());
            }
            if signal.supertrend_1m_direction == MarketDirection::Long
                && signal.supertrend_5m_direction == MarketDirection::Long
                && min_supertrend_distance_bps(signal).is_some_and(|distance| distance > 25.0)
            {
                ids.push(AlphaRuleId::R2lStFar.label().to_string());
            }
            if signal.ema_stack_direction == MarketDirection::Long
                && signal.pullback_depth_bps.is_some_and(|depth| depth > 35.0)
                && signal.pullback_touch_ema25
                && signal.pullback_touch_supertrend_1m
                && signal.pullback_reclaim_ema7
            {
                ids.push(AlphaRuleId::R2lPbDeep.label().to_string());
                if signal.fakeout_rate >= 0.5 && signal.wick_noise <= 0.45 {
                    ids.push(AlphaRuleId::R2lHqPbDeep.label().to_string());
                    if signal.pullback_confirmation_bars >= 1 {
                        ids.push(AlphaRuleId::R2lHqPbDeepConfirm.label().to_string());
                    }
                }
            }
        }
    }
    if signal.direction == MarketDirection::Long
        && signal.session_bucket == "us"
        && signal.kline_setup == KlineStructureSetup::LongSweepReclaim
        && signal
            .position_in_range
            .is_some_and(|position| position <= 0.25)
    {
        ids.push("R3".to_string());
        if signal.wick_noise <= 0.45
            && signal
                .entry_distance_bps
                .is_some_and(|distance_bps| distance_bps <= 15.0)
            && signal.consecutive_direction_scans >= 2
        {
            ids.push("R3-HQ".to_string());
        }
    }
    ids
}

pub(super) fn context_keys_for_signal(signal: &BacktestSignalResult) -> Vec<String> {
    let rule_ids = rule_ids_for_signal(signal);
    if rule_ids.is_empty() {
        return Vec::new();
    }
    let direction = format!("{:?}", signal.direction);
    let setup = format!("{:?}", signal.kline_setup);
    let scan = signal.scan_minute;
    let position = position_bucket(signal.position_in_range);
    let session = signal.session_bucket.as_str();
    let atr = atr_bucket(signal.atr_bps);
    let fakeout = fakeout_bucket(signal.fakeout_rate);
    let wick = wick_bucket(signal.wick_noise);
    let distance = entry_distance_bucket(signal.entry_distance_bps);
    let confirmation = confirmation_bucket(signal.consecutive_direction_scans);
    let supertrend = supertrend_alignment_bucket(signal);
    let supertrend_flip = supertrend_flip_bucket(signal);
    let supertrend_distance = supertrend_distance_bucket(signal);
    let pullback = pullback_bucket(signal);
    let pullback_confirmation = pullback_confirmation_bucket(signal.pullback_confirmation_bars);
    rule_ids
        .into_iter()
        .flat_map(|rule_id| {
            vec![
                format!("{rule_id}|direction={direction}"),
                format!("{rule_id}|setup={setup}"),
                format!("{rule_id}|scan={scan}"),
                format!("{rule_id}|pos={position}"),
                format!("{rule_id}|session={session}"),
                format!("{rule_id}|atr={atr}"),
                format!("{rule_id}|fakeout={fakeout}|wick={wick}"),
                format!("{rule_id}|dist={distance}"),
                format!("{rule_id}|confirm={confirmation}"),
                format!("{rule_id}|session={session}|direction={direction}"),
                format!("{rule_id}|scan={scan}|pos={position}"),
                format!("{rule_id}|dist={distance}|confirm={confirmation}"),
                format!(
                    "{rule_id}|session={session}|atr={atr}|dist={distance}|confirm={confirmation}"
                ),
                format!("{rule_id}|direction={direction}|fakeout={fakeout}|wick={wick}"),
                format!(
                    "{rule_id}|setup={setup}|scan={scan}|pos={position}|fakeout={fakeout}|wick={wick}"
                ),
                format!("{rule_id}|st={supertrend}"),
                format!("{rule_id}|st={supertrend}|st_flip={supertrend_flip}"),
                format!("{rule_id}|st={supertrend}|st_dist={supertrend_distance}"),
                format!("{rule_id}|st={supertrend}|pos={position}"),
                format!("{rule_id}|st={supertrend}|scan={scan}|pos={position}"),
                format!("{rule_id}|st={supertrend}|session={session}"),
                format!("{rule_id}|st={supertrend}|pb_confirm={pullback_confirmation}"),
                format!(
                    "{rule_id}|st={supertrend}|st_flip={supertrend_flip}|st_dist={supertrend_distance}"
                ),
                format!("{rule_id}|pb={pullback}"),
                format!("{rule_id}|pb={pullback}|confirm={confirmation}"),
                format!("{rule_id}|pb={pullback}|session={session}"),
                format!("{rule_id}|pb={pullback}|atr={atr}"),
                format!("{rule_id}|pb={pullback}|session={session}|atr={atr}|confirm={confirmation}"),
                format!("{rule_id}|pb_confirm={pullback_confirmation}"),
                format!("{rule_id}|pb={pullback}|pb_confirm={pullback_confirmation}"),
                format!("{rule_id}|st={supertrend}|pb={pullback}"),
                format!("{rule_id}|st={supertrend}|pb={pullback}|confirm={confirmation}"),
                format!("{rule_id}|st={supertrend}|pb={pullback}|pb_confirm={pullback_confirmation}"),
                format!("{rule_id}|st={supertrend}|pos={position}|pb_confirm={pullback_confirmation}"),
            ]
        })
        .collect()
}

fn min_supertrend_distance_bps(signal: &BacktestSignalResult) -> Option<f64> {
    signal
        .supertrend_1m_distance_bps
        .into_iter()
        .chain(signal.supertrend_5m_distance_bps)
        .filter(|value| value.is_finite())
        .map(f64::abs)
        .fold(None, |acc: Option<f64>, value| {
            Some(acc.map_or(value, |current| current.min(value)))
        })
}

fn position_bucket(position: Option<f64>) -> &'static str {
    let Some(position) = position else {
        return "unknown";
    };
    if position <= 0.25 {
        "lower_quarter"
    } else if position >= 0.75 {
        "upper_quarter"
    } else {
        "middle"
    }
}

fn atr_bucket(atr_bps: Option<f64>) -> &'static str {
    let Some(atr_bps) = atr_bps else {
        return "unknown";
    };
    if atr_bps < 6.0 {
        "low"
    } else if atr_bps < 14.0 {
        "mid"
    } else {
        "high"
    }
}

fn fakeout_bucket(fakeout_rate: f64) -> &'static str {
    if fakeout_rate <= 0.2 {
        "low"
    } else if fakeout_rate < 0.5 {
        "mid"
    } else {
        "high"
    }
}

fn wick_bucket(wick_noise: f64) -> &'static str {
    if wick_noise <= 0.45 {
        "low"
    } else if wick_noise < 0.75 {
        "mid"
    } else {
        "high"
    }
}

fn entry_distance_bucket(entry_distance_bps: Option<f64>) -> &'static str {
    let Some(distance_bps) = entry_distance_bps else {
        return "unknown";
    };
    if distance_bps <= 5.0 {
        "near"
    } else if distance_bps <= 15.0 {
        "mid"
    } else {
        "far"
    }
}

fn confirmation_bucket(consecutive_direction_scans: usize) -> &'static str {
    match consecutive_direction_scans {
        0 => "unknown",
        1 => "first",
        2 => "confirmed_2",
        _ => "confirmed_3plus",
    }
}

fn supertrend_alignment_bucket(signal: &BacktestSignalResult) -> &'static str {
    match (
        signal.supertrend_1m_direction,
        signal.supertrend_5m_direction,
    ) {
        (MarketDirection::Long, MarketDirection::Long) => "1m_long|5m_long",
        (MarketDirection::Short, MarketDirection::Short) => "1m_short|5m_short",
        (MarketDirection::Long, MarketDirection::Short) => "1m_long|5m_short",
        (MarketDirection::Short, MarketDirection::Long) => "1m_short|5m_long",
        (MarketDirection::Long, MarketDirection::Range) => "1m_long|5m_unknown",
        (MarketDirection::Short, MarketDirection::Range) => "1m_short|5m_unknown",
        (MarketDirection::Range, MarketDirection::Long) => "1m_unknown|5m_long",
        (MarketDirection::Range, MarketDirection::Short) => "1m_unknown|5m_short",
        (MarketDirection::Range, MarketDirection::Range) => "unknown",
    }
}

fn supertrend_flip_bucket(signal: &BacktestSignalResult) -> &'static str {
    let min_age = signal
        .supertrend_1m_flip_age
        .into_iter()
        .chain(signal.supertrend_5m_flip_age)
        .min();
    match min_age {
        None => "unknown",
        Some(0..=2) => "fresh",
        Some(3..=8) => "recent",
        Some(_) => "mature",
    }
}

fn supertrend_distance_bucket(signal: &BacktestSignalResult) -> &'static str {
    let distance = signal
        .supertrend_1m_distance_bps
        .into_iter()
        .chain(signal.supertrend_5m_distance_bps)
        .filter(|value| value.is_finite())
        .map(f64::abs)
        .fold(None, |acc: Option<f64>, value| {
            Some(acc.map_or(value, |current| current.min(value)))
        });
    let Some(distance) = distance else {
        return "unknown";
    };
    if distance <= 8.0 {
        "near"
    } else if distance <= 25.0 {
        "mid"
    } else {
        "far"
    }
}

fn pullback_bucket(signal: &BacktestSignalResult) -> String {
    let ema_stack = match signal.ema_stack_direction {
        MarketDirection::Long => "ema_long",
        MarketDirection::Short => "ema_short",
        MarketDirection::Range => "ema_mixed",
    };
    let depth = match signal.pullback_depth_bps {
        None => "unknown",
        Some(value) if value <= 12.0 => "shallow",
        Some(value) if value <= 35.0 => "mid",
        Some(_) => "deep",
    };
    let touch = match (
        signal.pullback_touch_ema25,
        signal.pullback_touch_supertrend_1m,
    ) {
        (true, true) => "ema25+st",
        (true, false) => "ema25",
        (false, true) => "st",
        (false, false) => "none",
    };
    let reclaim = if signal.pullback_reclaim_ema7 {
        "yes"
    } else {
        "no"
    };
    format!("{ema_stack}|depth={depth}|touch={touch}|reclaim={reclaim}")
}

fn pullback_confirmation_bucket(confirmation_bars: usize) -> &'static str {
    match confirmation_bars {
        0 => "none",
        1 => "first",
        2 => "second",
        _ => "third_plus",
    }
}

fn recommendation_rank(recommendation: TradeSimRecommendation) -> u8 {
    match recommendation {
        TradeSimRecommendation::Keep => 0,
        TradeSimRecommendation::Watch => 1,
        TradeSimRecommendation::Downgrade => 2,
        TradeSimRecommendation::InsufficientSamples => 3,
    }
}
