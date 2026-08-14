use std::collections::BTreeSet;

use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{
    PathRiskDataset, PathRiskTrainingConfig, PathRiskTrainingOutput, train_path_risk_model,
};

pub const PATH_RISK_L2_SWEEP_SCHEMA_VERSION: &str = "ten-minute-path-risk-l2-sweep.v1";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathRiskL2Candidate {
    pub candidate_id: String,
    pub l2: f64,
    pub output: PathRiskTrainingOutput,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathRiskL2SweepOutput {
    pub schema_version: String,
    pub sweep_id: String,
    pub source_identity_sha256: String,
    pub dataset_cutoff_ms: i64,
    pub l2_values: Vec<f64>,
    pub candidates: Vec<PathRiskL2Candidate>,
    pub actionable: bool,
}

pub fn train_path_risk_l2_sweep(
    dataset: &PathRiskDataset,
    l2_values: &[f64],
    base_config: &PathRiskTrainingConfig,
) -> anyhow::Result<PathRiskL2SweepOutput> {
    ensure!(!l2_values.is_empty(), "PathRisk L2 sweep is empty");
    let mut seen = BTreeSet::new();
    for l2 in l2_values {
        ensure!(
            l2.is_finite() && *l2 > 0.0,
            "PathRisk sweep L2 must be finite and positive"
        );
        ensure!(
            seen.insert(l2.to_bits()),
            "PathRisk sweep contains duplicate L2 values"
        );
    }
    let dataset_cutoff_ms = dataset
        .manifest
        .dataset_cutoff_ms
        .context("PathRisk L2 sweep dataset cutoff is missing")?;
    let mut candidates = Vec::with_capacity(l2_values.len());
    for l2 in l2_values {
        let mut config = base_config.clone();
        config.l2_grid = vec![*l2];
        let output = train_path_risk_model(dataset, &config)?;
        let candidate_id = digest_id(&serde_json::json!({
            "schema_version": PATH_RISK_L2_SWEEP_SCHEMA_VERSION,
            "l2": l2,
            "artifact_id": output.artifact_id,
        }))?;
        candidates.push(PathRiskL2Candidate {
            candidate_id,
            l2: *l2,
            output,
            actionable: false,
        });
    }
    let source_identity_sha256 = candidates
        .first()
        .context("PathRisk L2 sweep produced no candidates")?
        .output
        .model
        .source_identity_sha256
        .clone();
    ensure!(
        candidates.iter().all(|candidate| {
            candidate.output.model.source_identity_sha256 == source_identity_sha256
                && candidate.output.model.training_cutoff_ms == dataset_cutoff_ms
                && !candidate.actionable
                && !candidate.output.model.actionable
                && !candidate.output.report.actionable
        }),
        "PathRisk L2 candidates do not share one non-actionable dataset identity"
    );
    let sweep_id = digest_id(&serde_json::json!({
        "schema_version": PATH_RISK_L2_SWEEP_SCHEMA_VERSION,
        "source_identity_sha256": source_identity_sha256,
        "dataset_cutoff_ms": dataset_cutoff_ms,
        "l2_values": l2_values,
        "candidate_ids": candidates.iter().map(|candidate| &candidate.candidate_id).collect::<Vec<_>>(),
    }))?;
    Ok(PathRiskL2SweepOutput {
        schema_version: PATH_RISK_L2_SWEEP_SCHEMA_VERSION.into(),
        sweep_id,
        source_identity_sha256,
        dataset_cutoff_ms,
        l2_values: l2_values.to_vec(),
        candidates,
        actionable: false,
    })
}

fn digest_id<T: Serialize>(value: &T) -> anyhow::Result<String> {
    Ok(format!(
        "sha256:{:x}",
        Sha256::digest(serde_json::to_vec(value)?)
    ))
}
