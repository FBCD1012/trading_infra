use serde::{Deserialize, Serialize};

use crate::crowd_entry::joint_path_model::{
    JointPathCalibrationStateV1, JointPathCalibrationV1, JointPathValidationMetricsV1,
};

use super::calibration::FoldPredictionV1;

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct ArtifactAcceptanceConfigV1 {
    pub min_folds: usize,
    pub min_scored_samples: usize,
    pub material_improvement: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JointPathFoldReportV1 {
    pub fold_index: usize,
    pub training_samples: usize,
    pub validation_samples: usize,
    pub raw_prediction_count: usize,
    pub calibrated_prediction_count: usize,
    pub calibration_trained_through_fold: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JointPathTrainingReportV1 {
    pub protocol_hash: String,
    pub fold_reports: Vec<JointPathFoldReportV1>,
    pub oos_predictions: Vec<FoldPredictionV1>,
    pub validation: JointPathValidationMetricsV1,
    pub calibration: JointPathCalibrationV1,
    pub final_block_count: usize,
}

pub fn evaluate_artifact_acceptance(
    metrics: &JointPathValidationMetricsV1,
    fitted_calibration: Option<(f64, f64, usize)>,
    config: ArtifactAcceptanceConfigV1,
) -> JointPathCalibrationV1 {
    let mut blockers = Vec::new();
    let insufficient = metrics.fold_count < config.min_folds
        || metrics.scored_sample_count < config.min_scored_samples
        || fitted_calibration.is_none()
        || metrics.raw_brier.is_none()
        || metrics.calibrated_brier.is_none()
        || metrics.raw_log_loss.is_none()
        || metrics.calibrated_log_loss.is_none();
    if metrics.fold_count < config.min_folds {
        blockers.push(format!(
            "walk-forward folds {}/{}",
            metrics.fold_count, config.min_folds
        ));
    }
    if metrics.scored_sample_count < config.min_scored_samples {
        blockers.push(format!(
            "scored samples {}/{}",
            metrics.scored_sample_count, config.min_scored_samples
        ));
    }
    if fitted_calibration.is_none() {
        blockers.push("calibration model is unavailable".to_owned());
    }
    match (
        metrics.raw_brier,
        metrics.calibrated_brier,
        metrics.raw_log_loss,
        metrics.calibrated_log_loss,
    ) {
        (Some(raw_brier), Some(calibrated_brier), Some(raw_log), Some(calibrated_log)) => {
            if calibrated_brier > raw_brier {
                blockers.push("calibrated Brier is worse than raw Brier".to_owned());
            }
            if calibrated_log > raw_log {
                blockers.push("calibrated log loss is worse than raw log loss".to_owned());
            }
            if raw_brier - calibrated_brier < config.material_improvement
                && raw_log - calibrated_log < config.material_improvement
            {
                blockers.push("calibration lacks material OOS improvement".to_owned());
            }
            if calibrated_brier >= metrics.baseline_brier {
                blockers.push("calibrated Brier does not beat the 0.5 baseline".to_owned());
            }
            match (metrics.v5_brier, metrics.v5_log_loss) {
                (Some(v5_brier), Some(v5_log)) => {
                    if calibrated_brier >= v5_brier || calibrated_log >= v5_log {
                        blockers.push("calibrated v6 does not beat v5 on both metrics".to_owned());
                    }
                }
                _ => blockers.push("v5 same-timestamp comparison is unavailable".to_owned()),
            }
        }
        _ => blockers.push("raw/calibrated OOS metrics are incomplete".to_owned()),
    }
    let (intercept, slope, fitted_sample_count) = fitted_calibration.unwrap_or((0.0, 1.0, 0));
    let state = if blockers.is_empty() {
        JointPathCalibrationStateV1::Accepted
    } else if insufficient {
        JointPathCalibrationStateV1::InsufficientData
    } else {
        JointPathCalibrationStateV1::Rejected
    };
    JointPathCalibrationV1 {
        state,
        intercept,
        slope,
        fitted_sample_count,
        accepted_reason: (state == JointPathCalibrationStateV1::Accepted)
            .then(|| "purged walk-forward Brier and log loss passed".to_owned()),
        blockers,
    }
}
