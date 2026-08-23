use super::*;

pub fn persist_path_risk_structural_sweep_atomic(
    output_dir: &Path,
    manifest: &PathRiskDatasetManifest,
    output: &PathRiskStructuralSweepOutput,
) -> anyhow::Result<()> {
    ensure!(
        output.schema_version == PATH_RISK_STRUCTURAL_SWEEP_SCHEMA_VERSION && !output.actionable,
        "unsupported or actionable PathRisk structural sweep"
    );
    publish_new_directory(
        output_dir,
        "PathRisk structural sweep",
        "PathRisk structural",
        |temporary| {
            for candidate in &output.candidates {
                ensure!(
                    !candidate.actionable && !candidate.model.actionable,
                    "PathRisk structural candidate must be non-actionable"
                );
                let candidate_dir = temporary.join(candidate.kind.artifact_slug());
                fs::create_dir(&candidate_dir)?;
                write_new_structural_json(
                    &candidate_dir.join("path_risk_structural_v1.json"),
                    candidate,
                )?;
            }
            write_new_structural_json(&temporary.join("dataset_manifest_v1.json"), manifest)?;
            write_new_structural_json(&temporary.join("structural_sweep_report_v1.json"), output)?;
            Ok(())
        },
    )
}

pub fn load_path_risk_structural_candidate(
    path: &Path,
) -> anyhow::Result<PathRiskStructuralCandidateOutput> {
    let bytes = fs::read(path).with_context(|| format!("failed to read {}", path.display()))?;
    let candidate = serde_json::from_slice::<PathRiskStructuralCandidateOutput>(&bytes)
        .with_context(|| format!("invalid PathRisk structural candidate {}", path.display()))?;
    ensure!(
        candidate.recipe.kind == candidate.kind
            && candidate.recipe.transformed_feature_names
                == candidate.kind.transformed_feature_names(),
        "PathRisk structural candidate recipe mismatch"
    );
    ensure!(
        candidate.source_identity_sha256 == candidate.model.source_identity_sha256
            && candidate.training_cutoff_ms == candidate.model.training_cutoff_ms
            && !candidate.actionable,
        "PathRisk structural candidate identity mismatch"
    );
    validate_path_risk_model(&candidate.model)?;
    Ok(candidate)
}

pub(super) fn write_new_structural_json<T: Serialize>(
    path: &Path,
    value: &T,
) -> anyhow::Result<()> {
    ensure!(
        !path.exists(),
        "PathRisk structural output already exists: {}",
        path.display()
    );
    atomic_json::write_pretty_new(path, value)
}

pub(super) fn content_identity(value: &impl Serialize) -> anyhow::Result<String> {
    let bytes = serde_json::to_vec(value)?;
    Ok(sha256_prefixed(&bytes))
}
