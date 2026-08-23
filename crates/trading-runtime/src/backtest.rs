//! Backtest producer using the same feature and Alpha engines as realtime execution.

use std::fmt::Write;

use chrono::{TimeZone, Timelike, Utc};
pub use trading_core::backtest_protocol::{
    BacktestEntryMode, BacktestGradeHorizonSummary, BacktestOutcome, BacktestReport,
    BacktestSignalResult,
};
pub use trading_infra::backtest_cache::{
    BacktestCacheKey, BacktestCacheOptions, BacktestSeriesCache,
};
pub use trading_infra::backtest_data::{
    BacktestFetchPlan, resolve_backtest_oi_history, should_fetch_backtest_oi_history,
};

use crate::{
    buffer::rolling::RollingBuffer,
    config::Config,
    features::engine::build_feature_snapshot,
    market_structure::{PriceZone, SetupType},
    state::classifier::evaluate_market,
    types::{
        Candle, DataHealth, KlineStructureSetup, LiveWindowState, MarketDirection, MarketGrade,
        OiPoint,
    },
};

#[derive(Debug, Clone)]
pub struct BacktestInput<'a> {
    pub futures_1m: &'a [Candle],
    pub futures_5m: &'a [Candle],
    pub spot_1m: &'a [Candle],
    pub oi_points: &'a [OiPoint],
    pub horizons_minutes: Vec<usize>,
}

pub fn run_backtest_on_candles(config: &Config, input: BacktestInput<'_>) -> BacktestReport {
    run_backtest_on_candles_with_entry_mode(config, input, BacktestEntryMode::ScanClose)
}

pub fn run_backtest_on_candles_with_entry_mode(
    config: &Config,
    input: BacktestInput<'_>,
    entry_mode: BacktestEntryMode,
) -> BacktestReport {
    let horizons = normalized_horizons(input.horizons_minutes);
    let max_horizon = horizons.iter().copied().max().unwrap_or(1);
    let mut futures_1m = RollingBuffer::new(config.lookback.kline_1m.max(120));
    let mut futures_5m = RollingBuffer::new(config.lookback.kline_5m.max(80));
    let mut spot_1m = RollingBuffer::new(config.lookback.spot_1m.max(80));
    let mut oi_points = RollingBuffer::new(config.lookback.oi_5m.max(20));
    let mut futures_5m_idx = 0usize;
    let mut spot_1m_idx = 0usize;
    let mut oi_idx = 0usize;
    let mut signals = Vec::new();
    let mut last_signal_direction: Option<MarketDirection> = None;
    let mut consecutive_direction_scans = 0usize;

    for (idx, candle) in input.futures_1m.iter().enumerate() {
        futures_1m.push(candle.clone());
        while futures_5m_idx < input.futures_5m.len()
            && input.futures_5m[futures_5m_idx].close_time <= candle.close_time
        {
            futures_5m.push(input.futures_5m[futures_5m_idx].clone());
            futures_5m_idx += 1;
        }
        while spot_1m_idx < input.spot_1m.len()
            && input.spot_1m[spot_1m_idx].close_time <= candle.close_time
        {
            spot_1m.push(input.spot_1m[spot_1m_idx].clone());
            spot_1m_idx += 1;
        }
        while oi_idx < input.oi_points.len() && input.oi_points[oi_idx].ts <= candle.close_time {
            oi_points.push(input.oi_points[oi_idx].clone());
            oi_idx += 1;
        }

        if idx + max_horizon >= input.futures_1m.len()
            || !warmup_ready(config, &futures_1m, &futures_5m, &spot_1m)
        {
            continue;
        }

        let Some(live_window) = live_window_for(config, &futures_1m, candle) else {
            continue;
        };
        if !config.scan_minutes.contains(&live_window.minute_in_window) {
            continue;
        }

        let snapshot = build_feature_snapshot(
            config,
            &futures_1m,
            &futures_5m,
            &spot_1m,
            &oi_points,
            &live_window,
        );
        let decision = evaluate_market(config, snapshot, DataHealth::Ready, &live_window);
        if !decision.grade.shows_key_levels() || decision.direction == MarketDirection::Range {
            continue;
        }

        let structure = decision.features.kline_structure.clone();
        let fakeout_rate = decision.features.fakeout_rate;
        let wick_noise = decision.features.wick_noise;
        let atr_bps = bps_value(decision.features.atr, candle.close);
        let structure_plan =
            structure_entry_plan(&decision.features, candle.close, decision.direction);
        let entry_distance_bps =
            structure_plan.and_then(|plan| distance_to_zone_bps(candle.close, plan.entry_zone));
        let current_consecutive_direction_scans =
            if last_signal_direction == Some(decision.direction) {
                consecutive_direction_scans + 1
            } else {
                1
            };
        let entry = match entry_mode {
            BacktestEntryMode::ScanClose => BacktestEntry {
                triggered: true,
                entry_idx: idx,
                entry_price: candle.close,
                setup_type: structure_plan.as_ref().map(|plan| plan.setup_type),
                entry_zone: structure_plan.as_ref().map(|plan| plan.entry_zone),
            },
            BacktestEntryMode::StructureEntry => {
                let Some(plan) = structure_plan else {
                    continue;
                };
                let Some(entry) =
                    triggered_structure_entry(input.futures_1m, idx, max_horizon, plan)
                else {
                    continue;
                };
                entry
            }
        };
        let outcomes = horizons
            .iter()
            .filter_map(|horizon| {
                outcome_for_from_entry(
                    input.futures_1m,
                    entry.entry_idx,
                    entry.entry_price,
                    *horizon,
                    decision.direction,
                )
            })
            .collect::<Vec<_>>();
        if outcomes.is_empty() {
            continue;
        }

        signals.push(BacktestSignalResult {
            ts: decision.ts,
            scan_minute: decision.scan_minute,
            grade: decision.grade,
            direction: decision.direction,
            score: decision.score,
            entry_price: entry.entry_price,
            entry_open_time: input.futures_1m[entry.entry_idx].open_time,
            entry_mode,
            entry_triggered: entry.triggered,
            structure_setup_type: entry.setup_type,
            structure_entry_zone: entry.entry_zone,
            reasons: decision.reasons,
            kline_bias: structure.bias,
            kline_setup: structure.setup,
            position_in_range: structure.position_in_range,
            fakeout_rate,
            wick_noise,
            session_bucket: session_bucket(candle.close_time).to_string(),
            atr_bps,
            entry_distance_bps,
            consecutive_direction_scans: current_consecutive_direction_scans,
            supertrend_1m_direction: decision.features.supertrend_1m.direction,
            supertrend_5m_direction: decision.features.supertrend_5m.direction,
            supertrend_1m_flip_age: decision.features.supertrend_1m.flip_age,
            supertrend_5m_flip_age: decision.features.supertrend_5m.flip_age,
            supertrend_1m_distance_bps: decision.features.supertrend_1m.distance_bps,
            supertrend_5m_distance_bps: decision.features.supertrend_5m.distance_bps,
            ema_stack_direction: decision.features.pullback.ema_stack_direction,
            pullback_depth_bps: decision.features.pullback.depth_bps,
            pullback_touch_ema25: decision.features.pullback.touched_ema25,
            pullback_touch_supertrend_1m: decision.features.pullback.touched_supertrend,
            pullback_reclaim_ema7: decision.features.pullback.reclaimed_ema7,
            pullback_confirmation_bars: decision.features.pullback.confirmation_bars_after_touch,
            wave_pattern: decision.features.wave_structure.pattern,
            wave_sentiment_score: decision.features.wave_structure.sentiment_score,
            wave_impulse_bps: decision.features.wave_structure.impulse_bps,
            wave_pullback_retrace: decision.features.wave_structure.pullback_retrace,
            outcomes,
        });
        last_signal_direction = Some(decision.direction);
        consecutive_direction_scans = current_consecutive_direction_scans;
    }

    let summaries = summarize(&signals, &horizons);
    BacktestReport {
        total_signals: signals.len(),
        source_candles: input.futures_1m.len(),
        entry_mode,
        horizons_minutes: horizons,
        notes: Vec::new(),
        signals,
        summaries,
    }
}

fn session_bucket(ts_ms: i64) -> &'static str {
    let Some(ts) = Utc.timestamp_millis_opt(ts_ms).single() else {
        return "unknown";
    };
    match ts.hour() {
        0..=7 => "asia",
        8..=12 => "europe",
        13..=20 => "us",
        21..=23 => "late_us",
        _ => "unknown",
    }
}

fn bps_value(value: f64, reference_price: f64) -> Option<f64> {
    if value.is_finite() && value > 0.0 && reference_price.is_finite() && reference_price > 0.0 {
        Some(value / reference_price * 10_000.0)
    } else {
        None
    }
}

fn distance_to_zone_bps(price: f64, zone: PriceZone) -> Option<f64> {
    if !price.is_finite() || price <= 0.0 {
        return None;
    }
    let distance = if price < zone.low {
        zone.low - price
    } else if price > zone.high {
        price - zone.high
    } else {
        0.0
    };
    Some(distance / price * 10_000.0)
}

pub async fn run_recent_binance_backtest(
    config: &Config,
    limit: usize,
    horizons_minutes: Vec<usize>,
) -> anyhow::Result<BacktestReport> {
    run_recent_binance_backtest_with_entry_mode(
        config,
        limit,
        horizons_minutes,
        BacktestEntryMode::ScanClose,
    )
    .await
}

pub async fn run_recent_binance_backtest_with_entry_mode(
    config: &Config,
    limit: usize,
    horizons_minutes: Vec<usize>,
    entry_mode: BacktestEntryMode,
) -> anyhow::Result<BacktestReport> {
    run_recent_binance_backtest_with_entry_mode_and_cache(
        config,
        limit,
        horizons_minutes,
        entry_mode,
        None,
    )
    .await
}

pub async fn run_recent_binance_backtest_with_entry_mode_and_cache(
    config: &Config,
    limit: usize,
    horizons_minutes: Vec<usize>,
    entry_mode: BacktestEntryMode,
    cache_options: Option<BacktestCacheOptions>,
) -> anyhow::Result<BacktestReport> {
    let horizons = normalized_horizons(horizons_minutes);
    let fetch_plan = planned_recent_backtest_fetches(config, limit, &horizons);
    let market_data = trading_infra::backtest_data::fetch_backtest_market_data(
        trading_infra::backtest_data::BacktestDataRequest {
            futures_pair: config.futures_pair.clone(),
            futures_contract_type: config.futures_contract_type.clone(),
            spot_symbol: config.spot_symbol.clone(),
            fetch_plan,
            cache_options,
        },
    )
    .await?;

    let mut report = run_backtest_on_candles_with_entry_mode(
        config,
        BacktestInput {
            futures_1m: &market_data.futures_1m,
            futures_5m: &market_data.futures_5m,
            spot_1m: &market_data.spot_1m,
            oi_points: &market_data.oi_points,
            horizons_minutes: horizons,
        },
        entry_mode,
    );
    report.notes = market_data.notes;
    Ok(report)
}

pub fn planned_recent_backtest_fetches(
    config: &Config,
    limit: usize,
    horizons_minutes: &[usize],
) -> BacktestFetchPlan {
    let horizons = normalized_horizons(horizons_minutes.to_vec());
    trading_infra::backtest_data::planned_backtest_fetches(
        limit,
        &horizons,
        config.lookback.kline_5m,
    )
}

pub fn format_backtest_report(report: &BacktestReport) -> String {
    let mut output = String::new();
    let _ = writeln!(
        output,
        "K线小回测：不含历史盘口、滑点、手续费，只验证方向/等级统计"
    );
    let _ = writeln!(
        output,
        "数据量={}根1mK | B及以上方向样本={} | 周期={:?}",
        report.source_candles, report.total_signals, report.horizons_minutes
    );
    let _ = writeln!(output, "进场模式={:?}", report.entry_mode);
    for note in &report.notes {
        let _ = writeln!(output, "备注：{}", note);
    }
    if report.total_signals == 0 {
        let _ = writeln!(
            output,
            "结果：没有产生B及以上方向信号，建议增大 --limit 或检查配置阈值。"
        );
        return output;
    }

    for grade in [
        MarketGrade::APlus,
        MarketGrade::A,
        MarketGrade::AMinus,
        MarketGrade::B,
    ] {
        let grade_count = report.count_by_grade(grade);
        if grade_count == 0 {
            continue;
        }
        let _ = writeln!(output, "\n等级 {}：{} 次", grade.label(), grade_count);
        for summary in report
            .summaries
            .iter()
            .filter(|summary| summary.grade == grade)
        {
            let _ = writeln!(
                output,
                "  {}m | 胜率={:.1}% | 终值={:+.1}bps | 最大有利={:.1}bps | 最大不利={:.1}bps",
                summary.horizon_minutes,
                summary.directional_win_rate * 100.0,
                summary.avg_terminal_return_bps,
                summary.avg_favorable_bps,
                summary.avg_adverse_bps
            );
        }
    }
    output
}

#[derive(Debug, Clone, Copy)]
struct StructureEntryPlan {
    setup_type: SetupType,
    entry_zone: PriceZone,
}

#[derive(Debug, Clone, Copy)]
struct BacktestEntry {
    triggered: bool,
    entry_idx: usize,
    entry_price: f64,
    setup_type: Option<SetupType>,
    entry_zone: Option<PriceZone>,
}

fn structure_entry_plan(
    features: &crate::types::FeatureSnapshot,
    current_price: f64,
    direction: MarketDirection,
) -> Option<StructureEntryPlan> {
    let structure = &features.kline_structure;
    let range_high = structure.range_high_35?;
    let range_low = structure.range_low_35?;
    if !structure.ready || range_high <= range_low {
        return None;
    }
    let gap = (current_price.abs() * 0.0015).max(30.0);
    match direction {
        MarketDirection::Long => {
            let trigger = if structure.setup == KlineStructureSetup::LongContinuation {
                structure.mid_35.unwrap_or(range_low)
            } else {
                range_low
            };
            Some(StructureEntryPlan {
                setup_type: if trigger <= current_price {
                    SetupType::LowerSweepFailureLong
                } else {
                    SetupType::BreakoutRetestLong
                },
                entry_zone: PriceZone {
                    low: trigger,
                    high: trigger + gap,
                },
            })
        }
        MarketDirection::Short => {
            let trigger = if structure.setup == KlineStructureSetup::ShortContinuation {
                structure.mid_35.unwrap_or(range_high)
            } else {
                range_high
            };
            Some(StructureEntryPlan {
                setup_type: if trigger >= current_price {
                    SetupType::UpperSweepFailureShort
                } else {
                    SetupType::BreakdownRetestShort
                },
                entry_zone: PriceZone {
                    low: trigger - gap,
                    high: trigger,
                },
            })
        }
        MarketDirection::Range => None,
    }
}

fn triggered_structure_entry(
    candles: &[Candle],
    scan_idx: usize,
    max_horizon: usize,
    plan: StructureEntryPlan,
) -> Option<BacktestEntry> {
    let end = (scan_idx + max_horizon).min(candles.len().saturating_sub(1));
    for (idx, candle) in candles.iter().enumerate().take(end + 1).skip(scan_idx + 1) {
        if candle.high >= plan.entry_zone.low && candle.low <= plan.entry_zone.high {
            let entry_price = candle
                .close
                .clamp(plan.entry_zone.low, plan.entry_zone.high);
            return Some(BacktestEntry {
                triggered: true,
                entry_idx: idx,
                entry_price,
                setup_type: Some(plan.setup_type),
                entry_zone: Some(plan.entry_zone),
            });
        }
    }
    None
}

fn normalized_horizons(mut horizons: Vec<usize>) -> Vec<usize> {
    if horizons.is_empty() {
        horizons = vec![1, 3, 5, 10];
    }
    horizons.retain(|horizon| *horizon > 0);
    horizons.sort_unstable();
    horizons.dedup();
    if horizons.is_empty() {
        vec![1, 3, 5, 10]
    } else {
        horizons
    }
}

fn warmup_ready(
    config: &Config,
    futures_1m: &RollingBuffer<Candle>,
    futures_5m: &RollingBuffer<Candle>,
    spot_1m: &RollingBuffer<Candle>,
) -> bool {
    let required_futures_1m = 99
        .max(config.kline_structure.window)
        .max(config.ema.slow)
        .max(config.atr.period + config.atr.spike_window);
    futures_1m.len() >= required_futures_1m
        && futures_5m.len() >= config.ema.slow
        && spot_1m.len() >= 60
}

fn live_window_for(
    config: &Config,
    futures_1m: &RollingBuffer<Candle>,
    candle: &Candle,
) -> Option<LiveWindowState> {
    let now = Utc.timestamp_millis_opt(candle.close_time).single()?;
    let minute_in_window = now.minute() % crate::event_contract::EVENT_WINDOW_MINUTES;
    let window_open = futures_1m
        .iter()
        .rev()
        .find(|sample| {
            ((sample.open_time / 60_000) % crate::event_contract::EVENT_WINDOW_MINUTES as i64) == 0
                && sample.open_time <= candle.open_time
        })
        .map(|sample| sample.open)
        .unwrap_or(candle.open);
    let window_ret = if window_open.abs() <= f64::EPSILON {
        0.0
    } else {
        candle.close / window_open - 1.0
    };
    Some(LiveWindowState {
        window_open,
        current_price: candle.close,
        window_ret,
        window_cross_count: window_cross_count(config, futures_1m, candle, window_open),
        minute_in_window,
        last_update: now,
        price_last_update: now,
        price_source: Default::default(),
        liquidity_last_update: None,
    })
}

fn window_cross_count(
    _config: &Config,
    futures_1m: &RollingBuffer<Candle>,
    candle: &Candle,
    window_open: f64,
) -> usize {
    let window_start = candle.open_time
        - (candle.open_time / 60_000)
            .rem_euclid(crate::event_contract::EVENT_WINDOW_MINUTES as i64)
            * 60_000;
    let closes = futures_1m
        .iter()
        .filter(|sample| sample.open_time >= window_start && sample.open_time <= candle.open_time)
        .map(|sample| sample.close)
        .collect::<Vec<_>>();
    closes
        .windows(2)
        .filter(|pair| {
            (pair[0] - window_open).signum() != (pair[1] - window_open).signum()
                && (pair[0] - window_open).abs() > f64::EPSILON
                && (pair[1] - window_open).abs() > f64::EPSILON
        })
        .count()
}

fn outcome_for_from_entry(
    candles: &[Candle],
    idx: usize,
    entry: f64,
    horizon_minutes: usize,
    direction: MarketDirection,
) -> Option<BacktestOutcome> {
    if entry <= f64::EPSILON || idx + horizon_minutes >= candles.len() {
        return None;
    }
    let future = &candles[idx + 1..=idx + horizon_minutes];
    let terminal = future.last()?.close;
    let highest = future
        .iter()
        .map(|candle| candle.high)
        .fold(f64::MIN, f64::max);
    let lowest = future
        .iter()
        .map(|candle| candle.low)
        .fold(f64::MAX, f64::min);
    let (terminal_return, max_favorable, max_adverse) = match direction {
        MarketDirection::Long => (
            terminal / entry - 1.0,
            highest / entry - 1.0,
            (entry - lowest) / entry,
        ),
        MarketDirection::Short => (
            entry / terminal - 1.0,
            (entry - lowest) / entry,
            (highest - entry) / entry,
        ),
        MarketDirection::Range => return None,
    };
    Some(BacktestOutcome {
        horizon_minutes,
        directional_win: terminal_return > 0.0,
        terminal_return_bps: terminal_return * 10_000.0,
        max_favorable_bps: max_favorable.max(0.0) * 10_000.0,
        max_adverse_bps: max_adverse.max(0.0) * 10_000.0,
    })
}

fn summarize(
    signals: &[BacktestSignalResult],
    horizons: &[usize],
) -> Vec<BacktestGradeHorizonSummary> {
    let mut summaries = Vec::new();
    for grade in [
        MarketGrade::APlus,
        MarketGrade::A,
        MarketGrade::AMinus,
        MarketGrade::B,
    ] {
        for horizon in horizons {
            let outcomes = signals
                .iter()
                .filter(|signal| signal.grade == grade)
                .filter_map(|signal| {
                    signal
                        .outcomes
                        .iter()
                        .find(|outcome| outcome.horizon_minutes == *horizon)
                })
                .collect::<Vec<_>>();
            if outcomes.is_empty() {
                continue;
            }
            let samples = outcomes.len();
            let wins = outcomes
                .iter()
                .filter(|outcome| outcome.directional_win)
                .count();
            summaries.push(BacktestGradeHorizonSummary {
                grade,
                horizon_minutes: *horizon,
                samples,
                directional_win_rate: wins as f64 / samples as f64,
                avg_terminal_return_bps: avg_by(&outcomes, |outcome| outcome.terminal_return_bps),
                avg_favorable_bps: avg_by(&outcomes, |outcome| outcome.max_favorable_bps),
                avg_adverse_bps: avg_by(&outcomes, |outcome| outcome.max_adverse_bps),
            });
        }
    }
    summaries
}

fn avg_by(outcomes: &[&BacktestOutcome], value: impl Fn(&BacktestOutcome) -> f64) -> f64 {
    if outcomes.is_empty() {
        return 0.0;
    }
    outcomes.iter().map(|outcome| value(outcome)).sum::<f64>() / outcomes.len() as f64
}
