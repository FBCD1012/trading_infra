use std::collections::BTreeMap;

use anyhow::ensure;
use serde::{Deserialize, Serialize};

pub const M0_VALIDATION_SCHEMA_VERSION: &str = "ten-minute-m0-validation.v1";
pub const M0_RUNTIME_SCHEMA_VERSION: &str = "ten-minute-m0-runtime.v1";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M0ScoredEvent {
    pub event_cluster_id: String,
    pub sample_time_ms: i64,
    pub target_ms: i64,
    pub probability: f64,
    pub raw_structural_up_probability: f64,
    pub actual_up: f64,
    pub flat: bool,
    pub remaining_volatility_bps: Option<f64>,
    pub internal_missing_count: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum M0ProbabilityReadiness {
    ResearchProbability,
    FutureOosPassed,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct M0RuntimeChannelV1 {
    pub available: bool,
    pub model_version: Option<String>,
    pub up_probability: Option<f64>,
    pub down_probability: Option<f64>,
    pub blockers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M0RuntimeValidationV1 {
    pub readiness: M0ProbabilityReadiness,
    pub future_events: usize,
    pub required_future_events: usize,
    pub metrics: M0MetricSummary,
    pub blockers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M0RuntimeSnapshotV1 {
    pub schema_version: String,
    pub generated_at_ms: i64,
    pub event_cluster_id: String,
    pub window_start_ms: i64,
    pub target_settlement_ms: i64,
    pub protocol_hash: String,
    pub raw_structural_up_probability: Option<f64>,
    pub internal: M0RuntimeChannelV1,
    pub poly: M0RuntimeChannelV1,
    pub validation: M0RuntimeValidationV1,
    pub order_book_ready: bool,
    pub poly_quote_age_ms: Option<i64>,
    pub blockers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M0ValidationRequirements {
    pub min_future_events: usize,
    pub min_future_span_hours: u64,
    pub min_events_per_session: usize,
    pub min_events_per_volatility_bucket: usize,
    pub min_high_confidence_events: usize,
    pub max_ece: f64,
    pub min_calibration_slope: f64,
    pub max_calibration_slope: f64,
    pub max_abs_calibration_intercept: f64,
    pub max_high_confidence_calibration_gap: f64,
    pub min_slice_events: usize,
    pub max_slice_brier_degradation: f64,
    pub bootstrap_iterations: usize,
    pub bootstrap_seed: u64,
}

impl Default for M0ValidationRequirements {
    fn default() -> Self {
        Self {
            min_future_events: 240,
            min_future_span_hours: 48,
            min_events_per_session: 50,
            min_events_per_volatility_bucket: 50,
            min_high_confidence_events: 50,
            max_ece: 0.04,
            min_calibration_slope: 0.80,
            max_calibration_slope: 1.20,
            max_abs_calibration_intercept: 0.15,
            max_high_confidence_calibration_gap: 0.10,
            min_slice_events: 30,
            max_slice_brier_degradation: 0.02,
            bootstrap_iterations: 2_000,
            bootstrap_seed: 0x4d30_4f4f_5301,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct M0MetricSummary {
    pub events: usize,
    pub up_rate: f64,
    pub mean_probability: f64,
    pub brier: f64,
    pub raw_brier: f64,
    pub base_brier: f64,
    pub log_loss: f64,
    pub raw_log_loss: f64,
    pub base_log_loss: f64,
    pub ece: f64,
    pub calibration_intercept: Option<f64>,
    pub calibration_slope: Option<f64>,
    pub high_confidence_events: usize,
    pub high_confidence_accuracy: Option<f64>,
    pub high_confidence_mean_confidence: Option<f64>,
    pub high_confidence_calibration_gap: Option<f64>,
    pub brier_improvement_ci_low: Option<f64>,
    pub brier_improvement_ci_high: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct M0ChallengerComparison {
    pub matched_events: usize,
    pub internal_brier: f64,
    pub poly_brier: f64,
    pub internal_log_loss: f64,
    pub poly_log_loss: f64,
    pub brier_delta_ci_low: Option<f64>,
    pub brier_delta_ci_high: Option<f64>,
    pub enhancement_useful: bool,
    pub blockers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M0ValidationReport {
    pub readiness: M0ProbabilityReadiness,
    pub internal: M0MetricSummary,
    pub session_events: BTreeMap<String, usize>,
    pub volatility_events: BTreeMap<String, usize>,
    pub slice_metrics: BTreeMap<String, M0MetricSummary>,
    pub poly_comparison: Option<M0ChallengerComparison>,
    pub blockers: Vec<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum M0HistoricalEvaluationKind {
    #[default]
    SealedOos,
    HistoricalChronologicalHoldout,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M0ValidationStateV1 {
    pub schema_version: String,
    pub protocol_hash: String,
    pub internal_model_version: String,
    pub poly_model_version: Option<String>,
    pub frozen_at_ms: i64,
    #[serde(default)]
    pub historical_evaluation_kind: M0HistoricalEvaluationKind,
    pub sealed_oos_internal_events: Vec<M0ScoredEvent>,
    pub sealed_oos_poly_events: Vec<M0ScoredEvent>,
    pub sealed_oos_report: M0ValidationReport,
    pub future_internal_events: Vec<M0ScoredEvent>,
    pub future_poly_events: Vec<M0ScoredEvent>,
    pub future_report: M0ValidationReport,
}

pub fn validate_m0_validation_state(
    state: &M0ValidationStateV1,
    expected_protocol_hash: &str,
) -> anyhow::Result<()> {
    ensure!(
        state.schema_version == M0_VALIDATION_SCHEMA_VERSION,
        "unsupported M0 validation state schema"
    );
    ensure!(
        !expected_protocol_hash.trim().is_empty() && state.protocol_hash == expected_protocol_hash,
        "M0 validation state protocol mismatch"
    );
    ensure!(
        !state.internal_model_version.trim().is_empty(),
        "M0 validation state is missing Internal model identity"
    );
    ensure!(
        state.frozen_at_ms >= 0,
        "M0 validation state frozen timestamp is invalid"
    );
    Ok(())
}
