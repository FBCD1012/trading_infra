use anyhow::ensure;
use serde::{Deserialize, Serialize};

pub const JOINT_PROBABILITY_SCHEMA_V1: &str = "ten_minute_joint_probability.v1";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JointProbabilitySourceTierV1 {
    HistoricalReconstructed,
    FutureOos,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JointProbabilityRowV1 {
    pub schema_version: String,
    pub event_id: String,
    pub window_start_ms: i64,
    pub target_settlement_ms: i64,
    pub m2_observation_ms: i64,
    pub m3_observation_ms: i64,
    pub m2_up_probability: f64,
    pub m3_up_probability: f64,
    pub m2_upper_p80_bps: f64,
    pub m2_lower_p80_bps: f64,
    pub m2_predicted_scale_bps: f64,
    pub m3_upper_p80_bps: f64,
    pub m3_lower_p80_bps: f64,
    pub m3_predicted_scale_bps: f64,
    pub volatility_regime: String,
    pub actual_up: bool,
    pub source_tier: JointProbabilitySourceTierV1,
    pub actionable: bool,
}

impl JointProbabilityRowV1 {
    pub fn validate(&self) -> anyhow::Result<()> {
        let historical_lag_ms = match self.source_tier {
            JointProbabilitySourceTierV1::HistoricalReconstructed => 2_000,
            JointProbabilitySourceTierV1::FutureOos => 0,
        };
        ensure!(
            self.m2_observation_ms >= self.window_start_ms + 120_000 - historical_lag_ms
                && self.m2_observation_ms < self.target_settlement_ms,
            "invalid joint M2 observation time for {:?}",
            self.source_tier
        );
        ensure!(
            self.m3_observation_ms >= self.window_start_ms + 180_000 - historical_lag_ms
                && self.m3_observation_ms < self.target_settlement_ms,
            "invalid joint M3 observation time for {:?}",
            self.source_tier
        );
        ensure!(
            self.schema_version == JOINT_PROBABILITY_SCHEMA_V1 && !self.event_id.trim().is_empty(),
            "invalid joint row identity"
        );
        ensure!(
            self.window_start_ms >= 0
                && self.target_settlement_ms == self.window_start_ms + 600_000,
            "invalid joint ten-minute window"
        );
        ensure!(
            valid_probability(self.m2_up_probability),
            "invalid joint M2 probability {}",
            self.m2_up_probability
        );
        ensure!(
            valid_probability(self.m3_up_probability),
            "invalid joint M3 probability {}",
            self.m3_up_probability
        );
        ensure!(
            valid_path_pair(self.m2_upper_p80_bps, self.m2_lower_p80_bps),
            "invalid joint M2 P80 pair upper={} lower={}",
            self.m2_upper_p80_bps,
            self.m2_lower_p80_bps
        );
        ensure!(
            valid_positive(self.m2_predicted_scale_bps),
            "invalid joint M2 path scale {}",
            self.m2_predicted_scale_bps
        );
        ensure!(
            valid_path_pair(self.m3_upper_p80_bps, self.m3_lower_p80_bps),
            "invalid joint M3 P80 pair upper={} lower={}",
            self.m3_upper_p80_bps,
            self.m3_lower_p80_bps
        );
        ensure!(
            valid_positive(self.m3_predicted_scale_bps),
            "invalid joint M3 path scale {}",
            self.m3_predicted_scale_bps
        );
        ensure!(
            matches!(self.volatility_regime.as_str(), "low" | "medium" | "high"),
            "invalid joint volatility regime {}",
            self.volatility_regime
        );
        ensure!(
            !self.actionable,
            "historical joint row cannot be actionable"
        );
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JointProbabilityArtifactV1 {
    pub schema_version: String,
    pub model_version: String,
    pub protocol_hash: String,
    pub trained_through_ms: i64,
    pub feature_names: Vec<String>,
    pub feature_means: Vec<f64>,
    pub feature_scales: Vec<f64>,
    pub coefficients: Vec<f64>,
    pub source_tier: JointProbabilitySourceTierV1,
    pub blockers: Vec<String>,
    pub actionable: bool,
}

impl JointProbabilityArtifactV1 {
    pub const FEATURE_NAMES: [&str; 10] = [
        "intercept",
        "logit_m2",
        "logit_m3",
        "m2_p80_asymmetry",
        "m3_p80_asymmetry",
        "log_scale_m2",
        "log_scale_m3",
        "regime_medium",
        "regime_high",
        "m3_minus_m2_logit",
    ];

    pub fn validate(&self) -> anyhow::Result<()> {
        let expected = Self::FEATURE_NAMES
            .iter()
            .map(|value| (*value).to_string())
            .collect::<Vec<_>>();
        ensure!(
            self.schema_version == JOINT_PROBABILITY_SCHEMA_V1
                && !self.model_version.trim().is_empty()
                && !self.protocol_hash.trim().is_empty()
                && self.trained_through_ms > 0
                && self.feature_names == expected
                && self.feature_means.len() + 1 == self.feature_names.len()
                && self.feature_scales.len() == self.feature_means.len()
                && self.coefficients.len() == self.feature_names.len()
                && self.feature_means.iter().all(|value| value.is_finite())
                && self
                    .feature_scales
                    .iter()
                    .all(|value| value.is_finite() && *value > 0.0)
                && self.coefficients.iter().all(|value| value.is_finite())
                && self
                    .blockers
                    .iter()
                    .any(|value| value == "historical_reconstructed_not_future_oos")
                && !self.actionable,
            "invalid joint probability artifact"
        );
        Ok(())
    }
}

fn valid_probability(value: f64) -> bool {
    value.is_finite() && (0.0..=1.0).contains(&value)
}

fn valid_positive(value: f64) -> bool {
    value.is_finite() && value > 0.0
}

fn valid_path_pair(upper: f64, lower: f64) -> bool {
    upper.is_finite() && lower.is_finite() && upper >= 0.0 && lower >= 0.0
}
