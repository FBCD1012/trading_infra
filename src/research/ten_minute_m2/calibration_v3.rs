use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, OpenOptions},
    io::{BufWriter, Write},
    path::{Path, PathBuf},
};

use super::{
    M2Candidate, M2FutureEvent, M2ProbabilityMetrics, load_m2_future_state, m2_probability_metrics,
};
use crate::research::oos_kernel::sha256_prefixed;
use anyhow::{Context, ensure};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use trading_infra::storage::managed_csv::initialize_new;

mod fit;
mod fit_math;
mod future_lifecycle;
mod future_support;

pub use fit::*;
pub use fit_math::*;
pub use future_lifecycle::*;
pub use future_support::*;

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

fn sigmoid(value: f64) -> f64 {
    let value = value.clamp(-35.0, 35.0);
    if value >= 0.0 {
        1.0 / (1.0 + (-value).exp())
    } else {
        let exp = value.exp();
        exp / (1.0 + exp)
    }
}
