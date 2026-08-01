use std::collections::BTreeMap;

use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};

use crate::{alpha::sigmoid, features::poly_two_leg_time::SamplePhase};

pub const CROSS_MARKET_FUSION_SCHEMA_VERSION: &str = "cross-market-fusion-model.v1";
const MIN_PROBABILITY: f64 = 1e-6;
const MAX_LOG_LIKELIHOOD_RATIO: f64 = 3.0;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FrozenFusionValidation {
    pub independent_events: usize,
    pub brier_score: Option<f64>,
    pub log_loss: Option<f64>,
    pub drift_blocked: bool,
    pub blockers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FrozenLikelihoodTable {
    pub phase: SamplePhase,
    pub binance_probability_bucket: usize,
    pub poly_probability_bucket: usize,
    pub up_likelihood: f64,
    pub down_likelihood: f64,
    pub independent_events: usize,
    pub effective_samples: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FrozenCrossMarketFusionModelV1 {
    pub schema_version: String,
    pub model_version: String,
    pub protocol_hash: String,
    pub trained_through_ms: i64,
    pub probability_boundaries: Vec<f64>,
    pub conditional_likelihood_tables: Vec<FrozenLikelihoodTable>,
    pub dirichlet_strength: f64,
    pub validation: FrozenFusionValidation,
    pub shadow_actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FusionObservationV1 {
    pub observation_id: String,
    pub sample_time_ms: i64,
    pub poly_observed_ms: i64,
    pub binance_observed_ms: i64,
    pub phase: SamplePhase,
    pub poly_up_probability: Option<f64>,
    pub binance_up_probability: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FusionFilterStateV1 {
    pub last_phase: Option<SamplePhase>,
    pub previous_fused_up_probability: Option<f64>,
    pub applied_observations: BTreeMap<String, FusedProbabilityV1>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FusedProbabilityV1 {
    pub poly_up_probability: Option<f64>,
    pub binance_up_probability: Option<f64>,
    pub fused_up_probability: Option<f64>,
    pub uncertainty: Option<f64>,
    pub ready: bool,
    pub independent_events: usize,
    pub effective_samples: f64,
    pub backoff_level: String,
    pub blockers: Vec<String>,
}

impl FrozenCrossMarketFusionModelV1 {
    pub fn validate(&self) -> anyhow::Result<()> {
        ensure!(
            self.schema_version == CROSS_MARKET_FUSION_SCHEMA_VERSION,
            "unsupported cross-market fusion schema `{}`",
            self.schema_version
        );
        ensure!(
            !self.protocol_hash.is_empty(),
            "cross-market fusion protocol hash is empty"
        );
        ensure!(
            valid_boundaries(&self.probability_boundaries),
            "invalid fusion probability boundaries"
        );
        ensure!(
            self.dirichlet_strength.is_finite() && self.dirichlet_strength > 0.0,
            "invalid fusion Dirichlet strength"
        );
        let bucket_count = self.probability_boundaries.len() + 1;
        for table in &self.conditional_likelihood_tables {
            ensure!(
                table.binance_probability_bucket < bucket_count
                    && table.poly_probability_bucket < bucket_count,
                "fusion likelihood bucket is out of range"
            );
            ensure!(
                valid_likelihood(table.up_likelihood) && valid_likelihood(table.down_likelihood),
                "invalid fusion likelihood"
            );
            ensure!(
                table.effective_samples.is_finite() && table.effective_samples >= 0.0,
                "invalid fusion effective sample count"
            );
        }
        Ok(())
    }
}

pub fn update_fused_probability(
    model: &FrozenCrossMarketFusionModelV1,
    observation: &FusionObservationV1,
    expected_protocol_hash: &str,
    state: &mut FusionFilterStateV1,
) -> FusedProbabilityV1 {
    if let Some(existing) = state.applied_observations.get(&observation.observation_id) {
        return existing.clone();
    }

    let mut blockers = Vec::new();
    if let Err(error) = model.validate() {
        blockers.push(format!("invalid_model:{error}"));
    }
    if model.protocol_hash != expected_protocol_hash {
        blockers.push("protocol_mismatch".to_string());
    }
    if model.trained_through_ms >= observation.sample_time_ms {
        blockers.push("model_not_prior".to_string());
    }
    if observation.poly_observed_ms > observation.sample_time_ms
        || observation.binance_observed_ms > observation.sample_time_ms
    {
        blockers.push("future_observation".to_string());
    }
    if model.validation.drift_blocked {
        blockers.push("model_drifted".to_string());
    }
    if let Some(last_phase) = state.last_phase {
        if phase_rank(observation.phase) < phase_rank(last_phase) {
            blockers.push("phase_regression".to_string());
        }
    }
    let poly_probability = valid_optional_probability(observation.poly_up_probability);
    let binance_probability = valid_optional_probability(observation.binance_up_probability);
    if poly_probability.is_none() {
        blockers.push("poly_probability_unavailable".to_string());
    }
    if binance_probability.is_none() {
        blockers.push("binance_probability_unavailable".to_string());
    }
    if !blockers.is_empty() {
        blockers.sort();
        blockers.dedup();
        return blocked_fusion(
            observation.poly_up_probability,
            observation.binance_up_probability,
            blockers,
        );
    }

    let poly_probability = poly_probability.expect("validated above");
    let binance_probability = binance_probability.expect("validated above");
    let binance_bucket = probability_bucket(binance_probability, &model.probability_boundaries);
    let poly_bucket = probability_bucket(poly_probability, &model.probability_boundaries);
    let likelihood = lookup_likelihood(model, observation.phase, binance_bucket, poly_bucket);
    if likelihood.independent_events == 0 || likelihood.effective_samples <= 0.0 {
        return blocked_fusion(
            Some(poly_probability),
            Some(binance_probability),
            vec!["no_empirical_fusion_evidence".to_string()],
        );
    }
    let prior_logit = state
        .previous_fused_up_probability
        .map(|previous| 0.65 * logit(previous) + 0.35 * logit(binance_probability))
        .unwrap_or_else(|| logit(binance_probability));
    let evidence_discount = phase_evidence_discount(observation.phase);
    let evidence_log_ratio = (likelihood.up_likelihood / likelihood.down_likelihood)
        .ln()
        .clamp(-MAX_LOG_LIKELIHOOD_RATIO, MAX_LOG_LIKELIHOOD_RATIO);
    let fused_probability =
        sigmoid(prior_logit + evidence_discount * evidence_log_ratio).clamp(0.0, 1.0);
    let result = FusedProbabilityV1 {
        poly_up_probability: Some(poly_probability),
        binance_up_probability: Some(binance_probability),
        fused_up_probability: Some(fused_probability),
        uncertainty: Some((4.0 * fused_probability * (1.0 - fused_probability)).clamp(0.0, 1.0)),
        ready: true,
        independent_events: likelihood.independent_events,
        effective_samples: likelihood.effective_samples,
        backoff_level: likelihood.backoff_level.to_string(),
        blockers: Vec::new(),
    };
    state.last_phase = Some(observation.phase);
    state.previous_fused_up_probability = Some(fused_probability);
    state
        .applied_observations
        .insert(observation.observation_id.clone(), result.clone());
    result
}

#[derive(Debug, Clone)]
struct LikelihoodLookup {
    up_likelihood: f64,
    down_likelihood: f64,
    independent_events: usize,
    effective_samples: f64,
    backoff_level: &'static str,
}

fn lookup_likelihood(
    model: &FrozenCrossMarketFusionModelV1,
    phase: SamplePhase,
    binance_bucket: usize,
    poly_bucket: usize,
) -> LikelihoodLookup {
    let exact = model
        .conditional_likelihood_tables
        .iter()
        .filter(|table| {
            table.phase == phase
                && table.binance_probability_bucket == binance_bucket
                && table.poly_probability_bucket == poly_bucket
        })
        .collect::<Vec<_>>();
    if !exact.is_empty() {
        return aggregate_likelihood(model, exact, "exact");
    }
    let phase_poly = model
        .conditional_likelihood_tables
        .iter()
        .filter(|table| table.phase == phase && table.poly_probability_bucket == poly_bucket)
        .collect::<Vec<_>>();
    if !phase_poly.is_empty() {
        return aggregate_likelihood(model, phase_poly, "phase_poly");
    }
    let global_poly = model
        .conditional_likelihood_tables
        .iter()
        .filter(|table| table.poly_probability_bucket == poly_bucket)
        .collect::<Vec<_>>();
    if !global_poly.is_empty() {
        return aggregate_likelihood(model, global_poly, "global_poly");
    }
    let uniform = 1.0 / (model.probability_boundaries.len() + 1) as f64;
    LikelihoodLookup {
        up_likelihood: uniform,
        down_likelihood: uniform,
        independent_events: 0,
        effective_samples: 0.0,
        backoff_level: "dirichlet_prior",
    }
}

fn aggregate_likelihood(
    model: &FrozenCrossMarketFusionModelV1,
    tables: Vec<&FrozenLikelihoodTable>,
    backoff_level: &'static str,
) -> LikelihoodLookup {
    let total_weight = tables
        .iter()
        .map(|table| table.effective_samples.max(1.0))
        .sum::<f64>();
    let weighted_up = tables
        .iter()
        .map(|table| table.effective_samples.max(1.0) * table.up_likelihood)
        .sum::<f64>();
    let weighted_down = tables
        .iter()
        .map(|table| table.effective_samples.max(1.0) * table.down_likelihood)
        .sum::<f64>();
    let uniform = 1.0 / (model.probability_boundaries.len() + 1) as f64;
    let denominator = total_weight + model.dirichlet_strength;
    LikelihoodLookup {
        up_likelihood: ((weighted_up + model.dirichlet_strength * uniform) / denominator)
            .clamp(MIN_PROBABILITY, 1.0),
        down_likelihood: ((weighted_down + model.dirichlet_strength * uniform) / denominator)
            .clamp(MIN_PROBABILITY, 1.0),
        independent_events: tables.iter().map(|table| table.independent_events).sum(),
        effective_samples: tables.iter().map(|table| table.effective_samples).sum(),
        backoff_level,
    }
}

fn blocked_fusion(
    poly_up_probability: Option<f64>,
    binance_up_probability: Option<f64>,
    blockers: Vec<String>,
) -> FusedProbabilityV1 {
    FusedProbabilityV1 {
        poly_up_probability,
        binance_up_probability,
        fused_up_probability: None,
        uncertainty: None,
        ready: false,
        independent_events: 0,
        effective_samples: 0.0,
        backoff_level: "unavailable".to_string(),
        blockers,
    }
}

fn phase_rank(phase: SamplePhase) -> u8 {
    match phase {
        SamplePhase::M0 => 0,
        SamplePhase::M3 => 1,
        SamplePhase::M5 => 2,
        SamplePhase::M8 => 3,
    }
}

fn phase_evidence_discount(phase: SamplePhase) -> f64 {
    match phase {
        SamplePhase::M0 => 0.90,
        SamplePhase::M3 => 0.65,
        SamplePhase::M5 => 0.85,
        SamplePhase::M8 => 0.65,
    }
}

fn valid_optional_probability(value: Option<f64>) -> Option<f64> {
    value.filter(|value| value.is_finite() && (0.0..=1.0).contains(value))
}

fn valid_likelihood(value: f64) -> bool {
    value.is_finite() && value > 0.0 && value <= 1.0
}

fn valid_boundaries(boundaries: &[f64]) -> bool {
    boundaries
        .iter()
        .all(|value| value.is_finite() && (0.0..=1.0).contains(value))
        && boundaries.windows(2).all(|pair| pair[0] < pair[1])
}

pub(crate) fn probability_bucket(probability: f64, boundaries: &[f64]) -> usize {
    boundaries
        .iter()
        .take_while(|boundary| probability >= **boundary)
        .count()
}

fn logit(probability: f64) -> f64 {
    let probability = probability.clamp(MIN_PROBABILITY, 1.0 - MIN_PROBABILITY);
    (probability / (1.0 - probability)).ln()
}

pub fn load_frozen_cross_market_fusion_model(
    path: &std::path::Path,
) -> anyhow::Result<FrozenCrossMarketFusionModelV1> {
    let bytes = std::fs::read(path)
        .with_context(|| format!("failed to read fusion model {}", path.display()))?;
    let model: FrozenCrossMarketFusionModelV1 = serde_json::from_slice(&bytes)
        .with_context(|| format!("failed to decode fusion model {}", path.display()))?;
    model.validate()?;
    Ok(model)
}
