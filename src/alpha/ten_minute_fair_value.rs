use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};

use crate::features::ten_minute_model::{
    TenMinuteModelFeature, TenMinuteModelInput, TenMinuteModelValue,
};

pub const FAIR_MODEL_SCHEMA_VERSION: &str = "ten-minute-fair-model.v2";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FrozenGamFeature {
    Numeric {
        feature: TenMinuteModelFeature,
        median: f64,
        scale: f64,
        knots: Vec<f64>,
    },
    Categorical {
        feature: TenMinuteModelFeature,
        levels: Vec<String>,
    },
}

impl FrozenGamFeature {
    pub fn feature(&self) -> TenMinuteModelFeature {
        match self {
            Self::Numeric { feature, .. } | Self::Categorical { feature, .. } => *feature,
        }
    }

    pub fn encoded_width(&self) -> usize {
        match self {
            Self::Numeric { knots, .. } => 2 + knots.len(),
            Self::Categorical { levels, .. } => 1 + levels.len(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FrozenTenMinuteFairModel {
    pub schema_version: String,
    pub model_version: String,
    pub protocol_hash: String,
    pub trained_through_ms: i64,
    pub feature_specs: Vec<FrozenGamFeature>,
    pub coefficients: Vec<f64>,
    pub platt_intercept: f64,
    pub platt_slope: f64,
    #[serde(default)]
    pub training_summary: FairModelTrainingSummary,
    #[serde(default)]
    pub actionable_sample_minutes: Vec<u32>,
    pub shadow_actionable: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FairModelTrainingSummary {
    pub independent_events: usize,
    pub rows: usize,
    pub out_of_fold_rows: usize,
    pub raw_oof_brier: Option<f64>,
    pub calibrated_oof_brier: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FairProbabilityPrediction {
    pub up_probability: f64,
    pub down_probability: f64,
    pub raw_logit: f64,
    pub shadow_actionable: bool,
}

pub fn predict_fair_probability(
    model: &FrozenTenMinuteFairModel,
    input: &TenMinuteModelInput,
) -> anyhow::Result<FairProbabilityPrediction> {
    validate_frozen_fair_model(model)?;
    ensure!(
        model.trained_through_ms < input.generated_at_ms,
        "fair model is not strictly prior to the prediction timestamp"
    );
    let encoded = encode_model_input(&model.feature_specs, input)?;
    ensure!(
        encoded.len() == model.coefficients.len(),
        "fair-model coefficient length mismatch: encoded={} coefficients={}",
        encoded.len(),
        model.coefficients.len()
    );
    let raw_logit = dot(&encoded, &model.coefficients)?;
    let calibrated_logit = model.platt_intercept + model.platt_slope * raw_logit;
    ensure!(
        calibrated_logit.is_finite(),
        "fair-model logit is not finite"
    );
    let up_probability = sigmoid(calibrated_logit);
    Ok(FairProbabilityPrediction {
        up_probability,
        down_probability: 1.0 - up_probability,
        raw_logit,
        shadow_actionable: model.shadow_actionable
            && input_sample_minute(input)
                .is_some_and(|minute| model.actionable_sample_minutes.contains(&minute)),
    })
}

fn input_sample_minute(input: &TenMinuteModelInput) -> Option<u32> {
    match input.values.get(&TenMinuteModelFeature::SampleMinute) {
        Some(TenMinuteModelValue::Category(value)) => value.strip_prefix("M")?.parse().ok(),
        _ => None,
    }
}

pub fn encode_model_input(
    specs: &[FrozenGamFeature],
    input: &TenMinuteModelInput,
) -> anyhow::Result<Vec<f64>> {
    let mut encoded = Vec::with_capacity(
        1 + specs
            .iter()
            .map(FrozenGamFeature::encoded_width)
            .sum::<usize>(),
    );
    encoded.push(1.0);
    for spec in specs {
        match spec {
            FrozenGamFeature::Numeric {
                feature,
                median,
                scale,
                knots,
            } => {
                ensure!(
                    median.is_finite() && scale.is_finite() && *scale > 0.0,
                    "invalid numeric preprocessing for {feature:?}"
                );
                let value = match input.values.get(feature) {
                    Some(TenMinuteModelValue::Numeric(value)) if value.is_finite() => Some(*value),
                    _ => None,
                };
                let normalized = (value.unwrap_or(*median) - median) / scale;
                encoded.push(normalized);
                for knot in knots {
                    ensure!(knot.is_finite(), "non-finite spline knot for {feature:?}");
                    encoded.push((normalized - knot).max(0.0));
                }
                encoded.push(f64::from(value.is_none()));
            }
            FrozenGamFeature::Categorical { feature, levels } => {
                let value = match input.values.get(feature) {
                    Some(TenMinuteModelValue::Category(value)) => Some(value.as_str()),
                    _ => None,
                };
                for level in levels {
                    encoded.push(f64::from(value == Some(level.as_str())));
                }
                let recognized = value.is_some_and(|value| levels.iter().any(|item| item == value));
                encoded.push(f64::from(!recognized));
            }
        }
    }
    ensure!(
        encoded.iter().all(|value| value.is_finite()),
        "encoded fair-model input is not finite"
    );
    Ok(encoded)
}

fn dot(left: &[f64], right: &[f64]) -> anyhow::Result<f64> {
    ensure!(left.len() == right.len(), "dot-product length mismatch");
    let value: f64 = left
        .iter()
        .zip(right)
        .map(|(left, right)| left * right)
        .sum();
    ensure!(value.is_finite(), "dot product is not finite");
    Ok(value)
}

pub fn sigmoid(value: f64) -> f64 {
    let value = value.clamp(-35.0, 35.0);
    if value >= 0.0 {
        1.0 / (1.0 + (-value).exp())
    } else {
        let exp = value.exp();
        exp / (1.0 + exp)
    }
}

fn validate_frozen_fair_model(model: &FrozenTenMinuteFairModel) -> anyhow::Result<()> {
    ensure!(
        model.schema_version == FAIR_MODEL_SCHEMA_VERSION,
        "unsupported fair-model schema `{}`",
        model.schema_version
    );
    ensure!(
        !model.protocol_hash.is_empty(),
        "fair-model protocol hash is empty"
    );
    ensure!(
        model.platt_intercept.is_finite()
            && model.platt_slope.is_finite()
            && model.platt_slope > 0.0,
        "fair-model Platt calibration must have a finite positive slope"
    );
    let mut minutes = model.actionable_sample_minutes.clone();
    minutes.sort_unstable();
    minutes.dedup();
    ensure!(
        minutes.len() == model.actionable_sample_minutes.len()
            && minutes.iter().all(|minute| *minute <= 9),
        "fair-model actionable sample minutes are invalid"
    );
    ensure!(
        !model.shadow_actionable || !minutes.is_empty(),
        "actionable fair model has no validated sample phase"
    );
    Ok(())
}

pub fn load_frozen_fair_model(path: &std::path::Path) -> anyhow::Result<FrozenTenMinuteFairModel> {
    let bytes = std::fs::read(path)
        .with_context(|| format!("failed to read fair model {}", path.display()))?;
    let model: FrozenTenMinuteFairModel = serde_json::from_slice(&bytes)
        .with_context(|| format!("failed to decode fair model {}", path.display()))?;
    validate_frozen_fair_model(&model)?;
    Ok(model)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use crate::{
        alpha::ten_minute_fair_value::{
            FrozenGamFeature, FrozenTenMinuteFairModel, predict_fair_probability,
        },
        features::ten_minute_model::{
            TenMinuteModelFeature, TenMinuteModelInput, TenMinuteModelValue,
        },
    };

    #[test]
    fn frozen_model_rejects_negative_platt_slope_and_actionable_without_phase() {
        let input = TenMinuteModelInput {
            generated_at_ms: 200,
            values: BTreeMap::from([(
                TenMinuteModelFeature::SampleMinute,
                TenMinuteModelValue::Category("M0".to_string()),
            )]),
        };
        let base = FrozenTenMinuteFairModel {
            schema_version: "ten-minute-fair-model.v2".to_string(),
            model_version: "invalid".to_string(),
            protocol_hash: "protocol".to_string(),
            trained_through_ms: 100,
            feature_specs: Vec::new(),
            coefficients: vec![0.0],
            platt_intercept: 0.0,
            platt_slope: -1.0,
            training_summary: Default::default(),
            actionable_sample_minutes: vec![0],
            shadow_actionable: true,
        };
        assert!(predict_fair_probability(&base, &input).is_err());

        let mut no_phase = base;
        no_phase.platt_slope = 1.0;
        no_phase.actionable_sample_minutes.clear();
        assert!(predict_fair_probability(&no_phase, &input).is_err());
    }

    #[test]
    fn frozen_model_encodes_missing_numeric_values_explicitly() {
        let model = FrozenTenMinuteFairModel {
            schema_version: "ten-minute-fair-model.v2".to_string(),
            model_version: "test".to_string(),
            protocol_hash: "protocol".to_string(),
            trained_through_ms: 100,
            feature_specs: vec![FrozenGamFeature::Numeric {
                feature: TenMinuteModelFeature::ZToStrike,
                median: 0.0,
                scale: 1.0,
                knots: vec![-1.0, 0.0, 1.0],
            }],
            coefficients: vec![0.0, 0.0, 0.0, 0.0, 0.0, 2.0],
            platt_intercept: 0.0,
            platt_slope: 1.0,
            training_summary: Default::default(),
            actionable_sample_minutes: vec![0],
            shadow_actionable: false,
        };
        let missing = TenMinuteModelInput {
            generated_at_ms: 200,
            values: BTreeMap::new(),
        };
        let present = TenMinuteModelInput {
            generated_at_ms: 200,
            values: BTreeMap::from([(
                TenMinuteModelFeature::ZToStrike,
                TenMinuteModelValue::Numeric(0.0),
            )]),
        };

        let missing_prediction = predict_fair_probability(&model, &missing).expect("missing");
        let present_prediction = predict_fair_probability(&model, &present).expect("present");

        assert!(missing_prediction.up_probability > present_prediction.up_probability);
        assert!(!missing_prediction.shadow_actionable);
    }
}
