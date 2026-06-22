use std::fmt::Write;

use serde::Serialize;

use crate::{
    alpha::AlphaRuleId,
    backtest::{BacktestOutcome, BacktestReport, BacktestSignalResult},
    types::{KlineStructureSetup, MarketDirection, MarketGrade, WavePattern},
};

#[derive(Debug, Clone)]
pub struct RulesetConfig {
    pub horizons_minutes: Vec<usize>,
    pub payout_odds: f64,
    pub min_samples: usize,
    pub min_win_rate: f64,
    pub min_payout_expectancy: f64,
}

impl Default for RulesetConfig {
    fn default() -> Self {
        Self {
            horizons_minutes: vec![5, 8, 10],
            payout_odds: 0.8,
            min_samples: 50,
            min_win_rate: 0.65,
            min_payout_expectancy: 0.0,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct RulesetReport {
    pub horizons_minutes: Vec<usize>,
    pub payout_odds: f64,
    pub total_signals: usize,
    pub summaries: Vec<RulesetSummary>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct RulesetSummary {
    pub rule_id: String,
    pub rule_name: String,
    pub horizon_minutes: usize,
    pub samples: usize,
    pub win_rate: f64,
    pub payout_expectancy: f64,
    pub avg_terminal_return_bps: f64,
    pub avg_favorable_bps: f64,
    pub avg_adverse_bps: f64,
    pub recommendation: RulesetRecommendation,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
pub enum RulesetRecommendation {
    Keep,
    Watch,
    Downgrade,
    InsufficientSamples,
}

#[derive(Debug, Clone, Copy)]
struct CandidateRule {
    id: &'static str,
    name: &'static str,
    matches: fn(&BacktestSignalResult) -> bool,
}

#[derive(Debug, Default)]
struct RuleAccumulator {
    samples: usize,
    wins: usize,
    payout_sum: f64,
    terminal_sum: f64,
    favorable_sum: f64,
    adverse_sum: f64,
}

pub fn validate_rulesets(report: &BacktestReport, config: RulesetConfig) -> RulesetReport {
    let horizons = normalized_horizons(config.horizons_minutes.clone());
    let mut summaries = Vec::new();
    for rule in candidate_rules() {
        for horizon in &horizons {
            let mut acc = RuleAccumulator::default();
            for signal in report
                .signals
                .iter()
                .filter(|signal| (rule.matches)(signal))
            {
                if let Some(outcome) = signal
                    .outcomes
                    .iter()
                    .find(|outcome| outcome.horizon_minutes == *horizon)
                {
                    acc.push(outcome, config.payout_odds);
                }
            }
            if acc.samples == 0 {
                continue;
            }
            summaries.push(acc.into_summary(rule, *horizon, &config));
        }
    }

    summaries.sort_by(|a, b| {
        recommendation_rank(a.recommendation)
            .cmp(&recommendation_rank(b.recommendation))
            .then_with(|| a.rule_id.cmp(&b.rule_id))
            .then_with(|| a.horizon_minutes.cmp(&b.horizon_minutes))
    });

    RulesetReport {
        horizons_minutes: horizons,
        payout_odds: config.payout_odds,
        total_signals: report.total_signals,
        summaries,
    }
}

pub fn format_ruleset_report(report: &RulesetReport, config: &RulesetConfig) -> String {
    let mut output = String::new();
    let _ = writeln!(
        output,
        "候选规则验证：horizons={:?} | 赔率={:.2} | 样本={} | 保留门槛=胜率>={:.1}% 且赔率期望>{:.3}R",
        report.horizons_minutes,
        report.payout_odds,
        report.total_signals,
        config.min_win_rate * 100.0,
        config.min_payout_expectancy
    );
    write_section(
        &mut output,
        "建议接入观察/实盘过滤",
        report,
        RulesetRecommendation::Keep,
    );
    write_section(
        &mut output,
        "继续采样",
        report,
        RulesetRecommendation::Watch,
    );
    write_section(
        &mut output,
        "暂不接入",
        report,
        RulesetRecommendation::Downgrade,
    );
    write_section(
        &mut output,
        "样本不足",
        report,
        RulesetRecommendation::InsufficientSamples,
    );
    output
}

fn write_section(
    output: &mut String,
    title: &str,
    report: &RulesetReport,
    recommendation: RulesetRecommendation,
) {
    let rows = report
        .summaries
        .iter()
        .filter(|summary| summary.recommendation == recommendation)
        .collect::<Vec<_>>();
    if rows.is_empty() {
        return;
    }
    let _ = writeln!(output, "\n{}：", title);
    for summary in rows {
        let _ = writeln!(
            output,
            "  {} {} | {}m | n={} | 胜率={:.1}% | 赔率期望={:+.3}R | 终值={:+.1}bps | 有利/不利={:.1}/{:.1}bps",
            summary.rule_id,
            summary.rule_name,
            summary.horizon_minutes,
            summary.samples,
            summary.win_rate * 100.0,
            summary.payout_expectancy,
            summary.avg_terminal_return_bps,
            summary.avg_favorable_bps,
            summary.avg_adverse_bps
        );
    }
}

fn candidate_rules() -> Vec<CandidateRule> {
    // Legacy research layer: these historical mining labels are kept for
    // reports. Live Alpha execution now uses alpha::AlphaRegistry.
    vec![
        CandidateRule {
            id: AlphaRuleId::E3rLong.label(),
            name: "三推一回撤做多",
            matches: rule_e3r_long,
        },
        CandidateRule {
            id: AlphaRuleId::E3rLongPbConfirm.label(),
            name: "三推一回撤EMA回踩确认做多",
            matches: rule_e3r_long_pb_confirm,
        },
        CandidateRule {
            id: AlphaRuleId::E3rShort.label(),
            name: "三推一回撤做空",
            matches: rule_e3r_short,
        },
        CandidateRule {
            id: AlphaRuleId::E3rShortPbConfirm.label(),
            name: "三推一回撤EMA回踩确认做空",
            matches: rule_e3r_short_pb_confirm,
        },
        CandidateRule {
            id: "R1",
            name: "上扫失败做空",
            matches: rule_upper_sweep_failure_short,
        },
        CandidateRule {
            id: "R2",
            name: "A+窗口中段延续",
            matches: rule_a_plus_mid_window_continuation,
        },
        CandidateRule {
            id: "R2S",
            name: "A+窗口中段做空",
            matches: rule_a_plus_mid_window_short,
        },
        CandidateRule {
            id: "R2S-HQ",
            name: "A+窗口中段高质量做空",
            matches: rule_a_plus_mid_window_high_quality_short,
        },
        CandidateRule {
            id: "R2S-ST-FAR",
            name: "A+窗口中段Supertrend同向远距做空",
            matches: rule_a_plus_mid_window_short_supertrend_far,
        },
        CandidateRule {
            id: "R2L",
            name: "A+窗口中段做多",
            matches: rule_a_plus_mid_window_long,
        },
        CandidateRule {
            id: "R2L-HQ",
            name: "A+窗口中段高质量做多",
            matches: rule_a_plus_mid_window_high_quality_long,
        },
        CandidateRule {
            id: "R2L-ST-FAR",
            name: "A+窗口中段Supertrend同向远距做多",
            matches: rule_a_plus_mid_window_long_supertrend_far,
        },
        CandidateRule {
            id: "R2L-PB-DEEP",
            name: "A+窗口中段深回踩收回做多",
            matches: rule_a_plus_mid_window_long_deep_pullback_reclaim,
        },
        CandidateRule {
            id: "R2L-HQ-PB-DEEP",
            name: "A+窗口中段高质量深回踩收回做多",
            matches: rule_a_plus_mid_window_high_quality_long_deep_pullback_reclaim,
        },
        CandidateRule {
            id: "R2L-HQ-PB-DEEP-CONFIRM",
            name: "A+窗口中段高质量深回踩确认做多",
            matches: rule_a_plus_mid_window_high_quality_long_deep_pullback_confirmed_reclaim,
        },
        CandidateRule {
            id: "R3",
            name: "美盘下扫回收做多",
            matches: rule_us_lower_reclaim_long,
        },
        CandidateRule {
            id: "R3-HQ",
            name: "美盘高质量下扫回收做多",
            matches: rule_us_lower_reclaim_high_quality_long,
        },
    ]
}

fn rule_e3r_long(signal: &BacktestSignalResult) -> bool {
    signal.wave_pattern == WavePattern::ThreePushPullbackLong && signal.wave_sentiment_score >= 65
}

fn rule_e3r_long_pb_confirm(signal: &BacktestSignalResult) -> bool {
    rule_e3r_long(signal)
        && signal.session_bucket == "asia"
        && signal.ema_stack_direction == MarketDirection::Long
        && signal
            .pullback_depth_bps
            .is_some_and(|depth| depth > 12.0 && depth <= 35.0)
        && signal.pullback_touch_ema25
        && !signal.pullback_touch_supertrend_1m
        && signal.pullback_reclaim_ema7
        && signal.consecutive_direction_scans >= 3
        && signal.atr_bps.is_some_and(|atr| (6.0..14.0).contains(&atr))
}

fn rule_e3r_short(signal: &BacktestSignalResult) -> bool {
    signal.wave_pattern == WavePattern::ThreePushPullbackShort && signal.wave_sentiment_score >= 65
}

fn rule_e3r_short_pb_confirm(signal: &BacktestSignalResult) -> bool {
    rule_e3r_short(signal)
        && signal.session_bucket == "us"
        && signal.ema_stack_direction == MarketDirection::Short
        && signal
            .pullback_depth_bps
            .is_some_and(|depth| depth > 12.0 && depth <= 35.0)
        && signal.pullback_touch_ema25
        && !signal.pullback_touch_supertrend_1m
        && signal.pullback_reclaim_ema7
        && signal.consecutive_direction_scans >= 3
        && signal.atr_bps.is_some_and(|atr| (6.0..14.0).contains(&atr))
}

fn rule_upper_sweep_failure_short(signal: &BacktestSignalResult) -> bool {
    signal.direction == MarketDirection::Short
        && signal.scan_minute == 3
        && signal.kline_setup == KlineStructureSetup::ShortSweepRejection
        && signal
            .position_in_range
            .is_some_and(|position| position >= 0.75)
}

fn rule_a_plus_mid_window_continuation(signal: &BacktestSignalResult) -> bool {
    signal.grade == MarketGrade::APlus && signal.scan_minute == 5
}

fn rule_a_plus_mid_window_short(signal: &BacktestSignalResult) -> bool {
    rule_a_plus_mid_window_continuation(signal) && signal.direction == MarketDirection::Short
}

fn rule_a_plus_mid_window_high_quality_short(signal: &BacktestSignalResult) -> bool {
    rule_a_plus_mid_window_short(signal) && signal.fakeout_rate >= 0.5 && signal.wick_noise <= 0.45
}

fn rule_a_plus_mid_window_short_supertrend_far(signal: &BacktestSignalResult) -> bool {
    rule_a_plus_mid_window_short(signal)
        && signal.supertrend_1m_direction == MarketDirection::Short
        && signal.supertrend_5m_direction == MarketDirection::Short
        && min_supertrend_distance_bps(signal).is_some_and(|distance| distance > 25.0)
}

fn rule_a_plus_mid_window_long(signal: &BacktestSignalResult) -> bool {
    rule_a_plus_mid_window_continuation(signal) && signal.direction == MarketDirection::Long
}

fn rule_a_plus_mid_window_high_quality_long(signal: &BacktestSignalResult) -> bool {
    rule_a_plus_mid_window_long(signal) && signal.fakeout_rate >= 0.5 && signal.wick_noise <= 0.45
}

fn rule_a_plus_mid_window_long_supertrend_far(signal: &BacktestSignalResult) -> bool {
    rule_a_plus_mid_window_long(signal)
        && signal.supertrend_1m_direction == MarketDirection::Long
        && signal.supertrend_5m_direction == MarketDirection::Long
        && min_supertrend_distance_bps(signal).is_some_and(|distance| distance > 25.0)
}

fn rule_a_plus_mid_window_long_deep_pullback_reclaim(signal: &BacktestSignalResult) -> bool {
    rule_a_plus_mid_window_long(signal)
        && signal.ema_stack_direction == MarketDirection::Long
        && signal.pullback_depth_bps.is_some_and(|depth| depth > 35.0)
        && signal.pullback_touch_ema25
        && signal.pullback_touch_supertrend_1m
        && signal.pullback_reclaim_ema7
}

fn rule_a_plus_mid_window_high_quality_long_deep_pullback_reclaim(
    signal: &BacktestSignalResult,
) -> bool {
    rule_a_plus_mid_window_high_quality_long(signal)
        && rule_a_plus_mid_window_long_deep_pullback_reclaim(signal)
}

fn rule_a_plus_mid_window_high_quality_long_deep_pullback_confirmed_reclaim(
    signal: &BacktestSignalResult,
) -> bool {
    rule_a_plus_mid_window_high_quality_long_deep_pullback_reclaim(signal)
        && signal.pullback_confirmation_bars >= 3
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

fn rule_us_lower_reclaim_long(signal: &BacktestSignalResult) -> bool {
    signal.direction == MarketDirection::Long
        && signal.session_bucket == "us"
        && signal.kline_setup == KlineStructureSetup::LongSweepReclaim
        && signal
            .position_in_range
            .is_some_and(|position| position <= 0.25)
}

fn rule_us_lower_reclaim_high_quality_long(signal: &BacktestSignalResult) -> bool {
    rule_us_lower_reclaim_long(signal)
        && signal.wick_noise <= 0.45
        && signal
            .entry_distance_bps
            .is_some_and(|distance_bps| distance_bps <= 15.0)
        && signal.consecutive_direction_scans >= 2
}

fn normalized_horizons(mut horizons: Vec<usize>) -> Vec<usize> {
    horizons.retain(|horizon| *horizon > 0);
    horizons.sort_unstable();
    horizons.dedup();
    if horizons.is_empty() {
        vec![5, 8, 10]
    } else {
        horizons
    }
}

fn recommendation_rank(recommendation: RulesetRecommendation) -> u8 {
    match recommendation {
        RulesetRecommendation::Keep => 0,
        RulesetRecommendation::Watch => 1,
        RulesetRecommendation::Downgrade => 2,
        RulesetRecommendation::InsufficientSamples => 3,
    }
}

impl RuleAccumulator {
    fn push(&mut self, outcome: &BacktestOutcome, payout_odds: f64) {
        self.samples += 1;
        if outcome.directional_win {
            self.wins += 1;
            self.payout_sum += payout_odds;
        } else {
            self.payout_sum -= 1.0;
        }
        self.terminal_sum += outcome.terminal_return_bps;
        self.favorable_sum += outcome.max_favorable_bps;
        self.adverse_sum += outcome.max_adverse_bps;
    }

    fn into_summary(
        self,
        rule: CandidateRule,
        horizon_minutes: usize,
        config: &RulesetConfig,
    ) -> RulesetSummary {
        let samples = self.samples.max(1);
        let win_rate = self.wins as f64 / samples as f64;
        let payout_expectancy = self.payout_sum / samples as f64;
        let recommendation = if self.samples < config.min_samples {
            RulesetRecommendation::InsufficientSamples
        } else if win_rate >= config.min_win_rate
            && payout_expectancy > config.min_payout_expectancy
        {
            RulesetRecommendation::Keep
        } else if payout_expectancy > config.min_payout_expectancy {
            RulesetRecommendation::Watch
        } else {
            RulesetRecommendation::Downgrade
        };
        RulesetSummary {
            rule_id: rule.id.to_string(),
            rule_name: rule.name.to_string(),
            horizon_minutes,
            samples: self.samples,
            win_rate,
            payout_expectancy,
            avg_terminal_return_bps: self.terminal_sum / samples as f64,
            avg_favorable_bps: self.favorable_sum / samples as f64,
            avg_adverse_bps: self.adverse_sum / samples as f64,
            recommendation,
        }
    }
}
