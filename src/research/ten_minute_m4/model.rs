use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};

use super::{M4_FEATURE_NAMES, M4DatasetRow};
use crate::research::oos_kernel::sha256_prefixed;

pub const M4_MODEL_SCHEMA_VERSION: &str = "ten-minute-m4-probability-model.v1";
const M4_MODEL_VERSION: &str = "m4-phase-aware-logistic.v1";
const FEATURE_COUNT: usize = 6;
const PARAMETER_COUNT: usize = FEATURE_COUNT + 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4FitConfig {
    pub l2_penalty: f64,
    pub max_iterations: usize,
    pub convergence_tolerance: f64,
    pub max_newton_step: f64,
    pub minimum_feature_scale: f64,
}

impl Default for M4FitConfig {
    fn default() -> Self {
        Self {
            l2_penalty: 0.03,
            max_iterations: 200,
            convergence_tolerance: 1e-9,
            max_newton_step: 5.0,
            minimum_feature_scale: 1e-9,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4ProbabilityModel {
    pub schema_version: String,
    pub model_version: String,
    pub artifact_sha256: String,
    pub dataset_sha256: String,
    pub feature_names: Vec<String>,
    pub feature_means: [f64; FEATURE_COUNT],
    pub feature_scales: [f64; FEATURE_COUNT],
    pub coefficients: [f64; PARAMETER_COUNT],
    pub l2_penalty: f64,
    pub training_cutoff_ms: i64,
    pub training_events: usize,
    pub training_rows: usize,
    pub weighted_up_rate: f64,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct M4ProbabilityPrediction {
    pub up_probability: f64,
    pub down_probability: f64,
    pub raw_logit: f64,
    pub actionable: bool,
}

pub fn fit_m4_model(
    dataset_sha256: &str,
    rows: &[M4DatasetRow],
    config: &M4FitConfig,
) -> anyhow::Result<M4ProbabilityModel> {
    validate_fit_inputs(dataset_sha256, rows, config)?;
    let total_weight = rows.iter().map(|row| row.event_weight).sum::<f64>();
    let mut means = [0.0; FEATURE_COUNT];
    for column in 0..FEATURE_COUNT {
        means[column] = rows
            .iter()
            .map(|row| row.event_weight * row.features[column])
            .sum::<f64>()
            / total_weight;
    }
    let mut scales = [0.0; FEATURE_COUNT];
    for column in 0..FEATURE_COUNT {
        let variance = rows
            .iter()
            .map(|row| row.event_weight * (row.features[column] - means[column]).powi(2))
            .sum::<f64>()
            / total_weight;
        scales[column] = variance.sqrt().max(config.minimum_feature_scale);
    }

    let design = rows
        .iter()
        .map(|row| {
            let mut values = [0.0; PARAMETER_COUNT];
            values[0] = 1.0;
            for column in 0..FEATURE_COUNT {
                values[column + 1] = (row.features[column] - means[column]) / scales[column];
            }
            values
        })
        .collect::<Vec<_>>();
    let outcomes = rows
        .iter()
        .map(|row| f64::from(row.actual_up))
        .collect::<Vec<_>>();
    let weights = rows.iter().map(|row| row.event_weight).collect::<Vec<_>>();
    let coefficients = fit_weighted_logistic(&design, &outcomes, &weights, config)?;
    let weighted_up_rate = rows
        .iter()
        .map(|row| row.event_weight * f64::from(row.actual_up))
        .sum::<f64>()
        / total_weight;
    let training_cutoff_ms = rows
        .iter()
        .map(|row| row.target_settlement_ms)
        .max()
        .context("M4 training rows are empty")?;
    let training_events = rows
        .iter()
        .map(|row| row.event_cluster_id.as_str())
        .collect::<BTreeSet<_>>()
        .len();
    let mut model = M4ProbabilityModel {
        schema_version: M4_MODEL_SCHEMA_VERSION.to_string(),
        model_version: M4_MODEL_VERSION.to_string(),
        artifact_sha256: String::new(),
        dataset_sha256: dataset_sha256.to_string(),
        feature_names: M4_FEATURE_NAMES.iter().map(ToString::to_string).collect(),
        feature_means: means,
        feature_scales: scales,
        coefficients,
        l2_penalty: config.l2_penalty,
        training_cutoff_ms,
        training_events,
        training_rows: rows.len(),
        weighted_up_rate,
        actionable: false,
    };
    model.artifact_sha256 = model_hash(&model)?;
    validate_m4_model(&model)?;
    Ok(model)
}

pub fn predict_m4_probability(
    model: &M4ProbabilityModel,
    row: &M4DatasetRow,
) -> anyhow::Result<M4ProbabilityPrediction> {
    validate_m4_model(model)?;
    validate_prediction_row(row)?;
    ensure!(
        row.observation_time_ms > model.training_cutoff_ms,
        "M4 model is not strictly prior to the prediction timestamp"
    );
    let raw_logit = model.coefficients[0]
        + (0..FEATURE_COUNT)
            .map(|column| {
                model.coefficients[column + 1]
                    * (row.features[column] - model.feature_means[column])
                    / model.feature_scales[column]
            })
            .sum::<f64>();
    ensure!(raw_logit.is_finite(), "M4 model logit is not finite");
    let up_probability = sigmoid(raw_logit);
    ensure!(
        up_probability.is_finite() && (0.0..=1.0).contains(&up_probability),
        "M4 probability is invalid"
    );
    Ok(M4ProbabilityPrediction {
        up_probability,
        down_probability: 1.0 - up_probability,
        raw_logit,
        actionable: false,
    })
}

pub fn validate_m4_model(model: &M4ProbabilityModel) -> anyhow::Result<()> {
    ensure!(
        model.schema_version == M4_MODEL_SCHEMA_VERSION,
        "unsupported M4 model schema"
    );
    ensure!(
        model.model_version == M4_MODEL_VERSION,
        "M4 model version mismatch"
    );
    ensure!(
        model.dataset_sha256.starts_with("sha256:") && model.dataset_sha256.len() > "sha256:".len(),
        "M4 dataset identity is invalid"
    );
    ensure!(
        model.feature_names
            == M4_FEATURE_NAMES
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>(),
        "M4 model feature contract mismatch"
    );
    ensure!(
        model.feature_means.iter().all(|value| value.is_finite())
            && model
                .feature_scales
                .iter()
                .all(|value| value.is_finite() && *value > 0.0)
            && model.coefficients.iter().all(|value| value.is_finite())
            && model.l2_penalty.is_finite()
            && model.l2_penalty >= 0.0
            && model.weighted_up_rate.is_finite()
            && (0.0..=1.0).contains(&model.weighted_up_rate),
        "M4 model contains invalid numeric values"
    );
    ensure!(
        model.training_cutoff_ms > 0 && model.training_events >= 2 && model.training_rows >= 2,
        "M4 training summary is invalid"
    );
    ensure!(!model.actionable, "M4 research model cannot be actionable");
    ensure!(
        model.artifact_sha256 == model_hash(model)?,
        "M4 model artifact hash mismatch"
    );
    Ok(())
}

fn validate_fit_inputs(
    dataset_sha256: &str,
    rows: &[M4DatasetRow],
    config: &M4FitConfig,
) -> anyhow::Result<()> {
    ensure!(
        dataset_sha256.starts_with("sha256:") && dataset_sha256.len() > "sha256:".len(),
        "M4 dataset identity is invalid"
    );
    ensure!(
        config.l2_penalty.is_finite()
            && config.l2_penalty >= 0.0
            && config.max_iterations > 0
            && config.convergence_tolerance.is_finite()
            && config.convergence_tolerance > 0.0
            && config.max_newton_step.is_finite()
            && config.max_newton_step > 0.0
            && config.minimum_feature_scale.is_finite()
            && config.minimum_feature_scale > 0.0,
        "invalid M4 fit configuration"
    );
    ensure!(rows.len() >= 2, "M4 model requires at least two rows");
    ensure!(
        rows.iter().all(|row| {
            !row.actionable
                && !row.event_cluster_id.is_empty()
                && row.observation_time_ms < row.target_settlement_ms
                && row.features.iter().all(|value| value.is_finite())
                && row.event_weight.is_finite()
                && row.event_weight > 0.0
        }),
        "M4 training rows are invalid"
    );
    ensure!(
        rows.iter().any(|row| row.actual_up) && rows.iter().any(|row| !row.actual_up),
        "M4 training requires both outcomes"
    );
    let mut truths = BTreeMap::<&str, (i64, bool)>::new();
    for row in rows {
        let truth = (row.target_settlement_ms, row.actual_up);
        if let Some(existing) = truths.insert(&row.event_cluster_id, truth) {
            ensure!(existing == truth, "M4 training event truth mismatch");
        }
    }
    ensure!(truths.len() >= 2, "M4 model requires at least two events");
    Ok(())
}

fn validate_prediction_row(row: &M4DatasetRow) -> anyhow::Result<()> {
    ensure!(!row.actionable, "M4 prediction row cannot be actionable");
    ensure!(
        row.observation_time_ms < row.target_settlement_ms,
        "M4 prediction row is not causal"
    );
    ensure!(
        row.features.iter().all(|value| value.is_finite()),
        "M4 prediction features are not finite"
    );
    Ok(())
}

fn fit_weighted_logistic(
    design: &[[f64; PARAMETER_COUNT]],
    outcomes: &[f64],
    weights: &[f64],
    config: &M4FitConfig,
) -> anyhow::Result<[f64; PARAMETER_COUNT]> {
    ensure!(
        !design.is_empty() && design.len() == outcomes.len() && outcomes.len() == weights.len(),
        "invalid M4 logistic matrix"
    );
    let total_weight = weights.iter().sum::<f64>();
    ensure!(
        total_weight.is_finite() && total_weight > 0.0,
        "invalid M4 logistic weight total"
    );
    let base_rate = outcomes
        .iter()
        .zip(weights)
        .map(|(outcome, weight)| outcome * weight)
        .sum::<f64>()
        / total_weight;
    let rate = base_rate.clamp(1e-6, 1.0 - 1e-6);
    let mut coefficients = [0.0; PARAMETER_COUNT];
    coefficients[0] = (rate / (1.0 - rate)).ln();

    for _ in 0..config.max_iterations {
        let mut gradient = [0.0; PARAMETER_COUNT];
        let mut hessian = [[0.0; PARAMETER_COUNT]; PARAMETER_COUNT];
        for ((row, outcome), weight) in design.iter().zip(outcomes).zip(weights) {
            let probability = sigmoid(dot(row, &coefficients));
            let scaled_weight = weight / total_weight;
            let residual = probability - outcome;
            let curvature = (probability * (1.0 - probability)).max(1e-12);
            for column in 0..PARAMETER_COUNT {
                gradient[column] += scaled_weight * residual * row[column];
                for other in 0..PARAMETER_COUNT {
                    hessian[column][other] += scaled_weight * curvature * row[column] * row[other];
                }
            }
        }
        for column in 1..PARAMETER_COUNT {
            gradient[column] += config.l2_penalty * coefficients[column];
            hessian[column][column] += config.l2_penalty;
        }
        hessian[0][0] += 1e-10;
        let delta = solve_linear_system(hessian, gradient)?;
        let max_delta = delta.iter().map(|value| value.abs()).fold(0.0, f64::max);
        for (coefficient, step) in coefficients.iter_mut().zip(delta) {
            *coefficient -= step.clamp(-config.max_newton_step, config.max_newton_step);
        }
        ensure!(
            coefficients.iter().all(|value| value.is_finite()),
            "M4 logistic coefficients became non-finite"
        );
        if max_delta <= config.convergence_tolerance {
            return Ok(coefficients);
        }
    }
    anyhow::bail!("M4 logistic optimizer did not converge")
}

fn solve_linear_system(
    mut matrix: [[f64; PARAMETER_COUNT]; PARAMETER_COUNT],
    mut rhs: [f64; PARAMETER_COUNT],
) -> anyhow::Result<[f64; PARAMETER_COUNT]> {
    for pivot in 0..PARAMETER_COUNT {
        let best = (pivot..PARAMETER_COUNT)
            .max_by(|left, right| {
                matrix[*left][pivot]
                    .abs()
                    .total_cmp(&matrix[*right][pivot].abs())
            })
            .context("empty M4 linear system")?;
        ensure!(
            matrix[best][pivot].is_finite() && matrix[best][pivot].abs() > 1e-12,
            "singular M4 logistic Hessian"
        );
        matrix.swap(pivot, best);
        rhs.swap(pivot, best);
        let divisor = matrix[pivot][pivot];
        for column in pivot..PARAMETER_COUNT {
            matrix[pivot][column] /= divisor;
        }
        rhs[pivot] /= divisor;
        for row in 0..PARAMETER_COUNT {
            if row == pivot {
                continue;
            }
            let factor = matrix[row][pivot];
            for column in pivot..PARAMETER_COUNT {
                matrix[row][column] -= factor * matrix[pivot][column];
            }
            rhs[row] -= factor * rhs[pivot];
        }
    }
    ensure!(
        rhs.iter().all(|value| value.is_finite()),
        "M4 Newton update is non-finite"
    );
    Ok(rhs)
}

fn model_hash(model: &M4ProbabilityModel) -> anyhow::Result<String> {
    let mut unsigned = model.clone();
    unsigned.artifact_sha256.clear();
    let bytes = serde_json::to_vec(&unsigned)?;
    Ok(sha256_prefixed(&bytes))
}

fn dot(left: &[f64; PARAMETER_COUNT], right: &[f64; PARAMETER_COUNT]) -> f64 {
    left.iter().zip(right).map(|(a, b)| a * b).sum()
}

fn sigmoid(value: f64) -> f64 {
    if value >= 0.0 {
        1.0 / (1.0 + (-value).exp())
    } else {
        let exponential = value.exp();
        exponential / (1.0 + exponential)
    }
}
