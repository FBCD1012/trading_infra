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
    settlement::SettlementHealth,
    slo::FeedSloSummary,
};

#[derive(Debug, Clone)]
pub struct DailyReportInput {
    pub generated_at: DateTime<Utc>,
    pub outcomes: Vec<StrategyOutcome>,
    pub slo_summaries: Vec<FeedSloSummary>,
    pub thresholds: GovernanceThresholds,
    pub pending_summary: PendingSettlementSummary,
    pub settlement_health: SettlementHealth,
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
    pub settlement_health: SettlementHealth,
    pub health_notes: Vec<String>,
}

impl PendingSettlementSummary {
    pub fn kernel_owned() -> Self {
        Self {
            pending_path: "settlement-kernel.sqlite3".to_string(),
            pending_count: 0,
            overdue_count: 0,
            oldest_due_age_minutes: None,
            oldest_alpha_label: None,
        }
    }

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
        let values = serde_json::from_str::<Value>(&raw).with_context(|| {
            format!(
                "failed to parse pending settlements json from {}",
                path.display()
            )
        })?;

        let mut pending_count = 0usize;
        let mut overdue_count = 0usize;
        let mut oldest: Option<(i64, Option<String>)> = None;
        let pending_values = legacy_pending_values(&values);
        for value in pending_values {
            let age_minutes = pending_due_at(value)
                .transpose()?
                .map(|due_at| now.signed_duration_since(due_at).num_minutes());
            pending_count += 1;
            if age_minutes.is_some_and(|age| age > overdue_minutes) {
                overdue_count += 1;
            }
            let alpha_label = value
                .get("alpha_label")
                .and_then(Value::as_str)
                .map(ToString::to_string);
            if oldest
                .as_ref()
                .map(|(oldest_age, _)| age_minutes.is_some_and(|age| age > *oldest_age))
                .unwrap_or(true)
                && age_minutes.is_some()
            {
                oldest = Some((age_minutes.unwrap_or_default(), alpha_label));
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

    pub fn from_pending_files(
        paths: &[PathBuf],
        now: DateTime<Utc>,
        overdue_minutes: i64,
    ) -> anyhow::Result<Self> {
        let mut combined = Self {
            pending_path: paths
                .iter()
                .map(|path| path.display().to_string())
                .collect::<Vec<_>>()
                .join("|"),
            pending_count: 0,
            overdue_count: 0,
            oldest_due_age_minutes: None,
            oldest_alpha_label: None,
        };
        for path in paths {
            let summary = Self::from_pending_file(path, now, overdue_minutes)?;
            combined.pending_count = combined.pending_count.saturating_add(summary.pending_count);
            combined.overdue_count = combined.overdue_count.saturating_add(summary.overdue_count);
            if summary.oldest_due_age_minutes > combined.oldest_due_age_minutes {
                combined.oldest_due_age_minutes = summary.oldest_due_age_minutes;
                combined.oldest_alpha_label = summary.oldest_alpha_label;
            }
        }
        Ok(combined)
    }
}

fn legacy_pending_values(value: &Value) -> Vec<&Value> {
    match value {
        Value::Array(values) => values.iter().collect(),
        Value::Object(object) => object
            .get("pending")
            .and_then(Value::as_array)
            .map(|values| values.iter().collect())
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

fn pending_due_at(value: &Value) -> Option<anyhow::Result<DateTime<Utc>>> {
    let raw = ["settle_due_ts", "target_settlement_ms", "target_ts_ms"]
        .into_iter()
        .find_map(|key| value.get(key))?;
    Some(match raw {
        Value::String(value) => DateTime::parse_from_rfc3339(value)
            .map(|date| date.with_timezone(&Utc))
            .with_context(|| format!("invalid pending due timestamp `{value}`")),
        Value::Number(value) => value
            .as_i64()
            .and_then(|value| chrono::TimeZone::timestamp_millis_opt(&Utc, value).single())
            .with_context(|| format!("invalid pending due timestamp `{value}`")),
        _ => Err(anyhow::anyhow!("invalid pending due timestamp value")),
    })
}

pub fn build_daily_report(input: DailyReportInput) -> DailyReport {
    let ops = build_ops_report(OpsReportInput {
        outcomes: input.outcomes,
        slo_summaries: input.slo_summaries,
        thresholds: input.thresholds,
    });
    let mut health_notes = Vec::new();
    let unacknowledged = input
        .settlement_health
        .unacknowledged
        .map(|count| count.to_string())
        .unwrap_or_else(|| "unknown".to_string());
    health_notes.push(format!(
        "pending={} overdue={} retry={} quarantined={} unacked={} stats={} degraded={}",
        input.settlement_health.pending,
        input.settlement_health.overdue,
        input.settlement_health.retryable_error,
        input.settlement_health.quarantined,
        unacknowledged,
        input.settlement_health.statistics_status,
        input.settlement_health.degraded
    ));
    health_notes.push(format!(
        "legacy_pending={}",
        input.pending_summary.pending_count
    ));
    if input.settlement_health.overdue > 0 {
        health_notes.push("settlement overdue; check runtime continuity".into());
    }
    if input.settlement_health.retryable_error > 0 {
        health_notes.push("settlement delivery retry is pending".into());
    }
    if input.settlement_health.quarantined > 0 {
        health_notes.push("settlement quarantine requires operator review".into());
    }
    if input
        .settlement_health
        .unacknowledged
        .is_some_and(|count| count > 0)
    {
        health_notes.push("settlement result is awaiting acknowledgement".into());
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
        settlement_health: input.settlement_health,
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
    let unacknowledged = report
        .settlement_health
        .unacknowledged
        .map(|count| count.to_string())
        .unwrap_or_else(|| "unknown".to_string());
    output.push_str("系统日报\n");
    output.push_str(&format!(
        "生成={} | pending={} overdue={} retry={} quarantined={} unacked={} stats={} degraded={} | legacy_pending={}\n",
        report.generated_at,
        report.settlement_health.pending,
        report.settlement_health.overdue,
        report.settlement_health.retryable_error,
        report.settlement_health.quarantined,
        unacknowledged,
        report.settlement_health.statistics_status,
        report.settlement_health.degraded,
        report.pending_settlements.pending_count,
    ));
    if report.health_notes.is_empty() {
        output.push_str("健康备注=无\n");
    } else {
        output.push_str(&format!("健康备注={}\n", report.health_notes.join(" | ")));
    }
    output
}
