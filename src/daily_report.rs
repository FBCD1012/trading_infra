use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::Context;
use chrono::{DateTime, Datelike, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    governance::GovernanceThresholds,
    ops_report::{OpsReport, OpsReportInput, build_ops_report},
    risk_report::StrategyOutcome,
    slo::FeedSloSummary,
};

#[derive(Debug, Clone)]
pub struct DailyReportInput {
    pub generated_at: DateTime<Utc>,
    pub outcomes: Vec<StrategyOutcome>,
    pub slo_summaries: Vec<FeedSloSummary>,
    pub thresholds: GovernanceThresholds,
    pub pending_summary: PendingSettlementSummary,
    pub slo_latency_warn_ms: u64,
    pub slo_availability_warn: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PendingSettlementSummary {
    pub pending_path: String,
    pub pending_count: usize,
    pub overdue_count: usize,
    pub oldest_due_age_minutes: Option<i64>,
    pub oldest_alpha_label: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DailyReport {
    pub generated_at: DateTime<Utc>,
    pub ops: OpsReport,
    pub pending_settlements: PendingSettlementSummary,
    pub health_notes: Vec<String>,
}

impl PendingSettlementSummary {
    pub fn from_pending_file(
        path: &Path,
        now: DateTime<Utc>,
        overdue_minutes: i64,
    ) -> anyhow::Result<Self> {
        if !path.exists() {
            return Ok(Self {
                pending_path: path.display().to_string(),
                pending_count: 0,
                overdue_count: 0,
                oldest_due_age_minutes: None,
                oldest_alpha_label: None,
            });
        }

        let raw = fs::read_to_string(path)
            .with_context(|| format!("failed to read pending settlements {}", path.display()))?;
        let values = serde_json::from_str::<Vec<Value>>(&raw).with_context(|| {
            format!(
                "failed to parse pending settlements json from {}",
                path.display()
            )
        })?;

        let mut pending_count = 0usize;
        let mut overdue_count = 0usize;
        let mut oldest: Option<(i64, Option<String>)> = None;
        for value in values {
            let Some(due_ts) = value.get("settle_due_ts").and_then(Value::as_str) else {
                continue;
            };
            let due_at = DateTime::parse_from_rfc3339(due_ts)
                .with_context(|| format!("invalid settle_due_ts `{due_ts}`"))?
                .with_timezone(&Utc);
            let age_minutes = now.signed_duration_since(due_at).num_minutes();
            pending_count += 1;
            if age_minutes > overdue_minutes {
                overdue_count += 1;
            }
            let alpha_label = value
                .get("alpha_label")
                .and_then(Value::as_str)
                .map(ToString::to_string);
            if oldest
                .as_ref()
                .map(|(oldest_age, _)| age_minutes > *oldest_age)
                .unwrap_or(true)
            {
                oldest = Some((age_minutes, alpha_label));
            }
        }

        let (oldest_due_age_minutes, oldest_alpha_label) = oldest
            .map(|(age_minutes, alpha_label)| (Some(age_minutes), alpha_label))
            .unwrap_or((None, None));

        Ok(Self {
            pending_path: path.display().to_string(),
            pending_count,
            overdue_count,
            oldest_due_age_minutes,
            oldest_alpha_label,
        })
    }
}

pub fn build_daily_report(input: DailyReportInput) -> DailyReport {
    let ops = build_ops_report(OpsReportInput {
        outcomes: input.outcomes,
        slo_summaries: input.slo_summaries,
        thresholds: input.thresholds,
    });
    let mut health_notes = Vec::new();
    health_notes.push(format!(
        "pending={} overdue={}",
        input.pending_summary.pending_count, input.pending_summary.overdue_count
    ));
    if input.pending_summary.overdue_count > 0 {
        health_notes.push("paper settlement overdue; check strategy runtime continuity".into());
    }
    for summary in &ops.slo_summaries {
        if summary.availability < input.slo_availability_warn {
            health_notes.push(format!(
                "{} availability {:.1}% < {:.1}%",
                summary.feed,
                summary.availability * 100.0,
                input.slo_availability_warn * 100.0
            ));
        }
        if summary
            .p95_latency_ms
            .is_some_and(|p95| p95 > input.slo_latency_warn_ms)
        {
            health_notes.push(format!(
                "{} p95 latency {}ms > {}ms",
                summary.feed,
                summary.p95_latency_ms.unwrap_or_default(),
                input.slo_latency_warn_ms
            ));
        }
    }

    DailyReport {
        generated_at: input.generated_at,
        ops,
        pending_settlements: input.pending_summary,
        health_notes,
    }
}

pub fn write_daily_report_json(report: &DailyReport, path: &Path) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create daily report dir {}", parent.display()))?;
    }
    let json = serde_json::to_string_pretty(report).context("failed to serialize daily report")?;
    fs::write(path, json)
        .with_context(|| format!("failed to write daily report {}", path.display()))
}

pub fn default_daily_report_output_path(artifacts_dir: &Path, now: DateTime<Utc>) -> PathBuf {
    artifacts_dir.join(format!(
        "{:04}-{:02}-{:02}.json",
        now.year(),
        now.month(),
        now.day()
    ))
}

pub fn format_daily_report(report: &DailyReport) -> String {
    let mut output = String::new();
    output.push_str("系统日报\n");
    output.push_str(&format!(
        "生成={} | pending={} overdue={}\n",
        report.generated_at,
        report.pending_settlements.pending_count,
        report.pending_settlements.overdue_count
    ));
    if report.health_notes.is_empty() {
        output.push_str("健康备注=无\n");
    } else {
        output.push_str(&format!("健康备注={}\n", report.health_notes.join(" | ")));
    }
    output
}
