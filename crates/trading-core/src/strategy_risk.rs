use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StrategyOutcome {
    pub rule_id: String,
    pub result_r: f64,
    pub mfe_bps: f64,
    pub mae_bps: f64,
}

impl StrategyOutcome {
    pub fn new(rule_id: impl Into<String>, result_r: f64, mfe_bps: f64, mae_bps: f64) -> Self {
        Self {
            rule_id: rule_id.into(),
            result_r,
            mfe_bps,
            mae_bps,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StrategyRiskMetrics {
    pub rule_id: String,
    pub samples: usize,
    pub wins: usize,
    pub losses: usize,
    pub win_rate: f64,
    pub expectancy_r: f64,
    pub max_losing_streak: usize,
    pub max_drawdown_r: f64,
    pub profit_factor: f64,
    pub mean_mfe_bps: f64,
    pub mean_mae_bps: f64,
}

pub fn calculate_strategy_risk_metrics(
    rule_id: impl Into<String>,
    outcomes: &[StrategyOutcome],
) -> StrategyRiskMetrics {
    let rule_id = rule_id.into();
    let samples = outcomes.len();
    let wins = outcomes
        .iter()
        .filter(|outcome| outcome.result_r > 0.0)
        .count();
    let losses = outcomes
        .iter()
        .filter(|outcome| outcome.result_r < 0.0)
        .count();
    let win_rate = ratio(wins, samples);
    let expectancy_r = mean(outcomes.iter().map(|outcome| outcome.result_r));
    let max_losing_streak = max_losing_streak(outcomes);
    let max_drawdown_r = max_drawdown(outcomes);
    let gross_profit = outcomes
        .iter()
        .filter(|outcome| outcome.result_r > 0.0)
        .map(|outcome| outcome.result_r)
        .sum::<f64>();
    let gross_loss = outcomes
        .iter()
        .filter(|outcome| outcome.result_r < 0.0)
        .map(|outcome| outcome.result_r.abs())
        .sum::<f64>();
    let profit_factor = if gross_loss == 0.0 {
        if gross_profit > 0.0 {
            f64::INFINITY
        } else {
            0.0
        }
    } else {
        gross_profit / gross_loss
    };

    StrategyRiskMetrics {
        rule_id,
        samples,
        wins,
        losses,
        win_rate,
        expectancy_r,
        max_losing_streak,
        max_drawdown_r,
        profit_factor,
        mean_mfe_bps: mean(outcomes.iter().map(|outcome| outcome.mfe_bps)),
        mean_mae_bps: mean(outcomes.iter().map(|outcome| outcome.mae_bps)),
    }
}

fn ratio(numerator: usize, denominator: usize) -> f64 {
    if denominator == 0 {
        0.0
    } else {
        numerator as f64 / denominator as f64
    }
}

fn mean(values: impl Iterator<Item = f64>) -> f64 {
    let mut count = 0usize;
    let mut sum = 0.0;
    for value in values {
        count += 1;
        sum += value;
    }
    if count == 0 { 0.0 } else { sum / count as f64 }
}

fn max_losing_streak(outcomes: &[StrategyOutcome]) -> usize {
    let mut current = 0usize;
    let mut max_seen = 0usize;
    for outcome in outcomes {
        if outcome.result_r < 0.0 {
            current += 1;
            max_seen = max_seen.max(current);
        } else {
            current = 0;
        }
    }
    max_seen
}

fn max_drawdown(outcomes: &[StrategyOutcome]) -> f64 {
    let mut equity = 0.0;
    let mut peak = 0.0;
    let mut max_drawdown = 0.0;
    for outcome in outcomes {
        equity += outcome.result_r;
        if equity > peak {
            peak = equity;
        }
        let drawdown = peak - equity;
        if drawdown > max_drawdown {
            max_drawdown = drawdown;
        }
    }
    max_drawdown
}
