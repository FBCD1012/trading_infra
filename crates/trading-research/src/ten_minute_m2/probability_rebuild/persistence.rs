use std::{fs, path::Path};

use anyhow::{ensure, Context};

use super::{ProbabilityRebuildRunReportV1, PROBABILITY_REBUILD_REPORT_SCHEMA_VERSION};

pub fn persist_probability_rebuild_report_atomic(
    path: &Path,
    report: &ProbabilityRebuildRunReportV1,
) -> anyhow::Result<()> {
    validate_report(report)?;
    if path.exists() {
        let bytes = fs::read(path).with_context(|| {
            format!(
                "failed to read probability rebuild report {}",
                path.display()
            )
        })?;
        let existing: ProbabilityRebuildRunReportV1 = serde_json::from_slice(&bytes)
            .with_context(|| format!("invalid probability rebuild report {}", path.display()))?;
        validate_report(&existing)?;
        ensure!(
            existing.identity_sha256 == report.identity_sha256,
            "probability rebuild report identity cannot change in place"
        );
    }
    trading_infra::storage::atomic_json::write_pretty_durable(path, report)
}

fn validate_report(report: &ProbabilityRebuildRunReportV1) -> anyhow::Result<()> {
    ensure!(
        report.schema_version == PROBABILITY_REBUILD_REPORT_SCHEMA_VERSION,
        "unsupported probability rebuild report schema `{}`",
        report.schema_version
    );
    ensure!(
        !report.identity_sha256.is_empty()
            && !report.source_sha256.is_empty()
            && report.generated_at_ms > 0,
        "probability rebuild report identity is invalid"
    );
    ensure!(
        !report.actionable,
        "probability rebuild report cannot be actionable"
    );
    Ok(())
}
