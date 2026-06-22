use serde::Serialize;

use crate::{alpha::AlphaRuleId, types::MarketDirection};

#[derive(Debug, Clone, Copy)]
pub struct TradeSimConfig {
    pub max_hold_minutes: usize,
    pub risk_bps: f64,
    pub payout_r: f64,
    pub min_samples: usize,
    pub min_win_rate: f64,
}

impl Default for TradeSimConfig {
    fn default() -> Self {
        Self {
            max_hold_minutes: 5,
            risk_bps: 10.0,
            payout_r: 0.8,
            min_samples: 50,
            min_win_rate: 0.65,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct TradeSimReport {
    pub max_hold_minutes: usize,
    pub risk_bps: f64,
    pub payout_r: f64,
    pub min_samples: usize,
    pub min_win_rate: f64,
    pub trades: Vec<SimulatedTrade>,
    pub overall: TradeSimSummary,
    pub by_rule: Vec<TradeSimSummary>,
}

#[derive(Debug, Clone)]
pub struct TradeSimGridConfig {
    pub risk_bps_values: Vec<f64>,
    pub max_hold_values: Vec<usize>,
    pub payout_r: f64,
    pub min_samples: usize,
    pub min_win_rate: f64,
}

impl Default for TradeSimGridConfig {
    fn default() -> Self {
        Self {
            risk_bps_values: vec![4.0, 6.0, 8.0, 10.0, 12.0, 15.0],
            max_hold_values: vec![3, 5, 8, 10],
            payout_r: 0.8,
            min_samples: 50,
            min_win_rate: 0.65,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct TradeSimGridReport {
    pub results: Vec<TradeSimReport>,
}

#[derive(Debug, Clone)]
pub struct TradeSimRulesetValidationConfig {
    pub rule_ids: Vec<String>,
    pub split_halves: bool,
    pub min_samples: usize,
    pub min_win_rate: f64,
}

impl Default for TradeSimRulesetValidationConfig {
    fn default() -> Self {
        Self {
            rule_ids: vec![
                AlphaRuleId::E3rLong.label().to_string(),
                AlphaRuleId::E3rLongPbConfirm.label().to_string(),
                AlphaRuleId::E3rShort.label().to_string(),
                AlphaRuleId::E3rShortPbConfirm.label().to_string(),
                AlphaRuleId::R2lHqStUpper.label().to_string(),
                AlphaRuleId::R2lStFar.label().to_string(),
                AlphaRuleId::R2lPbDeep.label().to_string(),
                AlphaRuleId::R2lHqPbDeep.label().to_string(),
            ],
            split_halves: true,
            min_samples: 50,
            min_win_rate: 0.65,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct TradeSimRulesetValidationReport {
    pub max_hold_minutes: usize,
    pub risk_bps: f64,
    pub payout_r: f64,
    pub min_samples: usize,
    pub min_win_rate: f64,
    pub summaries: Vec<TradeSimRulesetValidationSummary>,
}

#[derive(Debug, Clone)]
pub struct TradeSimRulesetGridValidationConfig {
    pub risk_bps_values: Vec<f64>,
    pub max_hold_values: Vec<usize>,
    pub payout_r: f64,
    pub rule_ids: Vec<String>,
    pub split_halves: bool,
    pub min_samples: usize,
    pub min_win_rate: f64,
}

impl Default for TradeSimRulesetGridValidationConfig {
    fn default() -> Self {
        Self {
            risk_bps_values: vec![13.0],
            max_hold_values: vec![30],
            payout_r: 0.8,
            rule_ids: TradeSimRulesetValidationConfig::default().rule_ids,
            split_halves: true,
            min_samples: 50,
            min_win_rate: 0.65,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct TradeSimRulesetGridValidationReport {
    pub results: Vec<TradeSimRulesetValidationReport>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct TradeSimRulesetValidationSummary {
    pub rule_id: String,
    pub split: String,
    pub samples: usize,
    pub wins: usize,
    pub losses: usize,
    pub timeouts: usize,
    pub win_rate: f64,
    pub expectancy_r: f64,
    pub recommendation: TradeSimRecommendation,
}

#[derive(Debug, Clone, Serialize)]
pub struct SimulatedTrade {
    pub ts: i64,
    pub entry_price: f64,
    pub direction: MarketDirection,
    pub rule_id: Option<String>,
    pub rule_ids: Vec<String>,
    pub context_keys: Vec<String>,
    pub exit_kind: TradeExitKind,
    pub exit_open_time: Option<i64>,
    pub result_r: f64,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
pub enum TradeExitKind {
    TakeProfit,
    StopLoss,
    Timeout,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct TradeSimSummary {
    pub label: String,
    pub samples: usize,
    pub wins: usize,
    pub losses: usize,
    pub timeouts: usize,
    pub win_rate: f64,
    pub expectancy_r: f64,
    pub recommendation: TradeSimRecommendation,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
pub enum TradeSimRecommendation {
    Keep,
    Watch,
    Downgrade,
    InsufficientSamples,
}

#[derive(Debug, Default)]
pub(super) struct SummaryAccumulator {
    samples: usize,
    wins: usize,
    losses: usize,
    timeouts: usize,
    result_sum: f64,
}

impl SummaryAccumulator {
    pub(super) fn push(&mut self, trade: &SimulatedTrade) {
        self.samples += 1;
        self.result_sum += trade.result_r;
        match trade.exit_kind {
            TradeExitKind::TakeProfit => self.wins += 1,
            TradeExitKind::StopLoss => self.losses += 1,
            TradeExitKind::Timeout => self.timeouts += 1,
        }
    }

    pub(super) fn into_summary(self, label: &str, config: &TradeSimConfig) -> TradeSimSummary {
        let win_rate = if self.samples == 0 {
            0.0
        } else {
            self.wins as f64 / self.samples as f64
        };
        let expectancy_r = if self.samples == 0 {
            0.0
        } else {
            self.result_sum / self.samples as f64
        };
        let recommendation = if self.samples < config.min_samples {
            TradeSimRecommendation::InsufficientSamples
        } else if win_rate >= config.min_win_rate && expectancy_r > 0.0 {
            TradeSimRecommendation::Keep
        } else if expectancy_r > 0.0 {
            TradeSimRecommendation::Watch
        } else {
            TradeSimRecommendation::Downgrade
        };
        TradeSimSummary {
            label: label.to_string(),
            samples: self.samples,
            wins: self.wins,
            losses: self.losses,
            timeouts: self.timeouts,
            win_rate,
            expectancy_r,
            recommendation,
        }
    }
}
