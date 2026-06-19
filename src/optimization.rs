use std::collections::BTreeMap;
use std::fmt::Write;

use serde::Serialize;

use crate::{
    backtest::{BacktestOutcome, BacktestReport, BacktestSignalResult},
    types::MarketGrade,
};

#[derive(Debug, Clone, Copy)]
pub struct OptimizationConfig {
    pub horizon_minutes: usize,
    pub payout_odds: f64,
    pub min_samples: usize,
    pub min_net_win_rate: f64,
    pub min_payout_expectancy: f64,
}

impl Default for OptimizationConfig {
    fn default() -> Self {
        Self {
            horizon_minutes: 10,
            payout_odds: 0.8,
            min_samples: 10,
            min_net_win_rate: 0.56,
            min_payout_expectancy: 0.0,
        }
    }
}

impl OptimizationConfig {
    pub fn break_even_win_rate(self) -> f64 {
        if self.payout_odds <= f64::EPSILON {
            1.0
        } else {
            1.0 / (1.0 + self.payout_odds)
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct OptimizationReport {
    pub horizon_minutes: usize,
    pub payout_odds: f64,
    pub break_even_win_rate: f64,
    pub total_evaluated_signals: usize,
    pub groups: Vec<OptimizationGroupSummary>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct OptimizationGroupSummary {
    pub kind: String,
    pub key: String,
    pub samples: usize,
    pub net_win_rate: f64,
    pub avg_terminal_return_bps: f64,
    pub payout_expectancy: f64,
    pub avg_favorable_bps: f64,
    pub avg_adverse_bps: f64,
    pub recommendation: OptimizationRecommendation,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
pub enum OptimizationRecommendation {
    Keep,
    Watch,
    Downgrade,
    InsufficientSamples,
}

#[derive(Debug, Default)]
struct GroupAccumulator {
    samples: usize,
    net_wins: usize,
    terminal_sum: f64,
    payout_sum: f64,
    favorable_sum: f64,
    adverse_sum: f64,
}

pub fn optimize_report(report: &BacktestReport, config: OptimizationConfig) -> OptimizationReport {
    let mut groups: BTreeMap<(String, String), GroupAccumulator> = BTreeMap::new();
    let mut total_evaluated_signals = 0usize;

    for signal in &report.signals {
        let Some(outcome) = signal
            .outcomes
            .iter()
            .find(|outcome| outcome.horizon_minutes == config.horizon_minutes)
        else {
            continue;
        };
        total_evaluated_signals += 1;
        for (kind, key) in group_keys(signal) {
            groups
                .entry((kind, key))
                .or_default()
                .push(outcome, config.payout_odds);
        }
    }

    let mut groups = groups
        .into_iter()
        .map(|((kind, key), acc)| acc.into_summary(kind, key, &config))
        .collect::<Vec<_>>();
    sort_groups_for_discovery(&mut groups);

    OptimizationReport {
        horizon_minutes: config.horizon_minutes,
        payout_odds: config.payout_odds,
        break_even_win_rate: config.break_even_win_rate(),
        total_evaluated_signals,
        groups,
    }
}

pub fn format_optimization_report(
    report: &OptimizationReport,
    config: OptimizationConfig,
) -> String {
    let mut output = String::new();
    let _ = writeln!(
        output,
        "策略调优报告：horizon={}m | 赔率={:.2} | 盈亏平衡胜率={:.1}% | 样本={} | 保留门槛=胜率>={:.1}% 且赔率期望>{:.3}R",
        report.horizon_minutes,
        report.payout_odds,
        report.break_even_win_rate * 100.0,
        report.total_evaluated_signals,
        config.min_net_win_rate * 100.0,
        config.min_payout_expectancy
    );
    write_recommendation_section(
        &mut output,
        "建议保留",
        report,
        OptimizationRecommendation::Keep,
    );
    write_recommendation_section(
        &mut output,
        "观察/继续采样",
        report,
        OptimizationRecommendation::Watch,
    );
    write_recommendation_section(
        &mut output,
        "建议降权或剔除",
        report,
        OptimizationRecommendation::Downgrade,
    );
    write_recommendation_section(
        &mut output,
        "样本不足",
        report,
        OptimizationRecommendation::InsufficientSamples,
    );
    output
}

fn write_recommendation_section(
    output: &mut String,
    title: &str,
    report: &OptimizationReport,
    recommendation: OptimizationRecommendation,
) {
    let groups = report
        .groups
        .iter()
        .filter(|group| group.recommendation == recommendation)
        .take(12)
        .collect::<Vec<_>>();
    if groups.is_empty() {
        return;
    }
    let _ = writeln!(output, "\n{}：", title);
    for group in groups {
        let _ = writeln!(
            output,
            "  {}={} | n={} | 胜率={:.1}% | 赔率期望={:+.3}R | 原始终值={:+.1}bps | 有利/不利={:.1}/{:.1}bps",
            group.kind,
            group.key,
            group.samples,
            group.net_win_rate * 100.0,
            group.payout_expectancy,
            group.avg_terminal_return_bps,
            group.avg_favorable_bps,
            group.avg_adverse_bps
        );
    }
}

fn group_keys(signal: &BacktestSignalResult) -> Vec<(String, String)> {
    let position = position_bucket(signal.position_in_range);
    let fakeout = fakeout_bucket(signal.fakeout_rate);
    let wick = wick_bucket(signal.wick_noise);
    let atr = atr_bucket(signal.atr_bps);
    let entry_distance = entry_distance_bucket(signal.entry_distance_bps);
    let confirmation = confirmation_bucket(signal.consecutive_direction_scans);
    let session = signal.session_bucket.as_str();
    let grade = signal.grade.label();
    let direction = format!("{:?}", signal.direction);
    let setup = format!("{:?}", signal.kline_setup);
    let scan = signal.scan_minute;

    vec![
        ("grade".into(), grade.into()),
        ("direction".into(), direction.clone()),
        ("scan_minute".into(), scan.to_string()),
        ("kline_setup".into(), setup.clone()),
        ("fakeout_bucket".into(), fakeout.into()),
        ("wick_bucket".into(), wick.into()),
        (
            "grade+direction+setup".into(),
            format!("{grade}|{direction}|{setup}"),
        ),
        ("scan_minute+setup".into(), format!("{scan}|{setup}")),
        ("grade+scan_minute".into(), format!("{grade}|{scan}")),
        ("position_bucket".into(), position.into()),
        ("session".into(), session.into()),
        ("atr_bucket".into(), atr.into()),
        ("entry_distance_bucket".into(), entry_distance.into()),
        ("confirmation_bucket".into(), confirmation.into()),
        (
            "grade+direction+setup+scan".into(),
            format!("{grade}|{direction}|{setup}|scan={scan}"),
        ),
        (
            "grade+direction+setup+position".into(),
            format!("{grade}|{direction}|{setup}|pos={position}"),
        ),
        (
            "setup+scan+position".into(),
            format!("{setup}|scan={scan}|pos={position}"),
        ),
        ("quality".into(), format!("fakeout={fakeout}|wick={wick}")),
        (
            "alpha_candidate".into(),
            format!(
                "{grade}|{direction}|{setup}|scan={scan}|pos={position}|fakeout={fakeout}|wick={wick}"
            ),
        ),
        (
            "alpha_context".into(),
            format!(
                "{grade}|{direction}|{setup}|scan={scan}|pos={position}|fakeout={fakeout}|wick={wick}|session={session}|atr={atr}|dist={entry_distance}|confirm={confirmation}"
            ),
        ),
        (
            "session+setup+position".into(),
            format!("session={session}|{setup}|pos={position}"),
        ),
        (
            "volatility+setup".into(),
            format!("atr={atr}|{setup}|wick={wick}"),
        ),
        (
            "entry_context".into(),
            format!("dist={entry_distance}|confirm={confirmation}|scan={scan}"),
        ),
    ]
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

fn sort_groups_for_discovery(groups: &mut [OptimizationGroupSummary]) {
    groups.sort_by(|a, b| {
        recommendation_rank(a.recommendation)
            .cmp(&recommendation_rank(b.recommendation))
            .then_with(|| b.net_win_rate.total_cmp(&a.net_win_rate))
            .then_with(|| b.payout_expectancy.total_cmp(&a.payout_expectancy))
            .then_with(|| b.samples.cmp(&a.samples))
            .then_with(|| a.kind.cmp(&b.kind))
            .then_with(|| a.key.cmp(&b.key))
    });
}

fn recommendation_rank(recommendation: OptimizationRecommendation) -> u8 {
    match recommendation {
        OptimizationRecommendation::Keep => 0,
        OptimizationRecommendation::Watch => 1,
        OptimizationRecommendation::Downgrade => 2,
        OptimizationRecommendation::InsufficientSamples => 3,
    }
}

impl GroupAccumulator {
    fn push(&mut self, outcome: &BacktestOutcome, payout_odds: f64) {
        let payout_return = if outcome.directional_win {
            payout_odds
        } else {
            -1.0
        };
        self.samples += 1;
        if outcome.directional_win {
            self.net_wins += 1;
        }
        self.terminal_sum += outcome.terminal_return_bps;
        self.payout_sum += payout_return;
        self.favorable_sum += outcome.max_favorable_bps;
        self.adverse_sum += outcome.max_adverse_bps;
    }

    fn into_summary(
        self,
        kind: String,
        key: String,
        config: &OptimizationConfig,
    ) -> OptimizationGroupSummary {
        let samples = self.samples.max(1);
        let net_win_rate = self.net_wins as f64 / samples as f64;
        let payout_expectancy = self.payout_sum / samples as f64;
        let recommendation = if self.samples < config.min_samples {
            OptimizationRecommendation::InsufficientSamples
        } else if net_win_rate >= config.min_net_win_rate
            && payout_expectancy > config.min_payout_expectancy
        {
            OptimizationRecommendation::Keep
        } else if payout_expectancy > config.min_payout_expectancy {
            OptimizationRecommendation::Watch
        } else {
            OptimizationRecommendation::Downgrade
        };
        OptimizationGroupSummary {
            kind,
            key,
            samples: self.samples,
            net_win_rate,
            avg_terminal_return_bps: self.terminal_sum / samples as f64,
            payout_expectancy,
            avg_favorable_bps: self.favorable_sum / samples as f64,
            avg_adverse_bps: self.adverse_sum / samples as f64,
            recommendation,
        }
    }
}

#[allow(dead_code)]
fn grade_sort_key(grade: MarketGrade) -> u8 {
    match grade {
        MarketGrade::APlus => 0,
        MarketGrade::A => 1,
        MarketGrade::AMinus => 2,
        MarketGrade::B => 3,
        MarketGrade::C => 4,
        MarketGrade::D => 5,
    }
}
