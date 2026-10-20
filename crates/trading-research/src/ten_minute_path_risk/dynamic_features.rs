use anyhow::{ensure, Context};
use serde::{Deserialize, Serialize};

use super::{
    transform_path_risk_features, PathRiskDatasetRow, PathRiskFeatureRecipe, PathRiskPhase,
    PathRiskVariantKind,
};

const DYNAMIC_LIQUIDITY_FEATURES: [&str; 2] = ["max_churn_score", "max_vacuum_score"];
const DYNAMIC_HISTORY_FEATURES: [&str; 8] = [
    "realized_rms_60s_bps",
    "realized_rms_180s_bps",
    "realized_rms_300s_bps",
    "high_low_range_60s_bps",
    "high_low_range_180s_bps",
    "high_low_range_300s_bps",
    "short_long_rms_ratio_60s_300s",
    "medium_long_rms_ratio_180s_300s",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DynamicPathFeatureRecipe {
    pub schema_version: String,
    pub source_feature_names: Vec<String>,
    pub transformed_feature_names: Vec<String>,
}

impl DynamicPathFeatureRecipe {
    pub fn v2() -> Self {
        let shape = PathRiskFeatureRecipe::for_kind(PathRiskVariantKind::Shape);
        let mut transformed_feature_names = shape.transformed_feature_names;
        transformed_feature_names.extend(
            DYNAMIC_LIQUIDITY_FEATURES
                .iter()
                .chain(DYNAMIC_HISTORY_FEATURES.iter())
                .map(|name| (*name).to_string()),
        );
        Self {
            schema_version: "ten-minute-dynamic-path-feature-recipe.v2".to_string(),
            source_feature_names: shape.source_feature_names,
            transformed_feature_names,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DynamicPathPricePoint {
    pub time_ms: i64,
    pub price: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DynamicPathFeatureVector {
    pub names: Vec<String>,
    pub values: Vec<Option<f64>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DynamicPathFeatureRow {
    pub base_row: PathRiskDatasetRow,
    pub feature_names: Vec<String>,
    pub feature_values: Vec<Option<f64>>,
}

pub fn derive_dynamic_path_features(
    recipe: &DynamicPathFeatureRecipe,
    phase: PathRiskPhase,
    observation_time_ms: i64,
    raw_names: &[String],
    raw_values: &[Option<f64>],
    price_points: &[DynamicPathPricePoint],
) -> anyhow::Result<DynamicPathFeatureVector> {
    ensure!(
        recipe == &DynamicPathFeatureRecipe::v2(),
        "unsupported Dynamic Path feature recipe"
    );
    ensure!(
        raw_names.len() == raw_values.len(),
        "Dynamic Path raw feature count mismatch"
    );
    let shape = PathRiskFeatureRecipe::for_kind(PathRiskVariantKind::Shape);
    let mut values = transform_path_risk_features(&shape, phase, raw_names, raw_values)?;
    for name in DYNAMIC_LIQUIDITY_FEATURES {
        values.push(raw_feature(raw_names, raw_values, name)?);
    }

    let causal_points = causal_price_points(price_points, observation_time_ms)?;
    let rms_60 =
        window_metrics(&causal_points, observation_time_ms, 60_000).map(|metrics| metrics.rms_bps);
    let rms_180 =
        window_metrics(&causal_points, observation_time_ms, 180_000).map(|metrics| metrics.rms_bps);
    let rms_300 =
        window_metrics(&causal_points, observation_time_ms, 300_000).map(|metrics| metrics.rms_bps);
    let range_60 = window_metrics(&causal_points, observation_time_ms, 60_000)
        .map(|metrics| metrics.range_bps);
    let range_180 = window_metrics(&causal_points, observation_time_ms, 180_000)
        .map(|metrics| metrics.range_bps);
    let range_300 = window_metrics(&causal_points, observation_time_ms, 300_000)
        .map(|metrics| metrics.range_bps);
    values.extend([
        rms_60,
        rms_180,
        rms_300,
        range_60,
        range_180,
        range_300,
        finite_ratio(rms_60, rms_300),
        finite_ratio(rms_180, rms_300),
    ]);
    ensure!(
        values.len() == recipe.transformed_feature_names.len(),
        "Dynamic Path transformed feature count mismatch"
    );
    Ok(DynamicPathFeatureVector {
        names: recipe.transformed_feature_names.clone(),
        values,
    })
}

fn raw_feature(
    raw_names: &[String],
    raw_values: &[Option<f64>],
    name: &str,
) -> anyhow::Result<Option<f64>> {
    let index = raw_names
        .iter()
        .position(|candidate| candidate == name)
        .with_context(|| format!("Dynamic Path raw feature `{name}` is missing"))?;
    Ok(raw_values[index].filter(|value| value.is_finite()))
}

fn causal_price_points(
    points: &[DynamicPathPricePoint],
    observation_time_ms: i64,
) -> anyhow::Result<Vec<DynamicPathPricePoint>> {
    let mut causal = points
        .iter()
        .copied()
        .filter(|point| point.time_ms <= observation_time_ms)
        .collect::<Vec<_>>();
    ensure!(
        causal
            .iter()
            .all(|point| point.price.is_finite() && point.price > 0.0),
        "Dynamic Path price history contains an invalid price"
    );
    causal.sort_by_key(|point| point.time_ms);
    ensure!(
        causal
            .windows(2)
            .all(|pair| pair[0].time_ms < pair[1].time_ms),
        "Dynamic Path price history contains duplicate timestamps"
    );
    Ok(causal)
}

#[derive(Debug, Clone, Copy)]
struct WindowMetrics {
    rms_bps: f64,
    range_bps: f64,
}

fn window_metrics(
    points: &[DynamicPathPricePoint],
    observation_time_ms: i64,
    window_ms: i64,
) -> Option<WindowMetrics> {
    let start_ms = observation_time_ms.checked_sub(window_ms)?;
    let anchor_index = points.partition_point(|point| point.time_ms <= start_ms);
    let anchor_index = anchor_index.checked_sub(1)?;
    let end_index = points.partition_point(|point| point.time_ms <= observation_time_ms);
    if end_index <= anchor_index + 1 {
        return None;
    }
    let window = &points[anchor_index..end_index];
    if window.last()?.time_ms != observation_time_ms {
        return None;
    }
    let returns = window
        .windows(2)
        .map(|pair| (pair[1].price / pair[0].price - 1.0) * 10_000.0)
        .collect::<Vec<_>>();
    if returns.is_empty() || returns.iter().any(|value| !value.is_finite()) {
        return None;
    }
    let rms_bps =
        (returns.iter().map(|value| value * value).sum::<f64>() / returns.len() as f64).sqrt();
    let minimum = window
        .iter()
        .map(|point| point.price)
        .fold(f64::INFINITY, f64::min);
    let maximum = window
        .iter()
        .map(|point| point.price)
        .fold(f64::NEG_INFINITY, f64::max);
    let range_bps = (maximum / minimum - 1.0) * 10_000.0;
    (rms_bps.is_finite() && range_bps.is_finite()).then_some(WindowMetrics { rms_bps, range_bps })
}

fn finite_ratio(numerator: Option<f64>, denominator: Option<f64>) -> Option<f64> {
    let denominator = denominator.filter(|value| value.abs() > f64::EPSILON)?;
    let ratio = numerator? / denominator;
    ratio.is_finite().then_some(ratio)
}
