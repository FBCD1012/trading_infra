use std::{
    collections::{BTreeSet, HashSet},
    fs,
    path::Path,
};

use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{
    M4Dataset, M4DevelopmentTraining, M4FrozenBaselines, M4ProbabilityDiagnostics,
    M4ProbabilityMetrics, M4ProbabilityModel, M4ReliabilityBin, M4ScoredRow,
    m4_probability_diagnostics, predict_m4_probability, score_m4_matched_baselines,
    validate_m4_dataset, validate_m4_model,
};

pub const M4_TRAINING_REPORT_FILE: &str = "m4_training_report.json";
pub const M4_RELIABILITY_FILE: &str = "m4_reliability_bins.json";
pub const M4_CANDIDATE_FILE: &str = "m4_candidate.json";
const M4_REPORT_SCHEMA_VERSION: &str = "ten-minute-m4-training-report.v1";
const M4_CANDIDATE_SCHEMA_VERSION: &str = "ten-minute-m4-candidate.v1";
const M4_PREFLIGHT_SCHEMA_VERSION: &str = "ten-minute-m4-preflight-rejection.v1";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4ReleaseRequirements {
    pub max_phase_brier_regression: f64,
    pub max_abs_calibration_intercept: f64,
    pub min_calibration_slope: f64,
    pub max_calibration_slope: f64,
    pub min_high_confidence_events: f64,
    pub max_high_confidence_error_rate: f64,
    pub min_sessions: usize,
    pub min_volatility_regimes: usize,
}

impl Default for M4ReleaseRequirements {
    fn default() -> Self {
        Self {
            max_phase_brier_regression: 0.005,
            max_abs_calibration_intercept: 0.1,
            min_calibration_slope: 0.8,
            max_calibration_slope: 1.2,
            min_high_confidence_events: 50.0,
            max_high_confidence_error_rate: 0.20,
            min_sessions: 2,
            min_volatility_regimes: 2,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4TrainingReport {
    pub schema_version: String,
    pub report_sha256: String,
    pub source_dataset_sha256: String,
    pub development_dataset_sha256: String,
    pub selected_l2: f64,
    pub development_events: usize,
    pub holdout_events: usize,
    pub holdout_rows: usize,
    pub primary_baseline: String,
    pub m2_momentum_baseline: String,
    pub m3_v3_baseline: String,
    pub m4: M4ProbabilityDiagnostics,
    pub primary: M4ProbabilityDiagnostics,
    pub m2_momentum_composite: M4ProbabilityDiagnostics,
    pub v3_composite: M4ProbabilityDiagnostics,
    pub sessions: BTreeSet<String>,
    pub volatility_regimes: BTreeSet<String>,
    pub momentum_fallback_rows: usize,
    pub blockers: Vec<String>,
    pub candidate_created: bool,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4CandidateArtifact {
    pub schema_version: String,
    pub artifact_sha256: String,
    pub report_sha256: String,
    pub model: M4ProbabilityModel,
    pub validated_holdout_event_ids: Vec<String>,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4EvaluationOutput {
    pub report: M4TrainingReport,
    pub reliability_bins: Vec<M4ReliabilityBin>,
    pub candidate: Option<M4CandidateArtifact>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4PreflightRejection {
    pub schema_version: String,
    pub report_sha256: String,
    pub source_dataset_sha256: String,
    pub independent_events: usize,
    pub rows: usize,
    pub required_events: usize,
    pub blockers: Vec<String>,
    pub candidate_created: bool,
    pub actionable: bool,
}

pub fn evaluate_m4_holdout(
    dataset: &M4Dataset,
    training: &M4DevelopmentTraining,
    baselines: &M4FrozenBaselines,
    requirements: &M4ReleaseRequirements,
) -> anyhow::Result<M4EvaluationOutput> {
    validate_m4_dataset(dataset)?;
    validate_m4_model(&training.development_model)?;
    ensure!(
        training.development_model.dataset_sha256 == training.development_dataset_sha256,
        "M4 development model identity mismatch"
    );
    let ids = training
        .holdout_event_ids
        .iter()
        .map(String::as_str)
        .collect::<HashSet<_>>();
    let holdout = dataset
        .rows
        .iter()
        .filter(|row| ids.contains(row.event_cluster_id.as_str()))
        .cloned()
        .collect::<Vec<_>>();
    ensure!(!holdout.is_empty(), "M4 holdout rows are empty");
    ensure!(
        holdout
            .iter()
            .map(|row| row.event_cluster_id.as_str())
            .collect::<BTreeSet<_>>()
            .len()
            == training.holdout_event_ids.len(),
        "M4 holdout keys do not match sealed split"
    );

    let m4_scores = holdout
        .iter()
        .map(|row| {
            let prediction = predict_m4_probability(&training.development_model, row)?;
            Ok(scored(row, prediction.up_probability))
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    let baseline_scores = score_m4_matched_baselines(&holdout, baselines)?;
    ensure_matching_keys(&m4_scores, &baseline_scores.primary)?;
    ensure_matching_keys(&m4_scores, &baseline_scores.m2_momentum_composite)?;
    ensure_matching_keys(&m4_scores, &baseline_scores.v3_composite)?;

    let threshold = 0.70;
    let m4 = m4_probability_diagnostics(&m4_scores, threshold)?;
    let primary = m4_probability_diagnostics(&baseline_scores.primary, threshold)?;
    let m2_momentum_composite =
        m4_probability_diagnostics(&baseline_scores.m2_momentum_composite, threshold)?;
    let v3_composite = m4_probability_diagnostics(&baseline_scores.v3_composite, threshold)?;
    let sessions = holdout.iter().map(|row| row.session.clone()).collect();
    let volatility_regimes = holdout
        .iter()
        .map(|row| row.volatility_regime.clone())
        .collect();
    let blockers = m4_release_blockers(
        &m4.overall,
        &primary.overall,
        m4.m2.as_ref().context("M4 holdout has no M2 rows")?,
        primary
            .m2
            .as_ref()
            .context("primary holdout has no M2 rows")?,
        m4.m3.as_ref().context("M4 holdout has no M3 rows")?,
        primary
            .m3
            .as_ref()
            .context("primary holdout has no M3 rows")?,
        &sessions,
        &volatility_regimes,
        requirements,
    );
    let candidate_created = blockers.is_empty();
    let mut report = M4TrainingReport {
        schema_version: M4_REPORT_SCHEMA_VERSION.to_string(),
        report_sha256: String::new(),
        source_dataset_sha256: dataset.dataset_sha256.clone(),
        development_dataset_sha256: training.development_dataset_sha256.clone(),
        selected_l2: training.selected_l2,
        development_events: training.development_event_ids.len(),
        holdout_events: training.holdout_event_ids.len(),
        holdout_rows: holdout.len(),
        primary_baseline: format!(
            "M2:{};M3:{}",
            baselines.m2_z.model_version, baselines.m3_raw.model_version
        ),
        m2_momentum_baseline: baselines.m2_momentum.model_version.clone(),
        m3_v3_baseline: baselines.m3_v3.artifact_sha256.clone(),
        m4: m4.clone(),
        primary,
        m2_momentum_composite,
        v3_composite,
        sessions,
        volatility_regimes,
        momentum_fallback_rows: baseline_scores.momentum_fallback_rows,
        blockers,
        candidate_created,
        actionable: false,
    };
    report.report_sha256 = report_hash(&report)?;
    let candidate = if candidate_created {
        let mut candidate = M4CandidateArtifact {
            schema_version: M4_CANDIDATE_SCHEMA_VERSION.to_string(),
            artifact_sha256: String::new(),
            report_sha256: report.report_sha256.clone(),
            model: training.development_model.clone(),
            validated_holdout_event_ids: training.holdout_event_ids.clone(),
            actionable: false,
        };
        candidate.artifact_sha256 = candidate_hash(&candidate)?;
        Some(candidate)
    } else {
        None
    };
    let output = M4EvaluationOutput {
        report,
        reliability_bins: m4.reliability_bins,
        candidate,
    };
    validate_evaluation(&output)?;
    Ok(output)
}

pub fn persist_m4_evaluation(output_dir: &Path, output: &M4EvaluationOutput) -> anyhow::Result<()> {
    validate_evaluation(output)?;
    let report_path = output_dir.join(M4_TRAINING_REPORT_FILE);
    let reliability_path = output_dir.join(M4_RELIABILITY_FILE);
    let candidate_path = output_dir.join(M4_CANDIDATE_FILE);
    for path in [&report_path, &reliability_path, &candidate_path] {
        ensure!(
            !path.exists(),
            "refusing to overwrite M4 artifact {}",
            path.display()
        );
    }
    crate::storage::atomic_json::write_pretty_durable(&report_path, &output.report)?;
    crate::storage::atomic_json::write_pretty_durable(&reliability_path, &output.reliability_bins)?;
    if let Some(candidate) = &output.candidate {
        crate::storage::atomic_json::write_pretty_durable(&candidate_path, candidate)?;
    }
    Ok(())
}

pub fn persist_m4_preflight_rejection(
    output_dir: &Path,
    dataset: &M4Dataset,
    config: &super::M4TrainingConfig,
    blockers: Vec<String>,
) -> anyhow::Result<M4PreflightRejection> {
    validate_m4_dataset(dataset)?;
    ensure!(
        !blockers.is_empty(),
        "M4 preflight rejection has no blockers"
    );
    let report_path = output_dir.join(M4_TRAINING_REPORT_FILE);
    let candidate_path = output_dir.join(M4_CANDIDATE_FILE);
    ensure!(
        !report_path.exists() && !candidate_path.exists(),
        "refusing to overwrite an M4 report or candidate"
    );
    let mut report = M4PreflightRejection {
        schema_version: M4_PREFLIGHT_SCHEMA_VERSION.to_string(),
        report_sha256: String::new(),
        source_dataset_sha256: dataset.dataset_sha256.clone(),
        independent_events: dataset.independent_events,
        rows: dataset.rows.len(),
        required_events: config.holdout_events + config.initial_training_events + 1,
        blockers,
        candidate_created: false,
        actionable: false,
    };
    report.report_sha256 = preflight_hash(&report)?;
    crate::storage::atomic_json::write_pretty_durable(&report_path, &report)?;
    Ok(report)
}

pub fn load_m4_preflight_rejection(path: &Path) -> anyhow::Result<M4PreflightRejection> {
    let bytes = fs::read(path).with_context(|| format!("failed to read {}", path.display()))?;
    let report: M4PreflightRejection = serde_json::from_slice(&bytes)
        .with_context(|| format!("invalid M4 preflight report {}", path.display()))?;
    ensure!(
        report.schema_version == M4_PREFLIGHT_SCHEMA_VERSION
            && !report.actionable
            && !report.candidate_created
            && !report.blockers.is_empty()
            && report.report_sha256 == preflight_hash(&report)?,
        "M4 preflight report validation failed"
    );
    Ok(report)
}

pub fn load_m4_training_report(path: &Path) -> anyhow::Result<M4TrainingReport> {
    let bytes = fs::read(path).with_context(|| format!("failed to read {}", path.display()))?;
    let report: M4TrainingReport = serde_json::from_slice(&bytes)
        .with_context(|| format!("invalid M4 training report {}", path.display()))?;
    ensure!(
        report.schema_version == M4_REPORT_SCHEMA_VERSION
            && !report.actionable
            && report.report_sha256 == report_hash(&report)?,
        "M4 training report validation failed"
    );
    Ok(report)
}

fn validate_evaluation(output: &M4EvaluationOutput) -> anyhow::Result<()> {
    let report = &output.report;
    ensure!(
        report.schema_version == M4_REPORT_SCHEMA_VERSION,
        "unsupported M4 report schema"
    );
    ensure!(!report.actionable, "M4 report cannot be actionable");
    ensure!(
        report.report_sha256 == report_hash(report)?,
        "M4 report hash mismatch"
    );
    ensure!(
        output.reliability_bins.len() == 10,
        "M4 reliability bins must contain ten bins"
    );
    ensure!(
        report.candidate_created == output.candidate.is_some(),
        "M4 candidate state mismatch"
    );
    if let Some(candidate) = &output.candidate {
        ensure!(
            report.blockers.is_empty(),
            "blocked M4 report cannot create candidate"
        );
        ensure!(
            candidate.schema_version == M4_CANDIDATE_SCHEMA_VERSION,
            "unsupported M4 candidate schema"
        );
        ensure!(!candidate.actionable, "M4 candidate cannot be actionable");
        validate_m4_model(&candidate.model)?;
        ensure!(
            candidate.report_sha256 == report.report_sha256,
            "M4 candidate report mismatch"
        );
        ensure!(
            candidate.artifact_sha256 == candidate_hash(candidate)?,
            "M4 candidate hash mismatch"
        );
    } else {
        ensure!(
            !report.blockers.is_empty(),
            "unblocked M4 report must create a candidate"
        );
    }
    Ok(())
}

fn scored(row: &super::M4DatasetRow, up_probability: f64) -> M4ScoredRow {
    M4ScoredRow {
        event_cluster_id: row.event_cluster_id.clone(),
        phase: row.phase,
        observation_time_ms: row.observation_time_ms,
        target_settlement_ms: row.target_settlement_ms,
        up_probability,
        actual_up: row.actual_up,
        event_weight: row.event_weight,
        session: row.session.clone(),
        volatility_regime: row.volatility_regime.clone(),
    }
}

fn ensure_matching_keys(left: &[M4ScoredRow], right: &[M4ScoredRow]) -> anyhow::Result<()> {
    ensure!(
        left.len() == right.len(),
        "M4 matched baseline row count differs"
    );
    ensure!(
        left.iter().zip(right).all(|(left, right)| {
            left.event_cluster_id == right.event_cluster_id
                && left.phase == right.phase
                && left.observation_time_ms == right.observation_time_ms
                && left.target_settlement_ms == right.target_settlement_ms
                && left.actual_up == right.actual_up
                && left.event_weight == right.event_weight
        }),
        "M4 matched baseline keys differ"
    );
    Ok(())
}

fn report_hash(report: &M4TrainingReport) -> anyhow::Result<String> {
    let mut unsigned = report.clone();
    unsigned.report_sha256.clear();
    Ok(format!(
        "sha256:{:x}",
        Sha256::digest(serde_json::to_vec(&unsigned)?)
    ))
}

fn candidate_hash(candidate: &M4CandidateArtifact) -> anyhow::Result<String> {
    let mut unsigned = candidate.clone();
    unsigned.artifact_sha256.clear();
    Ok(format!(
        "sha256:{:x}",
        Sha256::digest(serde_json::to_vec(&unsigned)?)
    ))
}

fn preflight_hash(report: &M4PreflightRejection) -> anyhow::Result<String> {
    let mut unsigned = report.clone();
    unsigned.report_sha256.clear();
    Ok(format!(
        "sha256:{:x}",
        Sha256::digest(serde_json::to_vec(&unsigned)?)
    ))
}

#[allow(clippy::too_many_arguments)]
pub fn m4_release_blockers(
    m4: &M4ProbabilityMetrics,
    primary: &M4ProbabilityMetrics,
    m4_m2: &M4ProbabilityMetrics,
    primary_m2: &M4ProbabilityMetrics,
    m4_m3: &M4ProbabilityMetrics,
    primary_m3: &M4ProbabilityMetrics,
    sessions: &BTreeSet<String>,
    volatility_regimes: &BTreeSet<String>,
    requirements: &M4ReleaseRequirements,
) -> Vec<String> {
    let mut blockers = Vec::new();
    if m4.brier >= primary.brier {
        blockers.push("holdout_brier_not_better_than_primary".to_string());
    }
    if m4.log_loss >= primary.log_loss {
        blockers.push("holdout_log_loss_not_better_than_primary".to_string());
    }
    if m4.ece > primary.ece {
        blockers.push("holdout_ece_worse_than_primary".to_string());
    }
    if m4_m2.brier - primary_m2.brier > requirements.max_phase_brier_regression {
        blockers.push("m2_phase_brier_regression_gt_0_005".to_string());
    }
    if m4_m3.brier - primary_m3.brier > requirements.max_phase_brier_regression {
        blockers.push("m3_phase_brier_regression_gt_0_005".to_string());
    }
    if m4.calibration_intercept.abs() > requirements.max_abs_calibration_intercept {
        blockers.push("calibration_intercept_out_of_range".to_string());
    }
    if !(requirements.min_calibration_slope..=requirements.max_calibration_slope)
        .contains(&m4.calibration_slope)
    {
        blockers.push("calibration_slope_out_of_range".to_string());
    }
    if m4.high_confidence_event_weight < requirements.min_high_confidence_events {
        blockers.push("high_confidence_events_lt_50".to_string());
    }
    if m4
        .high_confidence_error_rate
        .is_none_or(|rate| rate > requirements.max_high_confidence_error_rate)
    {
        blockers.push("high_confidence_error_rate_gt_0_20".to_string());
    }
    if sessions.len() < requirements.min_sessions {
        blockers.push("session_coverage_lt_2".to_string());
    }
    if volatility_regimes.len() < requirements.min_volatility_regimes {
        blockers.push("volatility_coverage_lt_2".to_string());
    }
    blockers
}
