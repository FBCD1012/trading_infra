use anyhow::ensure;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const M3_V3_CALIBRATION_SCHEMA_VERSION: &str = "ten-minute-m3-calibration.v3";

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
    pub source_candidate: String,
    pub source_model_version: String,
    pub frozen_cutoff_ms: i64,
    pub development_events: usize,
    pub parameters: M3V3CalibrationParameters,
    pub actionable: bool,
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

pub fn freeze_m3_v3_calibration_artifact(
    source_model_version: &str,
    frozen_cutoff_ms: i64,
    development_events: usize,
    parameters: M3V3CalibrationParameters,
) -> anyhow::Result<M3V3CalibrationArtifact> {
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
        !artifact.source_model_version.is_empty(),
        "M3 v3 source model version is empty"
    );
    ensure!(artifact.frozen_cutoff_ms > 0, "M3 v3 cutoff is invalid");
    ensure!(
        artifact.development_events > 0,
        "M3 v3 development cohort is empty"
    );
    ensure!(!artifact.actionable, "M3 v3 artifact must be non-actionable");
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

fn artifact_hash(artifact: &M3V3CalibrationArtifact) -> anyhow::Result<String> {
    let mut unsigned = artifact.clone();
    unsigned.artifact_sha256.clear();
    let bytes = serde_json::to_vec(&unsigned)?;
    Ok(format!("sha256:{:x}", Sha256::digest(bytes)))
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
