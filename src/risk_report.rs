use std::{collections::BTreeMap, fs, path::Path};

use anyhow::Context;
use serde::{Deserialize, Serialize};

use crate::event_contract::{EventContractPayoff, EventOutcome};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StrategyOutcome {
    pub rule_id: String,
    pub result_r: f64,
    pub mfe_r: f64,
    pub mae_r: f64,
}

impl StrategyOutcome {
    pub fn new(rule_id: impl Into<String>, result_r: f64, mfe_r: f64, mae_r: f64) -> Self {
        Self {
            rule_id: rule_id.into(),
            result_r,
            mfe_r,
            mae_r,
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
    pub mean_mfe_r: f64,
    pub mean_mae_r: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PaperTradeRecord {
    pub rule_id: String,
    pub direction: String,
    pub scan_minute: Option<u32>,
    pub market_regime_label: String,
    pub market_regime_confidence: Option<u32>,
    pub market_regime_direction: String,
    pub result_r: f64,
    pub mfe_r: f64,
    pub mae_r: f64,
    pub outcome: String,
    pub loss_category: String,
    pub liquidity_summary: String,
}

const MAX_ABS_RESULT_R_FOR_RISK_REPORT: f64 = 10.0;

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
    let gross_profit: f64 = outcomes
        .iter()
        .filter(|outcome| outcome.result_r > 0.0)
        .map(|outcome| outcome.result_r)
        .sum();
    let gross_loss: f64 = outcomes
        .iter()
        .filter(|outcome| outcome.result_r < 0.0)
        .map(|outcome| outcome.result_r.abs())
        .sum();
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
        mean_mfe_r: mean(outcomes.iter().map(|outcome| outcome.mfe_r)),
        mean_mae_r: mean(outcomes.iter().map(|outcome| outcome.mae_r)),
    }
}

pub fn load_paper_outcomes_from_csv(path: &Path) -> anyhow::Result<Vec<StrategyOutcome>> {
    Ok(load_paper_trade_records_from_csv(path)?
        .into_iter()
        .map(|record| {
            StrategyOutcome::new(record.rule_id, record.result_r, record.mfe_r, record.mae_r)
        })
        .collect())
}

pub fn load_paper_trade_records_from_csv(path: &Path) -> anyhow::Result<Vec<PaperTradeRecord>> {
    let raw = fs::read_to_string(path)
        .with_context(|| format!("failed to read paper settlement csv {}", path.display()))?;
    let mut lines = raw.lines();
    let Some(header_line) = lines.next() else {
        return Ok(Vec::new());
    };
    let headers = parse_csv_line(header_line);
    let alpha_idx = required_column(&headers, "alpha")?;
    let return_bps_idx = optional_column(&headers, "return_bps");
    let risk_bps_idx = optional_column(&headers, "risk_bps");
    let event_result_r_idx = optional_column(&headers, "event_result_r");
    let direction_idx = optional_column(&headers, "direction");
    let scan_minute_idx = optional_column(&headers, "scan_minute");
    let market_regime_label_idx = optional_column(&headers, "market_regime_label");
    let market_regime_confidence_idx = optional_column(&headers, "market_regime_confidence");
    let market_regime_direction_idx = optional_column(&headers, "market_regime_direction");
    let mfe_r_idx = optional_column(&headers, "mfe_r");
    let mae_r_idx = optional_column(&headers, "mae_r");
    let outcome_idx = optional_column(&headers, "outcome");
    let loss_category_idx = optional_column(&headers, "loss_category");
    let liquidity_summary_idx = optional_column(&headers, "liquidity_summary");

    let mut records = Vec::new();
    for line in lines.filter(|line| !line.trim().is_empty()) {
        let fields = parse_csv_line(line);
        let alpha = fields.get(alpha_idx).cloned().unwrap_or_default();
        let return_bps = parse_f64_index(&fields, return_bps_idx);
        let risk_bps = parse_f64_index(&fields, risk_bps_idx);
        if alpha.is_empty() {
            continue;
        }
        let outcome = field_or_default(&fields, outcome_idx);
        let event_result_r = event_result_r_idx
            .and_then(|index| fields.get(index))
            .and_then(|value| value.parse::<f64>().ok())
            .filter(|value| value.is_finite())
            .or_else(|| {
                EventOutcome::from_label(&outcome)
                    .map(|outcome| EventContractPayoff::standard().realized_r(outcome))
            });
        let result_r = event_result_r.unwrap_or_else(|| {
            if risk_bps > 0.0 {
                return_bps / risk_bps
            } else {
                0.0
            }
        });
        if result_r.abs() > MAX_ABS_RESULT_R_FOR_RISK_REPORT {
            continue;
        }
        records.push(PaperTradeRecord {
            rule_id: alpha,
            direction: field_or_default(&fields, direction_idx),
            scan_minute: field_or_default(&fields, scan_minute_idx).parse().ok(),
            market_regime_label: field_or_default(&fields, market_regime_label_idx),
            market_regime_confidence: field_or_default(&fields, market_regime_confidence_idx)
                .parse()
                .ok(),
            market_regime_direction: field_or_default(&fields, market_regime_direction_idx),
            result_r,
            mfe_r: parse_f64_index(&fields, mfe_r_idx),
            mae_r: parse_f64_index(&fields, mae_r_idx),
            outcome,
            loss_category: field_or_default(&fields, loss_category_idx),
            liquidity_summary: field_or_default(&fields, liquidity_summary_idx),
        });
    }
    Ok(records)
}

pub fn format_strategy_risk_report(outcomes: &[StrategyOutcome]) -> String {
    let mut by_rule = BTreeMap::<String, Vec<StrategyOutcome>>::new();
    for outcome in outcomes {
        by_rule
            .entry(outcome.rule_id.clone())
            .or_default()
            .push(outcome.clone());
    }

    let mut output = String::new();
    output.push_str("纸面风险报告\n");
    if outcomes.is_empty() {
        output.push_str("  无纸面结算样本\n");
        return output;
    }
    for (rule_id, rule_outcomes) in by_rule {
        let metrics = calculate_strategy_risk_metrics(&rule_id, &rule_outcomes);
        output.push_str(&format!(
            "  {} | n={} win={:.1}% 期望={:+.3}R 连亏={} 回撤={:.2}R PF={:.2} MFE={:+.2}R MAE={:+.2}R\n",
            metrics.rule_id,
            metrics.samples,
            metrics.win_rate * 100.0,
            metrics.expectancy_r,
            metrics.max_losing_streak,
            metrics.max_drawdown_r,
            metrics.profit_factor,
            metrics.mean_mfe_r,
            metrics.mean_mae_r
        ));
    }
    output
}

pub fn classify_paper_loss(
    outcome: &str,
    return_bps: f64,
    mfe_bps: f64,
    _mae_bps: f64,
    kline_position_in_range: Option<f64>,
    data_health: &str,
    liquidity_blockers: &str,
    liquidity_summary: &str,
) -> String {
    if outcome != "LOSS" && return_bps >= 0.0 {
        return "-".to_string();
    }
    let health = data_health.to_ascii_lowercase();
    if health.contains("stale") || health.contains("过期") {
        return "数据不健康".to_string();
    }
    let blockers = liquidity_blockers.to_ascii_lowercase();
    let summary = liquidity_summary.to_ascii_lowercase();
    if blockers.contains("counter")
        || blockers.contains("cvd")
        || blockers.contains("depth")
        || summary.contains("cvd=up")
        || summary.contains("depth=buy")
    {
        return "盘口背离".to_string();
    }
    if mfe_bps > 0.0 {
        return "反抽".to_string();
    }
    if liquidity_summary.contains("价值区下方")
        || liquidity_summary.contains("价值区上方")
        || liquidity_summary.contains("VP空间不足")
    {
        return "VP空间不足".to_string();
    }
    if kline_position_in_range.is_some_and(|position| !(0.0..=1.0).contains(&position)) {
        return "追尾".to_string();
    }
    "方向错误".to_string()
}

pub fn format_r2s_hq_diagnostic_report(path: &Path) -> anyhow::Result<String> {
    let records = load_paper_trade_records_from_csv(path)?;
    let records = records
        .into_iter()
        .filter(|record| record.rule_id == "R2S-HQ")
        .collect::<Vec<_>>();
    let metrics = calculate_strategy_risk_metrics(
        "R2S-HQ",
        &records
            .iter()
            .map(|record| {
                StrategyOutcome::new(
                    record.rule_id.clone(),
                    record.result_r,
                    record.mfe_r,
                    record.mae_r,
                )
            })
            .collect::<Vec<_>>(),
    );
    let mut output = String::new();
    output.push_str("R2S-HQ专属报告\n");
    output.push_str(&format!(
        "  总样本={} win={:.1}% 期望={:+.3}R MFE={:+.2}R MAE={:+.2}R\n",
        metrics.samples,
        metrics.win_rate * 100.0,
        metrics.expectancy_r,
        metrics.mean_mfe_r,
        metrics.mean_mae_r
    ));
    append_group_report(
        &mut output,
        "按分钟",
        group_records(&records, |record| {
            record
                .scan_minute
                .map(|minute| format!("分钟={minute}"))
                .unwrap_or_else(|| "分钟=未知".to_string())
        }),
    );
    append_group_report(
        &mut output,
        "按市场状态",
        group_records(&records, |record| {
            let label = if record.market_regime_label.is_empty() {
                "未知"
            } else {
                &record.market_regime_label
            };
            let direction = if record.market_regime_direction.is_empty() {
                "未知"
            } else {
                &record.market_regime_direction
            };
            match record.market_regime_confidence {
                Some(confidence) => format!("市场={label} 方向={direction} 置信度={confidence}"),
                None => format!("市场={label} 方向={direction}"),
            }
        }),
    );
    append_group_report(
        &mut output,
        "按盘口",
        group_records(&records, |record| {
            format!(
                "深度={} CVD={}",
                liquidity_token(&record.liquidity_summary, "depth"),
                liquidity_token(&record.liquidity_summary, "cvd")
            )
        }),
    );
    append_group_report(
        &mut output,
        "按VP",
        group_records(&records, |record| {
            format!("VP={}", volume_profile_bucket(&record.liquidity_summary))
        }),
    );
    let mut losses = BTreeMap::<String, usize>::new();
    for record in records.iter().filter(|record| record.result_r < 0.0) {
        let category = if record.loss_category.is_empty() || record.loss_category == "-" {
            "未分类"
        } else {
            &record.loss_category
        };
        *losses.entry(category.to_string()).or_default() += 1;
    }
    output.push_str("  亏损分类");
    if losses.is_empty() {
        output.push_str("：无\n");
    } else {
        output.push_str("：");
        output.push_str(
            &losses
                .into_iter()
                .map(|(label, count)| format!("{label}={count}"))
                .collect::<Vec<_>>()
                .join(" "),
        );
        output.push('\n');
    }
    Ok(output)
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

fn required_column(headers: &[String], name: &str) -> anyhow::Result<usize> {
    headers
        .iter()
        .position(|header| header == name)
        .ok_or_else(|| anyhow::anyhow!("paper settlement csv missing `{name}` column"))
}

fn optional_column(headers: &[String], name: &str) -> Option<usize> {
    headers.iter().position(|header| header == name)
}

fn parse_f64(value: Option<&String>) -> f64 {
    value
        .and_then(|value| value.trim().parse::<f64>().ok())
        .unwrap_or(0.0)
}

fn parse_f64_index(fields: &[String], index: Option<usize>) -> f64 {
    parse_f64(index.and_then(|index| fields.get(index)))
}

fn field_or_default(fields: &[String], index: Option<usize>) -> String {
    index
        .and_then(|index| fields.get(index))
        .cloned()
        .unwrap_or_default()
}

fn group_records(
    records: &[PaperTradeRecord],
    key_fn: impl Fn(&PaperTradeRecord) -> String,
) -> BTreeMap<String, Vec<StrategyOutcome>> {
    let mut groups = BTreeMap::<String, Vec<StrategyOutcome>>::new();
    for record in records {
        groups
            .entry(key_fn(record))
            .or_default()
            .push(StrategyOutcome::new(
                record.rule_id.clone(),
                record.result_r,
                record.mfe_r,
                record.mae_r,
            ));
    }
    groups
}

fn append_group_report(
    output: &mut String,
    title: &str,
    groups: BTreeMap<String, Vec<StrategyOutcome>>,
) {
    output.push_str(&format!("  {title}\n"));
    if groups.is_empty() {
        output.push_str("    无样本\n");
        return;
    }
    for (label, outcomes) in groups {
        let metrics = calculate_strategy_risk_metrics(&label, &outcomes);
        output.push_str(&format!(
            "    {} | n={} win={:.1}% exp={:+.3}R\n",
            metrics.rule_id,
            metrics.samples,
            metrics.win_rate * 100.0,
            metrics.expectancy_r
        ));
    }
}

fn liquidity_token(summary: &str, key: &str) -> String {
    let needle = format!("{key}=");
    summary
        .split_whitespace()
        .find_map(|part| part.strip_prefix(&needle))
        .map(|value| value.trim_matches(['|', ';', ',']).to_string())
        .unwrap_or_else(|| "未知".to_string())
}

fn volume_profile_bucket(summary: &str) -> &'static str {
    if summary.contains("价值区下方") {
        "下方"
    } else if summary.contains("价值区上方") {
        "上方"
    } else if summary.contains("价值区内") {
        "区内"
    } else {
        "未知"
    }
}

fn parse_csv_line(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut field = String::new();
    let mut chars = line.chars().peekable();
    let mut in_quotes = false;
    while let Some(ch) = chars.next() {
        match ch {
            '"' if in_quotes && chars.peek() == Some(&'"') => {
                field.push('"');
                chars.next();
            }
            '"' => in_quotes = !in_quotes,
            ',' if !in_quotes => {
                fields.push(field);
                field = String::new();
            }
            _ => field.push(ch),
        }
    }
    fields.push(field);
    fields
}
