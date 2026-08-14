use std::{fs, path::Path};

use anyhow::{Context, ensure};

use super::{PathRiskTrainingOutput, validate_path_risk_model};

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
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    let temp = path.with_extension(format!("tmp-{}", std::process::id()));
    let bytes = serde_json::to_vec_pretty(output)?;
    fs::write(&temp, bytes).with_context(|| format!("failed to write {}", temp.display()))?;
    fs::rename(&temp, path).with_context(|| format!("failed to replace {}", path.display()))?;
    Ok(())
}

pub fn load_path_risk_artifact(path: &Path) -> anyhow::Result<PathRiskTrainingOutput> {
    let bytes = fs::read(path).with_context(|| format!("failed to read {}", path.display()))?;
    let output = serde_json::from_slice::<PathRiskTrainingOutput>(&bytes)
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
