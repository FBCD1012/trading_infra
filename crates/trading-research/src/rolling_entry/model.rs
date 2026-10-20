use super::{
    contracts::{Outcome, HOLD_MS, PROTOCOL as ENTRY_PROTOCOL},
    dataset::{RollingEntryFeaturesV1, RollingEntryRowV1, FEATURE_PROTOCOL},
};
use crate::{
    dynamic_wall_gate::DynamicGate, joint_microstructure_rebuild::model::Model as TreeEnsemble,
};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};

pub const MODEL_PROTOCOL: &str = "rolling_entry_model.v1";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProbabilityCalibration {
    pub retained_weight: f64,
    pub prior_up: f64,
}

impl ProbabilityCalibration {
    pub(crate) fn identity(prior_up: f64) -> Self {
        Self {
            retained_weight: 1.0,
            prior_up,
        }
    }

    fn apply(&self, probability: f64) -> Result<f64> {
        ensure!(
            self.retained_weight.is_finite()
                && (0.0..=1.0).contains(&self.retained_weight)
                && self.prior_up.is_finite()
                && (0.0..=1.0).contains(&self.prior_up)
                && probability.is_finite()
                && (0.0..=1.0).contains(&probability),
            "ROLLING_CALIBRATION"
        );
        Ok(self.retained_weight * probability + (1.0 - self.retained_weight) * self.prior_up)
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct DepthEnhancement {
    pub(crate) model: TreeEnsemble,
    pub(crate) gate: DynamicGate,
    pub(crate) depth_width: usize,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct RollingEntryModelV1 {
    pub protocol: String,
    pub feature_protocol: String,
    pub source_identity: String,
    pub trained_through_ms: i64,
    pub feature_names: Vec<String>,
    pub depth_feature_names: Vec<String>,
    pub(crate) rolling_core: TreeEnsemble,
    pub(crate) depth_enhancement: Option<DepthEnhancement>,
    pub calibration: ProbabilityCalibration,
    pub actionable: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RollingPredictionV1 {
    pub core_probability: f64,
    pub depth_probability: Option<f64>,
    pub weight: f64,
    pub probability: f64,
    pub route: String,
}

pub(crate) fn core_features(features: &RollingEntryFeaturesV1) -> Vec<f64> {
    let mut values = vec![features.fixed_window_probability];
    values.extend(&features.fixed_context);
    values.extend(&features.timeline_features);
    values.extend(&features.candle_features);
    values.extend([
        features.pre_entry_displacement_bps,
        features.pre_entry_range_bps,
        features.distance_from_observed_high_bps,
        features.distance_from_observed_low_bps,
    ]);
    values
}

pub(crate) fn depth_features(features: &RollingEntryFeaturesV1) -> Option<Vec<f64>> {
    features.depth.as_ref().map(|depth| {
        let mut values = core_features(features);
        values.extend(depth);
        values
    })
}

pub(crate) fn up_label(row: &RollingEntryRowV1) -> Option<usize> {
    match row.path.outcome {
        Outcome::Up => Some(0),
        Outcome::Down => Some(1),
        Outcome::Flat => None,
    }
}

pub(crate) fn binary_up(model: &TreeEnsemble, features: &[f64]) -> Result<f64> {
    let probability = model.predict(features)?;
    let binary_mass = probability[0] + probability[1];
    ensure!(
        binary_mass.is_finite() && binary_mass > 0.0,
        "ROLLING_BINARY_MASS"
    );
    let up = probability[0] / binary_mass;
    ensure!(
        up.is_finite() && (0.0..=1.0).contains(&up),
        "ROLLING_PROBABILITY"
    );
    Ok(up)
}

fn validate_features(features: &RollingEntryFeaturesV1) -> Result<()> {
    ensure!(
        features.protocol == ENTRY_PROTOCOL
            && features.feature_protocol == FEATURE_PROTOCOL
            && features.identity.protocol == ENTRY_PROTOCOL
            && features.identity.target_ms == features.identity.entry.event_time_ms + HOLD_MS,
        "ROLLING_FEATURE_PROTOCOL_OR_TARGET"
    );
    ensure!(
        features.fixed_window_probability.is_finite()
            && (0.0..=1.0).contains(&features.fixed_window_probability)
            && !features.fixed_context.is_empty()
            && features.fixed_context.iter().all(|x| x.is_finite())
            && features.timeline_features.len() == super::dataset::timeline_feature_names().len()
            && features.timeline_features.iter().all(|x| x.is_finite())
            && features.candle_features.len() == super::dataset::candle_feature_names().len()
            && features.candle_features.iter().all(|x| x.is_finite()),
        "ROLLING_FEATURE_VALUES"
    );
    ensure!(
        features.depth.is_some() != features.depth_rejection.is_some(),
        "ROLLING_DEPTH_AVAILABILITY"
    );
    ensure!(
        !features.provenance.is_empty()
            && [
                features.pre_entry_displacement_bps,
                features.pre_entry_range_bps,
                features.distance_from_observed_high_bps,
                features.distance_from_observed_low_bps,
            ]
            .into_iter()
            .all(f64::is_finite),
        "ROLLING_FEATURE_DERIVED"
    );
    Ok(())
}

impl RollingEntryModelV1 {
    pub fn predict(
        &self,
        source_identity: &str,
        features: &RollingEntryFeaturesV1,
    ) -> Result<RollingPredictionV1> {
        ensure!(
            self.protocol == MODEL_PROTOCOL
                && self.feature_protocol == FEATURE_PROTOCOL
                && !self.actionable
                && !self.source_identity.is_empty()
                && source_identity == self.source_identity,
            "ROLLING_MODEL_PROTOCOL_OR_IDENTITY"
        );
        validate_features(features)?;
        ensure!(
            features.identity.entry.event_time_ms > self.trained_through_ms,
            "ROLLING_MODEL_NOT_FUTURE"
        );
        let core_input = core_features(features);
        ensure!(
            core_input.len() == self.feature_names.len(),
            "ROLLING_CORE_WIDTH"
        );
        let core_probability = self
            .calibration
            .apply(binary_up(&self.rolling_core, &core_input)?)?;
        let Some(enhancement) = &self.depth_enhancement else {
            return Ok(RollingPredictionV1 {
                core_probability,
                depth_probability: None,
                weight: 0.0,
                probability: core_probability,
                route: "ROLLING_CORE_ONLY".into(),
            });
        };
        let Some(depth_input) = depth_features(features) else {
            return Ok(RollingPredictionV1 {
                core_probability,
                depth_probability: None,
                weight: 0.0,
                probability: core_probability,
                route: "ROLLING_CORE_NO_DEPTH".into(),
            });
        };
        ensure!(
            features.depth.as_ref().map(Vec::len) == Some(enhancement.depth_width)
                && depth_input.len() == self.feature_names.len() + enhancement.depth_width
                && self.depth_feature_names.len() == enhancement.depth_width,
            "ROLLING_DEPTH_WIDTH"
        );
        let depth_probability = binary_up(&enhancement.model, &depth_input)?;
        let gate_input = vec![
            core_probability,
            depth_probability - core_probability,
            features.depth.as_ref().expect("checked")[0],
            features.pre_entry_displacement_bps,
        ];
        let (probability, weight) = enhancement
            .gate
            .blend(core_probability, Some((depth_probability, &gate_input)))?;
        Ok(RollingPredictionV1 {
            core_probability,
            depth_probability: Some(depth_probability),
            weight,
            probability,
            route: "ROLLING_DEPTH_ENHANCED".into(),
        })
    }
}
