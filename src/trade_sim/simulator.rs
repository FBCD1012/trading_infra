use std::collections::BTreeMap;

use crate::{
    alpha::AlphaRuleId,
    backtest::{BacktestReport, BacktestSignalResult},
    types::{Candle, MarketDirection},
};

use super::{
    SimulatedTrade, TradeExitKind, TradeSimConfig, TradeSimGridConfig, TradeSimGridReport,
    TradeSimReport, TradeSimSummary,
    context::{context_keys_for_signal, rule_ids_for_signal},
    types::SummaryAccumulator,
};

pub fn simulate_trades(
    report: &BacktestReport,
    candles: &[Candle],
    config: TradeSimConfig,
) -> TradeSimReport {
    let candle_index = candles
        .iter()
        .enumerate()
        .map(|(idx, candle)| (candle.open_time, idx))
        .collect::<BTreeMap<_, _>>();

    let trades = report
        .signals
        .iter()
        .filter_map(|signal| {
            let entry_idx = *candle_index.get(&signal.entry_open_time)?;
            simulate_signal_trade(signal, candles, entry_idx, config)
        })
        .collect::<Vec<_>>();

    let overall = summarize("ALL", trades.iter(), &config);
    let mut by_rule = Vec::new();
    for rule_id in [
        AlphaRuleId::E3rLong.label(),
        AlphaRuleId::E3rLongPbConfirm.label(),
        AlphaRuleId::E3rShort.label(),
        AlphaRuleId::E3rShortPbConfirm.label(),
        "R1",
        "R2",
        "R2S",
        AlphaRuleId::R2sHq.label(),
        "R2L",
        "R2L-HQ",
        AlphaRuleId::R2lHqStUpper.label(),
        AlphaRuleId::R2lStFar.label(),
        AlphaRuleId::R2lPbDeep.label(),
        AlphaRuleId::R2lHqPbDeep.label(),
        "R3",
        "R3-HQ",
    ] {
        let summary = summarize(
            rule_id,
            trades
                .iter()
                .filter(|trade| trade.rule_ids.iter().any(|id| id == rule_id)),
            &config,
        );
        if summary.samples > 0 {
            by_rule.push(summary);
        }
    }

    TradeSimReport {
        max_hold_minutes: config.max_hold_minutes,
        risk_bps: config.risk_bps,
        payout_r: config.payout_r,
        min_samples: config.min_samples,
        min_win_rate: config.min_win_rate,
        trades,
        overall,
        by_rule,
    }
}

pub fn simulate_trade_grid(
    report: &BacktestReport,
    candles: &[Candle],
    config: TradeSimGridConfig,
) -> TradeSimGridReport {
    let mut risk_values = config.risk_bps_values;
    risk_values.retain(|value| value.is_finite() && *value > 0.0);
    risk_values.sort_by(f64::total_cmp);
    risk_values.dedup_by(|a, b| (*a - *b).abs() < f64::EPSILON);

    let mut hold_values = config.max_hold_values;
    hold_values.retain(|value| *value > 0);
    hold_values.sort_unstable();
    hold_values.dedup();

    let mut results = Vec::new();
    for risk_bps in risk_values {
        for max_hold_minutes in &hold_values {
            results.push(simulate_trades(
                report,
                candles,
                TradeSimConfig {
                    max_hold_minutes: *max_hold_minutes,
                    risk_bps,
                    payout_r: config.payout_r,
                    min_samples: config.min_samples,
                    min_win_rate: config.min_win_rate,
                },
            ));
        }
    }
    results.sort_by(|a, b| {
        b.overall
            .expectancy_r
            .total_cmp(&a.overall.expectancy_r)
            .then_with(|| b.overall.win_rate.total_cmp(&a.overall.win_rate))
            .then_with(|| a.risk_bps.total_cmp(&b.risk_bps))
            .then_with(|| a.max_hold_minutes.cmp(&b.max_hold_minutes))
    });
    TradeSimGridReport { results }
}

fn simulate_signal_trade(
    signal: &BacktestSignalResult,
    candles: &[Candle],
    entry_idx: usize,
    config: TradeSimConfig,
) -> Option<SimulatedTrade> {
    if signal.entry_price <= 0.0 || config.max_hold_minutes == 0 || config.risk_bps <= 0.0 {
        return None;
    }
    let tp_bps = config.risk_bps * config.payout_r;
    let risk = config.risk_bps / 10_000.0;
    let target = tp_bps / 10_000.0;
    let (tp_price, sl_price) = match signal.direction {
        MarketDirection::Long => (
            signal.entry_price * (1.0 + target),
            signal.entry_price * (1.0 - risk),
        ),
        MarketDirection::Short => (
            signal.entry_price * (1.0 - target),
            signal.entry_price * (1.0 + risk),
        ),
        MarketDirection::Range => return None,
    };
    let end_idx = (entry_idx + config.max_hold_minutes).min(candles.len().saturating_sub(1));
    for candle in candles.iter().take(end_idx + 1).skip(entry_idx + 1) {
        let hit_tp = match signal.direction {
            MarketDirection::Long => candle.high >= tp_price,
            MarketDirection::Short => candle.low <= tp_price,
            MarketDirection::Range => false,
        };
        let hit_sl = match signal.direction {
            MarketDirection::Long => candle.low <= sl_price,
            MarketDirection::Short => candle.high >= sl_price,
            MarketDirection::Range => false,
        };
        if hit_sl {
            return Some(build_trade(
                signal,
                TradeExitKind::StopLoss,
                Some(candle.open_time),
                -1.0,
            ));
        }
        if hit_tp {
            return Some(build_trade(
                signal,
                TradeExitKind::TakeProfit,
                Some(candle.open_time),
                config.payout_r,
            ));
        }
    }
    Some(build_trade(signal, TradeExitKind::Timeout, None, 0.0))
}

fn build_trade(
    signal: &BacktestSignalResult,
    exit_kind: TradeExitKind,
    exit_open_time: Option<i64>,
    result_r: f64,
) -> SimulatedTrade {
    SimulatedTrade {
        ts: signal.ts,
        entry_price: signal.entry_price,
        direction: signal.direction,
        rule_id: rule_ids_for_signal(signal).first().cloned(),
        rule_ids: rule_ids_for_signal(signal),
        context_keys: context_keys_for_signal(signal),
        exit_kind,
        exit_open_time,
        result_r,
    }
}

fn summarize<'a>(
    label: &str,
    trades: impl Iterator<Item = &'a SimulatedTrade>,
    config: &TradeSimConfig,
) -> TradeSimSummary {
    let mut acc = SummaryAccumulator::default();
    for trade in trades {
        acc.push(trade);
    }
    acc.into_summary(label, config)
}
