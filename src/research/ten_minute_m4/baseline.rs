use std::{fs, path::Path};

use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::research::ten_minute_m2::{
    FrozenM2ProbabilityModel, M2Candidate, M2Phase, load_m2_model, validate_m2_model,
};

use super::{M4DatasetRow, M4ScoredRow};

const M3_V3_SCHEMA_VERSION: &str = "ten-minute-m3-calibration.v3";

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct M3V3BaselineParameters {
    pub intercept: f64,
    pub slope: f64,
    pub input_clip: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M3V3BaselineArtifact {
    pub schema_version: String,
    pub artifact_sha256: String,
    pub source_identity_sha256: String,
    pub source_candidate: String,
    pub source_model_version: String,
    pub frozen_cutoff_ms: i64,
    pub development_events: usize,
    pub parameters: M3V3BaselineParameters,
    pub actionable: bool,
}

impl M3V3BaselineArtifact {
    pub fn new(
        source_identity_sha256: &str,
        source_model_version: &str,
        frozen_cutoff_ms: i64,
        development_events: usize,
        intercept: f64,
        slope: f64,
        input_clip: f64,
    ) -> anyhow::Result<Self> {
        let mut artifact = Self {
            schema_version: M3_V3_SCHEMA_VERSION.to_string(),
            artifact_sha256: String::new(),
            source_identity_sha256: source_identity_sha256.to_string(),
            source_candidate: "m3_distance_shadow.v2".to_string(),
            source_model_version: source_model_version.to_string(),
            frozen_cutoff_ms,
            development_events,
            parameters: M3V3BaselineParameters {
                intercept,
                slope,
                input_clip,
            },
            actionable: false,
        };
        artifact.artifact_sha256 = v3_hash(&artifact)?;
        validate_m3_v3_baseline(&artifact)?;
        Ok(artifact)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4FrozenBaselines {
    pub m2_z: FrozenM2ProbabilityModel,
    pub m2_momentum: FrozenM2ProbabilityModel,
    pub m3_raw: FrozenM2ProbabilityModel,
    pub m3_v3: M3V3BaselineArtifact,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4MatchedBaselineScores {
    pub primary: Vec<M4ScoredRow>,
    pub m2_momentum_composite: Vec<M4ScoredRow>,
    pub v3_composite: Vec<M4ScoredRow>,
    pub momentum_fallback_rows: usize,
}

pub fn load_m4_frozen_baselines(
    m2_models_dir: &Path,
    v3_candidate: &Path,
) -> anyhow::Result<M4FrozenBaselines> {
    let m2_z = load_m2_model(&m2_models_dir.join("m2_z_only.v2.json"))?;
    let m2_momentum = load_m2_model(&m2_models_dir.join("m2_z_momentum.v2.json"))?;
    let m3_raw = load_m2_model(&m2_models_dir.join("m3_distance_shadow.v2.json"))?;
    let bytes = fs::read(v3_candidate)
        .with_context(|| format!("failed to read M3 v3 baseline {}", v3_candidate.display()))?;
    let m3_v3: M3V3BaselineArtifact = serde_json::from_slice(&bytes)
        .with_context(|| format!("invalid M3 v3 baseline {}", v3_candidate.display()))?;
    let baselines = M4FrozenBaselines {
        m2_z,
        m2_momentum,
        m3_raw,
        m3_v3,
    };
    validate_baselines(&baselines)?;
    Ok(baselines)
}

pub fn score_m4_matched_baselines(
    rows: &[M4DatasetRow],
    baselines: &M4FrozenBaselines,
) -> anyhow::Result<M4MatchedBaselineScores> {
    validate_baselines(baselines)?;
    ensure!(!rows.is_empty(), "M4 matched baseline rows are empty");
    let mut primary = Vec::with_capacity(rows.len());
    let mut m2_momentum_composite = Vec::with_capacity(rows.len());
    let mut v3_composite = Vec::with_capacity(rows.len());
    let mut momentum_fallback_rows = 0;
    for row in rows {
        ensure!(!row.actionable, "M4 baseline row cannot be actionable");
        let raw_primary = match row.phase {
            M2Phase::M2 => score_m2_model(&baselines.m2_z, row)?,
            M2Phase::M3 => score_m2_model(&baselines.m3_raw, row)?,
        };
        let momentum_probability = match row.phase {
            M2Phase::M2 if row.features[5] == 0.0 => score_m2_model(&baselines.m2_momentum, row)?,
            M2Phase::M2 => {
                momentum_fallback_rows += 1;
                raw_primary
            }
            M2Phase::M3 => raw_primary,
        };
        let v3_probability = match row.phase {
            M2Phase::M2 => raw_primary,
            M2Phase::M3 => apply_v3(&baselines.m3_v3, raw_primary, row.observation_time_ms)?,
        };
        primary.push(scored(row, raw_primary));
        m2_momentum_composite.push(scored(row, momentum_probability));
        v3_composite.push(scored(row, v3_probability));
    }
    Ok(M4MatchedBaselineScores {
        primary,
        m2_momentum_composite,
        v3_composite,
        momentum_fallback_rows,
    })
}

pub fn validate_m3_v3_baseline(artifact: &M3V3BaselineArtifact) -> anyhow::Result<()> {
    ensure!(
        artifact.schema_version == M3_V3_SCHEMA_VERSION,
        "unsupported M3 v3 schema"
    );
    ensure!(
        artifact.source_identity_sha256.starts_with("sha256:")
            && artifact.source_identity_sha256.len() > "sha256:".len(),
        "M3 v3 source identity is invalid"
    );
    ensure!(
        artifact.source_candidate == "m3_distance_shadow.v2",
        "M3 v3 source candidate mismatch"
    );
    ensure!(
        !artifact.source_model_version.is_empty(),
        "M3 v3 source model is empty"
    );
    ensure!(artifact.frozen_cutoff_ms > 0, "M3 v3 cutoff is invalid");
    ensure!(
        artifact.development_events > 0,
        "M3 v3 development cohort is empty"
    );
    ensure!(
        artifact.parameters.intercept.is_finite()
            && artifact.parameters.slope.is_finite()
            && artifact.parameters.slope > 0.0
            && artifact.parameters.input_clip.is_finite()
            && (0.0..0.5).contains(&artifact.parameters.input_clip),
        "M3 v3 parameters are invalid"
    );
    ensure!(!artifact.actionable, "M3 v3 baseline cannot be actionable");
    ensure!(
        artifact.artifact_sha256 == v3_hash(artifact)?,
        "M3 v3 artifact hash mismatch"
    );
    Ok(())
}

fn validate_baselines(baselines: &M4FrozenBaselines) -> anyhow::Result<()> {
    for model in [&baselines.m2_z, &baselines.m2_momentum, &baselines.m3_raw] {
        validate_m2_model(model)?;
    }
    ensure!(
        baselines.m2_z.candidate == M2Candidate::M2ZOnly,
        "wrong M2-Z baseline"
    );
    ensure!(
        baselines.m2_momentum.candidate == M2Candidate::M2ZMomentum,
        "wrong M2 momentum baseline"
    );
    ensure!(
        baselines.m3_raw.candidate == M2Candidate::M3DistanceShadow,
        "wrong raw M3 baseline"
    );
    ensure!(
        baselines.m2_z.protocol_hash == baselines.m2_momentum.protocol_hash
            && baselines.m2_z.protocol_hash == baselines.m3_raw.protocol_hash,
        "M4 frozen baseline protocols do not match"
    );
    validate_m3_v3_baseline(&baselines.m3_v3)?;
    ensure!(
        baselines.m3_v3.source_model_version == baselines.m3_raw.model_version,
        "M3 v3 calibrator does not match raw M3 model"
    );
    Ok(())
}

fn score_m2_model(model: &FrozenM2ProbabilityModel, row: &M4DatasetRow) -> anyhow::Result<f64> {
    ensure!(
        row.observation_time_ms > model.trained_through_ms,
        "frozen baseline is not prior to M4 holdout row"
    );
    let values = match model.candidate {
        M2Candidate::M2ZOnly => {
            ensure!(row.phase == M2Phase::M2, "M2-Z used outside M2 phase");
            vec![row.features[0]]
        }
        M2Candidate::M2ZMomentum => {
            ensure!(
                row.phase == M2Phase::M2,
                "M2 momentum used outside M2 phase"
            );
            ensure!(row.features[5] == 0.0, "M2 momentum is missing");
            vec![row.features[0], row.features[1]]
        }
        M2Candidate::M3DistanceShadow => {
            ensure!(row.phase == M2Phase::M3, "raw M3 used outside M3 phase");
            vec![
                row.baseline_distance_to_strike_bps
                    .context("raw M3 baseline distance is unavailable")?,
            ]
        }
    };
    let logit = model.coefficients[0]
        + values
            .iter()
            .zip(&model.feature_means)
            .zip(&model.feature_scales)
            .zip(model.coefficients.iter().skip(1))
            .map(|(((value, mean), scale), coefficient)| coefficient * (value - mean) / scale)
            .sum::<f64>();
    ensure!(logit.is_finite(), "baseline logit is non-finite");
    Ok(sigmoid(logit))
}

fn apply_v3(
    artifact: &M3V3BaselineArtifact,
    raw_probability: f64,
    observation_time_ms: i64,
) -> anyhow::Result<f64> {
    ensure!(
        observation_time_ms > artifact.frozen_cutoff_ms,
        "M3 v3 baseline is not prior to M4 holdout row"
    );
    let clipped = raw_probability.clamp(
        artifact.parameters.input_clip,
        1.0 - artifact.parameters.input_clip,
    );
    let raw_logit = (clipped / (1.0 - clipped)).ln();
    Ok(sigmoid(
        artifact.parameters.intercept + artifact.parameters.slope * raw_logit,
    ))
}

fn scored(row: &M4DatasetRow, up_probability: f64) -> M4ScoredRow {
    M4ScoredRow {
        event_cluster_id: row.event_cluster_id.clone(),
        phase: row.phase,
        observation_time_ms: row.observation_time_ms,
        target_settlement_ms: row.target_settlement_ms,
        up_probability,
        actual_up: row.actual_up,
        event_weight: row.event_weight,
        session: row.session.clone(),
        volatility_regime: row.volatility_regime.clone(),
    }
}

fn v3_hash(artifact: &M3V3BaselineArtifact) -> anyhow::Result<String> {
    let mut unsigned = artifact.clone();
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
        let exponential = value.exp();
        exponential / (1.0 + exponential)
    }
}
