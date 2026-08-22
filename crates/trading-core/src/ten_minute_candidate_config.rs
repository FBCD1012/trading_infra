use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TenMinuteCandidateThresholdConfig {
    pub min_windows: usize,
    pub min_blocks: usize,
    pub min_samples: usize,
    pub min_positive_ev_window_ratio: f64,
    pub min_positive_edge_window_ratio: f64,
    pub min_fdr_pass_window_ratio: f64,
    pub min_condition_ev_r: f64,
    pub min_edge_vs_baseline_r: f64,
    #[serde(default)]
    pub require_positive_ci_lower: bool,
}

impl TenMinuteCandidateThresholdConfig {
    pub fn nomination_defaults() -> Self {
        Self {
            min_windows: 3,
            min_blocks: 20,
            min_samples: 50,
            min_positive_ev_window_ratio: 0.5,
            min_positive_edge_window_ratio: 2.0 / 3.0,
            min_fdr_pass_window_ratio: 0.5,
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
            min_fdr_pass_window_ratio: 0.7,
            min_condition_ev_r: 0.08,
            min_edge_vs_baseline_r: 0.1,
            require_positive_ci_lower: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct TenMinuteCandidateRejectionConfig {
    pub enabled: bool,
    pub min_observed_windows: usize,
    pub max_edge_ci_upper_r: f64,
    pub max_edge_vs_baseline_r: f64,
    pub max_positive_edge_window_ratio: f64,
}

impl Default for TenMinuteCandidateRejectionConfig {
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
pub struct TenMinuteCandidateMiningConfig {
    pub enabled: bool,
    pub feature_version: String,
    pub state_path: String,
    pub report_template: String,
    pub calibration_min_events: usize,
    pub calibration_min_span_hours: u64,
    pub calibration_min_events_per_session: usize,
    pub fair_model_path: String,
    pub model_validation_min_events: usize,
    pub model_validation_max_ece: f64,
    pub model_validation_min_actionable_events: usize,
    pub drift_window_count: usize,
    pub drift_watch_psi: f64,
    pub drift_block_psi: f64,
    pub max_interaction_order: usize,
    pub max_candidates_per_window: usize,
    pub min_samples_per_window: usize,
    pub min_window_sample_coverage_ratio: f64,
    pub max_active_candidates: usize,
    pub max_active_contexts_per_family: usize,
    pub max_fdr_q: f64,
    #[serde(default)]
    pub auto_register_paper: bool,
    #[serde(default)]
    pub auto_register_live: bool,
    #[serde(default = "TenMinuteCandidateThresholdConfig::nomination_defaults")]
    pub nomination: TenMinuteCandidateThresholdConfig,
    #[serde(default = "TenMinuteCandidateThresholdConfig::review_defaults")]
    pub review: TenMinuteCandidateThresholdConfig,
    #[serde(default)]
    pub rejection: TenMinuteCandidateRejectionConfig,
}

impl Default for TenMinuteCandidateMiningConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            feature_version: "ten-minute-context-v4-anchor".into(),
            state_path: "logs/ten_minute_candidate_validation_v6.json".into(),
            report_template:
                "artifacts/research_runs/ten_minute_candidates/ten_minute_candidates_v6_{timestamp}.json"
                    .into(),
            calibration_min_events: 600,
            calibration_min_span_hours: 120,
            calibration_min_events_per_session: 120,
            fair_model_path: "logs/ten_minute_fair_model_v3.json".into(),
            model_validation_min_events: 144,
            model_validation_max_ece: 0.04,
            model_validation_min_actionable_events: 36,
            drift_window_count: 3,
            drift_watch_psi: 0.10,
            drift_block_psi: 0.25,
            max_interaction_order: 2,
            max_candidates_per_window: 50_000,
            min_samples_per_window: 3,
            min_window_sample_coverage_ratio: 1.0,
            max_active_candidates: 20,
            max_active_contexts_per_family: 2,
            max_fdr_q: 0.10,
            auto_register_paper: false,
            auto_register_live: false,
            nomination: TenMinuteCandidateThresholdConfig::nomination_defaults(),
            review: TenMinuteCandidateThresholdConfig::review_defaults(),
            rejection: TenMinuteCandidateRejectionConfig::default(),
        }
    }
}
