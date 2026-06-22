use std::fmt::Write;

use serde::Serialize;

use super::{
    TradeSimConfig, TradeSimGridReport, TradeSimRecommendation, TradeSimReport,
    TradeSimRulesetGridValidationReport, TradeSimRulesetValidationReport, TradeSimSummary,
    mine_trade_contexts,
};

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
