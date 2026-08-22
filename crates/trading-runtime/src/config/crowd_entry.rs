use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CrowdEntryJointPathMode {
    Off,
    #[default]
    Shadow,
    Formal,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct CrowdEntryForecastConfig {
    pub joint_path_mode: CrowdEntryJointPathMode,
    pub joint_path_artifact_path: String,
    pub oi_stale_after_secs: u64,
    pub max_snapshot_age_ms: i64,
    pub max_settlement_lag_ms: i64,
    pub candidate_min_crowd_probability: f64,
    pub formal_min_conservative_probability: f64,
    pub min_probability_gap: f64,
    pub min_reverse_migration: f64,
    pub min_batch_direction_agreement: f64,
    pub zone_half_width_bps: f64,
    pub monte_carlo_paths: usize,
    pub monte_carlo_batches: usize,
    pub monte_carlo_step_secs: u64,
    pub monte_carlo_min_recent_trades: usize,
    pub monte_carlo_advice_threshold: f64,
    pub dual_shadow_sampling_enabled: bool,
    pub dual_shadow_opportunity_ttl_secs: u64,
    pub dual_shadow_min_data_quality: f64,
    pub dual_shadow_max_evaluation_latency_ms: u64,
    pub allow_paper: bool,
    pub allow_live: bool,
}

impl Default for CrowdEntryForecastConfig {
    fn default() -> Self {
        Self {
            joint_path_mode: CrowdEntryJointPathMode::Shadow,
            joint_path_artifact_path: "artifacts/crowd_entry/joint_path_v6.json".to_owned(),
            oi_stale_after_secs: 120,
            max_snapshot_age_ms: 2_000,
            max_settlement_lag_ms: 5_000,
            candidate_min_crowd_probability: 0.55,
            formal_min_conservative_probability: 0.55,
            min_probability_gap: 0.08,
            min_reverse_migration: 0.08,
            min_batch_direction_agreement: 0.80,
            zone_half_width_bps: 5.0,
            monte_carlo_paths: 20_000,
            monte_carlo_batches: 20,
            monte_carlo_step_secs: 5,
            monte_carlo_min_recent_trades: 20,
            monte_carlo_advice_threshold: 0.57,
            dual_shadow_sampling_enabled: false,
            dual_shadow_opportunity_ttl_secs: 60,
            dual_shadow_min_data_quality: 0.75,
            dual_shadow_max_evaluation_latency_ms: 2_000,
            allow_paper: false,
            allow_live: false,
        }
    }
}

impl CrowdEntryForecastConfig {
    pub fn validate_probability_boundaries(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            !self.joint_path_artifact_path.trim().is_empty(),
            "Crowd Entry joint-path artifact path is empty"
        );
        for (name, value) in [
            (
                "candidate_min_crowd_probability",
                self.candidate_min_crowd_probability,
            ),
            (
                "formal_min_conservative_probability",
                self.formal_min_conservative_probability,
            ),
            ("min_probability_gap", self.min_probability_gap),
            ("min_reverse_migration", self.min_reverse_migration),
            (
                "min_batch_direction_agreement",
                self.min_batch_direction_agreement,
            ),
        ] {
            anyhow::ensure!(
                value.is_finite() && (0.0..=1.0).contains(&value),
                "invalid Crowd Entry probability boundary {name}"
            );
        }
        anyhow::ensure!(
            self.candidate_min_crowd_probability >= 0.5,
            "candidate crowd probability must be at least 0.5"
        );
        anyhow::ensure!(
            self.formal_min_conservative_probability >= 0.5,
            "formal conservative probability must be at least 0.5"
        );
        anyhow::ensure!(
            self.dual_shadow_opportunity_ttl_secs > 0
                && self.dual_shadow_opportunity_ttl_secs <= 600,
            "dual-shadow opportunity TTL must be within 1..=600 seconds"
        );
        anyhow::ensure!(
            self.dual_shadow_min_data_quality.is_finite()
                && (0.0..=1.0).contains(&self.dual_shadow_min_data_quality),
            "dual-shadow minimum data quality must be within [0, 1]"
        );
        anyhow::ensure!(
            self.dual_shadow_max_evaluation_latency_ms > 0,
            "dual-shadow maximum evaluation latency must be positive"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::CrowdEntryForecastConfig;

    #[test]
    fn default_probability_boundaries_are_valid() {
        let config = CrowdEntryForecastConfig::default();

        config.validate_probability_boundaries().unwrap();
        assert_eq!(config.candidate_min_crowd_probability, 0.55);
        assert_eq!(config.formal_min_conservative_probability, 0.55);
        assert_eq!(config.min_probability_gap, 0.08);
        assert_eq!(config.min_reverse_migration, 0.08);
        assert_eq!(config.min_batch_direction_agreement, 0.80);
        assert!(!config.dual_shadow_sampling_enabled);
        assert_eq!(config.dual_shadow_opportunity_ttl_secs, 60);
        assert_eq!(config.dual_shadow_min_data_quality, 0.75);
        assert_eq!(config.dual_shadow_max_evaluation_latency_ms, 2_000);
    }

    #[test]
    fn invalid_probability_boundary_is_rejected() {
        let config = CrowdEntryForecastConfig {
            min_probability_gap: 1.1,
            ..CrowdEntryForecastConfig::default()
        };

        assert!(config.validate_probability_boundaries().is_err());
    }

    #[test]
    fn crowd_entry_config_does_not_advertise_a_local_oi_poller() {
        let value =
            serde_json::to_value(CrowdEntryForecastConfig::default()).expect("config serializes");

        assert!(value.get("oi_poll_interval_secs").is_none());
    }
}
