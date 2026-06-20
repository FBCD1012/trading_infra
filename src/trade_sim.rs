use std::collections::BTreeMap;
use std::fmt::Write;

use serde::Serialize;

use crate::{
    alpha::AlphaRuleId,
    backtest::{BacktestReport, BacktestSignalResult},
    types::{Candle, KlineStructureSetup, MarketDirection, MarketGrade},
};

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

#[derive(Debug, Clone)]
struct TradeSimGridContextCandidate {
    risk_bps: f64,
    max_hold_minutes: usize,
    summary: TradeSimSummary,
}

#[derive(Debug, Clone, Serialize)]
struct TradeSimGridCandidateRow {
    candidate_side: &'static str,
    sample_band: &'static str,
    risk_bps: f64,
    max_hold_minutes: usize,
    label: String,
    samples: usize,
    wins: usize,
    losses: usize,
    timeouts: usize,
    win_rate: f64,
    expectancy_r: f64,
    recommendation: TradeSimRecommendation,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
pub enum TradeSimRecommendation {
    Keep,
    Watch,
    Downgrade,
    InsufficientSamples,
}

#[derive(Debug, Default)]
struct SummaryAccumulator {
    samples: usize,
    wins: usize,
    losses: usize,
    timeouts: usize,
    result_sum: f64,
}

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

pub fn format_trade_sim_report(report: &TradeSimReport, config: TradeSimConfig) -> String {
    let mut output = String::new();
    let _ = writeln!(
        output,
        "交易结算模拟：TP=+{:.2}R | SL=-1.00R | risk={:.1}bps | max_hold={}m | 样本={} | 保留门槛=胜率>={:.1}%",
        report.payout_r,
        report.risk_bps,
        report.max_hold_minutes,
        report.trades.len(),
        config.min_win_rate * 100.0
    );
    write_summary(&mut output, &report.overall);
    if !report.by_rule.is_empty() {
        let _ = writeln!(output, "\n按候选规则：");
        for summary in &report.by_rule {
            write_summary(&mut output, summary);
        }
    }
    output
}

pub fn format_trade_sim_grid_report(report: &TradeSimGridReport) -> String {
    let mut output = String::new();
    let _ = writeln!(output, "交易结算网格搜索：按整体期望排序");
    for result in report.results.iter().take(12) {
        let _ = writeln!(
            output,
            "  risk={:.1}bps | hold={}m | ALL n={} TP={} SL={} timeout={} 胜率={:.1}% 期望={:+.3}R",
            result.risk_bps,
            result.max_hold_minutes,
            result.overall.samples,
            result.overall.wins,
            result.overall.losses,
            result.overall.timeouts,
            result.overall.win_rate * 100.0,
            result.overall.expectancy_r
        );
        for summary in &result.by_rule {
            let _ = writeln!(
                output,
                "    {} n={} TP={} SL={} timeout={} 胜率={:.1}% 期望={:+.3}R {:?}",
                summary.label,
                summary.samples,
                summary.wins,
                summary.losses,
                summary.timeouts,
                summary.win_rate * 100.0,
                summary.expectancy_r,
                summary.recommendation
            );
        }
        let context_config = TradeSimConfig {
            max_hold_minutes: result.max_hold_minutes,
            risk_bps: result.risk_bps,
            payout_r: result.payout_r,
            min_samples: result.min_samples,
            min_win_rate: result.min_win_rate,
        };
        for summary in mine_trade_contexts(result, &context_config)
            .into_iter()
            .filter(|summary| summary.samples >= 20)
            .take(2)
        {
            let _ = writeln!(
                output,
                "    filter {} | n={} TP={} SL={} timeout={} 胜率={:.1}% 期望={:+.3}R {:?}",
                summary.label,
                summary.samples,
                summary.wins,
                summary.losses,
                summary.timeouts,
                summary.win_rate * 100.0,
                summary.expectancy_r,
                summary.recommendation
            );
        }
        for summary in mine_trade_contexts(result, &context_config)
            .into_iter()
            .filter(|summary| {
                summary.samples >= 20
                    && (summary.label.starts_with("R2L") || summary.label.starts_with("R3"))
                    && summary.label.contains("|pb_confirm=")
            })
            .take(5)
        {
            let _ = writeln!(
                output,
                "    long-filter {} | n={} TP={} SL={} timeout={} 胜率={:.1}% 期望={:+.3}R {:?}",
                summary.label,
                summary.samples,
                summary.wins,
                summary.losses,
                summary.timeouts,
                summary.win_rate * 100.0,
                summary.expectancy_r,
                summary.recommendation
            );
        }
        for summary in mine_trade_contexts(result, &context_config)
            .into_iter()
            .filter(|summary| {
                summary.samples >= 20
                    && (summary.label.starts_with("R2L") || summary.label.starts_with("R3"))
                    && summary.label.contains("|pb=")
                    && !summary.label.contains("|pb_confirm=")
            })
            .take(5)
        {
            let _ = writeln!(
                output,
                "    long-filter {} | n={} TP={} SL={} timeout={} 胜率={:.1}% 期望={:+.3}R {:?}",
                summary.label,
                summary.samples,
                summary.wins,
                summary.losses,
                summary.timeouts,
                summary.win_rate * 100.0,
                summary.expectancy_r,
                summary.recommendation
            );
        }
        for summary in mine_trade_contexts(result, &context_config)
            .into_iter()
            .filter(|summary| {
                summary.samples >= 20
                    && (summary.label.starts_with("R2L") || summary.label.starts_with("R3"))
                    && summary.label.contains("|st=")
                    && !summary.label.contains("|pb=")
                    && !summary.label.contains("|pb_confirm=")
            })
            .take(5)
        {
            let _ = writeln!(
                output,
                "    long-filter {} | n={} TP={} SL={} timeout={} 胜率={:.1}% 期望={:+.3}R {:?}",
                summary.label,
                summary.samples,
                summary.wins,
                summary.losses,
                summary.timeouts,
                summary.win_rate * 100.0,
                summary.expectancy_r,
                summary.recommendation
            );
        }
        for summary in mine_trade_contexts(result, &context_config)
            .into_iter()
            .filter(|summary| {
                summary.samples >= 20
                    && (summary.label.starts_with("R2L") || summary.label.starts_with("R3"))
                    && !summary.label.contains("|st=")
            })
            .take(5)
        {
            let _ = writeln!(
                output,
                "    long-filter {} | n={} TP={} SL={} timeout={} 胜率={:.1}% 期望={:+.3}R {:?}",
                summary.label,
                summary.samples,
                summary.wins,
                summary.losses,
                summary.timeouts,
                summary.win_rate * 100.0,
                summary.expectancy_r,
                summary.recommendation
            );
        }
    }
    write_context_discovery_layers(&mut output, report);
    output
}

pub fn format_trade_sim_ruleset_validation_report(
    report: &TradeSimRulesetValidationReport,
) -> String {
    let mut output = String::new();
    let _ = writeln!(
        output,
        "命名规则TP/SL验证：TP=+{:.2}R | SL=-1.00R | risk={:.1}bps | max_hold={}m | 保留门槛=胜率>={:.1}% | split=前后半样本",
        report.payout_r,
        report.risk_bps,
        report.max_hold_minutes,
        report.min_win_rate * 100.0
    );
    for summary in &report.summaries {
        let _ = writeln!(
            output,
            "  {} {} | n={} TP={} SL={} timeout={} 胜率={:.1}% 期望={:+.3}R {:?}",
            summary.rule_id,
            summary.split,
            summary.samples,
            summary.wins,
            summary.losses,
            summary.timeouts,
            summary.win_rate * 100.0,
            summary.expectancy_r,
            summary.recommendation
        );
    }
    output
}

pub fn format_trade_sim_ruleset_grid_validation_report(
    report: &TradeSimRulesetGridValidationReport,
) -> String {
    let mut output = String::new();
    let _ = writeln!(
        output,
        "命名规则TP/SL网格验证：按通过组合和胜率排序；要求重点看 all / first_half / second_half 是否同时接近门槛"
    );
    for result in &report.results {
        let _ = writeln!(
            output,
            "\nrisk={:.1}bps | hold={}m | TP=+{:.2}R | 门槛=胜率>={:.1}% 样本>={}",
            result.risk_bps,
            result.max_hold_minutes,
            result.payout_r,
            result.min_win_rate * 100.0,
            result.min_samples
        );
        for summary in &result.summaries {
            let _ = writeln!(
                output,
                "  {} {} | n={} TP={} SL={} timeout={} 胜率={:.1}% 期望={:+.3}R {:?}",
                summary.rule_id,
                summary.split,
                summary.samples,
                summary.wins,
                summary.losses,
                summary.timeouts,
                summary.win_rate * 100.0,
                summary.expectancy_r,
                summary.recommendation
            );
        }
    }
    output
}

pub fn format_trade_sim_grid_candidate_jsonl(report: &TradeSimGridReport) -> String {
    let mut output = String::new();
    for row in collect_trade_sim_grid_candidate_rows(report) {
        let line = serde_json::to_string(&row).expect("candidate jsonl row should serialize");
        let _ = writeln!(output, "{line}");
    }
    output
}

fn collect_trade_sim_grid_candidate_rows(
    report: &TradeSimGridReport,
) -> Vec<TradeSimGridCandidateRow> {
    let mut rows = Vec::new();
    for candidate in mine_grid_context_candidates(report, is_long_context_label) {
        rows.push(TradeSimGridCandidateRow {
            candidate_side: "long",
            sample_band: sample_band(candidate.summary.samples),
            risk_bps: candidate.risk_bps,
            max_hold_minutes: candidate.max_hold_minutes,
            label: candidate.summary.label.clone(),
            samples: candidate.summary.samples,
            wins: candidate.summary.wins,
            losses: candidate.summary.losses,
            timeouts: candidate.summary.timeouts,
            win_rate: candidate.summary.win_rate,
            expectancy_r: candidate.summary.expectancy_r,
            recommendation: candidate.summary.recommendation,
        });
    }
    for candidate in mine_grid_context_candidates(report, is_short_context_label) {
        rows.push(TradeSimGridCandidateRow {
            candidate_side: "short",
            sample_band: sample_band(candidate.summary.samples),
            risk_bps: candidate.risk_bps,
            max_hold_minutes: candidate.max_hold_minutes,
            label: candidate.summary.label.clone(),
            samples: candidate.summary.samples,
            wins: candidate.summary.wins,
            losses: candidate.summary.losses,
            timeouts: candidate.summary.timeouts,
            win_rate: candidate.summary.win_rate,
            expectancy_r: candidate.summary.expectancy_r,
            recommendation: candidate.summary.recommendation,
        });
    }
    rows.sort_by(|a, b| {
        a.candidate_side
            .cmp(b.candidate_side)
            .then_with(|| sample_band_rank(a.sample_band).cmp(&sample_band_rank(b.sample_band)))
            .then_with(|| b.expectancy_r.total_cmp(&a.expectancy_r))
            .then_with(|| b.win_rate.total_cmp(&a.win_rate))
            .then_with(|| b.samples.cmp(&a.samples))
            .then_with(|| a.risk_bps.total_cmp(&b.risk_bps))
            .then_with(|| a.max_hold_minutes.cmp(&b.max_hold_minutes))
            .then_with(|| a.label.cmp(&b.label))
    });
    rows
}

fn write_context_discovery_layers(output: &mut String, report: &TradeSimGridReport) {
    let long_candidates = mine_grid_context_candidates(report, is_long_context_label);
    let short_candidates = mine_grid_context_candidates(report, is_short_context_label);
    let _ = writeln!(
        output,
        "\n候选组合分层（跨全部 risk/hold，按胜率门槛和正期望筛选）："
    );
    write_candidate_layer(
        output,
        "多头稳健 n>=100",
        "long-candidate",
        &long_candidates,
        100,
        None,
    );
    write_candidate_layer(
        output,
        "多头观察 n=50-99",
        "long-candidate",
        &long_candidates,
        50,
        Some(100),
    );
    write_candidate_layer(
        output,
        "多头探索 n=20-49",
        "long-candidate",
        &long_candidates,
        20,
        Some(50),
    );
    write_candidate_layer(
        output,
        "空头稳健 n>=100",
        "short-candidate",
        &short_candidates,
        100,
        None,
    );
    write_candidate_layer(
        output,
        "空头观察 n=50-99",
        "short-candidate",
        &short_candidates,
        50,
        Some(100),
    );
    write_candidate_layer(
        output,
        "空头探索 n=20-49",
        "short-candidate",
        &short_candidates,
        20,
        Some(50),
    );
}

fn mine_grid_context_candidates(
    report: &TradeSimGridReport,
    label_filter: fn(&str) -> bool,
) -> Vec<TradeSimGridContextCandidate> {
    let mut candidates = Vec::new();
    for result in &report.results {
        let context_config = TradeSimConfig {
            max_hold_minutes: result.max_hold_minutes,
            risk_bps: result.risk_bps,
            payout_r: result.payout_r,
            min_samples: result.min_samples,
            min_win_rate: result.min_win_rate,
        };
        for summary in mine_trade_contexts(result, &context_config) {
            if summary.samples >= 20
                && summary.win_rate >= result.min_win_rate
                && summary.expectancy_r > 0.0
                && label_filter(&summary.label)
            {
                candidates.push(TradeSimGridContextCandidate {
                    risk_bps: result.risk_bps,
                    max_hold_minutes: result.max_hold_minutes,
                    summary,
                });
            }
        }
    }
    candidates.sort_by(|a, b| {
        context_priority(&a.summary.label)
            .cmp(&context_priority(&b.summary.label))
            .then_with(|| b.summary.expectancy_r.total_cmp(&a.summary.expectancy_r))
            .then_with(|| b.summary.win_rate.total_cmp(&a.summary.win_rate))
            .then_with(|| b.summary.samples.cmp(&a.summary.samples))
            .then_with(|| a.risk_bps.total_cmp(&b.risk_bps))
            .then_with(|| a.max_hold_minutes.cmp(&b.max_hold_minutes))
            .then_with(|| a.summary.label.cmp(&b.summary.label))
    });
    candidates
}

fn write_candidate_layer(
    output: &mut String,
    title: &str,
    prefix: &str,
    candidates: &[TradeSimGridContextCandidate],
    min_samples: usize,
    max_samples: Option<usize>,
) {
    let _ = writeln!(output, "{title}:");
    let mut written = 0;
    for candidate in candidates.iter().filter(|candidate| {
        candidate.summary.samples >= min_samples
            && max_samples.is_none_or(|max_samples| candidate.summary.samples < max_samples)
    }) {
        if written >= 8 {
            break;
        }
        let summary = &candidate.summary;
        let _ = writeln!(
            output,
            "    {prefix} risk={:.1}bps hold={}m {} | n={} TP={} SL={} timeout={} 胜率={:.1}% 期望={:+.3}R {:?}",
            candidate.risk_bps,
            candidate.max_hold_minutes,
            summary.label,
            summary.samples,
            summary.wins,
            summary.losses,
            summary.timeouts,
            summary.win_rate * 100.0,
            summary.expectancy_r,
            summary.recommendation
        );
        written += 1;
    }
    if written == 0 {
        let _ = writeln!(output, "    无");
    }
}

fn is_long_context_label(label: &str) -> bool {
    label.starts_with("R2L") || label.starts_with("R3")
}

fn is_short_context_label(label: &str) -> bool {
    label.starts_with("R1") || label.starts_with("R2S")
}

fn context_priority(label: &str) -> u8 {
    if label.contains("|pb_confirm=") {
        0
    } else if label.contains("|pb=") {
        1
    } else if label.contains("|st=") {
        2
    } else {
        3
    }
}

fn sample_band(samples: usize) -> &'static str {
    if samples >= 100 {
        "100+"
    } else if samples >= 50 {
        "50-99"
    } else {
        "20-49"
    }
}

fn sample_band_rank(sample_band: &str) -> u8 {
    match sample_band {
        "100+" => 0,
        "50-99" => 1,
        _ => 2,
    }
}

fn write_summary(output: &mut String, summary: &TradeSimSummary) {
    let _ = writeln!(
        output,
        "  {} | n={} | TP={} | SL={} | timeout={} | 胜率={:.1}% | 期望={:+.3}R | {:?}",
        summary.label,
        summary.samples,
        summary.wins,
        summary.losses,
        summary.timeouts,
        summary.win_rate * 100.0,
        summary.expectancy_r,
        summary.recommendation
    );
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
        acc.samples += 1;
        acc.result_sum += trade.result_r;
        match trade.exit_kind {
            TradeExitKind::TakeProfit => acc.wins += 1,
            TradeExitKind::StopLoss => acc.losses += 1,
            TradeExitKind::Timeout => acc.timeouts += 1,
        }
    }
    acc.into_summary(label, config)
}

fn rule_ids_for_signal(signal: &BacktestSignalResult) -> Vec<String> {
    let mut ids = Vec::new();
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

fn context_keys_for_signal(signal: &BacktestSignalResult) -> Vec<String> {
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

impl SummaryAccumulator {
    fn push(&mut self, trade: &SimulatedTrade) {
        self.samples += 1;
        self.result_sum += trade.result_r;
        match trade.exit_kind {
            TradeExitKind::TakeProfit => self.wins += 1,
            TradeExitKind::StopLoss => self.losses += 1,
            TradeExitKind::Timeout => self.timeouts += 1,
        }
    }

    fn into_summary(self, label: &str, config: &TradeSimConfig) -> TradeSimSummary {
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
