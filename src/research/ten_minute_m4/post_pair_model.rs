use std::collections::BTreeSet;

use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{M4FitConfig, M4PostPairDatasetRow};

pub const M4_POST_PAIR_MODEL_SCHEMA_VERSION: &str = "ten-minute-m4-post-pair-probability-model.v1";
const M4_POST_PAIR_MODEL_VERSION: &str = "m4-post-pair-meta-logistic.v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum M4PostPairModelSpec {
    M2ZOnly,
    M2MomentumOnly,
    M3Only,
    M2ZAndM3,
    M2MomentumAndM3,
    JointWithInteraction,
}

impl M4PostPairModelSpec {
    pub const ALL: [Self; 6] = [
        Self::M2ZOnly,
        Self::M2MomentumOnly,
        Self::M3Only,
        Self::M2ZAndM3,
        Self::M2MomentumAndM3,
        Self::JointWithInteraction,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::M2ZOnly => "m2_z_only",
            Self::M2MomentumOnly => "m2_momentum_only",
            Self::M3Only => "m3_only",
            Self::M2ZAndM3 => "m2_z_and_m3",
            Self::M2MomentumAndM3 => "m2_momentum_and_m3",
            Self::JointWithInteraction => "m2_z_m3_interaction",
        }
    }

    pub fn feature_names(self) -> Vec<String> {
        match self {
            Self::M2ZOnly => vec!["m2_z_logit"],
            Self::M2MomentumOnly => vec!["m2_momentum_logit"],
            Self::M3Only => vec!["m3_logit"],
            Self::M2ZAndM3 => vec!["m2_z_logit", "m3_logit"],
            Self::M2MomentumAndM3 => vec!["m2_momentum_logit", "m3_logit"],
            Self::JointWithInteraction => {
                vec!["m2_z_logit", "m3_logit", "bounded_interaction"]
            }
        }
        .into_iter()
        .map(ToString::to_string)
        .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4PostPairProbabilityModel {
    pub schema_version: String,
    pub model_version: String,
    pub artifact_sha256: String,
    pub dataset_sha256: String,
    pub spec: M4PostPairModelSpec,
    pub feature_names: Vec<String>,
    pub feature_means: Vec<f64>,
    pub feature_scales: Vec<f64>,
    pub coefficients: Vec<f64>,
    pub l2_penalty: f64,
    pub training_cutoff_ms: i64,
    pub training_events: usize,
    pub training_rows: usize,
    pub weighted_up_rate: f64,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct M4PostPairInferenceInput {
    pub event_cluster_id: String,
    pub activated_at_ms: i64,
    pub m2_z_up_probability: Option<f64>,
    pub m2_momentum_up_probability: Option<f64>,
    pub m3_up_probability: Option<f64>,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct M4PostPairProbabilityPrediction {
    pub spec: M4PostPairModelSpec,
    pub up_probability: f64,
    pub down_probability: f64,
    pub raw_logit: f64,
    pub actionable: bool,
}

pub fn fit_m4_post_pair_model(
    dataset_sha256: &str,
    rows: &[M4PostPairDatasetRow],
    spec: M4PostPairModelSpec,
    config: &M4FitConfig,
) -> anyhow::Result<M4PostPairProbabilityModel> {
    ensure!(
        dataset_sha256.starts_with("sha256:"),
        "invalid M4 post-pair dataset identity"
    );
    ensure!(rows.len() >= 4, "M4 post-pair training rows are too small");
    ensure!(
        rows.iter().all(|row| !row.actionable)
            && rows.iter().any(|row| row.actual_up)
            && rows.iter().any(|row| !row.actual_up),
        "invalid M4 post-pair training outcomes"
    );
    validate_fit_config(config)?;
    let features = rows
        .iter()
        .map(|row| {
            post_pair_features(
                spec,
                row.m2_z_up_probability,
                row.m2_momentum_up_probability,
                row.m3_up_probability,
            )
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    let feature_count = features
        .first()
        .context("M4 post-pair features are empty")?
        .len();
    ensure!(
        feature_count > 0 && features.iter().all(|values| values.len() == feature_count),
        "inconsistent M4 post-pair features"
    );
    let weights = vec![1.0; rows.len()];
    let total_weight = rows.len() as f64;
    let mut means = vec![0.0; feature_count];
    let mut scales = vec![0.0; feature_count];
    for index in 0..feature_count {
        means[index] = features.iter().map(|values| values[index]).sum::<f64>() / total_weight;
        scales[index] = (features
            .iter()
            .map(|values| (values[index] - means[index]).powi(2))
            .sum::<f64>()
            / total_weight)
            .sqrt()
            .max(config.minimum_feature_scale);
    }
    let design = features
        .iter()
        .map(|features| {
            let mut values = Vec::with_capacity(feature_count + 1);
            values.push(1.0);
            values.extend(
                features
                    .iter()
                    .enumerate()
                    .map(|(index, value)| (value - means[index]) / scales[index]),
            );
            values
        })
        .collect::<Vec<_>>();
    let outcomes = rows
        .iter()
        .map(|row| f64::from(row.actual_up))
        .collect::<Vec<_>>();
    let coefficients = super::dual_head_model::fit_logistic(&design, &outcomes, &weights, config)?;
    let mut model = M4PostPairProbabilityModel {
        schema_version: M4_POST_PAIR_MODEL_SCHEMA_VERSION.to_string(),
        model_version: M4_POST_PAIR_MODEL_VERSION.to_string(),
        artifact_sha256: String::new(),
        dataset_sha256: dataset_sha256.to_string(),
        spec,
        feature_names: spec.feature_names(),
        feature_means: means,
        feature_scales: scales,
        coefficients,
        l2_penalty: config.l2_penalty,
        training_cutoff_ms: rows
            .iter()
            .map(|row| row.target_settlement_ms)
            .max()
            .context("M4 post-pair training rows are empty")?,
        training_events: rows
            .iter()
            .map(|row| row.event_cluster_id.as_str())
            .collect::<BTreeSet<_>>()
            .len(),
        training_rows: rows.len(),
        weighted_up_rate: outcomes.iter().sum::<f64>() / total_weight,
        actionable: false,
    };
    model.artifact_sha256 = model_hash(&model)?;
    validate_m4_post_pair_model(&model)?;
    Ok(model)
}

pub fn predict_m4_post_pair_probability(
    model: &M4PostPairProbabilityModel,
    input: &M4PostPairInferenceInput,
) -> anyhow::Result<M4PostPairProbabilityPrediction> {
    validate_m4_post_pair_model(model)?;
    ensure!(
        !input.actionable
            && !input.event_cluster_id.is_empty()
            && input.activated_at_ms > model.training_cutoff_ms,
        "M4 post-pair prediction is not strictly causal"
    );
    let features = inference_features(model.spec, input)?;
    let raw_logit = model.coefficients[0]
        + features
            .iter()
            .enumerate()
            .map(|(index, value)| {
                model.coefficients[index + 1] * (value - model.feature_means[index])
                    / model.feature_scales[index]
            })
            .sum::<f64>();
    let up_probability = sigmoid(raw_logit);
    Ok(M4PostPairProbabilityPrediction {
        spec: model.spec,
        up_probability,
        down_probability: 1.0 - up_probability,
        raw_logit,
        actionable: false,
    })
}

pub fn validate_m4_post_pair_model(model: &M4PostPairProbabilityModel) -> anyhow::Result<()> {
    let feature_count = model.spec.feature_names().len();
    ensure!(
        model.schema_version == M4_POST_PAIR_MODEL_SCHEMA_VERSION
            && model.model_version == M4_POST_PAIR_MODEL_VERSION
            && model.dataset_sha256.starts_with("sha256:")
            && model.feature_names == model.spec.feature_names()
            && model.feature_means.len() == feature_count
            && model.feature_scales.len() == feature_count
            && model.coefficients.len() == feature_count + 1
            && model.feature_means.iter().all(|value| value.is_finite())
            && model
                .feature_scales
                .iter()
                .all(|value| value.is_finite() && *value > 0.0)
            && model.coefficients.iter().all(|value| value.is_finite())
            && model.l2_penalty.is_finite()
            && model.l2_penalty >= 0.0
            && model.training_cutoff_ms > 0
            && model.training_events >= 2
            && model.training_rows >= 4
            && model.weighted_up_rate.is_finite()
            && (0.0..=1.0).contains(&model.weighted_up_rate)
            && !model.actionable,
        "unsupported or invalid M4 post-pair model"
    );
    ensure!(
        model.artifact_sha256 == model_hash(model)?,
        "M4 post-pair model hash mismatch"
    );
    Ok(())
}

pub fn post_pair_features(
    spec: M4PostPairModelSpec,
    m2_z_up_probability: f64,
    m2_momentum_up_probability: f64,
    m3_up_probability: f64,
) -> anyhow::Result<Vec<f64>> {
    ensure!(
        [
            m2_z_up_probability,
            m2_momentum_up_probability,
            m3_up_probability
        ]
        .into_iter()
        .all(|value| value.is_finite() && (0.0..=1.0).contains(&value)),
        "invalid M4 post-pair source probability"
    );
    let z = logit(m2_z_up_probability);
    let momentum = logit(m2_momentum_up_probability);
    let m3 = logit(m3_up_probability);
    Ok(match spec {
        M4PostPairModelSpec::M2ZOnly => vec![z],
        M4PostPairModelSpec::M2MomentumOnly => vec![momentum],
        M4PostPairModelSpec::M3Only => vec![m3],
        M4PostPairModelSpec::M2ZAndM3 => vec![z, m3],
        M4PostPairModelSpec::M2MomentumAndM3 => vec![momentum, m3],
        M4PostPairModelSpec::JointWithInteraction => {
            vec![
                z,
                m3,
                ((m2_z_up_probability - 0.5) * (m3_up_probability - 0.5) * 4.0).clamp(-1.0, 1.0),
            ]
        }
    })
}

fn inference_features(
    spec: M4PostPairModelSpec,
    input: &M4PostPairInferenceInput,
) -> anyhow::Result<Vec<f64>> {
    let required = |value: Option<f64>, name: &str| {
        value.ok_or_else(|| anyhow::anyhow!("M4 post-pair input lacks {name}"))
    };
    let z = input.m2_z_up_probability.unwrap_or(0.5);
    let momentum = input.m2_momentum_up_probability.unwrap_or(0.5);
    let m3 = input.m3_up_probability.unwrap_or(0.5);
    match spec {
        M4PostPairModelSpec::M2ZOnly => {
            required(input.m2_z_up_probability, "M2-Z probability")?;
        }
        M4PostPairModelSpec::M2MomentumOnly => {
            required(input.m2_momentum_up_probability, "M2-momentum probability")?;
        }
        M4PostPairModelSpec::M3Only => {
            required(input.m3_up_probability, "M3 probability")?;
        }
        M4PostPairModelSpec::M2ZAndM3 | M4PostPairModelSpec::JointWithInteraction => {
            required(input.m2_z_up_probability, "M2-Z probability")?;
            required(input.m3_up_probability, "M3 probability")?;
        }
        M4PostPairModelSpec::M2MomentumAndM3 => {
            required(input.m2_momentum_up_probability, "M2-momentum probability")?;
            required(input.m3_up_probability, "M3 probability")?;
        }
    }
    post_pair_features(spec, z, momentum, m3)
}

fn validate_fit_config(config: &M4FitConfig) -> anyhow::Result<()> {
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
        "invalid M4 post-pair fit configuration"
    );
    Ok(())
}

fn model_hash(model: &M4PostPairProbabilityModel) -> anyhow::Result<String> {
    let mut unsigned = model.clone();
    unsigned.artifact_sha256.clear();
    Ok(format!(
        "sha256:{:x}",
        Sha256::digest(serde_json::to_vec(&unsigned)?)
    ))
}

fn logit(probability: f64) -> f64 {
    let probability = probability.clamp(1e-6, 1.0 - 1e-6);
    (probability / (1.0 - probability)).ln()
}

fn sigmoid(value: f64) -> f64 {
    if value >= 0.0 {
        1.0 / (1.0 + (-value).exp())
    } else {
        let exp = value.exp();
        exp / (1.0 + exp)
    }
}
