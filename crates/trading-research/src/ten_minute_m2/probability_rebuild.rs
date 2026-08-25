use anyhow::ensure;
use serde::{Deserialize, Serialize};
use trading_core::probability_math::sigmoid_clamped_35 as sigmoid;

use super::{M2DatasetRow, M2Phase};

mod persistence;
mod pipeline;
mod report;
mod training;
mod validation;

pub use persistence::persist_probability_rebuild_report_atomic;
pub use pipeline::{ProbabilityRebuildRunOutput, run_probability_rebuild};
pub use report::{
    PROBABILITY_REBUILD_REPORT_SCHEMA_VERSION, ProbabilityRebuildGateDecision,
    ProbabilityRebuildGateEvidence, ProbabilityRebuildGateThresholds,
    ProbabilityRebuildRunReportV1, evaluate_probability_rebuild_gates,
};
pub use training::{
    ProbabilityRebuildPhaseFit, ProbabilityRebuildTrainingConfig, fit_rebuilt_phase_probability,
};
pub use validation::{
    ProbabilityRebuildCalibrationChoice, ProbabilityRebuildValidationConfig,
    ProbabilityRebuildValidationFold, ProbabilityRebuildValidationOutput,
    ProbabilityRebuildValidationReport, validate_rebuilt_phase_probability,
};

pub const PROBABILITY_REBUILD_SCHEMA_VERSION: &str = "ten-minute-m2-m3-probability-rebuild.v1";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RebuiltProbabilityArtifactV1 {
    pub schema_version: String,
    pub model_version: String,
    pub protocol_hash: String,
    pub phase: M2Phase,
    pub trained_through_ms: i64,
    pub sigma_reference_bps: f64,
    pub volatility_support_bps: [f64; 2],
    pub feature_means: [f64; 2],
    pub feature_scales: [f64; 2],
    pub coefficients: [f64; 3],
    pub temperature_intercept: f64,
    pub temperature_slope: f64,
    pub blockers: Vec<String>,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RebuiltProbabilityPrediction {
    pub up_probability: f64,
    pub down_probability: f64,
    pub raw_logit: f64,
    pub calibrated_logit: f64,
    pub feature_values: [f64; 2],
    pub actionable: bool,
}

pub fn validate_rebuilt_probability_artifact(
    model: &RebuiltProbabilityArtifactV1,
) -> anyhow::Result<()> {
    ensure!(
        model.schema_version == PROBABILITY_REBUILD_SCHEMA_VERSION,
        "unsupported probability rebuild schema `{}`",
        model.schema_version
    );
    ensure!(
        !model.model_version.is_empty() && !model.protocol_hash.is_empty(),
        "probability rebuild identity is empty"
    );
    ensure!(
        model.trained_through_ms > 0,
        "probability rebuild training cutoff is invalid"
    );
    ensure!(
        model.sigma_reference_bps.is_finite() && model.sigma_reference_bps > 0.0,
        "probability rebuild reference volatility is invalid"
    );
    let [support_low, support_high] = model.volatility_support_bps;
    ensure!(
        support_low.is_finite()
            && support_high.is_finite()
            && support_low > 0.0
            && support_low <= support_high,
        "probability rebuild volatility support is invalid"
    );
    ensure!(
        model.feature_means.iter().all(|value| value.is_finite())
            && model
                .feature_scales
                .iter()
                .all(|value| value.is_finite() && *value > 0.0)
            && model.coefficients.iter().all(|value| value.is_finite()),
        "probability rebuild model contains invalid coefficients"
    );
    ensure!(
        model.temperature_intercept.is_finite()
            && model.temperature_slope.is_finite()
            && model.temperature_slope > 0.0,
        "probability rebuild temperature scale is invalid"
    );
    for volatility_bps in model.volatility_support_bps {
        let log_volatility = (volatility_bps / model.sigma_reference_bps).ln();
        let derivative_scale = model.coefficients[1] / model.feature_scales[0]
            + model.coefficients[2] / model.feature_scales[1] * log_volatility;
        ensure!(
            derivative_scale > 0.0,
            "probability rebuild distance response is not monotone inside volatility support"
        );
    }
    ensure!(
        !model.actionable,
        "probability rebuild research artifact cannot be actionable"
    );
    Ok(())
}

pub fn predict_rebuilt_probability(
    model: &RebuiltProbabilityArtifactV1,
    row: &M2DatasetRow,
) -> anyhow::Result<RebuiltProbabilityPrediction> {
    validate_rebuilt_probability_artifact(model)?;
    ensure!(
        row.phase == model.phase,
        "probability rebuild row phase does not match model phase"
    );
    ensure!(
        row.observation_time_ms > model.trained_through_ms,
        "probability rebuild model is not prior to prediction timestamp"
    );
    ensure!(
        row.m0_remaining_volatility_bps.is_finite() && row.m0_remaining_volatility_bps > 0.0,
        "probability rebuild row volatility is invalid"
    );
    ensure!(
        row.distance_to_strike_bps.is_finite() && row.remaining_secs == row.phase.remaining_secs(),
        "probability rebuild row distance or horizon is invalid"
    );
    let remaining_fraction = row.remaining_secs as f64 / 600.0;
    let z_remaining =
        row.distance_to_strike_bps / (row.m0_remaining_volatility_bps * remaining_fraction.sqrt());
    let log_volatility = (row.m0_remaining_volatility_bps / model.sigma_reference_bps).ln();
    let feature_values = [z_remaining, z_remaining * log_volatility];
    ensure!(
        feature_values.iter().all(|value| value.is_finite()),
        "probability rebuild derived feature is invalid"
    );
    let raw_logit = model.coefficients[0]
        + model.coefficients[1] * (feature_values[0] - model.feature_means[0])
            / model.feature_scales[0]
        + model.coefficients[2] * (feature_values[1] - model.feature_means[1])
            / model.feature_scales[1];
    let calibrated_logit = model.temperature_intercept + model.temperature_slope * raw_logit;
    ensure!(
        raw_logit.is_finite() && calibrated_logit.is_finite(),
        "probability rebuild logit is invalid"
    );
    let up_probability = sigmoid(calibrated_logit);
    Ok(RebuiltProbabilityPrediction {
        up_probability,
        down_probability: 1.0 - up_probability,
        raw_logit,
        calibrated_logit,
        feature_values,
        actionable: false,
    })
}
