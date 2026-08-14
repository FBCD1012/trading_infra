use std::collections::{BTreeMap, BTreeSet};

use anyhow::ensure;
use serde::{Deserialize, Serialize};

use super::{PATH_RISK_FEATURE_NAMES, PathRiskPhase};

const STABLE_FEATURE_NAMES: [&str; 8] = [
    "price_change_10s_bps",
    "price_change_30s_bps",
    "price_change_60s_bps",
    "price_change_180s_bps",
    "cvd_delta_10s",
    "cvd_delta_60s",
    "flow_decay_score",
    "vp_10m_delta",
];

const SHAPE_DERIVED_FEATURE_NAMES: [&str; 11] = [
    "abs_price_change_10s_bps",
    "abs_price_change_30s_bps",
    "abs_price_change_60s_bps",
    "abs_price_change_180s_bps",
    "momentum_acceleration_10s_60s_bps",
    "momentum_acceleration_30s_180s_bps",
    "cvd_acceleration_10s_60s",
    "price_cvd_alignment_10s",
    "price_cvd_alignment_60s",
    "price_vp_alignment_180s",
    "flow_decay_momentum_60s",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PathRiskVariantKind {
    Stable,
    Shape,
    Pooled,
}

impl PathRiskVariantKind {
    pub const ALL: [Self; 3] = [Self::Stable, Self::Shape, Self::Pooled];

    pub fn transformed_feature_names(self) -> Vec<String> {
        let mut names = STABLE_FEATURE_NAMES
            .iter()
            .map(|name| (*name).to_string())
            .collect::<Vec<_>>();
        match self {
            Self::Stable => {}
            Self::Shape => names.extend(
                SHAPE_DERIVED_FEATURE_NAMES
                    .iter()
                    .map(|name| (*name).to_string()),
            ),
            Self::Pooled => {
                names.push("phase_seconds180".to_string());
                names.extend(
                    STABLE_FEATURE_NAMES
                        .iter()
                        .map(|name| format!("phase_seconds180_x_{name}")),
                );
            }
        }
        names
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PathRiskFeatureRecipe {
    pub kind: PathRiskVariantKind,
    pub source_feature_names: Vec<String>,
    pub transformed_feature_names: Vec<String>,
}

impl PathRiskFeatureRecipe {
    pub fn for_kind(kind: PathRiskVariantKind) -> Self {
        Self {
            kind,
            source_feature_names: PATH_RISK_FEATURE_NAMES
                .iter()
                .map(|name| (*name).to_string())
                .collect(),
            transformed_feature_names: kind.transformed_feature_names(),
        }
    }
}

pub fn transform_path_risk_features(
    recipe: &PathRiskFeatureRecipe,
    phase: PathRiskPhase,
    raw_names: &[String],
    raw_values: &[Option<f64>],
) -> anyhow::Result<Vec<Option<f64>>> {
    ensure!(
        raw_names.len() == raw_values.len(),
        "PathRisk structural raw feature count mismatch"
    );
    ensure!(
        recipe.source_feature_names
            == PATH_RISK_FEATURE_NAMES
                .iter()
                .map(|name| (*name).to_string())
                .collect::<Vec<_>>(),
        "PathRisk structural recipe source contract is unsupported"
    );
    ensure!(
        recipe.transformed_feature_names == recipe.kind.transformed_feature_names(),
        "PathRisk structural recipe output contract is malformed"
    );
    let unique = raw_names.iter().collect::<BTreeSet<_>>();
    ensure!(
        unique.len() == raw_names.len(),
        "PathRisk structural raw features contain duplicates"
    );
    let values = raw_names
        .iter()
        .zip(raw_values)
        .map(|(name, value)| (name.as_str(), *value))
        .collect::<BTreeMap<_, _>>();
    for required in PATH_RISK_FEATURE_NAMES {
        ensure!(
            values.contains_key(required),
            "PathRisk structural raw feature `{required}` is missing"
        );
    }
    let value = |name: &str| values.get(name).copied().flatten();
    let mut transformed = STABLE_FEATURE_NAMES
        .iter()
        .map(|name| value(name))
        .collect::<Vec<_>>();

    match recipe.kind {
        PathRiskVariantKind::Stable => {}
        PathRiskVariantKind::Shape => {
            for name in [
                "price_change_10s_bps",
                "price_change_30s_bps",
                "price_change_60s_bps",
                "price_change_180s_bps",
            ] {
                transformed.push(value(name).map(f64::abs));
            }
            transformed.push(binary(
                &value,
                "price_change_10s_bps",
                "price_change_60s_bps",
                |a, b| a - b,
            ));
            transformed.push(binary(
                &value,
                "price_change_30s_bps",
                "price_change_180s_bps",
                |a, b| a - b,
            ));
            transformed.push(binary(&value, "cvd_delta_10s", "cvd_delta_60s", |a, b| {
                a - b
            }));
            transformed.push(binary(
                &value,
                "price_change_10s_bps",
                "cvd_delta_10s",
                |a, b| a * b,
            ));
            transformed.push(binary(
                &value,
                "price_change_60s_bps",
                "cvd_delta_60s",
                |a, b| a * b,
            ));
            transformed.push(binary(
                &value,
                "price_change_180s_bps",
                "vp_10m_delta",
                |a, b| a * b,
            ));
            transformed.push(binary(
                &value,
                "flow_decay_score",
                "price_change_60s_bps",
                |a, b| a * b.abs(),
            ));
        }
        PathRiskVariantKind::Pooled => {
            let phase_indicator = if phase == PathRiskPhase::Seconds180 {
                1.0
            } else {
                0.0
            };
            transformed.push(Some(phase_indicator));
            transformed.extend(
                STABLE_FEATURE_NAMES
                    .iter()
                    .map(|name| value(name).map(|raw| raw * phase_indicator)),
            );
        }
    }
    ensure!(
        transformed.len() == recipe.transformed_feature_names.len(),
        "PathRisk structural transformed feature count mismatch"
    );
    Ok(transformed)
}

fn binary(
    value: &impl Fn(&str) -> Option<f64>,
    left: &str,
    right: &str,
    operation: impl FnOnce(f64, f64) -> f64,
) -> Option<f64> {
    Some(operation(value(left)?, value(right)?))
}
