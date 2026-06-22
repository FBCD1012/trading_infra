use crate::{backtest::BacktestReport, types::Candle};

use super::{
    SimulatedTrade, SummaryAccumulator, TradeSimConfig, TradeSimRecommendation, TradeSimReport,
    TradeSimRulesetGridValidationConfig, TradeSimRulesetGridValidationReport,
    TradeSimRulesetValidationConfig, TradeSimRulesetValidationReport,
    TradeSimRulesetValidationSummary, simulate_trades,
};

pub fn validate_trade_sim_rulesets(
    report: &TradeSimReport,
    config: TradeSimRulesetValidationConfig,
) -> TradeSimRulesetValidationReport {
    let rule_ids = if config.rule_ids.is_empty() {
        TradeSimRulesetValidationConfig::default().rule_ids
    } else {
        config.rule_ids.clone()
    };
    let mut summaries = Vec::new();
    for rule_id in rule_ids {
        let mut trades = report
            .trades
            .iter()
            .filter(|trade| trade.rule_ids.iter().any(|id| id == &rule_id))
            .collect::<Vec<_>>();
        trades.sort_by_key(|trade| trade.ts);
        if trades.is_empty() {
            continue;
        }
        summaries.push(summarize_validation_split(
            &rule_id, "all", &trades, &config,
        ));
        if config.split_halves && trades.len() >= 2 {
            let mid = trades.len() / 2;
            summaries.push(summarize_validation_split(
                &rule_id,
                "first_half",
                &trades[..mid],
                &config,
            ));
            summaries.push(summarize_validation_split(
                &rule_id,
                "second_half",
                &trades[mid..],
                &config,
            ));
        }
    }
    summaries.sort_by(|a, b| {
        a.rule_id
            .cmp(&b.rule_id)
            .then_with(|| validation_split_rank(&a.split).cmp(&validation_split_rank(&b.split)))
    });
    TradeSimRulesetValidationReport {
        max_hold_minutes: report.max_hold_minutes,
        risk_bps: report.risk_bps,
        payout_r: report.payout_r,
        min_samples: config.min_samples,
        min_win_rate: config.min_win_rate,
        summaries,
    }
}

pub fn validate_trade_sim_ruleset_grid(
    report: &BacktestReport,
    candles: &[Candle],
    config: TradeSimRulesetGridValidationConfig,
) -> TradeSimRulesetGridValidationReport {
    let mut risk_values = config.risk_bps_values;
    risk_values.retain(|value| value.is_finite() && *value > 0.0);
    risk_values.sort_by(f64::total_cmp);
    risk_values.dedup_by(|a, b| (*a - *b).abs() < f64::EPSILON);
    if risk_values.is_empty() {
        risk_values.push(13.0);
    }

    let mut hold_values = config.max_hold_values;
    hold_values.retain(|value| *value > 0);
    hold_values.sort_unstable();
    hold_values.dedup();
    if hold_values.is_empty() {
        hold_values.push(30);
    }

    let mut results = Vec::new();
    for risk_bps in risk_values {
        for max_hold_minutes in &hold_values {
            let trade_config = TradeSimConfig {
                max_hold_minutes: *max_hold_minutes,
                risk_bps,
                payout_r: config.payout_r,
                min_samples: config.min_samples,
                min_win_rate: config.min_win_rate,
            };
            let sim = simulate_trades(report, candles, trade_config);
            results.push(validate_trade_sim_rulesets(
                &sim,
                TradeSimRulesetValidationConfig {
                    rule_ids: config.rule_ids.clone(),
                    split_halves: config.split_halves,
                    min_samples: config.min_samples,
                    min_win_rate: config.min_win_rate,
                },
            ));
        }
    }
    results.sort_by(|a, b| {
        best_keep_win_rate(b)
            .total_cmp(&best_keep_win_rate(a))
            .then_with(|| b.risk_bps.total_cmp(&a.risk_bps))
            .then_with(|| a.max_hold_minutes.cmp(&b.max_hold_minutes))
    });
    TradeSimRulesetGridValidationReport { results }
}

fn summarize_validation_split(
    rule_id: &str,
    split: &str,
    trades: &[&SimulatedTrade],
    config: &TradeSimRulesetValidationConfig,
) -> TradeSimRulesetValidationSummary {
    let mut acc = SummaryAccumulator::default();
    for trade in trades {
        acc.push(trade);
    }
    let summary = acc.into_summary(
        rule_id,
        &TradeSimConfig {
            max_hold_minutes: 0,
            risk_bps: 0.0,
            payout_r: 0.8,
            min_samples: config.min_samples,
            min_win_rate: config.min_win_rate,
        },
    );
    TradeSimRulesetValidationSummary {
        rule_id: rule_id.to_string(),
        split: split.to_string(),
        samples: summary.samples,
        wins: summary.wins,
        losses: summary.losses,
        timeouts: summary.timeouts,
        win_rate: summary.win_rate,
        expectancy_r: summary.expectancy_r,
        recommendation: summary.recommendation,
    }
}

fn validation_split_rank(split: &str) -> u8 {
    match split {
        "all" => 0,
        "first_half" => 1,
        "second_half" => 2,
        _ => 3,
    }
}

fn best_keep_win_rate(report: &TradeSimRulesetValidationReport) -> f64 {
    report
        .summaries
        .iter()
        .filter(|summary| {
            summary.split == "all" && summary.recommendation == TradeSimRecommendation::Keep
        })
        .map(|summary| summary.win_rate)
        .max_by(f64::total_cmp)
        .unwrap_or(0.0)
}
