use std::{collections::BTreeSet, fs, path::Path};

use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{
    PathRiskDataset, PathRiskDatasetManifest, PathRiskPhase, PathRiskTrainingConfig,
    PathRiskTrainingOutput, chronological_window_split, persist_path_risk_artifact_atomic,
    predict_path_distribution, train_path_risk_model,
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
pub struct PathRiskL2PairwiseDifference {
    pub left_candidate_id: String,
    pub right_candidate_id: String,
    pub phase: PathRiskPhase,
    pub holdout_rows: usize,
    pub mean_absolute_excursion_quantile_difference_bps: f64,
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
    pub pairwise_differences: Vec<PathRiskL2PairwiseDifference>,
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
    let pairwise_differences = pairwise_differences(dataset, base_config, &candidates)?;
    let sweep_id = digest_id(&serde_json::json!({
        "schema_version": PATH_RISK_L2_SWEEP_SCHEMA_VERSION,
        "source_identity_sha256": source_identity_sha256,
        "dataset_cutoff_ms": dataset_cutoff_ms,
        "l2_values": l2_values,
        "candidate_ids": candidates.iter().map(|candidate| &candidate.candidate_id).collect::<Vec<_>>(),
        "pairwise_differences": pairwise_differences,
    }))?;
    Ok(PathRiskL2SweepOutput {
        schema_version: PATH_RISK_L2_SWEEP_SCHEMA_VERSION.into(),
        sweep_id,
        source_identity_sha256,
        dataset_cutoff_ms,
        l2_values: l2_values.to_vec(),
        candidates,
        pairwise_differences,
        actionable: false,
    })
}

pub fn persist_path_risk_l2_sweep_atomic(
    output_dir: &Path,
    manifest: &PathRiskDatasetManifest,
    output: &PathRiskL2SweepOutput,
) -> anyhow::Result<()> {
    ensure!(
        output.schema_version == PATH_RISK_L2_SWEEP_SCHEMA_VERSION && !output.actionable,
        "unsupported or actionable PathRisk L2 sweep"
    );
    ensure!(
        !output_dir.exists(),
        "PathRisk L2 sweep output already exists: {}",
        output_dir.display()
    );
    let parent = output_dir.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let file_name = output_dir
        .file_name()
        .and_then(|value| value.to_str())
        .context("PathRisk L2 sweep output directory name is invalid")?;
    let temporary = parent.join(format!(".{file_name}.tmp-{}", std::process::id()));
    ensure!(
        !temporary.exists(),
        "PathRisk L2 sweep temporary directory already exists"
    );
    fs::create_dir(&temporary)?;
    let result = (|| {
        for candidate in &output.candidates {
            ensure!(
                !candidate.actionable
                    && !candidate.output.model.actionable
                    && !candidate.output.report.actionable,
                "PathRisk L2 candidate must be non-actionable"
            );
            let candidate_dir = temporary.join(l2_slug(candidate.l2));
            persist_path_risk_artifact_atomic(
                &candidate_dir.join("path_risk_v1.json"),
                &candidate.output,
            )?;
        }
        write_new_json(&temporary.join("dataset_manifest_v1.json"), manifest)?;
        write_new_json(&temporary.join("l2_sweep_report_v1.json"), output)?;
        fs::rename(&temporary, output_dir)?;
        anyhow::Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&temporary);
    }
    result
}

fn pairwise_differences(
    dataset: &PathRiskDataset,
    config: &PathRiskTrainingConfig,
    candidates: &[PathRiskL2Candidate],
) -> anyhow::Result<Vec<PathRiskL2PairwiseDifference>> {
    let unique_windows = dataset
        .rows
        .iter()
        .map(|row| (row.window_id.clone(), row.target_settlement_ms))
        .collect::<BTreeSet<_>>();
    let training_count = (unique_windows.len() * 3 / 5).max(config.min_windows_per_phase);
    let selection_count = (unique_windows.len() / 5).max(1);
    let split = chronological_window_split(
        &dataset.rows,
        training_count,
        selection_count,
        config.embargo_windows,
    )?;
    let mut comparisons = Vec::new();
    for left_index in 0..candidates.len() {
        for right in &candidates[left_index + 1..] {
            let left = &candidates[left_index];
            for phase in PathRiskPhase::ALL {
                let rows = dataset
                    .rows
                    .iter()
                    .filter(|row| {
                        row.phase == phase && split.holdout_windows.contains(&row.window_id)
                    })
                    .collect::<Vec<_>>();
                ensure!(!rows.is_empty(), "PathRisk L2 holdout phase is empty");
                let mut total = 0.0;
                let mut values = 0_usize;
                for row in &rows {
                    let left_prediction =
                        predict_path_distribution(&left.output.model, phase, &row.feature_values)?;
                    let right_prediction =
                        predict_path_distribution(&right.output.model, phase, &row.feature_values)?;
                    let left_values = excursion_quantiles(&left_prediction);
                    let right_values = excursion_quantiles(&right_prediction);
                    for (left_value, right_value) in left_values.iter().zip(right_values) {
                        total += (left_value - right_value).abs();
                        values += 1;
                    }
                }
                comparisons.push(PathRiskL2PairwiseDifference {
                    left_candidate_id: left.candidate_id.clone(),
                    right_candidate_id: right.candidate_id.clone(),
                    phase,
                    holdout_rows: rows.len(),
                    mean_absolute_excursion_quantile_difference_bps: total / values as f64,
                    actionable: false,
                });
            }
        }
    }
    Ok(comparisons)
}

fn excursion_quantiles(prediction: &super::PathDistributionPrediction) -> [f64; 6] {
    [
        prediction.upper_excursion.p50,
        prediction.upper_excursion.p80,
        prediction.upper_excursion.p95,
        prediction.lower_excursion.p50,
        prediction.lower_excursion.p80,
        prediction.lower_excursion.p95,
    ]
}

fn l2_slug(l2: f64) -> String {
    let mut value = format!("{l2:.12}");
    while value.ends_with('0') {
        value.pop();
    }
    if value.ends_with('.') {
        value.push('0');
    }
    format!("l2_{}", value.replace('.', "_"))
}

fn write_new_json<T: Serialize>(path: &Path, value: &T) -> anyhow::Result<()> {
    ensure!(
        !path.exists(),
        "PathRisk L2 output already exists: {}",
        path.display()
    );
    fs::write(path, serde_json::to_vec_pretty(value)?)?;
    Ok(())
}

fn digest_id<T: Serialize>(value: &T) -> anyhow::Result<String> {
    Ok(format!(
        "sha256:{:x}",
        Sha256::digest(serde_json::to_vec(value)?)
    ))
}
