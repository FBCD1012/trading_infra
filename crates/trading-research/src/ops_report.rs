use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use trading_core::{
    governance::{
        AlphaGovernanceAssessment, AlphaGovernanceState, GovernanceThresholds,
        assess_rule_governance,
    },
    strategy_risk::{StrategyOutcome, StrategyRiskMetrics, calculate_strategy_risk_metrics},
};
use trading_infra::feed_slo::{FeedSloSummary, load_feed_observations_jsonl, summarize_feed_slo};

const DEFAULT_SLO_FEEDS: &[&str] = &[
    "price",
    "kline",
    "spot_kline",
    "liquidity",
    "liquidity_execution",
    "open_interest",
    "runtime_recorder",
    "storage_maintenance",
];

#[derive(Debug, Clone)]
pub struct OpsReportInput {
    pub outcomes: Vec<StrategyOutcome>,
    pub slo_summaries: Vec<FeedSloSummary>,
    pub thresholds: GovernanceThresholds,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct OpsRuleReport {
    pub metrics: StrategyRiskMetrics,
    pub governance: AlphaGovernanceAssessment,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct OpsReport {
    pub rules: Vec<OpsRuleReport>,
    pub slo_summaries: Vec<FeedSloSummary>,
}

pub fn build_ops_report(input: OpsReportInput) -> OpsReport {
    let mut by_rule = BTreeMap::<String, Vec<StrategyOutcome>>::new();
    for outcome in input.outcomes {
        by_rule
            .entry(outcome.rule_id.clone())
            .or_default()
            .push(outcome);
    }

    let rules = by_rule
        .into_iter()
        .map(|(rule_id, outcomes)| {
            let metrics = calculate_strategy_risk_metrics(&rule_id, &outcomes);
            let state = AlphaGovernanceState::live(rule_id);
            let governance = assess_rule_governance(&state, &metrics, &input.thresholds);
            OpsRuleReport {
                metrics,
                governance,
            }
        })
        .collect();

    OpsReport {
        rules,
        slo_summaries: input.slo_summaries,
    }
}

pub fn format_ops_report(report: &OpsReport) -> String {
    let mut output = String::new();
    output.push_str("运行日报\n");
    output.push_str("策略风险\n");
    if report.rules.is_empty() {
        output.push_str("  无纸面结算样本\n");
    } else {
        for rule in &report.rules {
            output.push_str(&format!(
                "  {} | n={} win={:.1}% exp={:+.3}R streak={} dd={:.2}R PF={:.2} => {:?}",
                rule.metrics.rule_id,
                rule.metrics.samples,
                rule.metrics.win_rate * 100.0,
                rule.metrics.expectancy_r,
                rule.metrics.max_losing_streak,
                rule.metrics.max_drawdown_r,
                rule.metrics.profit_factor,
                rule.governance.decision
            ));
            if !rule.governance.reasons.is_empty() {
                output.push_str(&format!(" | {}", rule.governance.reasons.join("; ")));
            }
            output.push('\n');
        }
    }

    output.push_str("数据SLO\n");
    if report.slo_summaries.is_empty() {
        output.push_str("  无SLO样本\n");
    } else {
        for summary in &report.slo_summaries {
            output.push_str(&format!(
                "  {} | n={} availability={:.1}% p95={}ms p99={}ms disconnects={} dropped={}\n",
                summary.feed,
                summary.total_observations,
                summary.availability * 100.0,
                format_optional_ms(summary.p95_latency_ms),
                format_optional_ms(summary.p99_latency_ms),
                summary.disconnects,
                summary.dropped_events
            ));
        }
    }

    output
}

pub fn load_slo_summaries_from_dir(dir: &Path) -> anyhow::Result<Vec<FeedSloSummary>> {
    let mut summaries = Vec::new();
    for feed in DEFAULT_SLO_FEEDS {
        let path = PathBuf::from(dir).join(format!("{feed}.jsonl"));
        if !path.exists() {
            continue;
        }
        let observations = load_feed_observations_jsonl(&path)?;
        summaries.push(summarize_feed_slo(*feed, &observations));
    }
    Ok(summaries)
}

fn format_optional_ms(value: Option<u64>) -> String {
    value
        .map(|value| value.to_string())
        .unwrap_or_else(|| "-".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use trading_infra::feed_slo::{FeedObservation, append_feed_observation_jsonl};

    #[test]
    fn default_ops_report_loads_runtime_storage_slo_feeds() {
        let root = std::env::temp_dir().join(format!(
            "ops-runtime-storage-slo-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        append_feed_observation_jsonl(&root, "runtime_recorder", FeedObservation::dropped(2))
            .expect("runtime recorder SLO");
        append_feed_observation_jsonl(&root, "storage_maintenance", FeedObservation::ok(7))
            .expect("storage maintenance SLO");

        let summaries = load_slo_summaries_from_dir(&root).expect("load default SLO feeds");
        assert!(
            summaries
                .iter()
                .any(|summary| summary.feed == "runtime_recorder")
        );
        assert!(
            summaries
                .iter()
                .any(|summary| summary.feed == "storage_maintenance")
        );
        let _ = std::fs::remove_dir_all(root);
    }
}
