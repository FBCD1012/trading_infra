use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, OpenOptions},
    io::{BufWriter, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, ensure};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{
    M2Candidate, M2FutureEvent, M2ProbabilityMetrics, load_m2_future_state, m2_probability_metrics,
};

pub const M3_V3_CALIBRATION_SCHEMA_VERSION: &str = "ten-minute-m3-calibration.v3";
pub const M3_V3_1_CALIBRATION_SCHEMA_VERSION: &str = "ten-minute-m3-calibration.v3.1";
pub const M3_V3_1_CANDIDATE_FILE: &str = "m3_calibration_v3_1_candidate.json";
pub const M3_V3_1_TRAINING_REPORT_FILE: &str = "m3_calibration_v3_1_training_report.json";
pub const M3_V3_CANDIDATE_FILE: &str = "m3_calibration_v3_candidate.json";
pub const M3_V3_TRAINING_REPORT_FILE: &str = "m3_calibration_v3_training_report.json";
pub const M3_V3_FUTURE_IDENTITY_FILE: &str = "m3_calibration_v3_identity.json";
pub const M3_V3_FUTURE_EVENTS_FILE: &str = "m3_calibration_v3_events.csv";
pub const M3_V3_FUTURE_STATE_FILE: &str = "m3_calibration_v3_state.json";
pub const M3_V3_FUTURE_REPORT_FILE: &str = "m3_calibration_v3_report.json";
pub const M3_V3_FUTURE_LOCK_FILE: &str = "m3_calibration_v3_state.lock";
const M3_V3_FUTURE_SCHEMA_VERSION: &str = "ten-minute-m3-calibration-future-oos.v3";
const M3_V3_EVENT_HEADER: &str = "event_cluster_id,model_version,observation_time_ms,target_settlement_ms,raw_up_probability,calibrated_up_probability,actual_up,session,volatility_regime,actionable";

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct M3V3CalibrationParameters {
    pub intercept: f64,
    pub slope: f64,
    pub input_clip: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M3V3CalibrationArtifact {
    pub schema_version: String,
    pub artifact_sha256: String,
    pub source_identity_sha256: String,
    pub source_candidate: String,
    pub source_model_version: String,
    pub frozen_cutoff_ms: i64,
    pub development_events: usize,
    pub parameters: M3V3CalibrationParameters,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M3V31BetaParameters {
    pub intercept: f64,
    pub alpha: f64,
    pub beta: f64,
    pub input_clip: f64,
    pub l2_penalty: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M3V31PiecewiseParameters {
    pub knots: Vec<f64>,
    pub values: Vec<f64>,
    pub input_clip: f64,
    pub prior_strength: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "method", rename_all = "snake_case")]
pub enum M3V31CalibrationMethod {
    Identity { input_clip: f64 },
    Platt(M3V3CalibrationParameters),
    Beta(M3V31BetaParameters),
    MonotonePiecewise(M3V31PiecewiseParameters),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "method", rename_all = "snake_case")]
pub enum M3V31MethodSpec {
    Identity,
    Platt { slope_l2_penalty: f64 },
    Beta { l2_penalty: f64 },
    MonotonePiecewise { prior_strength: f64 },
}

impl M3V31MethodSpec {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Identity => "identity",
            Self::Platt { .. } => "platt",
            Self::Beta { .. } => "beta",
            Self::MonotonePiecewise { .. } => "monotone_piecewise",
        }
    }
}

impl M3V31CalibrationMethod {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Identity { .. } => "identity",
            Self::Platt(_) => "platt",
            Self::Beta(_) => "beta",
            Self::MonotonePiecewise(_) => "monotone_piecewise",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M3V31CalibrationArtifact {
    pub schema_version: String,
    pub artifact_sha256: String,
    pub source_identity_sha256: String,
    pub source_candidate: String,
    pub source_model_version: String,
    pub frozen_cutoff_ms: i64,
    pub development_events: usize,
    pub nested_config_sha256: String,
    pub selected_method: M3V31CalibrationMethod,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M3V31NestedConfig {
    pub frozen_cutoff_ms: i64,
    pub min_events: usize,
    pub outer_initial_training_events: usize,
    pub outer_fold_events: usize,
    pub inner_initial_training_events: usize,
    pub inner_fold_events: usize,
    pub high_confidence_threshold: f64,
    pub input_clip: f64,
    pub max_ece_regression: f64,
    pub min_selected_fitted_outer_folds: usize,
    pub method_specs: Vec<M3V31MethodSpec>,
}

impl Default for M3V31NestedConfig {
    fn default() -> Self {
        Self {
            frozen_cutoff_ms: i64::MAX,
            min_events: 300,
            outer_initial_training_events: 240,
            outer_fold_events: 40,
            inner_initial_training_events: 120,
            inner_fold_events: 40,
            high_confidence_threshold: 0.70,
            input_clip: 1e-6,
            max_ece_regression: 0.0,
            min_selected_fitted_outer_folds: 2,
            method_specs: vec![
                M3V31MethodSpec::Identity,
                M3V31MethodSpec::Platt {
                    slope_l2_penalty: 1e-3,
                },
                M3V31MethodSpec::Beta { l2_penalty: 0.1 },
                M3V31MethodSpec::MonotonePiecewise {
                    prior_strength: 20.0,
                },
                M3V31MethodSpec::MonotonePiecewise {
                    prior_strength: 40.0,
                },
                M3V31MethodSpec::MonotonePiecewise {
                    prior_strength: 80.0,
                },
            ],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M3V31CandidateEvaluation {
    pub spec: M3V31MethodSpec,
    pub metrics: M2ProbabilityMetrics,
    pub eligible: bool,
    pub blockers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M3V31OuterFold {
    pub train_events: usize,
    pub validation_events: usize,
    pub train_through_ms: i64,
    pub validation_start_ms: i64,
    pub validation_end_ms: i64,
    pub selected_spec: M3V31MethodSpec,
    pub selected_method_name: String,
    pub inner_candidates: Vec<M3V31CandidateEvaluation>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M3V31ReliabilityBin {
    pub lower: f64,
    pub upper: f64,
    pub events: usize,
    pub mean_prediction: f64,
    pub actual_up_rate: f64,
    pub absolute_gap: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M3V31NestedTrainingReport {
    pub schema_version: String,
    pub source_identity_sha256: String,
    pub source_model_version: String,
    pub frozen_cutoff_ms: i64,
    pub development_events: usize,
    pub outer_oof_events: usize,
    pub folds: Vec<M3V31OuterFold>,
    pub raw_outer_metrics: M2ProbabilityMetrics,
    pub challenger_outer_metrics: M2ProbabilityMetrics,
    pub raw_outer_reliability: Vec<M3V31ReliabilityBin>,
    pub challenger_outer_reliability: Vec<M3V31ReliabilityBin>,
    pub selected_final_spec: M3V31MethodSpec,
    pub final_candidates: Vec<M3V31CandidateEvaluation>,
    pub selected_fitted_outer_folds: usize,
    pub accepted: bool,
    pub blockers: Vec<String>,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct M3V31NestedFitOutput {
    pub artifact: Option<M3V31CalibrationArtifact>,
    pub report: M3V31NestedTrainingReport,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M3V3FitConfig {
    pub frozen_cutoff_ms: i64,
    pub min_events: usize,
    pub min_training_events: usize,
    pub fold_events: usize,
    pub high_confidence_threshold: f64,
    pub input_clip: f64,
    pub slope_l2_penalty: f64,
}

impl Default for M3V3FitConfig {
    fn default() -> Self {
        Self {
            frozen_cutoff_ms: i64::MAX,
            min_events: 120,
            min_training_events: 80,
            fold_events: 40,
            high_confidence_threshold: 0.70,
            input_clip: 1e-6,
            slope_l2_penalty: 1e-3,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M3V3OofFold {
    pub train_events: usize,
    pub validation_events: usize,
    pub train_through_ms: i64,
    pub validation_start_ms: i64,
    pub validation_end_ms: i64,
    pub parameters: M3V3CalibrationParameters,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M3V3TrainingReport {
    pub schema_version: String,
    pub source_identity_sha256: String,
    pub source_model_version: String,
    pub frozen_cutoff_ms: i64,
    pub development_events: usize,
    pub oof_events: usize,
    pub folds: Vec<M3V3OofFold>,
    pub raw_oof_metrics: M2ProbabilityMetrics,
    pub calibrated_oof_metrics: M2ProbabilityMetrics,
    pub final_parameters: M3V3CalibrationParameters,
    pub accepted: bool,
    pub blockers: Vec<String>,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct M3V3FitOutput {
    pub artifact: Option<M3V3CalibrationArtifact>,
    pub report: M3V3TrainingReport,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M3V3FutureRequirements {
    pub initial_checkpoint_events: usize,
    pub min_events: usize,
    pub min_sessions: usize,
    pub min_volatility_regimes: usize,
    pub min_high_confidence_events: usize,
    pub max_high_confidence_error_rate: f64,
    pub high_confidence_threshold: f64,
    pub bootstrap_samples: usize,
    pub bootstrap_block_events: usize,
    pub min_slice_events: usize,
    pub max_slice_brier_regression: f64,
}

impl Default for M3V3FutureRequirements {
    fn default() -> Self {
        Self {
            initial_checkpoint_events: 200,
            min_events: 1_000,
            min_sessions: 2,
            min_volatility_regimes: 2,
            min_high_confidence_events: 50,
            max_high_confidence_error_rate: 0.20,
            high_confidence_threshold: 0.70,
            bootstrap_samples: 2_000,
            bootstrap_block_events: 12,
            min_slice_events: 30,
            max_slice_brier_regression: 0.01,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M3V3FutureIdentity {
    pub schema_version: String,
    pub identity_sha256: String,
    pub source_v2_dir: PathBuf,
    pub source_identity_sha256: String,
    pub source_model_version: String,
    pub calibrator: M3V3CalibrationArtifact,
    pub frozen_cutoff_ms: i64,
    pub requirements: M3V3FutureRequirements,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M3V3FutureEvent {
    pub event_cluster_id: String,
    pub model_version: String,
    pub observation_time_ms: i64,
    pub target_settlement_ms: i64,
    pub raw_up_probability: f64,
    pub calibrated_up_probability: f64,
    pub actual_up: bool,
    pub session: String,
    pub volatility_regime: String,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M3V3FutureState {
    pub schema_version: String,
    pub identity: M3V3FutureIdentity,
    pub events: Vec<M3V3FutureEvent>,
    pub actionable: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum M3V3FutureReadiness {
    WaitingFutureSamples,
    Accumulating,
    InitialCheckpoint,
    ResearchValidated,
    ResearchRejected,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct M3V3FutureInterval {
    pub lower: f64,
    pub upper: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct M3V3FutureGateEvidence {
    pub events: usize,
    pub raw_brier: f64,
    pub calibrated_brier: f64,
    pub raw_log_loss: f64,
    pub calibrated_log_loss: f64,
    pub raw_ece: f64,
    pub calibrated_ece: f64,
    pub brier_improvement_ci95: (f64, f64),
    pub log_loss_improvement_ci95: (f64, f64),
    pub calibration_intercept: f64,
    pub calibration_slope: f64,
    pub high_confidence_events: usize,
    pub high_confidence_error_rate: Option<f64>,
    pub sessions: usize,
    pub volatility_regimes: usize,
    pub max_session_brier_regression: f64,
    pub max_volatility_brier_regression: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M3V3FutureReport {
    pub schema_version: String,
    pub identity_sha256: String,
    pub generated_at_ms: i64,
    pub events: usize,
    pub raw_metrics: Option<M2ProbabilityMetrics>,
    pub calibrated_metrics: Option<M2ProbabilityMetrics>,
    pub brier_improvement: Option<f64>,
    pub log_loss_improvement: Option<f64>,
    pub brier_improvement_ci95: Option<M3V3FutureInterval>,
    pub log_loss_improvement_ci95: Option<M3V3FutureInterval>,
    pub session_counts: BTreeMap<String, usize>,
    pub volatility_counts: BTreeMap<String, usize>,
    pub initial_checkpoint_reached: bool,
    pub readiness: M3V3FutureReadiness,
    pub blockers: Vec<String>,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct M3V3FutureUpdateResult {
    pub added_events: usize,
    pub state: M3V3FutureState,
    pub report: M3V3FutureReport,
}

pub fn calibrate_m3_probability(
    parameters: &M3V3CalibrationParameters,
    raw_up_probability: f64,
) -> anyhow::Result<f64> {
    validate_parameters(parameters)?;
    ensure!(
        raw_up_probability.is_finite() && (0.0..=1.0).contains(&raw_up_probability),
        "M3 v3 raw probability is invalid"
    );
    let probability = raw_up_probability.clamp(parameters.input_clip, 1.0 - parameters.input_clip);
    let logit = (probability / (1.0 - probability)).ln();
    let calibrated = sigmoid(parameters.intercept + parameters.slope * logit);
    ensure!(
        calibrated.is_finite() && (0.0..1.0).contains(&calibrated),
        "M3 v3 calibrated probability is invalid"
    );
    Ok(calibrated)
}

pub fn calibrate_m3_v3_1_probability(
    method: &M3V31CalibrationMethod,
    raw_up_probability: f64,
) -> anyhow::Result<f64> {
    validate_m3_v3_1_method(method)?;
    ensure!(
        raw_up_probability.is_finite() && (0.0..=1.0).contains(&raw_up_probability),
        "M3 v3.1 raw probability is invalid"
    );
    let calibrated = match method {
        M3V31CalibrationMethod::Identity { input_clip } => {
            raw_up_probability.clamp(*input_clip, 1.0 - *input_clip)
        }
        M3V31CalibrationMethod::Platt(parameters) => {
            calibrate_m3_probability(parameters, raw_up_probability)?
        }
        M3V31CalibrationMethod::Beta(parameters) => {
            let probability =
                raw_up_probability.clamp(parameters.input_clip, 1.0 - parameters.input_clip);
            sigmoid(
                parameters.intercept + parameters.alpha * probability.ln()
                    - parameters.beta * (1.0 - probability).ln(),
            )
        }
        M3V31CalibrationMethod::MonotonePiecewise(parameters) => {
            let probability =
                raw_up_probability.clamp(parameters.input_clip, 1.0 - parameters.input_clip);
            piecewise_interpolate(parameters, probability)
        }
    };
    ensure!(
        calibrated.is_finite() && (0.0..1.0).contains(&calibrated),
        "M3 v3.1 calibrated probability is invalid"
    );
    Ok(calibrated)
}

pub fn freeze_m3_v3_1_calibration_artifact(
    source_identity_sha256: &str,
    source_model_version: &str,
    frozen_cutoff_ms: i64,
    development_events: usize,
    selected_method: M3V31CalibrationMethod,
    nested_config_sha256: &str,
) -> anyhow::Result<M3V31CalibrationArtifact> {
    ensure!(
        !source_identity_sha256.is_empty(),
        "M3 v3.1 source identity is empty"
    );
    ensure!(
        !source_model_version.is_empty(),
        "M3 v3.1 source model is empty"
    );
    ensure!(frozen_cutoff_ms > 0, "M3 v3.1 cutoff is invalid");
    ensure!(
        development_events > 0,
        "M3 v3.1 development cohort is empty"
    );
    ensure!(
        !nested_config_sha256.is_empty(),
        "M3 v3.1 nested config hash is empty"
    );
    validate_m3_v3_1_method(&selected_method)?;
    let mut artifact = M3V31CalibrationArtifact {
        schema_version: M3_V3_1_CALIBRATION_SCHEMA_VERSION.to_string(),
        artifact_sha256: String::new(),
        source_identity_sha256: source_identity_sha256.to_string(),
        source_candidate: "m3_distance_shadow.v2".to_string(),
        source_model_version: source_model_version.to_string(),
        frozen_cutoff_ms,
        development_events,
        nested_config_sha256: nested_config_sha256.to_string(),
        selected_method,
        actionable: false,
    };
    artifact.artifact_sha256 = m3_v3_1_artifact_hash(&artifact)?;
    validate_m3_v3_1_calibration_artifact(&artifact)?;
    Ok(artifact)
}

pub fn fit_m3_v3_1_method(
    events: &[M2FutureEvent],
    spec: &M3V31MethodSpec,
    input_clip: f64,
) -> anyhow::Result<M3V31CalibrationMethod> {
    validate_probability_clip(input_clip)?;
    ensure!(
        events.len() >= 2,
        "M3 v3.1 fit requires at least two events"
    );
    ensure!(
        events.iter().all(|event| {
            event.candidate == M2Candidate::M3DistanceShadow
                && !event.actionable
                && event.up_probability.is_finite()
                && (0.0..=1.0).contains(&event.up_probability)
        }),
        "M3 v3.1 fit event is invalid"
    );
    let method = match spec {
        M3V31MethodSpec::Identity => M3V31CalibrationMethod::Identity { input_clip },
        M3V31MethodSpec::Platt { slope_l2_penalty } => {
            ensure!(
                slope_l2_penalty.is_finite() && *slope_l2_penalty >= 0.0,
                "M3 v3.1 Platt penalty is invalid"
            );
            let config = M3V3FitConfig {
                input_clip,
                slope_l2_penalty: *slope_l2_penalty,
                ..M3V3FitConfig::default()
            };
            M3V31CalibrationMethod::Platt(fit_parameters(events, &config)?)
        }
        M3V31MethodSpec::Beta { l2_penalty } => {
            M3V31CalibrationMethod::Beta(fit_beta_parameters(events, input_clip, *l2_penalty)?)
        }
        M3V31MethodSpec::MonotonePiecewise { prior_strength } => {
            M3V31CalibrationMethod::MonotonePiecewise(fit_piecewise_parameters(
                events,
                input_clip,
                *prior_strength,
            )?)
        }
    };
    validate_m3_v3_1_method(&method)?;
    Ok(method)
}

pub fn m3_v3_1_candidate_blockers(
    candidate: &M2ProbabilityMetrics,
    identity: &M2ProbabilityMetrics,
    max_ece_regression: f64,
) -> Vec<String> {
    let mut blockers = Vec::new();
    if candidate.brier >= identity.brier {
        blockers.push("brier_not_better_than_identity".to_string());
    }
    if candidate.log_loss >= identity.log_loss {
        blockers.push("log_loss_not_better_than_identity".to_string());
    }
    if candidate.ece > identity.ece + max_ece_regression {
        blockers.push("ece_worse_than_identity".to_string());
    }
    blockers
}

pub fn fit_m3_v3_1_nested(
    events: &[M2FutureEvent],
    source_identity_sha256: &str,
    config: &M3V31NestedConfig,
) -> anyhow::Result<M3V31NestedFitOutput> {
    validate_m3_v3_1_nested_inputs(events, source_identity_sha256, config)?;
    let source_model_version = events[0].model_version.clone();
    let mut folds = Vec::new();
    let mut raw_outer = Vec::new();
    let mut challenger_outer = Vec::new();
    let mut validation_start = config.outer_initial_training_events;
    while validation_start < events.len() {
        let validation_end = (validation_start + config.outer_fold_events).min(events.len());
        let (selected_spec, inner_candidates) =
            select_m3_v3_1_spec(&events[..validation_start], config)?;
        let selected_method = fit_m3_v3_1_method(
            &events[..validation_start],
            &selected_spec,
            config.input_clip,
        )?;
        let train_through_ms = events[validation_start - 1].target_settlement_ms;
        let validation_start_ms = events[validation_start].target_settlement_ms;
        ensure!(
            train_through_ms < validation_start_ms,
            "M3 v3.1 outer OOF fold leaks future targets"
        );
        for event in &events[validation_start..validation_end] {
            raw_outer.push((
                event.target_settlement_ms,
                event.up_probability,
                event.actual_up,
            ));
            challenger_outer.push((
                event.target_settlement_ms,
                calibrate_m3_v3_1_probability(&selected_method, event.up_probability)?,
                event.actual_up,
            ));
        }
        folds.push(M3V31OuterFold {
            train_events: validation_start,
            validation_events: validation_end - validation_start,
            train_through_ms,
            validation_start_ms,
            validation_end_ms: events[validation_end - 1].target_settlement_ms,
            selected_method_name: selected_spec.name().to_string(),
            selected_spec,
            inner_candidates,
        });
        validation_start = validation_end;
    }
    ensure!(
        folds.len() >= 2 && !raw_outer.is_empty(),
        "M3 v3.1 requires at least two outer OOF folds"
    );

    let raw_outer_metrics = m2_probability_metrics(&raw_outer, config.high_confidence_threshold)?;
    let challenger_outer_metrics =
        m2_probability_metrics(&challenger_outer, config.high_confidence_threshold)?;
    let raw_outer_reliability = m3_v3_1_reliability_bins(&raw_outer);
    let challenger_outer_reliability = m3_v3_1_reliability_bins(&challenger_outer);
    let (selected_final_spec, final_candidates) = select_m3_v3_1_spec(events, config)?;
    let selected_fitted_outer_folds = folds
        .iter()
        .filter(|fold| fold.selected_spec != M3V31MethodSpec::Identity)
        .count();
    let mut blockers = m3_v3_1_candidate_blockers(
        &challenger_outer_metrics,
        &raw_outer_metrics,
        config.max_ece_regression,
    )
    .into_iter()
    .map(|blocker| format!("outer_oof_{blocker}"))
    .collect::<Vec<_>>();
    if selected_fitted_outer_folds < config.min_selected_fitted_outer_folds {
        blockers.push("insufficient_fitted_outer_fold_selections".to_string());
    }
    if selected_final_spec == M3V31MethodSpec::Identity {
        blockers.push("final_selection_is_identity".to_string());
    }
    let accepted = blockers.is_empty();
    let artifact = if accepted {
        let selected_method = fit_m3_v3_1_method(events, &selected_final_spec, config.input_clip)?;
        Some(freeze_m3_v3_1_calibration_artifact(
            source_identity_sha256,
            &source_model_version,
            config.frozen_cutoff_ms,
            events.len(),
            selected_method,
            &m3_v3_1_nested_config_hash(config)?,
        )?)
    } else {
        None
    };
    Ok(M3V31NestedFitOutput {
        artifact,
        report: M3V31NestedTrainingReport {
            schema_version: M3_V3_1_CALIBRATION_SCHEMA_VERSION.to_string(),
            source_identity_sha256: source_identity_sha256.to_string(),
            source_model_version,
            frozen_cutoff_ms: config.frozen_cutoff_ms,
            development_events: events.len(),
            outer_oof_events: raw_outer.len(),
            folds,
            raw_outer_metrics,
            challenger_outer_metrics,
            raw_outer_reliability,
            challenger_outer_reliability,
            selected_final_spec,
            final_candidates,
            selected_fitted_outer_folds,
            accepted,
            blockers,
            actionable: false,
        },
    })
}

pub fn fit_m3_v3_1_from_v2_source(
    source_dir: &Path,
    output_dir: &Path,
    config: &M3V31NestedConfig,
) -> anyhow::Result<M3V31NestedFitOutput> {
    ensure!(
        !output_dir.exists()
            || fs::read_dir(output_dir)
                .with_context(|| format!("failed to inspect {}", output_dir.display()))?
                .next()
                .is_none(),
        "M3 v3.1 calibration output directory is not empty"
    );
    let state = load_m2_future_state(source_dir)?;
    let source_model = state
        .identity
        .models
        .iter()
        .find(|model| model.candidate == M2Candidate::M3DistanceShadow)
        .context("M3 v3.1 source identity has no M3 model")?;
    let mut by_id = BTreeMap::<String, M2FutureEvent>::new();
    for event in state.events.into_iter().filter(|event| {
        event.candidate == M2Candidate::M3DistanceShadow
            && event.target_settlement_ms <= config.frozen_cutoff_ms
    }) {
        ensure!(
            event.model_version == source_model.model_version,
            "M3 v3.1 source event model version mismatch"
        );
        if let Some(existing) = by_id.get(&event.event_cluster_id) {
            ensure!(
                existing == &event,
                "M3 v3.1 source has conflicting duplicate event"
            );
            continue;
        }
        by_id.insert(event.event_cluster_id.clone(), event);
    }
    let mut events = by_id.into_values().collect::<Vec<_>>();
    events.sort_by(|left, right| {
        left.target_settlement_ms
            .cmp(&right.target_settlement_ms)
            .then_with(|| left.event_cluster_id.cmp(&right.event_cluster_id))
    });
    let output = fit_m3_v3_1_nested(&events, &state.identity.identity_sha256, config)?;
    fs::create_dir_all(output_dir)
        .with_context(|| format!("failed to create {}", output_dir.display()))?;
    crate::storage::atomic_json::write_pretty_durable(
        &output_dir.join(M3_V3_1_TRAINING_REPORT_FILE),
        &output.report,
    )?;
    if let Some(artifact) = &output.artifact {
        crate::storage::atomic_json::write_pretty_durable(
            &output_dir.join(M3_V3_1_CANDIDATE_FILE),
            artifact,
        )?;
    }
    Ok(output)
}

fn m3_v3_1_reliability_bins(predictions: &[(i64, f64, bool)]) -> Vec<M3V31ReliabilityBin> {
    let mut bins = [(0_usize, 0.0_f64, 0.0_f64); 10];
    for (_, probability, actual_up) in predictions {
        let index = (probability * 10.0).floor().clamp(0.0, 9.0) as usize;
        bins[index].0 += 1;
        bins[index].1 += probability;
        bins[index].2 += f64::from(*actual_up);
    }
    bins.into_iter()
        .enumerate()
        .filter_map(|(index, (events, prediction_sum, actual_sum))| {
            if events == 0 {
                return None;
            }
            let count = events as f64;
            let mean_prediction = prediction_sum / count;
            let actual_up_rate = actual_sum / count;
            Some(M3V31ReliabilityBin {
                lower: index as f64 / 10.0,
                upper: (index + 1) as f64 / 10.0,
                events,
                mean_prediction,
                actual_up_rate,
                absolute_gap: (mean_prediction - actual_up_rate).abs(),
            })
        })
        .collect()
}

fn select_m3_v3_1_spec(
    events: &[M2FutureEvent],
    config: &M3V31NestedConfig,
) -> anyhow::Result<(M3V31MethodSpec, Vec<M3V31CandidateEvaluation>)> {
    ensure!(
        events.len() > config.inner_initial_training_events,
        "M3 v3.1 inner OOF cohort is insufficient"
    );
    let mut evaluations = Vec::with_capacity(config.method_specs.len());
    for spec in &config.method_specs {
        let mut predictions = Vec::new();
        let mut validation_start = config.inner_initial_training_events;
        while validation_start < events.len() {
            let validation_end = (validation_start + config.inner_fold_events).min(events.len());
            let method = fit_m3_v3_1_method(&events[..validation_start], spec, config.input_clip)?;
            for event in &events[validation_start..validation_end] {
                predictions.push((
                    event.target_settlement_ms,
                    calibrate_m3_v3_1_probability(&method, event.up_probability)?,
                    event.actual_up,
                ));
            }
            validation_start = validation_end;
        }
        let metrics = m2_probability_metrics(&predictions, config.high_confidence_threshold)?;
        evaluations.push(M3V31CandidateEvaluation {
            spec: spec.clone(),
            metrics,
            eligible: false,
            blockers: Vec::new(),
        });
    }
    let identity_index = evaluations
        .iter()
        .position(|candidate| candidate.spec == M3V31MethodSpec::Identity)
        .context("M3 v3.1 method list must contain Identity")?;
    let identity_metrics = evaluations[identity_index].metrics.clone();
    for evaluation in &mut evaluations {
        if evaluation.spec == M3V31MethodSpec::Identity {
            evaluation.eligible = true;
        } else {
            evaluation.blockers = m3_v3_1_candidate_blockers(
                &evaluation.metrics,
                &identity_metrics,
                config.max_ece_regression,
            );
            evaluation.eligible = evaluation.blockers.is_empty();
        }
    }
    let selected = evaluations
        .iter()
        .enumerate()
        .filter(|(_, evaluation)| evaluation.eligible)
        .min_by(|(left_index, left), (right_index, right)| {
            left.metrics
                .log_loss
                .total_cmp(&right.metrics.log_loss)
                .then_with(|| left.metrics.brier.total_cmp(&right.metrics.brier))
                .then_with(|| left_index.cmp(right_index))
        })
        .map(|(_, evaluation)| evaluation.spec.clone())
        .context("M3 v3.1 has no eligible calibration method")?;
    Ok((selected, evaluations))
}

fn validate_m3_v3_1_nested_inputs(
    events: &[M2FutureEvent],
    source_identity_sha256: &str,
    config: &M3V31NestedConfig,
) -> anyhow::Result<()> {
    ensure!(
        !source_identity_sha256.is_empty(),
        "M3 v3.1 source identity is empty"
    );
    validate_probability_clip(config.input_clip)?;
    ensure!(
        config.min_events >= 2
            && events.len() >= config.min_events
            && config.outer_initial_training_events > config.inner_initial_training_events
            && config.outer_initial_training_events < events.len()
            && config.outer_fold_events > 0
            && config.inner_initial_training_events >= 2
            && config.inner_fold_events > 0,
        "M3 v3.1 nested fold configuration is invalid"
    );
    ensure!(
        (0.5..1.0).contains(&config.high_confidence_threshold),
        "M3 v3.1 high-confidence threshold is invalid"
    );
    ensure!(
        config.max_ece_regression.is_finite() && config.max_ece_regression >= 0.0,
        "M3 v3.1 ECE tolerance is invalid"
    );
    ensure!(
        config.min_selected_fitted_outer_folds > 0 && !config.method_specs.is_empty(),
        "M3 v3.1 candidate configuration is empty"
    );
    ensure!(
        config
            .method_specs
            .iter()
            .filter(|spec| **spec == M3V31MethodSpec::Identity)
            .count()
            == 1,
        "M3 v3.1 candidate configuration requires one Identity"
    );
    ensure!(
        events.iter().all(|event| {
            event.candidate == M2Candidate::M3DistanceShadow
                && !event.actionable
                && event.target_settlement_ms <= config.frozen_cutoff_ms
                && event.up_probability.is_finite()
                && (0.0..=1.0).contains(&event.up_probability)
        }),
        "M3 v3.1 development event is invalid or after cutoff"
    );
    ensure!(
        events.windows(2).all(|pair| {
            pair[0].target_settlement_ms < pair[1].target_settlement_ms
                && pair[0].event_cluster_id != pair[1].event_cluster_id
        }),
        "M3 v3.1 development events must have unique strictly increasing targets"
    );
    let source_model_version = &events[0].model_version;
    ensure!(
        !source_model_version.is_empty()
            && events
                .iter()
                .all(|event| event.model_version == *source_model_version),
        "M3 v3.1 source model version mismatch"
    );
    Ok(())
}

fn m3_v3_1_nested_config_hash(config: &M3V31NestedConfig) -> anyhow::Result<String> {
    let encoded = serde_json::to_vec(config).context("failed to encode M3 v3.1 nested config")?;
    Ok(format!("sha256:{:x}", Sha256::digest(encoded)))
}

pub fn validate_m3_v3_1_calibration_artifact(
    artifact: &M3V31CalibrationArtifact,
) -> anyhow::Result<()> {
    ensure!(
        artifact.schema_version == M3_V3_1_CALIBRATION_SCHEMA_VERSION,
        "unsupported M3 v3.1 calibration schema"
    );
    ensure!(
        !artifact.source_identity_sha256.is_empty(),
        "M3 v3.1 source identity is empty"
    );
    ensure!(
        artifact.source_candidate == "m3_distance_shadow.v2",
        "M3 v3.1 source candidate mismatch"
    );
    ensure!(
        !artifact.source_model_version.is_empty(),
        "M3 v3.1 source model is empty"
    );
    ensure!(artifact.frozen_cutoff_ms > 0, "M3 v3.1 cutoff is invalid");
    ensure!(
        artifact.development_events > 0,
        "M3 v3.1 development cohort is empty"
    );
    ensure!(
        !artifact.nested_config_sha256.is_empty(),
        "M3 v3.1 nested config hash is empty"
    );
    ensure!(
        !artifact.actionable,
        "M3 v3.1 artifact must be non-actionable"
    );
    validate_m3_v3_1_method(&artifact.selected_method)?;
    ensure!(
        artifact.artifact_sha256 == m3_v3_1_artifact_hash(artifact)?,
        "M3 v3.1 artifact hash mismatch"
    );
    Ok(())
}

pub fn freeze_m3_v3_calibration_artifact(
    source_identity_sha256: &str,
    source_model_version: &str,
    frozen_cutoff_ms: i64,
    development_events: usize,
    parameters: M3V3CalibrationParameters,
) -> anyhow::Result<M3V3CalibrationArtifact> {
    ensure!(
        !source_identity_sha256.is_empty(),
        "M3 v3 source identity is empty"
    );
    ensure!(
        !source_model_version.is_empty(),
        "M3 v3 source model version is empty"
    );
    ensure!(frozen_cutoff_ms > 0, "M3 v3 cutoff is invalid");
    ensure!(development_events > 0, "M3 v3 development cohort is empty");
    validate_parameters(&parameters)?;
    let mut artifact = M3V3CalibrationArtifact {
        schema_version: M3_V3_CALIBRATION_SCHEMA_VERSION.to_string(),
        artifact_sha256: String::new(),
        source_identity_sha256: source_identity_sha256.to_string(),
        source_candidate: "m3_distance_shadow.v2".to_string(),
        source_model_version: source_model_version.to_string(),
        frozen_cutoff_ms,
        development_events,
        parameters,
        actionable: false,
    };
    artifact.artifact_sha256 = artifact_hash(&artifact)?;
    validate_m3_v3_calibration_artifact(&artifact)?;
    Ok(artifact)
}

pub fn fit_m3_v3_calibrator(
    events: &[M2FutureEvent],
    source_identity_sha256: &str,
    config: &M3V3FitConfig,
) -> anyhow::Result<M3V3FitOutput> {
    validate_fit_config(config)?;
    ensure!(
        !source_identity_sha256.is_empty(),
        "M3 v3 source identity is empty"
    );
    ensure!(
        events.len() >= config.min_events,
        "M3 v3 development events are insufficient"
    );
    ensure!(
        events
            .iter()
            .all(|event| event.candidate == M2Candidate::M3DistanceShadow),
        "M3 v3 development cohort contains another candidate"
    );
    ensure!(
        events.iter().all(|event| {
            !event.actionable
                && event.up_probability.is_finite()
                && (0.0..=1.0).contains(&event.up_probability)
                && event.target_settlement_ms <= config.frozen_cutoff_ms
        }),
        "M3 v3 development event is invalid or after cutoff"
    );
    ensure!(
        events.windows(2).all(|pair| {
            pair[0].target_settlement_ms < pair[1].target_settlement_ms
                && pair[0].event_cluster_id != pair[1].event_cluster_id
        }),
        "M3 v3 development events must have unique strictly increasing targets"
    );
    let source_model_version = events[0].model_version.clone();
    ensure!(
        !source_model_version.is_empty()
            && events
                .iter()
                .all(|event| event.model_version == source_model_version),
        "M3 v3 source model version mismatch"
    );

    let mut folds = Vec::new();
    let mut raw_oof = Vec::new();
    let mut calibrated_oof = Vec::new();
    let mut validation_start = config.min_training_events;
    while validation_start < events.len() {
        let validation_end = (validation_start + config.fold_events).min(events.len());
        let parameters = fit_parameters(&events[..validation_start], config)?;
        let train_through_ms = events[validation_start - 1].target_settlement_ms;
        let validation_start_ms = events[validation_start].target_settlement_ms;
        ensure!(
            train_through_ms < validation_start_ms,
            "M3 v3 OOF fold leaks future targets"
        );
        for event in &events[validation_start..validation_end] {
            raw_oof.push((
                event.target_settlement_ms,
                event.up_probability,
                event.actual_up,
            ));
            calibrated_oof.push((
                event.target_settlement_ms,
                calibrate_m3_probability(&parameters, event.up_probability)?,
                event.actual_up,
            ));
        }
        folds.push(M3V3OofFold {
            train_events: validation_start,
            validation_events: validation_end - validation_start,
            train_through_ms,
            validation_start_ms,
            validation_end_ms: events[validation_end - 1].target_settlement_ms,
            parameters,
        });
        validation_start = validation_end;
    }
    ensure!(
        !folds.is_empty() && !raw_oof.is_empty(),
        "M3 v3 has no chronological OOF folds"
    );

    let raw_oof_metrics = m2_probability_metrics(&raw_oof, config.high_confidence_threshold)?;
    let calibrated_oof_metrics =
        m2_probability_metrics(&calibrated_oof, config.high_confidence_threshold)?;
    let final_parameters = fit_parameters(events, config)?;
    let mut blockers = Vec::new();
    if calibrated_oof_metrics.brier >= raw_oof_metrics.brier {
        blockers.push("oof_brier_not_improved".to_string());
    }
    if calibrated_oof_metrics.log_loss >= raw_oof_metrics.log_loss {
        blockers.push("oof_log_loss_not_improved".to_string());
    }
    if !final_parameters.slope.is_finite() || final_parameters.slope <= 0.0 {
        blockers.push("calibration_slope_not_positive".to_string());
    }
    let accepted = blockers.is_empty();
    let artifact = if accepted {
        Some(freeze_m3_v3_calibration_artifact(
            source_identity_sha256,
            &source_model_version,
            config.frozen_cutoff_ms,
            events.len(),
            final_parameters,
        )?)
    } else {
        None
    };
    Ok(M3V3FitOutput {
        artifact,
        report: M3V3TrainingReport {
            schema_version: M3_V3_CALIBRATION_SCHEMA_VERSION.to_string(),
            source_identity_sha256: source_identity_sha256.to_string(),
            source_model_version,
            frozen_cutoff_ms: config.frozen_cutoff_ms,
            development_events: events.len(),
            oof_events: raw_oof.len(),
            folds,
            raw_oof_metrics,
            calibrated_oof_metrics,
            final_parameters,
            accepted,
            blockers,
            actionable: false,
        },
    })
}

pub fn fit_m3_v3_from_v2_source(
    source_dir: &Path,
    output_dir: &Path,
    config: &M3V3FitConfig,
) -> anyhow::Result<M3V3FitOutput> {
    ensure!(
        !output_dir.exists()
            || fs::read_dir(output_dir)
                .with_context(|| format!("failed to inspect {}", output_dir.display()))?
                .next()
                .is_none(),
        "M3 v3 calibration output directory is not empty"
    );
    let state = load_m2_future_state(source_dir)?;
    let source_model = state
        .identity
        .models
        .iter()
        .find(|model| model.candidate == M2Candidate::M3DistanceShadow)
        .context("M3 v3 source identity has no M3 model")?;
    let mut by_id = BTreeMap::<String, M2FutureEvent>::new();
    for event in state.events.into_iter().filter(|event| {
        event.candidate == M2Candidate::M3DistanceShadow
            && event.target_settlement_ms <= config.frozen_cutoff_ms
    }) {
        ensure!(
            event.model_version == source_model.model_version,
            "M3 v3 source event model version mismatch"
        );
        if let Some(existing) = by_id.get(&event.event_cluster_id) {
            ensure!(
                existing == &event,
                "M3 v3 source has conflicting duplicate event"
            );
            continue;
        }
        by_id.insert(event.event_cluster_id.clone(), event);
    }
    let mut events = by_id.into_values().collect::<Vec<_>>();
    events.sort_by(|left, right| {
        left.target_settlement_ms
            .cmp(&right.target_settlement_ms)
            .then_with(|| left.event_cluster_id.cmp(&right.event_cluster_id))
    });
    let output = fit_m3_v3_calibrator(&events, &state.identity.identity_sha256, config)?;
    fs::create_dir_all(output_dir)
        .with_context(|| format!("failed to create {}", output_dir.display()))?;
    crate::storage::atomic_json::write_pretty_durable(
        &output_dir.join(M3_V3_TRAINING_REPORT_FILE),
        &output.report,
    )?;
    if let Some(artifact) = &output.artifact {
        crate::storage::atomic_json::write_pretty_durable(
            &output_dir.join(M3_V3_CANDIDATE_FILE),
            artifact,
        )?;
    }
    Ok(output)
}

pub fn initialize_m3_v3_future_oos(
    candidate_dir: &Path,
    source_v2_dir: &Path,
    output_dir: &Path,
    requirements: &M3V3FutureRequirements,
) -> anyhow::Result<M3V3FutureUpdateResult> {
    validate_future_requirements(requirements)?;
    ensure!(
        !output_dir.exists()
            || fs::read_dir(output_dir)
                .with_context(|| format!("failed to inspect {}", output_dir.display()))?
                .next()
                .is_none(),
        "M3 v3 future OOS output directory is not empty"
    );
    let artifact = load_m3_v3_calibration_artifact(candidate_dir)?;
    let source = load_m2_future_state(source_v2_dir)?;
    ensure!(
        source.identity.identity_sha256 == artifact.source_identity_sha256,
        "M3 v3 calibrator/source identity mismatch"
    );
    let source_model = source
        .identity
        .models
        .iter()
        .find(|model| model.candidate == M2Candidate::M3DistanceShadow)
        .context("M3 v3 source identity has no M3 model")?;
    ensure!(
        source_model.model_version == artifact.source_model_version,
        "M3 v3 calibrator/source model mismatch"
    );
    let mut identity = M3V3FutureIdentity {
        schema_version: M3_V3_FUTURE_SCHEMA_VERSION.to_string(),
        identity_sha256: String::new(),
        source_v2_dir: source_v2_dir.to_path_buf(),
        source_identity_sha256: source.identity.identity_sha256,
        source_model_version: source_model.model_version.clone(),
        frozen_cutoff_ms: artifact.frozen_cutoff_ms,
        calibrator: artifact,
        requirements: requirements.clone(),
        actionable: false,
    };
    identity.identity_sha256 = future_identity_hash(&identity)?;
    validate_future_identity(&identity)?;
    fs::create_dir_all(output_dir)
        .with_context(|| format!("failed to create {}", output_dir.display()))?;
    let events_path = output_dir.join(M3_V3_FUTURE_EVENTS_FILE);
    let mut events_file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&events_path)
        .with_context(|| format!("failed to create {}", events_path.display()))?;
    writeln!(events_file, "{M3_V3_EVENT_HEADER}")?;
    events_file.sync_all()?;
    let state = M3V3FutureState {
        schema_version: M3_V3_FUTURE_SCHEMA_VERSION.to_string(),
        identity: identity.clone(),
        events: Vec::new(),
        actionable: false,
    };
    let report = build_m3_v3_future_report(&state)?;
    crate::storage::atomic_json::write_pretty_durable(
        &output_dir.join(M3_V3_FUTURE_IDENTITY_FILE),
        &identity,
    )?;
    persist_future_state_and_report(output_dir, &state, &report)?;
    Ok(M3V3FutureUpdateResult {
        added_events: 0,
        state,
        report,
    })
}

pub fn load_m3_v3_future_state(output_dir: &Path) -> anyhow::Result<M3V3FutureState> {
    let path = output_dir.join(M3_V3_FUTURE_STATE_FILE);
    let bytes = fs::read(&path).with_context(|| format!("failed to read {}", path.display()))?;
    let state: M3V3FutureState = serde_json::from_slice(&bytes)
        .with_context(|| format!("invalid M3 v3 future state {}", path.display()))?;
    ensure!(
        state.schema_version == M3_V3_FUTURE_SCHEMA_VERSION && !state.actionable,
        "unsupported or actionable M3 v3 future state"
    );
    validate_future_identity(&state.identity)?;
    ensure!(
        state.events.iter().all(|event| {
            !event.actionable
                && event.target_settlement_ms > state.identity.frozen_cutoff_ms
                && event.model_version == state.identity.source_model_version
        }),
        "M3 v3 future state contains an invalid event"
    );
    Ok(state)
}

pub fn load_m3_v3_future_report(output_dir: &Path) -> anyhow::Result<M3V3FutureReport> {
    let path = output_dir.join(M3_V3_FUTURE_REPORT_FILE);
    let bytes = fs::read(&path).with_context(|| format!("failed to read {}", path.display()))?;
    let report: M3V3FutureReport = serde_json::from_slice(&bytes)
        .with_context(|| format!("invalid M3 v3 future report {}", path.display()))?;
    ensure!(
        report.schema_version == M3_V3_FUTURE_SCHEMA_VERSION && !report.actionable,
        "unsupported or actionable M3 v3 future report"
    );
    Ok(report)
}

pub fn update_m3_v3_future_oos(output_dir: &Path) -> anyhow::Result<M3V3FutureUpdateResult> {
    let _lock = M3V3UpdateLock::acquire(&output_dir.join(M3_V3_FUTURE_LOCK_FILE))?;
    let mut state = load_m3_v3_future_state(output_dir)?;
    let source = load_m2_future_state(&state.identity.source_v2_dir)?;
    ensure!(
        source.identity.identity_sha256 == state.identity.source_identity_sha256,
        "M3 v3 future source identity changed"
    );
    let existing = state
        .events
        .iter()
        .map(|event| event.event_cluster_id.as_str())
        .collect::<BTreeSet<_>>();
    let mut staged = BTreeSet::new();
    let mut additions = Vec::new();
    for event in source.events.into_iter().filter(|event| {
        event.candidate == M2Candidate::M3DistanceShadow
            && event.target_settlement_ms > state.identity.frozen_cutoff_ms
    }) {
        ensure!(
            event.model_version == state.identity.source_model_version,
            "M3 v3 future source model version mismatch"
        );
        ensure!(
            !event.actionable
                && event.up_probability.is_finite()
                && (0.0..=1.0).contains(&event.up_probability),
            "M3 v3 future source event is invalid"
        );
        if existing.contains(event.event_cluster_id.as_str()) {
            continue;
        }
        ensure!(
            staged.insert(event.event_cluster_id.clone()),
            "M3 v3 future source contains a duplicate event"
        );
        additions.push(M3V3FutureEvent {
            event_cluster_id: event.event_cluster_id,
            model_version: event.model_version,
            observation_time_ms: event.observation_time_ms,
            target_settlement_ms: event.target_settlement_ms,
            raw_up_probability: event.up_probability,
            calibrated_up_probability: calibrate_m3_probability(
                &state.identity.calibrator.parameters,
                event.up_probability,
            )?,
            actual_up: event.actual_up,
            session: event.session,
            volatility_regime: event.volatility_regime,
            actionable: false,
        });
    }
    additions.sort_by(|left, right| {
        left.target_settlement_ms
            .cmp(&right.target_settlement_ms)
            .then_with(|| left.event_cluster_id.cmp(&right.event_cluster_id))
    });
    append_future_events(output_dir, &additions)?;
    let added_events = additions.len();
    state.events.extend(additions);
    state.events.sort_by(|left, right| {
        left.target_settlement_ms
            .cmp(&right.target_settlement_ms)
            .then_with(|| left.event_cluster_id.cmp(&right.event_cluster_id))
    });
    let report = build_m3_v3_future_report(&state)?;
    persist_future_state_and_report(output_dir, &state, &report)?;
    Ok(M3V3FutureUpdateResult {
        added_events,
        state,
        report,
    })
}

pub fn validate_m3_v3_calibration_artifact(
    artifact: &M3V3CalibrationArtifact,
) -> anyhow::Result<()> {
    ensure!(
        artifact.schema_version == M3_V3_CALIBRATION_SCHEMA_VERSION,
        "unsupported M3 v3 calibration schema"
    );
    ensure!(
        artifact.source_candidate == "m3_distance_shadow.v2",
        "M3 v3 source candidate mismatch"
    );
    ensure!(
        !artifact.source_identity_sha256.is_empty(),
        "M3 v3 source identity is empty"
    );
    ensure!(
        !artifact.source_model_version.is_empty(),
        "M3 v3 source model version is empty"
    );
    ensure!(artifact.frozen_cutoff_ms > 0, "M3 v3 cutoff is invalid");
    ensure!(
        artifact.development_events > 0,
        "M3 v3 development cohort is empty"
    );
    ensure!(
        !artifact.actionable,
        "M3 v3 artifact must be non-actionable"
    );
    validate_parameters(&artifact.parameters)?;
    ensure!(
        artifact.artifact_sha256 == artifact_hash(artifact)?,
        "M3 v3 artifact hash mismatch"
    );
    Ok(())
}

fn validate_parameters(parameters: &M3V3CalibrationParameters) -> anyhow::Result<()> {
    ensure!(
        parameters.intercept.is_finite(),
        "M3 v3 calibration intercept is invalid"
    );
    ensure!(
        parameters.slope.is_finite() && parameters.slope > 0.0,
        "M3 v3 calibration slope must be finite and positive"
    );
    ensure!(
        parameters.input_clip.is_finite()
            && parameters.input_clip > 0.0
            && parameters.input_clip < 0.5,
        "M3 v3 probability clip is invalid"
    );
    Ok(())
}

fn validate_fit_config(config: &M3V3FitConfig) -> anyhow::Result<()> {
    ensure!(config.frozen_cutoff_ms > 0, "M3 v3 cutoff is invalid");
    ensure!(
        config.min_events > config.min_training_events
            && config.min_training_events >= 2
            && config.fold_events > 0,
        "M3 v3 chronological fold configuration is invalid"
    );
    ensure!(
        (0.5..1.0).contains(&config.high_confidence_threshold),
        "M3 v3 high-confidence threshold is invalid"
    );
    ensure!(
        config.input_clip.is_finite() && config.input_clip > 0.0 && config.input_clip < 0.5,
        "M3 v3 input clip is invalid"
    );
    ensure!(
        config.slope_l2_penalty.is_finite() && config.slope_l2_penalty >= 0.0,
        "M3 v3 slope penalty is invalid"
    );
    Ok(())
}

fn fit_parameters(
    events: &[M2FutureEvent],
    config: &M3V3FitConfig,
) -> anyhow::Result<M3V3CalibrationParameters> {
    ensure!(
        events.len() >= 2,
        "M3 v3 calibration fit requires two events"
    );
    let logits = events
        .iter()
        .map(|event| {
            let probability = event
                .up_probability
                .clamp(config.input_clip, 1.0 - config.input_clip);
            (probability / (1.0 - probability)).ln()
        })
        .collect::<Vec<_>>();
    let up_rate =
        events.iter().filter(|event| event.actual_up).count() as f64 / events.len() as f64;
    let rate = up_rate.clamp(config.input_clip, 1.0 - config.input_clip);
    let mut intercept = (rate / (1.0 - rate)).ln();
    let mut slope = 1.0_f64;
    for _ in 0..100 {
        let mut gradient = [0.0_f64; 2];
        let mut hessian = [[0.0_f64; 2]; 2];
        for (event, logit) in events.iter().zip(&logits) {
            let probability = sigmoid(intercept + slope * logit);
            let residual = probability - f64::from(event.actual_up);
            let curvature = (probability * (1.0 - probability)).max(1e-9);
            gradient[0] += residual;
            gradient[1] += residual * logit;
            hessian[0][0] += curvature;
            hessian[0][1] += curvature * logit;
            hessian[1][0] += curvature * logit;
            hessian[1][1] += curvature * logit * logit;
        }
        gradient[1] += config.slope_l2_penalty * (slope - 1.0);
        hessian[1][1] += config.slope_l2_penalty.max(1e-9);
        let determinant = hessian[0][0] * hessian[1][1] - hessian[0][1] * hessian[1][0];
        ensure!(
            determinant.is_finite(),
            "M3 v3 calibration Hessian is invalid"
        );
        if determinant.abs() < 1e-12 {
            break;
        }
        let delta_intercept =
            (gradient[0] * hessian[1][1] - gradient[1] * hessian[0][1]) / determinant;
        let delta_slope = (hessian[0][0] * gradient[1] - hessian[1][0] * gradient[0]) / determinant;
        intercept -= delta_intercept.clamp(-5.0, 5.0);
        slope -= delta_slope.clamp(-5.0, 5.0);
        if delta_intercept.abs().max(delta_slope.abs()) < 1e-9 {
            break;
        }
    }
    let parameters = M3V3CalibrationParameters {
        intercept,
        slope,
        input_clip: config.input_clip,
    };
    validate_parameters(&parameters)?;
    Ok(parameters)
}

fn artifact_hash(artifact: &M3V3CalibrationArtifact) -> anyhow::Result<String> {
    let mut unsigned = artifact.clone();
    unsigned.artifact_sha256.clear();
    let bytes = serde_json::to_vec(&unsigned)?;
    Ok(format!("sha256:{:x}", Sha256::digest(bytes)))
}

fn fit_beta_parameters(
    events: &[M2FutureEvent],
    input_clip: f64,
    l2_penalty: f64,
) -> anyhow::Result<M3V31BetaParameters> {
    ensure!(
        l2_penalty.is_finite() && l2_penalty >= 0.0,
        "M3 v3.1 beta penalty is invalid"
    );
    let features = events
        .iter()
        .map(|event| {
            let probability = event.up_probability.clamp(input_clip, 1.0 - input_clip);
            [1.0, probability.ln(), -(1.0 - probability).ln()]
        })
        .collect::<Vec<_>>();
    let prior = [0.0_f64, 1.0, 1.0];
    let mut coefficients = prior;
    for _ in 0..100 {
        let mut gradient = [0.0_f64; 3];
        let mut hessian = [[0.0_f64; 3]; 3];
        for (event, feature) in events.iter().zip(&features) {
            let linear = coefficients
                .iter()
                .zip(feature)
                .map(|(coefficient, value)| coefficient * value)
                .sum::<f64>();
            let probability = sigmoid(linear);
            let residual = probability - f64::from(event.actual_up);
            let curvature = (probability * (1.0 - probability)).max(1e-9);
            for row in 0..3 {
                gradient[row] += residual * feature[row];
                for column in 0..3 {
                    hessian[row][column] += curvature * feature[row] * feature[column];
                }
            }
        }
        for index in 0..3 {
            gradient[index] += l2_penalty * (coefficients[index] - prior[index]);
            hessian[index][index] += l2_penalty.max(1e-9);
        }
        let delta = solve_3x3(hessian, gradient).context("M3 v3.1 beta Hessian is singular")?;
        for index in 0..3 {
            coefficients[index] -= delta[index].clamp(-2.0, 2.0);
        }
        coefficients[1] = coefficients[1].max(1e-8);
        coefficients[2] = coefficients[2].max(1e-8);
        if delta.iter().map(|value| value.abs()).fold(0.0, f64::max) < 1e-9 {
            break;
        }
    }
    Ok(M3V31BetaParameters {
        intercept: coefficients[0],
        alpha: coefficients[1],
        beta: coefficients[2],
        input_clip,
        l2_penalty,
    })
}

fn solve_3x3(mut matrix: [[f64; 3]; 3], mut vector: [f64; 3]) -> Option<[f64; 3]> {
    for pivot in 0..3 {
        let best = (pivot..3).max_by(|left, right| {
            matrix[*left][pivot]
                .abs()
                .total_cmp(&matrix[*right][pivot].abs())
        })?;
        if matrix[best][pivot].abs() < 1e-12 {
            return None;
        }
        matrix.swap(pivot, best);
        vector.swap(pivot, best);
        let divisor = matrix[pivot][pivot];
        for column in pivot..3 {
            matrix[pivot][column] /= divisor;
        }
        vector[pivot] /= divisor;
        for row in 0..3 {
            if row == pivot {
                continue;
            }
            let factor = matrix[row][pivot];
            for column in pivot..3 {
                matrix[row][column] -= factor * matrix[pivot][column];
            }
            vector[row] -= factor * vector[pivot];
        }
    }
    vector
        .iter()
        .all(|value| value.is_finite())
        .then_some(vector)
}

fn fit_piecewise_parameters(
    events: &[M2FutureEvent],
    input_clip: f64,
    prior_strength: f64,
) -> anyhow::Result<M3V31PiecewiseParameters> {
    ensure!(
        prior_strength.is_finite() && prior_strength > 0.0,
        "M3 v3.1 piecewise prior is invalid"
    );
    let knots = vec![0.0_f64, 0.2, 0.4, 0.6, 0.8, 1.0];
    let mut weights = vec![prior_strength; knots.len()];
    let mut successes = knots
        .iter()
        .map(|knot| prior_strength * knot)
        .collect::<Vec<_>>();
    for event in events {
        let probability = event.up_probability.clamp(0.0, 1.0);
        let upper = knots
            .partition_point(|knot| *knot < probability)
            .min(knots.len() - 1);
        if upper == 0 {
            weights[0] += 1.0;
            successes[0] += f64::from(event.actual_up);
            continue;
        }
        let lower = upper - 1;
        let upper_weight = (probability - knots[lower]) / (knots[upper] - knots[lower]);
        let lower_weight = 1.0 - upper_weight;
        weights[lower] += lower_weight;
        weights[upper] += upper_weight;
        successes[lower] += lower_weight * f64::from(event.actual_up);
        successes[upper] += upper_weight * f64::from(event.actual_up);
    }
    let raw_values = successes
        .iter()
        .zip(&weights)
        .map(|(success, weight)| success / weight)
        .collect::<Vec<_>>();
    let values = weighted_pava(&raw_values, &weights);
    Ok(M3V31PiecewiseParameters {
        knots,
        values,
        input_clip,
        prior_strength,
    })
}

fn weighted_pava(values: &[f64], weights: &[f64]) -> Vec<f64> {
    #[derive(Clone)]
    struct Block {
        start: usize,
        end: usize,
        weight: f64,
        weighted_value: f64,
    }
    let mut blocks = Vec::<Block>::new();
    for (index, (value, weight)) in values.iter().zip(weights).enumerate() {
        blocks.push(Block {
            start: index,
            end: index + 1,
            weight: *weight,
            weighted_value: value * weight,
        });
        while blocks.len() >= 2 {
            let right = blocks.len() - 1;
            let left = right - 1;
            let left_mean = blocks[left].weighted_value / blocks[left].weight;
            let right_mean = blocks[right].weighted_value / blocks[right].weight;
            if left_mean <= right_mean {
                break;
            }
            let right_block = blocks.pop().expect("right PAVA block");
            let left_block = blocks.pop().expect("left PAVA block");
            blocks.push(Block {
                start: left_block.start,
                end: right_block.end,
                weight: left_block.weight + right_block.weight,
                weighted_value: left_block.weighted_value + right_block.weighted_value,
            });
        }
    }
    let mut output = vec![0.0; values.len()];
    for block in blocks {
        let mean = block.weighted_value / block.weight;
        output[block.start..block.end].fill(mean.clamp(0.0, 1.0));
    }
    output
}

fn validate_m3_v3_1_method(method: &M3V31CalibrationMethod) -> anyhow::Result<()> {
    match method {
        M3V31CalibrationMethod::Identity { input_clip } => {
            validate_probability_clip(*input_clip)?;
        }
        M3V31CalibrationMethod::Platt(parameters) => validate_parameters(parameters)?,
        M3V31CalibrationMethod::Beta(parameters) => {
            validate_probability_clip(parameters.input_clip)?;
            ensure!(
                parameters.intercept.is_finite(),
                "M3 v3.1 beta intercept is invalid"
            );
            ensure!(
                parameters.alpha.is_finite()
                    && parameters.beta.is_finite()
                    && parameters.alpha >= 0.0
                    && parameters.beta >= 0.0
                    && parameters.alpha + parameters.beta > 0.0,
                "M3 v3.1 beta coefficients must be finite, non-negative, and nonzero"
            );
            ensure!(
                parameters.l2_penalty.is_finite() && parameters.l2_penalty >= 0.0,
                "M3 v3.1 beta penalty is invalid"
            );
        }
        M3V31CalibrationMethod::MonotonePiecewise(parameters) => {
            validate_probability_clip(parameters.input_clip)?;
            ensure!(
                parameters.knots.len() >= 2 && parameters.knots.len() == parameters.values.len(),
                "M3 v3.1 piecewise width is invalid"
            );
            ensure!(
                parameters.knots.first() == Some(&0.0)
                    && parameters.knots.last() == Some(&1.0)
                    && parameters
                        .knots
                        .windows(2)
                        .all(|pair| pair[0].is_finite() && pair[0] < pair[1]),
                "M3 v3.1 piecewise knots are invalid"
            );
            ensure!(
                parameters
                    .values
                    .iter()
                    .all(|value| value.is_finite() && (0.0..=1.0).contains(value))
                    && parameters.values.windows(2).all(|pair| pair[0] <= pair[1]),
                "M3 v3.1 piecewise values are not monotone probabilities"
            );
            ensure!(
                parameters.prior_strength.is_finite() && parameters.prior_strength > 0.0,
                "M3 v3.1 piecewise prior is invalid"
            );
        }
    }
    let mut previous = None;
    for index in 0..=100 {
        let probability = index as f64 / 100.0;
        let value = unchecked_m3_v3_1_probability(method, probability);
        ensure!(
            value.is_finite() && (0.0..1.0).contains(&value),
            "M3 v3.1 method output is invalid"
        );
        if let Some(previous) = previous {
            ensure!(previous <= value + 1e-12, "M3 v3.1 method is not monotone");
        }
        previous = Some(value);
    }
    Ok(())
}

fn unchecked_m3_v3_1_probability(method: &M3V31CalibrationMethod, probability: f64) -> f64 {
    match method {
        M3V31CalibrationMethod::Identity { input_clip } => {
            probability.clamp(*input_clip, 1.0 - *input_clip)
        }
        M3V31CalibrationMethod::Platt(parameters) => {
            let p = probability.clamp(parameters.input_clip, 1.0 - parameters.input_clip);
            sigmoid(parameters.intercept + parameters.slope * (p / (1.0 - p)).ln())
        }
        M3V31CalibrationMethod::Beta(parameters) => {
            let p = probability.clamp(parameters.input_clip, 1.0 - parameters.input_clip);
            sigmoid(
                parameters.intercept + parameters.alpha * p.ln() - parameters.beta * (1.0 - p).ln(),
            )
        }
        M3V31CalibrationMethod::MonotonePiecewise(parameters) => piecewise_interpolate(
            parameters,
            probability.clamp(parameters.input_clip, 1.0 - parameters.input_clip),
        ),
    }
}

fn validate_probability_clip(input_clip: f64) -> anyhow::Result<()> {
    ensure!(
        input_clip.is_finite() && input_clip > 0.0 && input_clip < 0.5,
        "M3 v3.1 probability clip is invalid"
    );
    Ok(())
}

fn piecewise_interpolate(parameters: &M3V31PiecewiseParameters, probability: f64) -> f64 {
    let upper = parameters
        .knots
        .partition_point(|knot| *knot < probability)
        .min(parameters.knots.len() - 1);
    if upper == 0 {
        return parameters.values[0].clamp(parameters.input_clip, 1.0 - parameters.input_clip);
    }
    let lower = upper - 1;
    let width = parameters.knots[upper] - parameters.knots[lower];
    let weight = (probability - parameters.knots[lower]) / width;
    (parameters.values[lower] + weight * (parameters.values[upper] - parameters.values[lower]))
        .clamp(parameters.input_clip, 1.0 - parameters.input_clip)
}

fn m3_v3_1_artifact_hash(artifact: &M3V31CalibrationArtifact) -> anyhow::Result<String> {
    let mut unsigned = artifact.clone();
    unsigned.artifact_sha256.clear();
    let bytes = serde_json::to_vec(&unsigned)?;
    Ok(format!("sha256:{:x}", Sha256::digest(bytes)))
}

fn load_m3_v3_calibration_artifact(
    candidate_dir: &Path,
) -> anyhow::Result<M3V3CalibrationArtifact> {
    let path = candidate_dir.join(M3_V3_CANDIDATE_FILE);
    let bytes = fs::read(&path).with_context(|| format!("failed to read {}", path.display()))?;
    let artifact: M3V3CalibrationArtifact = serde_json::from_slice(&bytes)
        .with_context(|| format!("invalid M3 v3 artifact {}", path.display()))?;
    validate_m3_v3_calibration_artifact(&artifact)?;
    Ok(artifact)
}

fn validate_future_requirements(requirements: &M3V3FutureRequirements) -> anyhow::Result<()> {
    ensure!(
        requirements.initial_checkpoint_events > 0
            && requirements.initial_checkpoint_events < requirements.min_events,
        "M3 v3 future checkpoint requirements are invalid"
    );
    ensure!(
        requirements.min_sessions > 0
            && requirements.min_volatility_regimes > 0
            && requirements.min_high_confidence_events > 0,
        "M3 v3 future coverage requirements are invalid"
    );
    ensure!(
        requirements.max_high_confidence_error_rate.is_finite()
            && (0.0..=1.0).contains(&requirements.max_high_confidence_error_rate)
            && (0.5..1.0).contains(&requirements.high_confidence_threshold),
        "M3 v3 future probability requirements are invalid"
    );
    ensure!(
        requirements.bootstrap_samples >= 20 && requirements.bootstrap_block_events > 0,
        "M3 v3 future bootstrap requirements are invalid"
    );
    ensure!(
        requirements.min_slice_events > 0
            && requirements.max_slice_brier_regression.is_finite()
            && requirements.max_slice_brier_regression >= 0.0,
        "M3 v3 future slice requirements are invalid"
    );
    Ok(())
}

fn validate_future_identity(identity: &M3V3FutureIdentity) -> anyhow::Result<()> {
    ensure!(
        identity.schema_version == M3_V3_FUTURE_SCHEMA_VERSION,
        "unsupported M3 v3 future identity schema"
    );
    ensure!(
        !identity.actionable,
        "M3 v3 future identity must be non-actionable"
    );
    validate_future_requirements(&identity.requirements)?;
    validate_m3_v3_calibration_artifact(&identity.calibrator)?;
    ensure!(
        identity.source_identity_sha256 == identity.calibrator.source_identity_sha256
            && identity.source_model_version == identity.calibrator.source_model_version
            && identity.frozen_cutoff_ms == identity.calibrator.frozen_cutoff_ms,
        "M3 v3 future identity/calibrator mismatch"
    );
    ensure!(
        identity.identity_sha256 == future_identity_hash(identity)?,
        "M3 v3 future identity hash mismatch"
    );
    Ok(())
}

fn future_identity_hash(identity: &M3V3FutureIdentity) -> anyhow::Result<String> {
    let mut unsigned = identity.clone();
    unsigned.identity_sha256.clear();
    let bytes = serde_json::to_vec(&unsigned)?;
    Ok(format!("sha256:{:x}", Sha256::digest(bytes)))
}

pub fn build_m3_v3_future_report(state: &M3V3FutureState) -> anyhow::Result<M3V3FutureReport> {
    validate_future_identity(&state.identity)?;
    ensure!(
        !state.actionable,
        "M3 v3 future state must be non-actionable"
    );
    let mut session_counts = BTreeMap::new();
    let mut volatility_counts = BTreeMap::new();
    for event in &state.events {
        *session_counts.entry(event.session.clone()).or_insert(0) += 1;
        *volatility_counts
            .entry(event.volatility_regime.clone())
            .or_insert(0) += 1;
    }
    if state.events.is_empty() {
        return Ok(M3V3FutureReport {
            schema_version: M3_V3_FUTURE_SCHEMA_VERSION.to_string(),
            identity_sha256: state.identity.identity_sha256.clone(),
            generated_at_ms: Utc::now().timestamp_millis(),
            events: 0,
            raw_metrics: None,
            calibrated_metrics: None,
            brier_improvement: None,
            log_loss_improvement: None,
            brier_improvement_ci95: None,
            log_loss_improvement_ci95: None,
            session_counts,
            volatility_counts,
            initial_checkpoint_reached: false,
            readiness: M3V3FutureReadiness::WaitingFutureSamples,
            blockers: vec![format!(
                "future_events<{}",
                state.identity.requirements.min_events
            )],
            actionable: false,
        });
    }
    let (raw_metrics, calibrated_metrics) = {
        let raw = state
            .events
            .iter()
            .map(|event| {
                (
                    event.target_settlement_ms,
                    event.raw_up_probability,
                    event.actual_up,
                )
            })
            .collect::<Vec<_>>();
        let calibrated = state
            .events
            .iter()
            .map(|event| {
                (
                    event.target_settlement_ms,
                    event.calibrated_up_probability,
                    event.actual_up,
                )
            })
            .collect::<Vec<_>>();
        (
            m2_probability_metrics(&raw, state.identity.requirements.high_confidence_threshold)?,
            m2_probability_metrics(
                &calibrated,
                state.identity.requirements.high_confidence_threshold,
            )?,
        )
    };
    let brier_interval = paired_improvement_interval(
        &state.events,
        state.identity.requirements.bootstrap_samples,
        state.identity.requirements.bootstrap_block_events,
        7_341_991,
        PairedLoss::Brier,
    )?;
    let log_loss_interval = paired_improvement_interval(
        &state.events,
        state.identity.requirements.bootstrap_samples,
        state.identity.requirements.bootstrap_block_events,
        9_991_337,
        PairedLoss::LogLoss,
    )?;
    let max_session_brier_regression = max_slice_brier_regression(
        &state.events,
        |event| event.session.as_str(),
        state.identity.requirements.min_slice_events,
    );
    let max_volatility_brier_regression = max_slice_brier_regression(
        &state.events,
        |event| event.volatility_regime.as_str(),
        state.identity.requirements.min_slice_events,
    );
    let evidence = M3V3FutureGateEvidence {
        events: state.events.len(),
        raw_brier: raw_metrics.brier,
        calibrated_brier: calibrated_metrics.brier,
        raw_log_loss: raw_metrics.log_loss,
        calibrated_log_loss: calibrated_metrics.log_loss,
        raw_ece: raw_metrics.ece,
        calibrated_ece: calibrated_metrics.ece,
        brier_improvement_ci95: brier_interval,
        log_loss_improvement_ci95: log_loss_interval,
        calibration_intercept: calibrated_metrics.calibration_intercept,
        calibration_slope: calibrated_metrics.calibration_slope,
        high_confidence_events: calibrated_metrics.high_confidence_events,
        high_confidence_error_rate: calibrated_metrics.high_confidence_error_rate,
        sessions: session_counts.len(),
        volatility_regimes: volatility_counts.len(),
        max_session_brier_regression,
        max_volatility_brier_regression,
    };
    let blockers = m3_v3_future_release_blockers(&evidence, &state.identity.requirements);
    let initial_checkpoint_reached =
        state.events.len() >= state.identity.requirements.initial_checkpoint_events;
    let readiness = if state.events.len() < state.identity.requirements.initial_checkpoint_events {
        M3V3FutureReadiness::Accumulating
    } else if state.events.len() < state.identity.requirements.min_events {
        M3V3FutureReadiness::InitialCheckpoint
    } else if blockers.is_empty() {
        M3V3FutureReadiness::ResearchValidated
    } else {
        M3V3FutureReadiness::ResearchRejected
    };
    Ok(M3V3FutureReport {
        schema_version: M3_V3_FUTURE_SCHEMA_VERSION.to_string(),
        identity_sha256: state.identity.identity_sha256.clone(),
        generated_at_ms: Utc::now().timestamp_millis(),
        events: state.events.len(),
        brier_improvement: Some(raw_metrics.brier - calibrated_metrics.brier),
        log_loss_improvement: Some(raw_metrics.log_loss - calibrated_metrics.log_loss),
        raw_metrics: Some(raw_metrics),
        calibrated_metrics: Some(calibrated_metrics),
        brier_improvement_ci95: Some(M3V3FutureInterval {
            lower: brier_interval.0,
            upper: brier_interval.1,
        }),
        log_loss_improvement_ci95: Some(M3V3FutureInterval {
            lower: log_loss_interval.0,
            upper: log_loss_interval.1,
        }),
        session_counts,
        volatility_counts,
        initial_checkpoint_reached,
        readiness,
        blockers,
        actionable: false,
    })
}

pub fn m3_v3_future_release_blockers(
    evidence: &M3V3FutureGateEvidence,
    requirements: &M3V3FutureRequirements,
) -> Vec<String> {
    let mut blockers = Vec::new();
    if evidence.events < requirements.min_events {
        blockers.push(format!("future_events<{}", requirements.min_events));
    }
    if evidence.calibrated_brier >= evidence.raw_brier {
        blockers.push("brier_not_better_than_raw_m3_v2".to_string());
    }
    if evidence.calibrated_log_loss >= evidence.raw_log_loss {
        blockers.push("log_loss_not_better_than_raw_m3_v2".to_string());
    }
    if evidence.brier_improvement_ci95.0 <= 0.0 {
        blockers.push("brier_improvement_interval_crosses_zero".to_string());
    }
    if evidence.log_loss_improvement_ci95.0 <= 0.0 {
        blockers.push("log_loss_improvement_interval_crosses_zero".to_string());
    }
    if evidence.calibrated_ece > evidence.raw_ece {
        blockers.push("ece_worse_than_raw_m3_v2".to_string());
    }
    if evidence.calibration_intercept.abs() > 0.1 {
        blockers.push("calibration_intercept_out_of_range".to_string());
    }
    if !(0.8..=1.2).contains(&evidence.calibration_slope) {
        blockers.push("calibration_slope_out_of_range".to_string());
    }
    if evidence.high_confidence_events < requirements.min_high_confidence_events {
        blockers.push(format!(
            "high_confidence_events<{}",
            requirements.min_high_confidence_events
        ));
    }
    if evidence
        .high_confidence_error_rate
        .is_some_and(|rate| rate > requirements.max_high_confidence_error_rate)
    {
        blockers.push("high_confidence_error_rate_too_high".to_string());
    }
    if evidence.sessions < requirements.min_sessions {
        blockers.push(format!("session_coverage<{}", requirements.min_sessions));
    }
    if evidence.volatility_regimes < requirements.min_volatility_regimes {
        blockers.push(format!(
            "volatility_regime_coverage<{}",
            requirements.min_volatility_regimes
        ));
    }
    if evidence.max_session_brier_regression > requirements.max_slice_brier_regression {
        blockers.push("material_session_brier_regression".to_string());
    }
    if evidence.max_volatility_brier_regression > requirements.max_slice_brier_regression {
        blockers.push("material_volatility_brier_regression".to_string());
    }
    blockers
}

#[derive(Debug, Clone, Copy)]
enum PairedLoss {
    Brier,
    LogLoss,
}

fn paired_improvement_interval(
    events: &[M3V3FutureEvent],
    samples: usize,
    block_events: usize,
    seed: u64,
    loss: PairedLoss,
) -> anyhow::Result<(f64, f64)> {
    ensure!(
        !events.is_empty() && samples >= 20 && block_events > 0,
        "invalid M3 v3 paired bootstrap configuration"
    );
    let improvements = events
        .iter()
        .map(|event| {
            let actual = f64::from(event.actual_up);
            match loss {
                PairedLoss::Brier => {
                    (event.raw_up_probability - actual).powi(2)
                        - (event.calibrated_up_probability - actual).powi(2)
                }
                PairedLoss::LogLoss => {
                    binary_log_loss(event.raw_up_probability, event.actual_up)
                        - binary_log_loss(event.calibrated_up_probability, event.actual_up)
                }
            }
        })
        .collect::<Vec<_>>();
    let blocks = improvements.chunks(block_events).collect::<Vec<_>>();
    let mut state = seed;
    let mut means = Vec::with_capacity(samples);
    for _ in 0..samples {
        let mut sum = 0.0;
        let mut count = 0;
        while count < improvements.len() {
            let block = blocks[m3_v3_next_index(&mut state, blocks.len())];
            for value in block {
                if count == improvements.len() {
                    break;
                }
                sum += value;
                count += 1;
            }
        }
        means.push(sum / count as f64);
    }
    means.sort_by(f64::total_cmp);
    Ok((m3_v3_quantile(&means, 0.025), m3_v3_quantile(&means, 0.975)))
}

fn max_slice_brier_regression<'a>(
    events: &'a [M3V3FutureEvent],
    key: impl Fn(&'a M3V3FutureEvent) -> &'a str,
    min_slice_events: usize,
) -> f64 {
    let mut slices = BTreeMap::<&str, Vec<&M3V3FutureEvent>>::new();
    for event in events {
        slices.entry(key(event)).or_default().push(event);
    }
    slices
        .values()
        .filter(|slice| slice.len() >= min_slice_events)
        .map(|slice| {
            slice
                .iter()
                .map(|event| {
                    let actual = f64::from(event.actual_up);
                    (event.calibrated_up_probability - actual).powi(2)
                        - (event.raw_up_probability - actual).powi(2)
                })
                .sum::<f64>()
                / slice.len() as f64
        })
        .fold(0.0_f64, f64::max)
}

fn binary_log_loss(probability: f64, actual_up: bool) -> f64 {
    let probability = probability.clamp(1e-9, 1.0 - 1e-9);
    if actual_up {
        -probability.ln()
    } else {
        -(1.0 - probability).ln()
    }
}

fn m3_v3_next_index(state: &mut u64, upper: usize) -> usize {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    (*state as usize) % upper
}

fn m3_v3_quantile(values: &[f64], probability: f64) -> f64 {
    let index = ((values.len() - 1) as f64 * probability).round() as usize;
    values[index]
}

fn append_future_events(output_dir: &Path, events: &[M3V3FutureEvent]) -> anyhow::Result<()> {
    if events.is_empty() {
        return Ok(());
    }
    let path = output_dir.join(M3_V3_FUTURE_EVENTS_FILE);
    let file = OpenOptions::new()
        .append(true)
        .open(&path)
        .with_context(|| format!("failed to append {}", path.display()))?;
    let mut writer = BufWriter::new(file);
    for event in events {
        writeln!(
            writer,
            "{},{},{},{},{:.12},{:.12},{},{},{},{}",
            event.event_cluster_id,
            event.model_version,
            event.observation_time_ms,
            event.target_settlement_ms,
            event.raw_up_probability,
            event.calibrated_up_probability,
            event.actual_up,
            event.session,
            event.volatility_regime,
            event.actionable,
        )?;
    }
    writer.flush()?;
    writer.get_ref().sync_all()?;
    Ok(())
}

fn persist_future_state_and_report(
    output_dir: &Path,
    state: &M3V3FutureState,
    report: &M3V3FutureReport,
) -> anyhow::Result<()> {
    crate::storage::atomic_json::write_pretty_durable(
        &output_dir.join(M3_V3_FUTURE_STATE_FILE),
        state,
    )?;
    crate::storage::atomic_json::write_pretty_durable(
        &output_dir.join(M3_V3_FUTURE_REPORT_FILE),
        report,
    )
}

struct M3V3UpdateLock {
    path: PathBuf,
}

impl M3V3UpdateLock {
    fn acquire(path: &Path) -> anyhow::Result<Self> {
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .with_context(|| {
                format!("M3 v3 future update is already running: {}", path.display())
            })?;
        Ok(Self {
            path: path.to_path_buf(),
        })
    }
}

impl Drop for M3V3UpdateLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn sigmoid(value: f64) -> f64 {
    let value = value.clamp(-35.0, 35.0);
    if value >= 0.0 {
        1.0 / (1.0 + (-value).exp())
    } else {
        let exp = value.exp();
        exp / (1.0 + exp)
    }
}
