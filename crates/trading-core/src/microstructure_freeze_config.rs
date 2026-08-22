use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MicrostructureFreezeThresholdConfig {
    pub min_windows: usize,
    pub min_blocks: usize,
    pub min_samples: usize,
    pub min_positive_ev_window_ratio: f64,
    pub min_positive_edge_window_ratio: f64,
    pub min_condition_ev_r: f64,
    pub min_edge_vs_baseline_r: f64,
    #[serde(default)]
    pub require_positive_ci_lower: bool,
}

impl MicrostructureFreezeThresholdConfig {
    pub fn nomination_defaults() -> Self {
        Self {
            min_windows: 3,
            min_blocks: 20,
            min_samples: 50,
            min_positive_ev_window_ratio: 0.5,
            min_positive_edge_window_ratio: 2.0 / 3.0,
            min_condition_ev_r: 0.0,
            min_edge_vs_baseline_r: 0.0,
            require_positive_ci_lower: false,
        }
    }

    pub fn review_defaults() -> Self {
        Self {
            min_windows: 30,
            min_blocks: 200,
            min_samples: 500,
            min_positive_ev_window_ratio: 0.7,
            min_positive_edge_window_ratio: 0.75,
            min_condition_ev_r: 0.08,
            min_edge_vs_baseline_r: 0.1,
            require_positive_ci_lower: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FrozenMicrostructureCandidateConfig {
    pub id: String,
    #[serde(default = "default_frozen_candidate_version")]
    pub version: u32,
    #[serde(default = "default_frozen_candidate_schema_version")]
    pub schema_version: String,
    #[serde(default = "default_frozen_candidate_feature_version")]
    pub feature_version: String,
    #[serde(default = "default_frozen_candidate_cluster_gap_sec")]
    pub cluster_gap_sec: u64,
    pub flow_state: String,
    pub cvd_trend: String,
    pub depth_pressure: String,
    pub trade_side: String,
    pub vp_10m_position: String,
    pub market_session: String,
    pub volatility_bucket: String,
    #[serde(default)]
    pub frozen_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct MicrostructureFreezeRejectionConfig {
    pub enabled: bool,
    pub min_observed_windows: usize,
    pub max_edge_ci_upper_r: f64,
    pub max_edge_vs_baseline_r: f64,
    pub max_positive_edge_window_ratio: f64,
}

impl Default for MicrostructureFreezeRejectionConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            min_observed_windows: 30,
            max_edge_ci_upper_r: 0.0,
            max_edge_vs_baseline_r: 0.0,
            max_positive_edge_window_ratio: 0.25,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct MicrostructureFreezeConfig {
    #[serde(default)]
    pub enabled: bool,
    pub state_path: String,
    pub report_template: String,
    pub max_active_candidates: usize,
    pub max_active_contexts_per_family: usize,
    #[serde(default)]
    pub auto_register_paper: bool,
    #[serde(default)]
    pub auto_register_live: bool,
    #[serde(default = "MicrostructureFreezeThresholdConfig::nomination_defaults")]
    pub nomination: MicrostructureFreezeThresholdConfig,
    #[serde(default = "MicrostructureFreezeThresholdConfig::review_defaults")]
    pub review: MicrostructureFreezeThresholdConfig,
    #[serde(default)]
    pub rejection: MicrostructureFreezeRejectionConfig,
    #[serde(default)]
    pub candidates: Vec<FrozenMicrostructureCandidateConfig>,
}

impl Default for MicrostructureFreezeConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            state_path: "logs/frozen_microstructure_validation_v3.json".into(),
            report_template:
                "artifacts/research_runs/frozen_validation/frozen_validation_v3_{timestamp}.json"
                    .into(),
            max_active_candidates: 20,
            max_active_contexts_per_family: 2,
            auto_register_paper: false,
            auto_register_live: false,
            nomination: MicrostructureFreezeThresholdConfig::nomination_defaults(),
            review: MicrostructureFreezeThresholdConfig::review_defaults(),
            rejection: MicrostructureFreezeRejectionConfig::default(),
            candidates: Vec::new(),
        }
    }
}

fn default_frozen_candidate_version() -> u32 {
    1
}
fn default_frozen_candidate_schema_version() -> String {
    "microstructure.v3".into()
}
fn default_frozen_candidate_feature_version() -> String {
    "flow6w-depth-v1".into()
}
fn default_frozen_candidate_cluster_gap_sec() -> u64 {
    15
}
