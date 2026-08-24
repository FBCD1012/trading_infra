use std::collections::BTreeSet;

use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};

use super::{PathRiskV2Phase, PathRiskV2Row};

const VARIANCE_EPSILON: f64 = 1e-16;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VolatilityScaleKind {
    Har,
    Shar,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RemainingVolatilityScaleModel {
    pub phase: PathRiskV2Phase,
    pub kind: VolatilityScaleKind,
    pub feature_names: Vec<String>,
    pub feature_means: Vec<f64>,
    pub feature_scales: Vec<f64>,
    pub intercept: f64,
    pub coefficients: Vec<f64>,
    pub l2: f64,
    pub training_windows: usize,
    pub actionable: bool,
}

pub fn fit_remaining_volatility_scale(
    rows: &[PathRiskV2Row],
    phase: PathRiskV2Phase,
    kind: VolatilityScaleKind,
    training_windows: &BTreeSet<i64>,
    l2: f64,
    iterations: usize,
) -> anyhow::Result<RemainingVolatilityScaleModel> {
    ensure!(
        !training_windows.is_empty(),
        "scale training windows are empty"
    );
    ensure!(
        l2.is_finite() && l2 >= 0.0,
        "scale L2 must be finite and non-negative"
    );
    ensure!(iterations > 0, "scale iterations must be positive");
    let training = rows
        .iter()
        .filter(|row| row.phase == phase && training_windows.contains(&row.window_start_ms))
        .collect::<Vec<_>>();
    ensure!(
        training.len() == training_windows.len(),
        "scale training requires exactly one row per selected phase and window"
    );
    ensure!(
        training.len() >= 4,
        "scale training requires at least four windows"
    );

    let feature_names = feature_names(kind);
    let raw = training
        .iter()
        .map(|row| raw_features(row, kind))
        .collect::<anyhow::Result<Vec<_>>>()?;
    let feature_count = feature_names.len();
    let mut feature_means = vec![0.0; feature_count];
    for features in &raw {
        for (index, value) in features.iter().enumerate() {
            feature_means[index] += value / raw.len() as f64;
        }
    }
    let mut feature_scales = vec![0.0; feature_count];
    for features in &raw {
        for (index, value) in features.iter().enumerate() {
            feature_scales[index] += (value - feature_means[index]).powi(2) / raw.len() as f64;
        }
    }
    for scale in &mut feature_scales {
        *scale = scale.sqrt().max(1e-9);
    }
    let normalized = raw
        .iter()
        .map(|features| normalize(features, &feature_means, &feature_scales))
        .collect::<Vec<_>>();
    let targets = training
        .iter()
        .map(|row| future_scale_bps(row).ln())
        .collect::<Vec<_>>();
    let mut intercept = targets.iter().sum::<f64>() / targets.len() as f64;
    let mut coefficients = vec![0.0; feature_count];
    let learning_rate = 0.05;
    for _ in 0..iterations {
        let mut intercept_gradient = 0.0;
        let mut gradients = vec![0.0; feature_count];
        for (features, target) in normalized.iter().zip(&targets) {
            let prediction = intercept
                + coefficients
                    .iter()
                    .zip(features)
                    .map(|(coefficient, feature)| coefficient * feature)
                    .sum::<f64>();
            let residual = prediction - target;
            intercept_gradient += residual;
            for (index, feature) in features.iter().enumerate() {
                gradients[index] += residual * feature;
            }
        }
        intercept -= learning_rate * intercept_gradient / targets.len() as f64;
        for (coefficient, gradient) in coefficients.iter_mut().zip(gradients) {
            *coefficient -= learning_rate * (gradient / targets.len() as f64 + l2 * *coefficient);
        }
    }

    Ok(RemainingVolatilityScaleModel {
        phase,
        kind,
        feature_names,
        feature_means,
        feature_scales,
        intercept,
        coefficients,
        l2,
        training_windows: training_windows.len(),
        actionable: false,
    })
}

pub fn predict_remaining_volatility_bps(
    model: &RemainingVolatilityScaleModel,
    row: &PathRiskV2Row,
) -> anyhow::Result<f64> {
    predict_remaining_volatility_bps_from_observation(
        model,
        row.phase,
        &row.variation_by_horizon_secs,
        row.volatility_of_volatility,
        row.trade_arrival_intensity_180s,
        row.aggressive_trade_imbalance_180s,
    )
}

pub(super) fn predict_remaining_volatility_bps_from_observation(
    model: &RemainingVolatilityScaleModel,
    phase: PathRiskV2Phase,
    variation_by_horizon_secs: &std::collections::BTreeMap<
        u32,
        Option<super::PathRiskV2HistoricalVariation>,
    >,
    volatility_of_volatility: f64,
    trade_arrival_intensity_180s: f64,
    aggressive_trade_imbalance_180s: f64,
) -> anyhow::Result<f64> {
    ensure!(phase == model.phase, "volatility scale phase mismatch");
    ensure!(
        !model.actionable,
        "Path Risk V2 scale model must be non-actionable"
    );
    let features = raw_features_from_observation(
        variation_by_horizon_secs,
        volatility_of_volatility,
        trade_arrival_intensity_180s,
        aggressive_trade_imbalance_180s,
        model.kind,
    )?;
    ensure!(
        features.len() == model.coefficients.len()
            && features.len() == model.feature_means.len()
            && features.len() == model.feature_scales.len(),
        "volatility scale feature contract mismatch"
    );
    let normalized = normalize(&features, &model.feature_means, &model.feature_scales);
    let log_scale = model.intercept
        + model
            .coefficients
            .iter()
            .zip(normalized)
            .map(|(coefficient, feature)| coefficient * feature)
            .sum::<f64>();
    let scale = log_scale.exp();
    ensure!(
        scale.is_finite() && scale > 0.0,
        "volatility scale prediction is invalid"
    );
    Ok(scale)
}

fn future_scale_bps(row: &PathRiskV2Row) -> f64 {
    (row.future_path_variation
        .realized_variance
        .max(VARIANCE_EPSILON))
    .sqrt()
        * 10_000.0
}

fn feature_names(kind: VolatilityScaleKind) -> Vec<String> {
    let mut names = Vec::new();
    for horizon in [10, 30, 60, 180] {
        names.push(format!("log_rv_{horizon}s"));
        names.push(format!("missing_rv_{horizon}s"));
    }
    names.extend([
        "jump_ratio_180s".to_string(),
        "log_quarticity_180s".to_string(),
        "volatility_of_volatility".to_string(),
        "log_trade_arrival_intensity".to_string(),
    ]);
    if kind == VolatilityScaleKind::Shar {
        names.extend([
            "log_positive_semivariance_180s".to_string(),
            "log_negative_semivariance_180s".to_string(),
            "aggressive_trade_imbalance_180s".to_string(),
        ]);
    }
    names
}

fn raw_features(row: &PathRiskV2Row, kind: VolatilityScaleKind) -> anyhow::Result<Vec<f64>> {
    raw_features_from_observation(
        &row.variation_by_horizon_secs,
        row.volatility_of_volatility,
        row.trade_arrival_intensity_180s,
        row.aggressive_trade_imbalance_180s,
        kind,
    )
}

fn raw_features_from_observation(
    variation_by_horizon_secs: &std::collections::BTreeMap<
        u32,
        Option<super::PathRiskV2HistoricalVariation>,
    >,
    volatility_of_volatility: f64,
    trade_arrival_intensity_180s: f64,
    aggressive_trade_imbalance_180s: f64,
    kind: VolatilityScaleKind,
) -> anyhow::Result<Vec<f64>> {
    let mut features = Vec::new();
    for horizon in [10, 30, 60, 180] {
        let variation = variation_by_horizon_secs
            .get(&horizon)
            .context("volatility scale horizon is missing")?;
        features.push(variation.as_ref().map_or(VARIANCE_EPSILON.ln(), |value| {
            (value.realized_variance + VARIANCE_EPSILON).ln()
        }));
        features.push(f64::from(variation.is_none()));
    }
    let long = variation_by_horizon_secs
        .get(&180)
        .and_then(Option::as_ref)
        .context("volatility scale requires 180-second variation")?;
    features.extend([
        long.jump_ratio,
        (long.realized_quarticity + VARIANCE_EPSILON).ln(),
        volatility_of_volatility,
        (trade_arrival_intensity_180s + VARIANCE_EPSILON).ln(),
    ]);
    if kind == VolatilityScaleKind::Shar {
        features.extend([
            (long.positive_semivariance + VARIANCE_EPSILON).ln(),
            (long.negative_semivariance + VARIANCE_EPSILON).ln(),
            aggressive_trade_imbalance_180s,
        ]);
    }
    ensure!(
        features.iter().all(|value| value.is_finite()),
        "volatility scale features are not finite"
    );
    Ok(features)
}

fn normalize(features: &[f64], means: &[f64], scales: &[f64]) -> Vec<f64> {
    features
        .iter()
        .zip(means)
        .zip(scales)
        .map(|((value, mean), scale)| (value - mean) / scale)
        .collect()
}
