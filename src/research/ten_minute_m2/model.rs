use anyhow::ensure;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{M2DatasetRow, M2Phase};

pub const M2_MODEL_SCHEMA_VERSION: &str = "ten-minute-m2-probability-model.v2";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum M2Candidate {
    M2ZOnly,
    M2ZMomentum,
    M3DistanceShadow,
}

impl M2Candidate {
    pub const ALL: [Self; 3] = [Self::M2ZOnly, Self::M2ZMomentum, Self::M3DistanceShadow];

    pub fn name(self) -> &'static str {
        match self {
            Self::M2ZOnly => "m2_z_only.v2",
            Self::M2ZMomentum => "m2_z_momentum.v2",
            Self::M3DistanceShadow => "m3_distance_shadow.v2",
        }
    }

    pub fn phase(self) -> M2Phase {
        match self {
            Self::M2ZOnly | Self::M2ZMomentum => M2Phase::M2,
            Self::M3DistanceShadow => M2Phase::M3,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum M2ModelState {
    CollectingOos,
    ResearchRejected,
    ValidatedResearch,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct M2ModelTrainingSummary {
    pub independent_events: usize,
    pub rows: usize,
    pub up_events: usize,
    pub up_rate: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FrozenM2ProbabilityModel {
    pub schema_version: String,
    pub model_version: String,
    pub protocol_hash: String,
    pub candidate: M2Candidate,
    pub trained_through_ms: i64,
    pub feature_names: Vec<String>,
    pub feature_means: Vec<f64>,
    pub feature_scales: Vec<f64>,
    pub coefficients: Vec<f64>,
    pub l2_penalty: f64,
    pub training_summary: M2ModelTrainingSummary,
    pub state: M2ModelState,
    pub blockers: Vec<String>,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct M2ProbabilityPrediction {
    pub up_probability: f64,
    pub down_probability: f64,
    pub raw_logit: f64,
    pub actionable: bool,
}

pub fn candidate_feature_names(candidate: M2Candidate) -> &'static [&'static str] {
    match candidate {
        M2Candidate::M2ZOnly => &["z_remaining"],
        M2Candidate::M2ZMomentum => &["z_remaining", "price_change_60s_bps"],
        M2Candidate::M3DistanceShadow => &["distance_to_strike_bps"],
    }
}

pub fn freeze_m2_model(
    candidate: M2Candidate,
    protocol_hash: &str,
    trained_through_ms: i64,
    training_rows: &[M2DatasetRow],
    coefficients: Vec<f64>,
    l2_penalty: f64,
) -> anyhow::Result<FrozenM2ProbabilityModel> {
    ensure!(!protocol_hash.is_empty(), "M2 model protocol hash is empty");
    ensure!(
        trained_through_ms > 0,
        "M2 model training cutoff is invalid"
    );
    ensure!(
        l2_penalty.is_finite() && l2_penalty >= 0.0,
        "M2 model L2 penalty is invalid"
    );
    ensure!(
        training_rows.len() >= 2,
        "M2 model requires at least two training rows"
    );
    ensure!(
        training_rows.iter().all(|row| {
            row.phase == candidate.phase() && row.target_settlement_ms <= trained_through_ms
        }),
        "M2 training rows do not match candidate phase or cutoff"
    );
    let feature_names = candidate_feature_names(candidate)
        .iter()
        .map(|name| (*name).to_string())
        .collect::<Vec<_>>();
    ensure!(
        coefficients.len() == feature_names.len() + 1,
        "M2 coefficient width does not match frozen features"
    );
    ensure!(
        coefficients.iter().all(|value| value.is_finite()),
        "M2 coefficients contain a non-finite value"
    );
    let matrix = training_rows
        .iter()
        .map(|row| feature_values(candidate, row))
        .collect::<anyhow::Result<Vec<_>>>()?;
    let mut feature_means = Vec::with_capacity(feature_names.len());
    let mut feature_scales = Vec::with_capacity(feature_names.len());
    for column in 0..feature_names.len() {
        let mean = matrix.iter().map(|row| row[column]).sum::<f64>() / matrix.len() as f64;
        let variance = matrix
            .iter()
            .map(|row| (row[column] - mean).powi(2))
            .sum::<f64>()
            / matrix.len() as f64;
        feature_means.push(mean);
        feature_scales.push(variance.sqrt().max(1e-9));
    }
    let model_version = stable_model_version(
        candidate,
        protocol_hash,
        trained_through_ms,
        &feature_names,
        &feature_means,
        &feature_scales,
        &coefficients,
        l2_penalty,
    );
    let model = FrozenM2ProbabilityModel {
        schema_version: M2_MODEL_SCHEMA_VERSION.to_string(),
        model_version,
        protocol_hash: protocol_hash.to_string(),
        candidate,
        trained_through_ms,
        feature_names,
        feature_means,
        feature_scales,
        coefficients,
        l2_penalty,
        training_summary: M2ModelTrainingSummary {
            independent_events: training_rows
                .iter()
                .map(|row| row.event_cluster_id.as_str())
                .collect::<std::collections::BTreeSet<_>>()
                .len(),
            rows: training_rows.len(),
            up_events: training_rows.iter().filter(|row| row.actual_up).count(),
            up_rate: training_rows.iter().filter(|row| row.actual_up).count() as f64
                / training_rows.len() as f64,
        },
        state: M2ModelState::CollectingOos,
        blockers: vec!["sealed_future_oos_not_available".to_string()],
        actionable: false,
    };
    validate_m2_model(&model)?;
    Ok(model)
}

pub fn predict_m2_probability(
    model: &FrozenM2ProbabilityModel,
    row: &M2DatasetRow,
) -> anyhow::Result<M2ProbabilityPrediction> {
    validate_m2_model(model)?;
    ensure!(
        row.observation_time_ms > model.trained_through_ms,
        "M2 model is not strictly prior to the prediction timestamp"
    );
    ensure!(
        row.phase == model.candidate.phase(),
        "M2 prediction row does not match candidate phase"
    );
    let values = feature_values(model.candidate, row)?;
    let raw_logit = model.coefficients[0]
        + values
            .iter()
            .zip(&model.feature_means)
            .zip(&model.feature_scales)
            .zip(model.coefficients.iter().skip(1))
            .map(|(((value, mean), scale), coefficient)| coefficient * (value - mean) / scale)
            .sum::<f64>();
    ensure!(raw_logit.is_finite(), "M2 model logit is not finite");
    let up_probability = sigmoid(raw_logit);
    Ok(M2ProbabilityPrediction {
        up_probability,
        down_probability: 1.0 - up_probability,
        raw_logit,
        actionable: false,
    })
}

pub fn validate_m2_model(model: &FrozenM2ProbabilityModel) -> anyhow::Result<()> {
    ensure!(
        model.schema_version == M2_MODEL_SCHEMA_VERSION,
        "unsupported M2 model schema `{}`",
        model.schema_version
    );
    ensure!(
        !model.protocol_hash.is_empty(),
        "M2 model protocol hash is empty"
    );
    let expected_names = candidate_feature_names(model.candidate);
    ensure!(
        model.feature_names.len() == expected_names.len()
            && model
                .feature_names
                .iter()
                .zip(expected_names)
                .all(|(actual, expected)| actual == expected),
        "M2 model feature contract mismatch"
    );
    ensure!(
        model.feature_means.len() == expected_names.len()
            && model.feature_scales.len() == expected_names.len()
            && model.coefficients.len() == expected_names.len() + 1,
        "M2 model vector width mismatch"
    );
    ensure!(
        model.feature_means.iter().all(|value| value.is_finite())
            && model
                .feature_scales
                .iter()
                .all(|value| value.is_finite() && *value > 0.0)
            && model.coefficients.iter().all(|value| value.is_finite())
            && model.l2_penalty.is_finite()
            && model.l2_penalty >= 0.0,
        "M2 model contains invalid numeric values"
    );
    ensure!(!model.actionable, "M2 research model cannot be actionable");
    Ok(())
}

pub(super) fn feature_values(
    candidate: M2Candidate,
    row: &M2DatasetRow,
) -> anyhow::Result<Vec<f64>> {
    let values = match candidate {
        M2Candidate::M2ZOnly => vec![row.z_remaining],
        M2Candidate::M2ZMomentum => vec![
            row.z_remaining,
            row.price_change_60s_bps
                .ok_or_else(|| anyhow::anyhow!("M2 momentum feature is missing"))?,
        ],
        M2Candidate::M3DistanceShadow => vec![row.distance_to_strike_bps],
    };
    ensure!(
        values.iter().all(|value| value.is_finite()),
        "M2 input contains a non-finite feature"
    );
    Ok(values)
}

#[allow(clippy::too_many_arguments)]
fn stable_model_version(
    candidate: M2Candidate,
    protocol_hash: &str,
    trained_through_ms: i64,
    feature_names: &[String],
    feature_means: &[f64],
    feature_scales: &[f64],
    coefficients: &[f64],
    l2_penalty: f64,
) -> String {
    let identity = serde_json::json!({
        "candidate": candidate,
        "protocol_hash": protocol_hash,
        "trained_through_ms": trained_through_ms,
        "feature_names": feature_names,
        "feature_means": feature_means,
        "feature_scales": feature_scales,
        "coefficients": coefficients,
        "l2_penalty": l2_penalty,
    });
    let digest = Sha256::digest(serde_json::to_vec(&identity).expect("serialize model identity"));
    let short = digest
        .iter()
        .take(12)
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    format!("{}-{short}", candidate.name())
}

fn sigmoid(value: f64) -> f64 {
    let value = value.clamp(-35.0, 35.0);
    if value >= 0.0 {
        1.0 / (1.0 + (-value).exp())
    } else {
        let exp = value.exp();
        exp / (1.0 + exp)
    }
}
