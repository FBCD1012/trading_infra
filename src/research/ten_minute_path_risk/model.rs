use std::collections::BTreeSet;

use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};

use super::PathRiskPhase;

pub const PATH_RISK_MODEL_SCHEMA_VERSION: &str = "ten-minute-path-risk-model.v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PathRiskModelState {
    ResearchRejected,
    CollectingOos,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LinearPathHead {
    pub intercept: f64,
    pub coefficients: Vec<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathQuantileModel {
    pub p50: LinearPathHead,
    pub p80: LinearPathHead,
    pub p95: LinearPathHead,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathTouchCurveModel {
    pub barriers_bps: Vec<f64>,
    pub logit_heads: Vec<LinearPathHead>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathRiskFirstSideModel {
    pub upper: LinearPathHead,
    pub lower: LinearPathHead,
    pub neither: LinearPathHead,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathRiskPhaseModel {
    pub phase: PathRiskPhase,
    pub horizon_ms: i64,
    pub feature_names: Vec<String>,
    pub feature_means: Vec<f64>,
    pub feature_scales: Vec<f64>,
    pub material_move_bps: f64,
    pub upper_excursion: PathQuantileModel,
    pub lower_excursion: PathQuantileModel,
    pub upper_time: PathQuantileModel,
    pub lower_time: PathQuantileModel,
    pub upper_touch: PathTouchCurveModel,
    pub lower_touch: PathTouchCurveModel,
    pub first_side: PathRiskFirstSideModel,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FrozenPathRiskModel {
    pub schema_version: String,
    pub model_version: String,
    pub training_cutoff_ms: i64,
    pub source_identity_sha256: String,
    pub phase_models: Vec<PathRiskPhaseModel>,
    pub state: PathRiskModelState,
    pub blockers: Vec<String>,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PredictedPathQuantiles {
    pub p50: f64,
    pub p80: f64,
    pub p95: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PredictedTouchCurve {
    pub barriers_bps: Vec<f64>,
    pub probabilities: Vec<f64>,
}

impl PredictedTouchCurve {
    pub fn probability_at(&self, barrier_bps: f64) -> anyhow::Result<f64> {
        ensure!(
            barrier_bps.is_finite() && barrier_bps >= 0.0,
            "PathRisk touch barrier must be finite and non-negative"
        );
        ensure!(
            !self.barriers_bps.is_empty() && self.barriers_bps.len() == self.probabilities.len(),
            "PathRisk predicted touch curve is malformed"
        );
        if barrier_bps <= self.barriers_bps[0] {
            return Ok(self.probabilities[0]);
        }
        if barrier_bps >= *self.barriers_bps.last().unwrap_or(&0.0) {
            return Ok(*self.probabilities.last().unwrap_or(&0.0));
        }
        let upper = self
            .barriers_bps
            .partition_point(|candidate| *candidate < barrier_bps);
        let lower = upper - 1;
        let left_barrier = self.barriers_bps[lower];
        let right_barrier = self.barriers_bps[upper];
        let weight = (barrier_bps - left_barrier) / (right_barrier - left_barrier);
        Ok(self.probabilities[lower] * (1.0 - weight) + self.probabilities[upper] * weight)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathDistributionPrediction {
    pub model_version: String,
    pub phase: PathRiskPhase,
    pub material_move_bps: f64,
    pub upper_excursion: PredictedPathQuantiles,
    pub lower_excursion: PredictedPathQuantiles,
    pub upper_time: PredictedPathQuantiles,
    pub lower_time: PredictedPathQuantiles,
    pub upper_touch: PredictedTouchCurve,
    pub lower_touch: PredictedTouchCurve,
    pub first_upper_probability: f64,
    pub first_lower_probability: f64,
    pub neither_probability: f64,
    pub actionable: bool,
}

pub fn validate_path_risk_model(model: &FrozenPathRiskModel) -> anyhow::Result<()> {
    ensure!(
        model.schema_version == PATH_RISK_MODEL_SCHEMA_VERSION,
        "unsupported PathRisk model schema"
    );
    ensure!(
        !model.model_version.is_empty(),
        "PathRisk model version is empty"
    );
    ensure!(model.training_cutoff_ms > 0, "PathRisk cutoff is invalid");
    ensure!(
        !model.source_identity_sha256.is_empty(),
        "PathRisk source identity is empty"
    );
    ensure!(!model.actionable, "PathRisk model must be non-actionable");
    ensure!(
        !model.phase_models.is_empty(),
        "PathRisk model contains no phase model"
    );
    let mut phases = BTreeSet::new();
    for phase_model in &model.phase_models {
        ensure!(
            phases.insert(phase_model.phase),
            "PathRisk model contains duplicate phases"
        );
        validate_phase_model(phase_model)?;
    }
    Ok(())
}

pub fn predict_path_distribution(
    model: &FrozenPathRiskModel,
    phase: PathRiskPhase,
    features: &[Option<f64>],
) -> anyhow::Result<PathDistributionPrediction> {
    validate_path_risk_model(model)?;
    let phase_model = model
        .phase_models
        .iter()
        .find(|candidate| candidate.phase == phase)
        .with_context(|| format!("PathRisk model is missing phase {phase:?}"))?;
    ensure!(
        features.len() == phase_model.feature_names.len(),
        "PathRisk feature count mismatch"
    );
    let expanded = expand_features(
        features,
        &phase_model.feature_means,
        &phase_model.feature_scales,
    )?;
    let upper_excursion = predict_quantiles(&phase_model.upper_excursion, &expanded, None)?;
    let lower_excursion = predict_quantiles(&phase_model.lower_excursion, &expanded, None)?;
    let upper_time = predict_quantiles(
        &phase_model.upper_time,
        &expanded,
        Some(phase_model.horizon_ms as f64),
    )?;
    let lower_time = predict_quantiles(
        &phase_model.lower_time,
        &expanded,
        Some(phase_model.horizon_ms as f64),
    )?;
    let upper_touch = predict_touch_curve(&phase_model.upper_touch, &expanded)?;
    let lower_touch = predict_touch_curve(&phase_model.lower_touch, &expanded)?;
    let first_logits = [
        phase_model.first_side.upper.predict(&expanded)?,
        phase_model.first_side.lower.predict(&expanded)?,
        phase_model.first_side.neither.predict(&expanded)?,
    ];
    let first_probabilities = softmax(first_logits)?;
    Ok(PathDistributionPrediction {
        model_version: model.model_version.clone(),
        phase,
        material_move_bps: phase_model.material_move_bps,
        upper_excursion,
        lower_excursion,
        upper_time,
        lower_time,
        upper_touch,
        lower_touch,
        first_upper_probability: first_probabilities[0],
        first_lower_probability: first_probabilities[1],
        neither_probability: first_probabilities[2],
        actionable: false,
    })
}

impl LinearPathHead {
    fn predict(&self, features: &[f64]) -> anyhow::Result<f64> {
        ensure!(
            self.coefficients.len() == features.len(),
            "PathRisk linear head feature count mismatch"
        );
        let value = self
            .coefficients
            .iter()
            .zip(features)
            .fold(self.intercept, |total, (coefficient, feature)| {
                total + coefficient * feature
            });
        ensure!(
            value.is_finite(),
            "PathRisk linear prediction is not finite"
        );
        Ok(value)
    }
}

fn validate_phase_model(model: &PathRiskPhaseModel) -> anyhow::Result<()> {
    ensure!(
        !model.actionable,
        "PathRisk phase model must be non-actionable"
    );
    ensure!(model.horizon_ms > 0, "PathRisk phase horizon is invalid");
    ensure!(
        !model.feature_names.is_empty()
            && model.feature_names.len() == model.feature_means.len()
            && model.feature_names.len() == model.feature_scales.len(),
        "PathRisk feature normalization is malformed"
    );
    ensure!(
        model.feature_means.iter().all(|value| value.is_finite())
            && model
                .feature_scales
                .iter()
                .all(|value| value.is_finite() && *value > 0.0),
        "PathRisk feature normalization is invalid"
    );
    ensure!(
        model.material_move_bps.is_finite() && model.material_move_bps > 0.0,
        "PathRisk material move is invalid"
    );
    let expanded_count = model.feature_names.len() * 2;
    for quantiles in [
        &model.upper_excursion,
        &model.lower_excursion,
        &model.upper_time,
        &model.lower_time,
    ] {
        validate_quantiles(quantiles, expanded_count)?;
    }
    validate_touch_curve(&model.upper_touch, expanded_count)?;
    validate_touch_curve(&model.lower_touch, expanded_count)?;
    for head in [
        &model.first_side.upper,
        &model.first_side.lower,
        &model.first_side.neither,
    ] {
        validate_head(head, expanded_count)?;
    }
    Ok(())
}

fn validate_quantiles(model: &PathQuantileModel, count: usize) -> anyhow::Result<()> {
    validate_head(&model.p50, count)?;
    validate_head(&model.p80, count)?;
    validate_head(&model.p95, count)
}

fn validate_touch_curve(model: &PathTouchCurveModel, count: usize) -> anyhow::Result<()> {
    ensure!(
        !model.barriers_bps.is_empty() && model.barriers_bps.len() == model.logit_heads.len(),
        "PathRisk touch curve is malformed"
    );
    ensure!(
        model
            .barriers_bps
            .iter()
            .all(|value| value.is_finite() && *value > 0.0)
            && model.barriers_bps.windows(2).all(|pair| pair[0] < pair[1]),
        "PathRisk touch barriers must be strictly increasing"
    );
    for head in &model.logit_heads {
        validate_head(head, count)?;
    }
    Ok(())
}

fn validate_head(head: &LinearPathHead, count: usize) -> anyhow::Result<()> {
    ensure!(
        head.intercept.is_finite()
            && head.coefficients.len() == count
            && head.coefficients.iter().all(|value| value.is_finite()),
        "PathRisk linear head is malformed"
    );
    Ok(())
}

fn expand_features(
    features: &[Option<f64>],
    means: &[f64],
    scales: &[f64],
) -> anyhow::Result<Vec<f64>> {
    ensure!(
        features.len() == means.len() && features.len() == scales.len(),
        "PathRisk feature normalization count mismatch"
    );
    let mut expanded = Vec::with_capacity(features.len() * 2);
    for ((feature, mean), scale) in features.iter().zip(means).zip(scales) {
        ensure!(
            mean.is_finite() && scale.is_finite() && *scale > 0.0,
            "PathRisk feature normalization is invalid"
        );
        let missing = feature.is_none();
        let value = feature.unwrap_or(*mean);
        ensure!(value.is_finite(), "PathRisk feature is not finite");
        expanded.push((value - mean) / scale);
        expanded.push(if missing { 1.0 } else { 0.0 });
    }
    Ok(expanded)
}

fn predict_quantiles(
    model: &PathQuantileModel,
    features: &[f64],
    upper_bound: Option<f64>,
) -> anyhow::Result<PredictedPathQuantiles> {
    let mut values = [
        model.p50.predict(features)?.max(0.0),
        model.p80.predict(features)?.max(0.0),
        model.p95.predict(features)?.max(0.0),
    ];
    values.sort_by(f64::total_cmp);
    if let Some(upper_bound) = upper_bound {
        for value in &mut values {
            *value = value.min(upper_bound);
        }
    }
    Ok(PredictedPathQuantiles {
        p50: values[0],
        p80: values[1],
        p95: values[2],
    })
}

fn predict_touch_curve(
    model: &PathTouchCurveModel,
    features: &[f64],
) -> anyhow::Result<PredictedTouchCurve> {
    let mut probabilities = model
        .logit_heads
        .iter()
        .map(|head| head.predict(features).map(sigmoid))
        .collect::<anyhow::Result<Vec<_>>>()?;
    for index in 1..probabilities.len() {
        probabilities[index] = probabilities[index].min(probabilities[index - 1]);
    }
    Ok(PredictedTouchCurve {
        barriers_bps: model.barriers_bps.clone(),
        probabilities,
    })
}

fn sigmoid(value: f64) -> f64 {
    if value >= 0.0 {
        1.0 / (1.0 + (-value).exp())
    } else {
        let exp = value.exp();
        exp / (1.0 + exp)
    }
}

fn softmax(logits: [f64; 3]) -> anyhow::Result<[f64; 3]> {
    ensure!(
        logits.iter().all(|value| value.is_finite()),
        "PathRisk first-side logits are invalid"
    );
    let maximum = logits.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let weights = logits.map(|value| (value - maximum).exp());
    let total = weights.iter().sum::<f64>();
    ensure!(
        total.is_finite() && total > 0.0,
        "PathRisk first-side normalization failed"
    );
    Ok(weights.map(|value| value / total))
}
