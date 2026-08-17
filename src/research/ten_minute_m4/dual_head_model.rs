use std::collections::BTreeSet;

use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::research::ten_minute_m2::M2Phase;

use super::{M4DualHeadDatasetRow, M4FitConfig};

pub const M4_DUAL_HEAD_MODEL_SCHEMA_VERSION: &str = "ten-minute-m4-dual-head-model.v2";
const M4_DUAL_HEAD_MODEL_VERSION: &str = "m4-independent-phase-heads.v2";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4DualHeadLinearModel {
    pub feature_names: Vec<String>,
    pub feature_means: Vec<f64>,
    pub feature_scales: Vec<f64>,
    pub coefficients: Vec<f64>,
    pub training_events: usize,
    pub training_rows: usize,
    pub weighted_up_rate: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4DualHeadProbabilityModel {
    pub schema_version: String,
    pub model_version: String,
    pub artifact_sha256: String,
    pub dataset_sha256: String,
    pub m2: M4DualHeadLinearModel,
    pub m3: M4DualHeadLinearModel,
    pub l2_penalty: f64,
    pub training_cutoff_ms: i64,
    pub training_events: usize,
    pub training_rows: usize,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct M4DualHeadProbabilityPrediction {
    pub phase: M2Phase,
    pub up_probability: f64,
    pub down_probability: f64,
    pub raw_logit: f64,
    pub actionable: bool,
}

pub fn fit_m4_dual_head_model(
    dataset_sha256: &str,
    rows: &[M4DualHeadDatasetRow],
    config: &M4FitConfig,
) -> anyhow::Result<M4DualHeadProbabilityModel> {
    validate_fit_inputs(dataset_sha256, rows, config)?;
    let m2_rows = rows
        .iter()
        .filter(|row| row.phase == M2Phase::M2)
        .collect::<Vec<_>>();
    let m3_rows = rows
        .iter()
        .filter(|row| row.phase == M2Phase::M3)
        .collect::<Vec<_>>();
    let m2 = fit_head(
        &m2_rows,
        &["z_remaining", "price_change_60s_bps", "momentum_missing"],
        config,
        |row| {
            let z = row.z_remaining.context("M2 dual-head row lacks Z")?;
            Ok(vec![
                z,
                row.price_change_60s_bps.unwrap_or(0.0),
                f64::from(row.price_change_60s_bps.is_none()),
            ])
        },
    )?;
    let m3 = fit_head(&m3_rows, &["distance_to_strike_bps"], config, |row| {
        Ok(vec![
            row.distance_to_strike_bps
                .context("M3 dual-head row lacks distance")?,
        ])
    })?;
    let mut model = M4DualHeadProbabilityModel {
        schema_version: M4_DUAL_HEAD_MODEL_SCHEMA_VERSION.to_string(),
        model_version: M4_DUAL_HEAD_MODEL_VERSION.to_string(),
        artifact_sha256: String::new(),
        dataset_sha256: dataset_sha256.to_string(),
        m2,
        m3,
        l2_penalty: config.l2_penalty,
        training_cutoff_ms: rows
            .iter()
            .map(|row| row.target_settlement_ms)
            .max()
            .context("M4 dual-head training rows are empty")?,
        training_events: rows
            .iter()
            .map(|row| row.event_cluster_id.as_str())
            .collect::<BTreeSet<_>>()
            .len(),
        training_rows: rows.len(),
        actionable: false,
    };
    model.artifact_sha256 = model_hash(&model)?;
    validate_m4_dual_head_model(&model)?;
    Ok(model)
}

pub fn predict_m4_dual_head_probability(
    model: &M4DualHeadProbabilityModel,
    row: &M4DualHeadDatasetRow,
) -> anyhow::Result<M4DualHeadProbabilityPrediction> {
    validate_m4_dual_head_model(model)?;
    ensure!(
        !row.actionable
            && row.observation_time_ms < row.target_settlement_ms
            && row.observation_time_ms > model.training_cutoff_ms,
        "M4 dual-head prediction row is not strictly causal"
    );
    let (head, features) = match row.phase {
        M2Phase::M2 => (
            &model.m2,
            vec![
                row.z_remaining.context("M2 dual-head prediction lacks Z")?,
                row.price_change_60s_bps.unwrap_or(0.0),
                f64::from(row.price_change_60s_bps.is_none()),
            ],
        ),
        M2Phase::M3 => (
            &model.m3,
            vec![
                row.distance_to_strike_bps
                    .context("M3 dual-head prediction lacks distance")?,
            ],
        ),
    };
    ensure!(
        features.iter().all(|value| value.is_finite()),
        "non-finite M4 dual-head feature"
    );
    let raw_logit = head.coefficients[0]
        + features
            .iter()
            .enumerate()
            .map(|(index, value)| {
                head.coefficients[index + 1] * (value - head.feature_means[index])
                    / head.feature_scales[index]
            })
            .sum::<f64>();
    let up_probability = sigmoid(raw_logit);
    Ok(M4DualHeadProbabilityPrediction {
        phase: row.phase,
        up_probability,
        down_probability: 1.0 - up_probability,
        raw_logit,
        actionable: false,
    })
}

pub fn validate_m4_dual_head_model(model: &M4DualHeadProbabilityModel) -> anyhow::Result<()> {
    ensure!(
        model.schema_version == M4_DUAL_HEAD_MODEL_SCHEMA_VERSION
            && model.model_version == M4_DUAL_HEAD_MODEL_VERSION
            && !model.actionable,
        "unsupported or actionable M4 dual-head model"
    );
    ensure!(
        model.dataset_sha256.starts_with("sha256:")
            && model.training_cutoff_ms > 0
            && model.training_events >= 2
            && model.training_rows >= 4
            && model.l2_penalty.is_finite()
            && model.l2_penalty >= 0.0,
        "invalid M4 dual-head model metadata"
    );
    validate_head(&model.m2, 3)?;
    validate_head(&model.m3, 1)?;
    ensure!(
        model.artifact_sha256 == model_hash(model)?,
        "M4 dual-head model hash mismatch"
    );
    Ok(())
}

fn fit_head<F>(
    rows: &[&M4DualHeadDatasetRow],
    feature_names: &[&str],
    config: &M4FitConfig,
    feature_values: F,
) -> anyhow::Result<M4DualHeadLinearModel>
where
    F: Fn(&M4DualHeadDatasetRow) -> anyhow::Result<Vec<f64>>,
{
    ensure!(
        rows.len() >= 2,
        "M4 dual-head phase requires at least two rows"
    );
    ensure!(
        rows.iter().any(|row| row.actual_up) && rows.iter().any(|row| !row.actual_up),
        "M4 dual-head phase requires both outcomes"
    );
    let features = rows
        .iter()
        .map(|row| feature_values(row))
        .collect::<anyhow::Result<Vec<_>>>()?;
    ensure!(
        features
            .iter()
            .all(|values| values.len() == feature_names.len()
                && values.iter().all(|value| value.is_finite())),
        "invalid M4 dual-head feature matrix"
    );
    let total_weight = rows.iter().map(|row| row.event_weight).sum::<f64>();
    ensure!(
        total_weight.is_finite() && total_weight > 0.0,
        "invalid phase weight"
    );
    let mut means = vec![0.0; feature_names.len()];
    let mut scales = vec![0.0; feature_names.len()];
    for index in 0..feature_names.len() {
        means[index] = rows
            .iter()
            .zip(&features)
            .map(|(row, values)| row.event_weight * values[index])
            .sum::<f64>()
            / total_weight;
        scales[index] = (rows
            .iter()
            .zip(&features)
            .map(|(row, values)| row.event_weight * (values[index] - means[index]).powi(2))
            .sum::<f64>()
            / total_weight)
            .sqrt()
            .max(config.minimum_feature_scale);
    }
    let design = features
        .iter()
        .map(|values| {
            std::iter::once(1.0)
                .chain(
                    values
                        .iter()
                        .enumerate()
                        .map(|(index, value)| (value - means[index]) / scales[index]),
                )
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    let outcomes = rows
        .iter()
        .map(|row| f64::from(row.actual_up))
        .collect::<Vec<_>>();
    let weights = rows.iter().map(|row| row.event_weight).collect::<Vec<_>>();
    let coefficients = fit_logistic(&design, &outcomes, &weights, config)?;
    Ok(M4DualHeadLinearModel {
        feature_names: feature_names.iter().map(ToString::to_string).collect(),
        feature_means: means,
        feature_scales: scales,
        coefficients,
        training_events: rows
            .iter()
            .map(|row| row.event_cluster_id.as_str())
            .collect::<BTreeSet<_>>()
            .len(),
        training_rows: rows.len(),
        weighted_up_rate: rows
            .iter()
            .map(|row| row.event_weight * f64::from(row.actual_up))
            .sum::<f64>()
            / total_weight,
    })
}

fn validate_fit_inputs(
    dataset_sha256: &str,
    rows: &[M4DualHeadDatasetRow],
    config: &M4FitConfig,
) -> anyhow::Result<()> {
    ensure!(
        dataset_sha256.starts_with("sha256:"),
        "invalid M4 dual-head dataset identity"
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
        "invalid M4 dual-head fit configuration"
    );
    ensure!(
        rows.iter().all(|row| !row.actionable
            && !row.event_cluster_id.is_empty()
            && row.observation_time_ms < row.target_settlement_ms
            && row.event_weight.is_finite()
            && row.event_weight > 0.0),
        "invalid M4 dual-head training row"
    );
    Ok(())
}

fn validate_head(head: &M4DualHeadLinearModel, feature_count: usize) -> anyhow::Result<()> {
    ensure!(
        head.feature_names.len() == feature_count
            && head.feature_means.len() == feature_count
            && head.feature_scales.len() == feature_count
            && head.coefficients.len() == feature_count + 1
            && head.feature_means.iter().all(|value| value.is_finite())
            && head
                .feature_scales
                .iter()
                .all(|value| value.is_finite() && *value > 0.0)
            && head.coefficients.iter().all(|value| value.is_finite())
            && head.training_events >= 2
            && head.training_rows >= 2
            && head.weighted_up_rate.is_finite()
            && (0.0..=1.0).contains(&head.weighted_up_rate),
        "invalid M4 dual-head phase model"
    );
    Ok(())
}

pub(super) fn fit_logistic(
    design: &[Vec<f64>],
    outcomes: &[f64],
    weights: &[f64],
    config: &M4FitConfig,
) -> anyhow::Result<Vec<f64>> {
    let width = design.first().context("empty M4 dual-head design")?.len();
    ensure!(
        width >= 2
            && design.iter().all(|row| row.len() == width)
            && design.len() == outcomes.len()
            && outcomes.len() == weights.len(),
        "invalid M4 dual-head logistic matrix"
    );
    let total_weight = weights.iter().sum::<f64>();
    let base_rate = outcomes
        .iter()
        .zip(weights)
        .map(|(outcome, weight)| outcome * weight)
        .sum::<f64>()
        / total_weight;
    let rate = base_rate.clamp(1e-6, 1.0 - 1e-6);
    let mut coefficients = vec![0.0; width];
    coefficients[0] = (rate / (1.0 - rate)).ln();
    for _ in 0..config.max_iterations {
        let mut gradient = vec![0.0; width];
        let mut hessian = vec![vec![0.0; width]; width];
        for ((row, outcome), weight) in design.iter().zip(outcomes).zip(weights) {
            let probability = sigmoid(row.iter().zip(&coefficients).map(|(a, b)| a * b).sum());
            let scaled_weight = weight / total_weight;
            let residual = probability - outcome;
            let curvature = (probability * (1.0 - probability)).max(1e-12);
            for column in 0..width {
                gradient[column] += scaled_weight * residual * row[column];
                for other in 0..width {
                    hessian[column][other] += scaled_weight * curvature * row[column] * row[other];
                }
            }
        }
        for column in 1..width {
            gradient[column] += config.l2_penalty * coefficients[column];
            hessian[column][column] += config.l2_penalty;
        }
        hessian[0][0] += 1e-10;
        let delta = solve_linear_system(hessian, gradient)?;
        let max_delta = delta.iter().map(|value| value.abs()).fold(0.0, f64::max);
        for (coefficient, step) in coefficients.iter_mut().zip(delta) {
            *coefficient -= step.clamp(-config.max_newton_step, config.max_newton_step);
        }
        if max_delta <= config.convergence_tolerance {
            return Ok(coefficients);
        }
    }
    anyhow::bail!("M4 dual-head logistic optimizer did not converge")
}

fn solve_linear_system(mut matrix: Vec<Vec<f64>>, mut rhs: Vec<f64>) -> anyhow::Result<Vec<f64>> {
    let width = rhs.len();
    for pivot in 0..width {
        let best = (pivot..width)
            .max_by(|left, right| {
                matrix[*left][pivot]
                    .abs()
                    .total_cmp(&matrix[*right][pivot].abs())
            })
            .context("empty M4 dual-head linear system")?;
        ensure!(
            matrix[best][pivot].abs() > 1e-12,
            "singular M4 dual-head Hessian"
        );
        matrix.swap(pivot, best);
        rhs.swap(pivot, best);
        let divisor = matrix[pivot][pivot];
        for column in pivot..width {
            matrix[pivot][column] /= divisor;
        }
        rhs[pivot] /= divisor;
        for row in 0..width {
            if row == pivot {
                continue;
            }
            let factor = matrix[row][pivot];
            for column in pivot..width {
                matrix[row][column] -= factor * matrix[pivot][column];
            }
            rhs[row] -= factor * rhs[pivot];
        }
    }
    ensure!(
        rhs.iter().all(|value| value.is_finite()),
        "non-finite M4 dual-head update"
    );
    Ok(rhs)
}

fn model_hash(model: &M4DualHeadProbabilityModel) -> anyhow::Result<String> {
    let mut unsigned = model.clone();
    unsigned.artifact_sha256.clear();
    Ok(format!(
        "sha256:{:x}",
        Sha256::digest(serde_json::to_vec(&unsigned)?)
    ))
}

fn sigmoid(value: f64) -> f64 {
    if value >= 0.0 {
        1.0 / (1.0 + (-value).exp())
    } else {
        let exp = value.exp();
        exp / (1.0 + exp)
    }
}
