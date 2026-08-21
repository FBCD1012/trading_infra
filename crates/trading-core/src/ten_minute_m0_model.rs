use std::collections::BTreeSet;

use anyhow::ensure;
use serde::{Deserialize, Serialize};

use crate::ten_minute_m0_probability::{
    M0FeatureValue, M0InternalFeature, M0InternalInput, M0Lead5mFeature, M0Lead5mInput,
    M0PolyFeature, M0PolyInput,
};

use crate::probability_math::sigmoid_clamped_35 as sigmoid;

pub const M0_MODEL_SCHEMA_VERSION: &str = "ten-minute-m0-probability-model.v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum M0ModelKind {
    Internal,
    PolyChallenger,
    Lead5mChallenger,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum M0CandidateFamily {
    #[default]
    CoreLinear,
    AllLinear,
    FullGam,
}

impl M0CandidateFamily {
    pub const ALL: [Self; 3] = [Self::CoreLinear, Self::AllLinear, Self::FullGam];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "source", content = "feature", rename_all = "snake_case")]
pub enum M0ModelFeature {
    Internal(M0InternalFeature),
    Poly(M0PolyFeature),
    Lead5m(M0Lead5mFeature),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FrozenM0Feature {
    Numeric {
        feature: M0ModelFeature,
        median: f64,
        scale: f64,
        knots: Vec<f64>,
    },
    Categorical {
        feature: M0ModelFeature,
        levels: Vec<String>,
    },
}

impl FrozenM0Feature {
    pub fn feature(&self) -> M0ModelFeature {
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

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct M0TrainingSummary {
    #[serde(default)]
    pub selected_candidate: M0CandidateFamily,
    pub independent_events: usize,
    pub training_rows: usize,
    pub training_oof_rows: usize,
    pub calibration_rows: usize,
    pub sealed_oos_rows: usize,
    pub training_through_ms: i64,
    pub calibration_through_ms: i64,
    pub sealed_oos_through_ms: i64,
    pub volatility_low_upper: Option<f64>,
    pub volatility_mid_upper: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FrozenM0ProbabilityModelV1 {
    pub schema_version: String,
    pub model_version: String,
    pub model_kind: M0ModelKind,
    pub protocol_hash: String,
    pub trained_through_ms: i64,
    pub feature_specs: Vec<FrozenM0Feature>,
    pub coefficients: Vec<f64>,
    pub platt_intercept: f64,
    pub platt_slope: f64,
    #[serde(default)]
    pub training_summary: M0TrainingSummary,
}

#[derive(Debug, Clone, Copy)]
pub enum M0ProbabilityInput<'a> {
    Internal(&'a M0InternalInput),
    Poly(&'a M0PolyInput),
    Lead5m(&'a M0Lead5mInput),
}

impl<'a> M0ProbabilityInput<'a> {
    fn model_kind(self) -> M0ModelKind {
        match self {
            Self::Internal(_) => M0ModelKind::Internal,
            Self::Poly(_) => M0ModelKind::PolyChallenger,
            Self::Lead5m(_) => M0ModelKind::Lead5mChallenger,
        }
    }

    fn generated_at_ms(self) -> i64 {
        match self {
            Self::Internal(input) => input.generated_at_ms,
            Self::Poly(input) => input.internal.generated_at_ms,
            Self::Lead5m(input) => input.internal.generated_at_ms,
        }
    }

    fn internal(self) -> &'a M0InternalInput {
        match self {
            Self::Internal(input) => input,
            Self::Poly(input) => &input.internal,
            Self::Lead5m(input) => &input.internal,
        }
    }

    fn poly(self) -> Option<&'a M0PolyInput> {
        match self {
            Self::Internal(_) => None,
            Self::Poly(input) => Some(input),
            Self::Lead5m(_) => None,
        }
    }

    fn lead5m(self) -> Option<&'a M0Lead5mInput> {
        match self {
            Self::Internal(_) | Self::Poly(_) => None,
            Self::Lead5m(input) => Some(input),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct M0ProbabilityPrediction {
    pub up_probability: f64,
    pub down_probability: f64,
    pub raw_logit: f64,
    pub calibrated_logit: f64,
}

pub fn predict_m0_probability(
    model: &FrozenM0ProbabilityModelV1,
    input: M0ProbabilityInput<'_>,
    as_of_ms: i64,
) -> anyhow::Result<M0ProbabilityPrediction> {
    let encoded = encode_m0_input(model, input, as_of_ms)?;
    let raw_logit = dot(&encoded, &model.coefficients)?;
    let calibrated_logit = model.platt_intercept + model.platt_slope * raw_logit;
    ensure!(
        calibrated_logit.is_finite(),
        "M0 calibrated logit is not finite"
    );
    let up_probability = sigmoid(calibrated_logit);
    Ok(M0ProbabilityPrediction {
        up_probability,
        down_probability: 1.0 - up_probability,
        raw_logit,
        calibrated_logit,
    })
}

pub fn encode_m0_input(
    model: &FrozenM0ProbabilityModelV1,
    input: M0ProbabilityInput<'_>,
    as_of_ms: i64,
) -> anyhow::Result<Vec<f64>> {
    validate_m0_model(model)?;
    ensure!(
        model.model_kind == input.model_kind(),
        "M0 model kind does not match input channel"
    );
    ensure!(
        as_of_ms == input.generated_at_ms(),
        "M0 as-of timestamp does not match input timestamp"
    );
    ensure!(
        model.trained_through_ms < as_of_ms,
        "M0 model is not strictly prior to prediction timestamp"
    );
    if let M0ProbabilityInput::Lead5m(input) = input {
        input.validate()?;
    }

    let encoded = encode_m0_feature_specs(&model.feature_specs, input)?;
    ensure!(
        encoded.len() == model.coefficients.len(),
        "M0 coefficient length mismatch"
    );
    Ok(encoded)
}

pub fn encode_m0_feature_specs(
    specs: &[FrozenM0Feature],
    input: M0ProbabilityInput<'_>,
) -> anyhow::Result<Vec<f64>> {
    let mut encoded = Vec::with_capacity(
        1 + specs
            .iter()
            .map(FrozenM0Feature::encoded_width)
            .sum::<usize>(),
    );
    encoded.push(1.0);
    for spec in specs {
        match spec {
            FrozenM0Feature::Numeric {
                feature,
                median,
                scale,
                knots,
            } => {
                let value = numeric_feature(input, *feature);
                let normalized = (value.unwrap_or(*median) - median) / scale;
                encoded.push(normalized);
                for knot in knots {
                    encoded.push((normalized - knot).max(0.0));
                }
                encoded.push(f64::from(value.is_none()));
            }
            FrozenM0Feature::Categorical { feature, levels } => {
                let value = categorical_feature(input, *feature);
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
        "M0 encoded input is not finite"
    );
    Ok(encoded)
}

pub fn validate_m0_model(model: &FrozenM0ProbabilityModelV1) -> anyhow::Result<()> {
    ensure!(
        model.schema_version == M0_MODEL_SCHEMA_VERSION,
        "unsupported M0 model schema"
    );
    ensure!(
        !model.model_version.trim().is_empty() && !model.protocol_hash.trim().is_empty(),
        "M0 model identity is incomplete"
    );
    ensure!(
        model.trained_through_ms >= 0,
        "M0 training cutoff is invalid"
    );
    ensure!(
        model.platt_intercept.is_finite()
            && model.platt_slope.is_finite()
            && model.platt_slope > 0.0,
        "M0 Platt calibration must have a finite positive slope"
    );
    ensure!(
        model.coefficients.iter().all(|value| value.is_finite()),
        "M0 coefficients contain non-finite values"
    );
    let expected_width = 1 + model
        .feature_specs
        .iter()
        .map(FrozenM0Feature::encoded_width)
        .sum::<usize>();
    ensure!(
        expected_width == model.coefficients.len(),
        "M0 coefficient length mismatch"
    );
    let mut seen = BTreeSet::new();
    for spec in &model.feature_specs {
        let feature = spec.feature();
        ensure!(seen.insert(feature), "duplicate M0 model feature");
        match feature {
            M0ModelFeature::Internal(_) => {}
            M0ModelFeature::Poly(_) => ensure!(
                model.model_kind == M0ModelKind::PolyChallenger,
                "non-Poly M0 model contains Poly feature"
            ),
            M0ModelFeature::Lead5m(_) => ensure!(
                model.model_kind == M0ModelKind::Lead5mChallenger,
                "non-Lead5m M0 model contains Lead5m feature"
            ),
        }
        match spec {
            FrozenM0Feature::Numeric {
                feature,
                median,
                scale,
                knots,
            } => {
                ensure!(
                    median.is_finite()
                        && scale.is_finite()
                        && *scale > 0.0
                        && knots.iter().all(|value| value.is_finite()),
                    "invalid M0 numeric preprocessing"
                );
                ensure!(
                    !matches!(
                        feature,
                        M0ModelFeature::Internal(internal) if internal.is_categorical()
                    ),
                    "categorical M0 feature cannot use numeric preprocessing"
                );
            }
            FrozenM0Feature::Categorical { feature, levels } => {
                ensure!(
                    matches!(
                        feature,
                        M0ModelFeature::Internal(internal) if internal.is_categorical()
                    ),
                    "numeric M0 feature cannot use categorical preprocessing"
                );
                let unique = levels.iter().collect::<BTreeSet<_>>();
                ensure!(unique.len() == levels.len(), "duplicate M0 category level");
            }
        }
    }
    Ok(())
}

fn numeric_feature(input: M0ProbabilityInput<'_>, feature: M0ModelFeature) -> Option<f64> {
    match feature {
        M0ModelFeature::Internal(feature) => input.internal().numeric(feature),
        M0ModelFeature::Poly(feature) => input.poly()?.numeric(feature),
        M0ModelFeature::Lead5m(feature) => input.lead5m()?.numeric(feature),
    }
    .filter(|value| value.is_finite())
}

fn categorical_feature(input: M0ProbabilityInput<'_>, feature: M0ModelFeature) -> Option<&str> {
    match feature {
        M0ModelFeature::Internal(feature) => match input.internal().values.get(&feature) {
            Some(M0FeatureValue::Category(value)) => Some(value.as_str()),
            _ => None,
        },
        M0ModelFeature::Poly(_) => None,
        M0ModelFeature::Lead5m(_) => None,
    }
}

fn dot(left: &[f64], right: &[f64]) -> anyhow::Result<f64> {
    ensure!(left.len() == right.len(), "M0 dot-product length mismatch");
    let value = left.iter().zip(right).map(|(a, b)| a * b).sum::<f64>();
    ensure!(value.is_finite(), "M0 dot product is not finite");
    Ok(value)
}
