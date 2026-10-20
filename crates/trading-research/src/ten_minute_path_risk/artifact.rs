use std::path::Path;

use anyhow::{ensure, Context};
use trading_infra::storage::atomic_json;

use super::{validate_path_risk_model, PathRiskTrainingOutput};

pub fn persist_path_risk_artifact_atomic(
    path: &Path,
    output: &PathRiskTrainingOutput,
) -> anyhow::Result<()> {
    ensure!(
        !path.exists(),
        "PathRisk artifact already exists: {}",
        path.display()
    );
    validate_output(output)?;
    atomic_json::write_pretty_new(path, output)
        .with_context(|| format!("failed to create PathRisk artifact {}", path.display()))
}

pub fn load_path_risk_artifact(path: &Path) -> anyhow::Result<PathRiskTrainingOutput> {
    let output = atomic_json::read::<PathRiskTrainingOutput>(path)
        .with_context(|| format!("invalid PathRisk artifact {}", path.display()))?;
    validate_output(&output)?;
    Ok(output)
}

fn validate_output(output: &PathRiskTrainingOutput) -> anyhow::Result<()> {
    ensure!(
        output.artifact_id == output.report.artifact_id,
        "PathRisk artifact/report identity mismatch"
    );
    ensure!(
        output.model.source_identity_sha256 == output.report.source_identity_sha256,
        "PathRisk model/report source mismatch"
    );
    ensure!(
        output.model.training_cutoff_ms == output.report.training_cutoff_ms,
        "PathRisk model/report cutoff mismatch"
    );
    ensure!(
        output.model.state == output.report.state
            && output.model.blockers == output.report.blockers
            && !output.report.actionable,
        "PathRisk model/report state mismatch"
    );
    validate_path_risk_model(&output.model)
}
