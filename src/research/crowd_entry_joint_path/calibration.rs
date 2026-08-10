use anyhow::ensure;
use serde::{Deserialize, Serialize};

use crate::crowd_entry::joint_path_model::JointPathCalibrationMethodV1;

const LOGIT_EPSILON: f64 = 1e-6;
const RIDGE_LAMBDA: f64 = 1.0;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FoldPredictionV1 {
    pub fold_index: usize,
    pub signal_ts_ms: i64,
    pub target_ts_ms: i64,
    pub raw_p_up: f64,
    pub event_up: bool,
    pub calibrated_p_up: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JointPathPlattModelV1 {
    pub intercept: f64,
    pub slope: f64,
    pub fitted_sample_count: usize,
    pub trained_through_fold: usize,
    pub trained_through_target_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CalibrationCandidateEvidenceV1 {
    pub method: JointPathCalibrationMethodV1,
    pub inner_fold_count: usize,
    pub scored_sample_count: usize,
    pub brier: f64,
    pub log_loss: f64,
    pub brier_improvement: f64,
    pub log_loss_improvement: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NestedCalibrationSelectionV1 {
    pub method: JointPathCalibrationMethodV1,
    pub intercept: f64,
    pub slope: f64,
    pub beta_log_one_minus_slope: f64,
    pub fitted_sample_count: usize,
    pub trained_through_fold: Option<usize>,
    pub trained_through_target_ms: Option<i64>,
    pub inner_fold_count: usize,
    pub identity_brier: Option<f64>,
    pub identity_log_loss: Option<f64>,
    pub candidate_evidence: Vec<CalibrationCandidateEvidenceV1>,
    pub selection_blockers: Vec<String>,
}

impl Default for NestedCalibrationSelectionV1 {
    fn default() -> Self {
        Self {
            method: JointPathCalibrationMethodV1::Identity,
            intercept: 0.0,
            slope: 1.0,
            beta_log_one_minus_slope: 0.0,
            fitted_sample_count: 0,
            trained_through_fold: None,
            trained_through_target_ms: None,
            inner_fold_count: 0,
            identity_brier: None,
            identity_log_loss: None,
            candidate_evidence: Vec::new(),
            selection_blockers: vec!["nested prior OOS evidence is unavailable".to_owned()],
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct CalibrationParametersV1 {
    intercept: f64,
    slope: f64,
    beta_log_one_minus_slope: f64,
}

pub fn select_nested_prior_calibration(
    predictions: &[FoldPredictionV1],
    current_outer_fold: usize,
    min_samples: usize,
    material_improvement: f64,
) -> anyhow::Result<NestedCalibrationSelectionV1> {
    ensure!(
        min_samples > 0,
        "minimum calibration samples must be positive"
    );
    ensure!(
        material_improvement.is_finite() && material_improvement >= 0.0,
        "material calibration improvement must be finite and non-negative"
    );
    let mut eligible = predictions
        .iter()
        .filter(|prediction| {
            prediction.fold_index < current_outer_fold
                && valid_probability(prediction.raw_p_up)
                && prediction.target_ts_ms >= prediction.signal_ts_ms
        })
        .collect::<Vec<_>>();
    eligible.sort_by_key(|prediction| {
        (
            prediction.fold_index,
            prediction.target_ts_ms,
            prediction.signal_ts_ms,
        )
    });
    if eligible.is_empty() {
        return Ok(NestedCalibrationSelectionV1::default());
    }

    let trained_through_fold = eligible.iter().map(|row| row.fold_index).max();
    let trained_through_target_ms = eligible.iter().map(|row| row.target_ts_ms).max();
    let mut folds = eligible
        .iter()
        .map(|row| row.fold_index)
        .collect::<Vec<_>>();
    folds.sort_unstable();
    folds.dedup();

    let mut identity_oos = Vec::new();
    let mut platt_oos = Vec::new();
    let mut beta_oos = Vec::new();
    let mut inner_fold_count = 0usize;
    for validation_fold in folds {
        let training = eligible
            .iter()
            .copied()
            .filter(|row| row.fold_index < validation_fold)
            .collect::<Vec<_>>();
        let validation = eligible
            .iter()
            .copied()
            .filter(|row| row.fold_index == validation_fold)
            .collect::<Vec<_>>();
        if training.len() < min_samples || validation.is_empty() || !has_both_outcomes(&training) {
            continue;
        }
        let platt = fit_platt(&training)?;
        let beta = fit_beta(&training)?;
        for row in validation {
            identity_oos.push((row.raw_p_up, row.event_up));
            platt_oos.push((
                apply_parameters(row.raw_p_up, JointPathCalibrationMethodV1::Platt, platt)?,
                row.event_up,
            ));
            beta_oos.push((
                apply_parameters(row.raw_p_up, JointPathCalibrationMethodV1::Beta, beta)?,
                row.event_up,
            ));
        }
        inner_fold_count += 1;
    }

    let mut selection = NestedCalibrationSelectionV1 {
        fitted_sample_count: eligible.len(),
        trained_through_fold,
        trained_through_target_ms,
        inner_fold_count,
        ..NestedCalibrationSelectionV1::default()
    };
    let Some((identity_brier, identity_log_loss, _)) = probability_metrics(identity_oos) else {
        selection.selection_blockers =
            vec!["nested prior OOS evidence is unavailable; Identity retained".to_owned()];
        return Ok(selection);
    };
    selection.identity_brier = Some(identity_brier);
    selection.identity_log_loss = Some(identity_log_loss);

    for (method, values) in [
        (JointPathCalibrationMethodV1::Platt, platt_oos),
        (JointPathCalibrationMethodV1::Beta, beta_oos),
    ] {
        if let Some((brier, log_loss, scored_sample_count)) = probability_metrics(values) {
            selection
                .candidate_evidence
                .push(CalibrationCandidateEvidenceV1 {
                    method,
                    inner_fold_count,
                    scored_sample_count,
                    brier,
                    log_loss,
                    brier_improvement: identity_brier - brier,
                    log_loss_improvement: identity_log_loss - log_loss,
                });
        }
    }
    let selected_method = selection
        .candidate_evidence
        .iter()
        .filter(|evidence| {
            evidence.brier_improvement >= material_improvement
                && evidence.log_loss_improvement >= material_improvement
        })
        .min_by(|left, right| {
            (left.brier + left.log_loss)
                .total_cmp(&(right.brier + right.log_loss))
                .then_with(|| method_rank(left.method).cmp(&method_rank(right.method)))
        })
        .map(|evidence| evidence.method)
        .unwrap_or(JointPathCalibrationMethodV1::Identity);

    let parameters = match selected_method {
        JointPathCalibrationMethodV1::Identity => CalibrationParametersV1 {
            intercept: 0.0,
            slope: 1.0,
            beta_log_one_minus_slope: 0.0,
        },
        JointPathCalibrationMethodV1::Platt => fit_platt(&eligible)?,
        JointPathCalibrationMethodV1::Beta => fit_beta(&eligible)?,
    };
    selection.method = selected_method;
    selection.intercept = parameters.intercept;
    selection.slope = parameters.slope;
    selection.beta_log_one_minus_slope = parameters.beta_log_one_minus_slope;
    selection.selection_blockers = if selected_method == JointPathCalibrationMethodV1::Identity {
        vec![
            "no fitted calibrator achieved material improvement on both inner OOS metrics; Identity retained"
                .to_owned(),
        ]
    } else {
        Vec::new()
    };
    Ok(selection)
}

pub fn apply_nested_calibration_selection(
    raw_p_up: f64,
    selection: &NestedCalibrationSelectionV1,
) -> anyhow::Result<f64> {
    apply_parameters(
        raw_p_up,
        selection.method,
        CalibrationParametersV1 {
            intercept: selection.intercept,
            slope: selection.slope,
            beta_log_one_minus_slope: selection.beta_log_one_minus_slope,
        },
    )
}

pub fn fit_prior_fold_calibrator(
    predictions: &[FoldPredictionV1],
    current_fold: usize,
    min_samples: usize,
) -> anyhow::Result<Option<JointPathPlattModelV1>> {
    ensure!(
        min_samples > 0,
        "minimum calibration samples must be positive"
    );
    let mut eligible = predictions
        .iter()
        .filter(|prediction| {
            prediction.fold_index < current_fold
                && valid_probability(prediction.raw_p_up)
                && prediction.target_ts_ms >= prediction.signal_ts_ms
        })
        .collect::<Vec<_>>();
    eligible.sort_by(|left, right| {
        left.target_ts_ms
            .cmp(&right.target_ts_ms)
            .then(left.fold_index.cmp(&right.fold_index))
            .then(left.signal_ts_ms.cmp(&right.signal_ts_ms))
    });
    if eligible.len() < min_samples
        || !eligible.iter().any(|prediction| prediction.event_up)
        || !eligible.iter().any(|prediction| !prediction.event_up)
    {
        return Ok(None);
    }
    let parameters = fit_platt(&eligible)?;
    Ok(Some(JointPathPlattModelV1 {
        intercept: parameters.intercept,
        slope: parameters.slope,
        fitted_sample_count: eligible.len(),
        trained_through_fold: eligible
            .iter()
            .map(|prediction| prediction.fold_index)
            .max()
            .expect("eligible predictions are not empty"),
        trained_through_target_ms: eligible
            .last()
            .expect("eligible predictions are not empty")
            .target_ts_ms,
    }))
}

pub fn apply_platt(raw_p_up: f64, model: &JointPathPlattModelV1) -> anyhow::Result<f64> {
    ensure!(valid_probability(raw_p_up), "raw probability is invalid");
    ensure!(
        model.intercept.is_finite() && model.slope.is_finite(),
        "calibration parameters are invalid"
    );
    Ok(sigmoid(model.intercept + model.slope * logit(raw_p_up))
        .clamp(LOGIT_EPSILON, 1.0 - LOGIT_EPSILON))
}

pub fn probability_metrics(
    predictions: impl IntoIterator<Item = (f64, bool)>,
) -> Option<(f64, f64, usize)> {
    let predictions = predictions
        .into_iter()
        .filter(|(probability, _)| valid_probability(*probability))
        .collect::<Vec<_>>();
    if predictions.is_empty() {
        return None;
    }
    let brier = predictions
        .iter()
        .map(|(probability, event_up)| (probability - if *event_up { 1.0 } else { 0.0 }).powi(2))
        .sum::<f64>()
        / predictions.len() as f64;
    let log_loss = predictions
        .iter()
        .map(|(probability, event_up)| {
            let probability = probability.clamp(LOGIT_EPSILON, 1.0 - LOGIT_EPSILON);
            if *event_up {
                -probability.ln()
            } else {
                -(1.0 - probability).ln()
            }
        })
        .sum::<f64>()
        / predictions.len() as f64;
    Some((brier, log_loss, predictions.len()))
}

fn fit_platt(samples: &[&FoldPredictionV1]) -> anyhow::Result<CalibrationParametersV1> {
    let mut intercept = 0.0;
    let mut slope = 1.0;
    for _ in 0..50 {
        let mut gradient_intercept = 0.0;
        let mut gradient_slope = RIDGE_LAMBDA * slope;
        let mut hessian_intercept = 1e-9;
        let mut hessian_cross = 0.0;
        let mut hessian_slope = RIDGE_LAMBDA;
        for sample in samples {
            let x = logit(sample.raw_p_up);
            let y = f64::from(sample.event_up);
            let probability = sigmoid(intercept + slope * x);
            let error = probability - y;
            let weight = (probability * (1.0 - probability)).max(1e-9);
            gradient_intercept += error;
            gradient_slope += error * x;
            hessian_intercept += weight;
            hessian_cross += weight * x;
            hessian_slope += weight * x * x;
        }
        let determinant = hessian_intercept * hessian_slope - hessian_cross.powi(2);
        ensure!(
            determinant.is_finite() && determinant > 1e-12,
            "singular joint-path Platt fit"
        );
        let delta_intercept =
            (hessian_slope * gradient_intercept - hessian_cross * gradient_slope) / determinant;
        let delta_slope = (-hessian_cross * gradient_intercept
            + hessian_intercept * gradient_slope)
            / determinant;
        intercept = (intercept - delta_intercept).clamp(-10.0, 10.0);
        slope = (slope - delta_slope).clamp(0.0, 5.0);
        if delta_intercept.abs() + delta_slope.abs() < 1e-8 {
            break;
        }
    }
    ensure!(
        intercept.is_finite() && slope.is_finite(),
        "invalid joint-path Platt fit"
    );
    Ok(CalibrationParametersV1 {
        intercept,
        slope,
        beta_log_one_minus_slope: 0.0,
    })
}

fn fit_beta(samples: &[&FoldPredictionV1]) -> anyhow::Result<CalibrationParametersV1> {
    let mut parameters = [0.0, 1.0, -1.0];
    for _ in 0..75 {
        let mut gradient = [0.0; 3];
        let mut hessian = [[0.0; 3]; 3];
        hessian[0][0] = 1e-9;
        hessian[1][1] = RIDGE_LAMBDA;
        hessian[2][2] = RIDGE_LAMBDA;
        gradient[1] = RIDGE_LAMBDA * parameters[1];
        gradient[2] = RIDGE_LAMBDA * parameters[2];
        for sample in samples {
            let probability = sample.raw_p_up.clamp(LOGIT_EPSILON, 1.0 - LOGIT_EPSILON);
            let features = [1.0, probability.ln(), (1.0 - probability).ln()];
            let linear = parameters
                .iter()
                .zip(features)
                .map(|(parameter, feature)| parameter * feature)
                .sum::<f64>();
            let fitted = sigmoid(linear);
            let error = fitted - f64::from(sample.event_up);
            let weight = (fitted * (1.0 - fitted)).max(1e-9);
            for row in 0..3 {
                gradient[row] += error * features[row];
                for column in 0..3 {
                    hessian[row][column] += weight * features[row] * features[column];
                }
            }
        }
        let delta = solve_three_by_three(hessian, gradient)?;
        for index in 0..3 {
            parameters[index] -= delta[index];
        }
        parameters[0] = parameters[0].clamp(-10.0, 10.0);
        parameters[1] = parameters[1].clamp(0.0, 10.0);
        parameters[2] = parameters[2].clamp(-10.0, 0.0);
        if delta.iter().map(|value| value.abs()).sum::<f64>() < 1e-8 {
            break;
        }
    }
    ensure!(
        parameters.iter().all(|value| value.is_finite()),
        "invalid joint-path Beta fit"
    );
    Ok(CalibrationParametersV1 {
        intercept: parameters[0],
        slope: parameters[1],
        beta_log_one_minus_slope: parameters[2],
    })
}

fn solve_three_by_three(mut matrix: [[f64; 3]; 3], mut rhs: [f64; 3]) -> anyhow::Result<[f64; 3]> {
    for pivot in 0..3 {
        let best = (pivot..3)
            .max_by(|left, right| {
                matrix[*left][pivot]
                    .abs()
                    .total_cmp(&matrix[*right][pivot].abs())
            })
            .expect("pivot range is non-empty");
        matrix.swap(pivot, best);
        rhs.swap(pivot, best);
        ensure!(
            matrix[pivot][pivot].abs() > 1e-12,
            "singular joint-path Beta fit"
        );
        for row in (pivot + 1)..3 {
            let factor = matrix[row][pivot] / matrix[pivot][pivot];
            for column in pivot..3 {
                matrix[row][column] -= factor * matrix[pivot][column];
            }
            rhs[row] -= factor * rhs[pivot];
        }
    }
    let mut solution = [0.0; 3];
    for row in (0..3).rev() {
        let known = ((row + 1)..3)
            .map(|column| matrix[row][column] * solution[column])
            .sum::<f64>();
        solution[row] = (rhs[row] - known) / matrix[row][row];
    }
    Ok(solution)
}

fn apply_parameters(
    raw_p_up: f64,
    method: JointPathCalibrationMethodV1,
    parameters: CalibrationParametersV1,
) -> anyhow::Result<f64> {
    ensure!(valid_probability(raw_p_up), "raw probability is invalid");
    if method == JointPathCalibrationMethodV1::Identity {
        return Ok(raw_p_up);
    }
    let probability = raw_p_up.clamp(LOGIT_EPSILON, 1.0 - LOGIT_EPSILON);
    let linear = match method {
        JointPathCalibrationMethodV1::Identity => unreachable!("identity returned above"),
        JointPathCalibrationMethodV1::Platt => {
            parameters.intercept + parameters.slope * logit(probability)
        }
        JointPathCalibrationMethodV1::Beta => {
            parameters.intercept
                + parameters.slope * probability.ln()
                + parameters.beta_log_one_minus_slope * (1.0 - probability).ln()
        }
    };
    Ok(sigmoid(linear).clamp(LOGIT_EPSILON, 1.0 - LOGIT_EPSILON))
}

fn has_both_outcomes(samples: &[&FoldPredictionV1]) -> bool {
    samples.iter().any(|sample| sample.event_up) && samples.iter().any(|sample| !sample.event_up)
}

fn method_rank(method: JointPathCalibrationMethodV1) -> usize {
    match method {
        JointPathCalibrationMethodV1::Identity => 0,
        JointPathCalibrationMethodV1::Platt => 1,
        JointPathCalibrationMethodV1::Beta => 2,
    }
}

fn valid_probability(value: f64) -> bool {
    value.is_finite() && (0.0..=1.0).contains(&value)
}

fn logit(probability: f64) -> f64 {
    let probability = probability.clamp(LOGIT_EPSILON, 1.0 - LOGIT_EPSILON);
    (probability / (1.0 - probability)).ln()
}

fn sigmoid(value: f64) -> f64 {
    if value >= 0.0 {
        1.0 / (1.0 + (-value).exp())
    } else {
        let exponential = value.exp();
        exponential / (1.0 + exponential)
    }
}
