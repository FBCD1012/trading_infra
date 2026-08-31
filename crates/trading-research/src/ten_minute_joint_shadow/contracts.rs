use anyhow::ensure;
use serde::{Deserialize, Serialize};

use crate::{
    ten_minute_m2::M2Phase,
    ten_minute_path_risk_v2::{PathRiskV2Phase, VolatilityRegimeV1},
};

pub const JOINT_SHADOW_SCHEMA: &str = "ten_minute_pricing_path_joint_shadow.v1";
const TEN_MINUTES_MS: i64 = 600_000;
const M2_OFFSET_MS: i64 = 120_000;
const M3_OFFSET_MS: i64 = 180_000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JointShadowPolicyV1 {
    pub schema_version: String,
    pub uncertain_probability_width: f64,
    pub material_logit_change: f64,
    pub path_dominance_ratio: f64,
    pub wide_path_p80_bps: f64,
    pub m2_max_observation_lag_ms: i64,
    pub m3_max_observation_lag_ms: i64,
    pub source_state_stale_after_ms: i64,
    pub actionable: bool,
}

impl Default for JointShadowPolicyV1 {
    fn default() -> Self {
        Self {
            schema_version: JOINT_SHADOW_SCHEMA.into(),
            uncertain_probability_width: 0.05,
            material_logit_change: 0.10,
            path_dominance_ratio: 1.25,
            wide_path_p80_bps: 30.0,
            m2_max_observation_lag_ms: 5_000,
            m3_max_observation_lag_ms: 5_000,
            source_state_stale_after_ms: 30_000,
            actionable: false,
        }
    }
}

impl JointShadowPolicyV1 {
    pub fn validate(&self) -> anyhow::Result<()> {
        ensure!(
            self.schema_version == JOINT_SHADOW_SCHEMA
                && self.uncertain_probability_width.is_finite()
                && (0.0..0.5).contains(&self.uncertain_probability_width)
                && self.material_logit_change.is_finite()
                && self.material_logit_change > 0.0
                && self.path_dominance_ratio.is_finite()
                && self.path_dominance_ratio > 1.0
                && self.wide_path_p80_bps.is_finite()
                && self.wide_path_p80_bps > 0.0
                && self.m2_max_observation_lag_ms >= 0
                && self.m3_max_observation_lag_ms >= 0
                && self.source_state_stale_after_ms > 0
                && !self.actionable,
            "invalid ten-minute joint shadow policy"
        );
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PricingPhaseInputV1 {
    pub phase: M2Phase,
    pub model_version: String,
    pub observation_time_ms: i64,
    pub target_settlement_ms: i64,
    pub up_probability: f64,
    pub signed_distance_to_strike_bps: f64,
    pub actionable: bool,
}

impl PricingPhaseInputV1 {
    pub fn validate(&self) -> anyhow::Result<()> {
        ensure!(
            !self.model_version.trim().is_empty()
                && self.observation_time_ms >= 0
                && self.target_settlement_ms > self.observation_time_ms
                && self.up_probability.is_finite()
                && (0.0..=1.0).contains(&self.up_probability)
                && self.signed_distance_to_strike_bps.is_finite()
                && !self.actionable,
            "invalid joint pricing phase input"
        );
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PathPhaseInputV1 {
    pub phase: PathRiskV2Phase,
    pub source_identity_sha256: String,
    pub observation_time_ms: i64,
    pub target_settlement_ms: i64,
    pub predicted_scale_bps: f64,
    pub regime: VolatilityRegimeV1,
    pub upper_bps: [f64; 3],
    pub lower_bps: [f64; 3],
    pub actionable: bool,
}

impl PathPhaseInputV1 {
    pub fn validate(&self) -> anyhow::Result<()> {
        ensure!(
            !self.source_identity_sha256.trim().is_empty()
                && self.observation_time_ms >= 0
                && self.target_settlement_ms > self.observation_time_ms
                && self.predicted_scale_bps.is_finite()
                && self.predicted_scale_bps > 0.0
                && valid_quantiles(self.upper_bps)
                && valid_quantiles(self.lower_bps)
                && !self.actionable,
            "invalid joint path phase input"
        );
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JointWindowInputV1 {
    pub schema_version: String,
    pub window_start_ms: i64,
    pub target_settlement_ms: i64,
    pub m2: Option<PricingPhaseInputV1>,
    pub m3: Option<PricingPhaseInputV1>,
    pub path_m2: Option<PathPhaseInputV1>,
    pub path_m3: Option<PathPhaseInputV1>,
    pub actionable: bool,
}

impl JointWindowInputV1 {
    pub fn validate(&self, policy: &JointShadowPolicyV1) -> anyhow::Result<()> {
        policy.validate()?;
        ensure!(
            self.schema_version == JOINT_SHADOW_SCHEMA
                && self.window_start_ms >= 0
                && self.target_settlement_ms == self.window_start_ms + TEN_MINUTES_MS
                && !self.actionable,
            "invalid joint window identity"
        );
        validate_pricing_phase(
            self.m2.as_ref(),
            M2Phase::M2,
            self.window_start_ms + M2_OFFSET_MS,
            policy.m2_max_observation_lag_ms,
            self.target_settlement_ms,
        )?;
        validate_pricing_phase(
            self.m3.as_ref(),
            M2Phase::M3,
            self.window_start_ms + M3_OFFSET_MS,
            policy.m3_max_observation_lag_ms,
            self.target_settlement_ms,
        )?;
        validate_path_phase(
            self.path_m2.as_ref(),
            PathRiskV2Phase::M2,
            self.window_start_ms + M2_OFFSET_MS,
            policy.m2_max_observation_lag_ms,
            self.target_settlement_ms,
        )?;
        validate_path_phase(
            self.path_m3.as_ref(),
            PathRiskV2Phase::M3,
            self.window_start_ms + M3_OFFSET_MS,
            policy.m3_max_observation_lag_ms,
            self.target_settlement_ms,
        )?;
        Ok(())
    }
}

fn valid_quantiles(values: [f64; 3]) -> bool {
    values
        .iter()
        .all(|value| value.is_finite() && *value >= 0.0)
        && values[0] <= values[1]
        && values[1] <= values[2]
}

fn validate_pricing_phase(
    value: Option<&PricingPhaseInputV1>,
    phase: M2Phase,
    scheduled_ms: i64,
    max_lag_ms: i64,
    target_ms: i64,
) -> anyhow::Result<()> {
    let Some(value) = value else { return Ok(()) };
    value.validate()?;
    ensure!(
        value.phase == phase
            && value.target_settlement_ms == target_ms
            && value.observation_time_ms.abs_diff(scheduled_ms) <= max_lag_ms as u64,
        "joint pricing phase mismatch"
    );
    Ok(())
}

fn validate_path_phase(
    value: Option<&PathPhaseInputV1>,
    phase: PathRiskV2Phase,
    scheduled_ms: i64,
    max_lag_ms: i64,
    target_ms: i64,
) -> anyhow::Result<()> {
    let Some(value) = value else { return Ok(()) };
    value.validate()?;
    ensure!(
        value.phase == phase
            && value.target_settlement_ms == target_ms
            && value.observation_time_ms.abs_diff(scheduled_ms) <= max_lag_ms as u64,
        "joint path phase mismatch"
    );
    Ok(())
}
