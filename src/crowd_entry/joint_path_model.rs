use anyhow::ensure;
use serde::{Deserialize, Serialize};

use crate::crowd_entry::joint_path::{
    JOINT_FRAME_SCHEMA_VERSION, JOINT_PATH_PROTOCOL_VERSION, JointPathBlockV1,
    JointPathFeatureSpecV1,
};

pub const JOINT_PATH_ARTIFACT_VERSION: &str = "crowd_entry_joint_path_artifact.v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JointPathCalibrationStateV1 {
    Accepted,
    Rejected,
    InsufficientData,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JointPathCalibrationMethodV1 {
    Identity,
    Platt,
    Beta,
}

impl Default for JointPathCalibrationMethodV1 {
    fn default() -> Self {
        Self::Platt
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JointPathCalibrationV1 {
    pub state: JointPathCalibrationStateV1,
    #[serde(default)]
    pub method: JointPathCalibrationMethodV1,
    pub intercept: f64,
    pub slope: f64,
    #[serde(default)]
    pub beta_log_one_minus_slope: f64,
    pub fitted_sample_count: usize,
    pub accepted_reason: Option<String>,
    pub blockers: Vec<String>,
}

pub fn apply_joint_path_calibration(
    raw_p_up: f64,
    calibration: &JointPathCalibrationV1,
) -> anyhow::Result<f64> {
    ensure!(
        raw_p_up.is_finite() && (0.0..=1.0).contains(&raw_p_up),
        "raw probability is invalid"
    );
    if calibration.method == JointPathCalibrationMethodV1::Identity {
        return Ok(raw_p_up);
    }
    let probability = raw_p_up.clamp(1e-6, 1.0 - 1e-6);
    let linear = match calibration.method {
        JointPathCalibrationMethodV1::Identity => unreachable!("identity returned above"),
        JointPathCalibrationMethodV1::Platt => {
            calibration.intercept + calibration.slope * (probability / (1.0 - probability)).ln()
        }
        JointPathCalibrationMethodV1::Beta => {
            calibration.intercept
                + calibration.slope * probability.ln()
                + calibration.beta_log_one_minus_slope * (1.0 - probability).ln()
        }
    };
    ensure!(linear.is_finite(), "calibrated probability is invalid");
    let calibrated = if linear >= 0.0 {
        1.0 / (1.0 + (-linear).exp())
    } else {
        let exponential = linear.exp();
        exponential / (1.0 + exponential)
    };
    Ok(calibrated.clamp(1e-6, 1.0 - 1e-6))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JointPathValidationMetricsV1 {
    pub fold_count: usize,
    pub scored_sample_count: usize,
    pub raw_brier: Option<f64>,
    pub calibrated_brier: Option<f64>,
    pub raw_log_loss: Option<f64>,
    pub calibrated_log_loss: Option<f64>,
    pub v5_brier: Option<f64>,
    pub v5_log_loss: Option<f64>,
    pub baseline_brier: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CrowdEntryJointPathArtifactV1 {
    pub artifact_version: String,
    pub artifact_id: String,
    pub protocol_version: String,
    pub protocol_hash: String,
    pub frame_schema_version: String,
    pub built_at_ms: i64,
    pub training_start_ms: i64,
    pub training_cutoff_ms: i64,
    pub valid_until_ms: i64,
    pub feature_spec: JointPathFeatureSpecV1,
    pub blocks: Vec<JointPathBlockV1>,
    pub min_effective_neighbors: f64,
    pub min_valid_paths: usize,
    pub calibration: JointPathCalibrationV1,
    pub validation: JointPathValidationMetricsV1,
}

impl CrowdEntryJointPathArtifactV1 {
    pub fn validate_structure(&self) -> anyhow::Result<()> {
        ensure!(
            self.artifact_version == JOINT_PATH_ARTIFACT_VERSION,
            "unsupported joint-path artifact version {}",
            self.artifact_version
        );
        ensure!(!self.artifact_id.trim().is_empty(), "artifact_id is empty");
        ensure!(
            self.protocol_version == JOINT_PATH_PROTOCOL_VERSION,
            "unsupported joint-path protocol {}",
            self.protocol_version
        );
        ensure!(
            !self.protocol_hash.trim().is_empty(),
            "protocol_hash is empty"
        );
        ensure!(
            self.frame_schema_version == JOINT_FRAME_SCHEMA_VERSION,
            "unsupported frame schema {}",
            self.frame_schema_version
        );
        ensure!(
            self.training_start_ms > 0
                && self.training_start_ms <= self.training_cutoff_ms
                && self.training_cutoff_ms <= self.built_at_ms
                && self.built_at_ms <= self.valid_until_ms,
            "artifact time bounds are invalid"
        );
        self.feature_spec.validate()?;
        ensure!(
            !self.blocks.is_empty(),
            "joint-path block reservoir is empty"
        );
        let feature_count = self.feature_spec.names.len();
        for block in &self.blocks {
            ensure!(!block.block_id.trim().is_empty(), "block_id is empty");
            ensure!(
                !block.sequence_id.trim().is_empty(),
                "block sequence_id is empty"
            );
            ensure!(
                block.anchor_features.len() == feature_count,
                "block anchor_features length does not match feature spec"
            );
            ensure!(
                block.anchor_features.iter().all(|value| value.is_finite()),
                "block anchor_features contains a non-finite value"
            );
            ensure!(!block.steps.is_empty(), "joint-path block has no steps");
            let mut previous_index = None;
            let mut previous_ts = None;
            for step in &block.steps {
                ensure!(
                    step.source_end_ts_ms > 0 && step.source_end_ts_ms <= self.training_cutoff_ms,
                    "block step lies beyond the training cutoff"
                );
                ensure!(
                    step.log_return_5s.is_finite(),
                    "block step log_return_5s is not finite"
                );
                ensure!(
                    step.next_state_features.len() == feature_count,
                    "block step next_state_features length does not match feature spec"
                );
                ensure!(
                    step.next_state_features
                        .iter()
                        .all(|value| value.is_finite()),
                    "block step next_state_features contains a non-finite value"
                );
                if let Some(previous_index) = previous_index {
                    ensure!(
                        step.source_frame_index == previous_index + 1,
                        "block source frame indexes are not contiguous"
                    );
                }
                if let Some(previous_ts) = previous_ts {
                    ensure!(
                        step.source_end_ts_ms > previous_ts,
                        "block source timestamps are not increasing"
                    );
                }
                previous_index = Some(step.source_frame_index);
                previous_ts = Some(step.source_end_ts_ms);
            }
        }
        ensure!(
            self.min_effective_neighbors.is_finite() && self.min_effective_neighbors > 0.0,
            "min_effective_neighbors must be finite and positive"
        );
        ensure!(self.min_valid_paths > 0, "min_valid_paths must be positive");
        validate_calibration(&self.calibration)?;
        validate_metrics(&self.validation)?;
        Ok(())
    }

    pub fn validate_for_runtime(&self, now_ms: i64) -> anyhow::Result<()> {
        self.validate_structure()?;
        ensure!(
            self.calibration.state == JointPathCalibrationStateV1::Accepted,
            "joint-path calibration is not accepted"
        );
        ensure!(
            now_ms >= self.built_at_ms,
            "runtime clock predates artifact"
        );
        ensure!(
            now_ms <= self.valid_until_ms,
            "joint-path artifact has expired"
        );
        Ok(())
    }
}

fn validate_calibration(calibration: &JointPathCalibrationV1) -> anyhow::Result<()> {
    ensure!(
        calibration.intercept.is_finite(),
        "calibration intercept is not finite"
    );
    ensure!(
        calibration.slope.is_finite(),
        "calibration slope is not finite"
    );
    ensure!(
        calibration.beta_log_one_minus_slope.is_finite(),
        "calibration beta coefficient is not finite"
    );
    match calibration.method {
        JointPathCalibrationMethodV1::Identity => {
            ensure!(
                calibration.intercept == 0.0
                    && calibration.slope == 1.0
                    && calibration.beta_log_one_minus_slope == 0.0,
                "identity calibration parameters are not canonical"
            );
        }
        JointPathCalibrationMethodV1::Platt => {}
        JointPathCalibrationMethodV1::Beta => {}
    }
    if calibration.state == JointPathCalibrationStateV1::Accepted {
        ensure!(
            calibration.fitted_sample_count > 0,
            "accepted calibration has no fitted samples"
        );
        ensure!(
            calibration
                .accepted_reason
                .as_deref()
                .is_some_and(|reason| !reason.trim().is_empty()),
            "accepted calibration reason is missing"
        );
        ensure!(
            calibration.blockers.is_empty(),
            "accepted calibration contains blockers"
        );
    }
    Ok(())
}

fn validate_metrics(metrics: &JointPathValidationMetricsV1) -> anyhow::Result<()> {
    for (name, value) in [
        ("raw_brier", metrics.raw_brier),
        ("calibrated_brier", metrics.calibrated_brier),
        ("raw_log_loss", metrics.raw_log_loss),
        ("calibrated_log_loss", metrics.calibrated_log_loss),
        ("v5_brier", metrics.v5_brier),
        ("v5_log_loss", metrics.v5_log_loss),
        ("baseline_brier", Some(metrics.baseline_brier)),
    ] {
        if let Some(value) = value {
            ensure!(
                value.is_finite() && value >= 0.0,
                "validation metric {name} must be finite and non-negative"
            );
        }
    }
    Ok(())
}
