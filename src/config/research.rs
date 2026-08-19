use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct StorageConfig {
    pub max_file_bytes: u64,
    pub max_archives: usize,
    pub research_budget_bytes: u64,
}

impl Default for StorageConfig {
    fn default() -> Self {
        Self {
            max_file_bytes: 268_435_456,
            max_archives: 4,
            research_budget_bytes: 8_589_934_592,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GovernanceConfig {
    pub state_path: String,
    pub min_research_samples: usize,
    pub min_paper_samples: usize,
    pub min_win_rate: f64,
    pub min_split_win_rate: f64,
    pub min_expectancy_r: f64,
    pub max_losing_streak: usize,
    pub demote_after_failures: usize,
}

impl Default for GovernanceConfig {
    fn default() -> Self {
        Self {
            state_path: "artifacts/governance/alpha_governance_state.json".into(),
            min_research_samples: 300,
            min_paper_samples: 80,
            min_win_rate: 0.65,
            min_split_win_rate: 0.63,
            min_expectancy_r: 0.12,
            max_losing_streak: 5,
            demote_after_failures: 2,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ReplayConfig {
    pub raw_dir: String,
    pub strategy_dir: String,
    pub raw_retention_days: u32,
    #[serde(default)]
    pub keep_strategy_snapshots_forever: bool,
    pub strategy_snapshot_interval_ms: u64,
}

impl Default for ReplayConfig {
    fn default() -> Self {
        Self {
            raw_dir: "logs/replay/raw".into(),
            strategy_dir: "logs/replay/strategy".into(),
            raw_retention_days: 90,
            keep_strategy_snapshots_forever: true,
            strategy_snapshot_interval_ms: 500,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SloConfig {
    pub artifacts_dir: String,
    pub latency_warn_ms: u64,
    pub availability_warn: f64,
}

impl Default for SloConfig {
    fn default() -> Self {
        Self {
            artifacts_dir: "artifacts/slo".into(),
            latency_warn_ms: 2_000,
            availability_warn: 0.995,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct RiskReportingConfig {
    pub artifacts_dir: String,
    #[serde(default)]
    pub include_group_breakdowns: bool,
}

impl Default for RiskReportingConfig {
    fn default() -> Self {
        Self {
            artifacts_dir: "artifacts/risk_reports".into(),
            include_group_breakdowns: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DailyReportConfig {
    pub artifacts_dir: String,
    pub pending_overdue_minutes: i64,
}

impl Default for DailyReportConfig {
    fn default() -> Self {
        Self {
            artifacts_dir: "artifacts/daily_reports".into(),
            pending_overdue_minutes: 15,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ResearchOutputConfig {
    pub artifacts_dir: String,
    pub alpha_context_edge_report_template: String,
    pub microstructure_edge_report_template: String,
    pub microstructure_asof_reversal_report_template: String,
    pub ten_minute_pricing_report_template: String,
    pub poly_two_leg_report_template: String,
    pub forward_edge_report_template: String,
    pub forward_asof_reversal_report_template: String,
    pub forward_edge_state_path: String,
}

impl Default for ResearchOutputConfig {
    fn default() -> Self {
        Self {
            artifacts_dir: "artifacts/research_runs".into(),
            alpha_context_edge_report_template:
                "artifacts/research_runs/alpha_strategy_test_{timestamp}.json".into(),
            microstructure_edge_report_template:
                "artifacts/research_runs/microstructure_edge_{timestamp}.json".into(),
            microstructure_asof_reversal_report_template:
                "artifacts/research_runs/microstructure_asof_reversal_{timestamp}.json".into(),
            ten_minute_pricing_report_template:
                "artifacts/research_runs/ten_minute_pricing_{timestamp}.json.gz".into(),
            poly_two_leg_report_template:
                "artifacts/research_runs/poly_two_leg_report_{timestamp}.json.gz".into(),
            forward_edge_report_template:
                "artifacts/research_runs/microstructure_edge_forward_{window_start}_{window_end}.json"
                    .into(),
            forward_asof_reversal_report_template:
                "artifacts/research_runs/microstructure_asof_reversal_{window_start}_{window_end}.json"
                    .into(),
            forward_edge_state_path:
                "artifacts/research_runs/microstructure_edge_forward.state".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct MicrostructureSampleConfig {
    pub enabled: bool,
    pub interval_secs: u64,
    pub cycle_hours: u64,
    pub depth_behavior_window_secs: Vec<u64>,
    pub depth_delta_tape_max_bytes: u64,
    pub depth_delta_tape_max_archives: usize,
    pub depth_compact_archive_enabled: bool,
    pub depth_compact_archive_root: String,
    pub depth_compact_retention_days: u32,
    pub markout_horizons_secs: Vec<u64>,
    pub max_markout_lag_ms: i64,
    pub pending_checkpoint_interval_secs: u64,
    pub pending_checkpoint_max_mutations: usize,
}

impl Default for MicrostructureSampleConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            interval_secs: 5,
            cycle_hours: 5,
            depth_behavior_window_secs: vec![1, 5, 30, 60],
            depth_delta_tape_max_bytes: 268_435_456,
            depth_delta_tape_max_archives: 4,
            depth_compact_archive_enabled: true,
            depth_compact_archive_root: "artifacts/research_streams/depth_compact_v1".into(),
            depth_compact_retention_days: 7,
            markout_horizons_secs: vec![30, 60, 180, 300, 600],
            max_markout_lag_ms: 5_000,
            pending_checkpoint_interval_secs: 30,
            pending_checkpoint_max_mutations: 100,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TenMinutePricingResearchConfig {
    pub enabled: bool,
    pub sample_minutes: Vec<u32>,
    pub sample_capture_max_delay_ms: i64,
    pub samples_path: String,
    pub markouts_path: String,
    pub pending_path: String,
    pub max_markout_lag_ms: i64,
    #[serde(default)]
    pub allow_paper: bool,
    #[serde(default)]
    pub allow_live: bool,
}

impl Default for TenMinutePricingResearchConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            sample_minutes: vec![0, 3, 5, 8],
            sample_capture_max_delay_ms: 10_000,
            samples_path: "logs/ten_minute_pricing_samples_v4.csv".into(),
            markouts_path: "logs/ten_minute_pricing_markouts_v4.csv".into(),
            pending_path: "logs/ten_minute_pricing_pending_v4.json".into(),
            max_markout_lag_ms: 5_000,
            allow_paper: false,
            allow_live: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct TenMinuteM0ProbabilityConfig {
    pub enabled: bool,
    pub sample_minute: u32,
    pub internal_model_path: String,
    pub poly_model_path: String,
    pub validation_state_path: String,
    pub predictions_path: String,
    pub runtime_state_path: String,
    pub poly_quote_max_age_ms: i64,
    pub min_future_events: usize,
    pub min_future_span_hours: u64,
    pub min_events_per_session: usize,
    pub min_events_per_volatility_bucket: usize,
    pub min_high_confidence_events: usize,
    pub max_ece: f64,
    #[serde(default)]
    pub allow_paper: bool,
    #[serde(default)]
    pub allow_live: bool,
    #[serde(default)]
    pub auto_register: bool,
}

impl TenMinuteM0ProbabilityConfig {
    pub fn protocol_hash(&self) -> String {
        let canonical = format!(
            "ten-minute-m0-probability.v1|enabled={}|sample_minute={}|poly_quote_max_age_ms={}|min_future_events={}|min_future_span_hours={}|min_events_per_session={}|min_events_per_volatility_bucket={}|min_high_confidence_events={}|max_ece={:.12}|allow_paper={}|allow_live={}|auto_register={}",
            self.enabled,
            self.sample_minute,
            self.poly_quote_max_age_ms,
            self.min_future_events,
            self.min_future_span_hours,
            self.min_events_per_session,
            self.min_events_per_volatility_bucket,
            self.min_high_confidence_events,
            self.max_ece,
            self.allow_paper,
            self.allow_live,
            self.auto_register,
        );
        format!("sha256:{:x}", Sha256::digest(canonical.as_bytes()))
    }
}

impl Default for TenMinuteM0ProbabilityConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            sample_minute: 0,
            internal_model_path: "logs/ten_minute_m0_internal_model_v1.json".into(),
            poly_model_path: "logs/ten_minute_m0_poly_challenger_v1.json".into(),
            validation_state_path: "logs/ten_minute_m0_validation_v1.json".into(),
            predictions_path: "logs/ten_minute_m0_predictions_v1.csv".into(),
            runtime_state_path: "logs/ten_minute_m0_runtime_v1.json".into(),
            poly_quote_max_age_ms: 2_000,
            min_future_events: 240,
            min_future_span_hours: 48,
            min_events_per_session: 50,
            min_events_per_volatility_bucket: 50,
            min_high_confidence_events: 50,
            max_ece: 0.04,
            allow_paper: false,
            allow_live: false,
            auto_register: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct PolyTwoLegResearchConfig {
    pub enabled: bool,
    pub sample_minutes: Vec<u32>,
    pub samples_path: String,
    pub markouts_path: String,
    pub pending_path: String,
    pub markov_model_path: String,
    pub fusion_model_path: String,
    pub quote_max_age_ms: i64,
    pub phase_capture_delay_ms: i64,
    pub phase_finalize_after_ms: i64,
    pub contract_clock_tolerance_ms: i64,
    pub max_spread: f64,
    pub max_markout_lag_ms: i64,
    #[serde(default)]
    pub governance: CrossMarketFusionGovernanceConfig,
    #[serde(default)]
    pub allow_paper: bool,
    #[serde(default)]
    pub allow_live: bool,
}

impl Default for PolyTwoLegResearchConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            sample_minutes: vec![0, 3, 5, 8],
            samples_path: "logs/poly_two_leg_samples_v4.csv".into(),
            markouts_path: "logs/poly_two_leg_markouts_v4.csv".into(),
            pending_path: "logs/poly_two_leg_pending_v3.json".into(),
            markov_model_path: "logs/poly_markov_model_v3.json".into(),
            fusion_model_path: "logs/cross_market_fusion_model_v3.json".into(),
            quote_max_age_ms: 2_000,
            phase_capture_delay_ms: 5_000,
            phase_finalize_after_ms: 50_000,
            contract_clock_tolerance_ms: 1_000,
            max_spread: 0.10,
            max_markout_lag_ms: 5_000,
            governance: CrossMarketFusionGovernanceConfig::default(),
            allow_paper: false,
            allow_live: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct CrossMarketFusionGovernanceConfig {
    pub enabled: bool,
    pub state_path: String,
    pub min_calibration_events: usize,
    pub min_calibration_hours: u64,
    pub min_events_per_utc_session: usize,
    pub min_future_events: usize,
    pub min_future_windows: usize,
    pub max_ece: f64,
    pub min_positive_edge_window_ratio: f64,
    pub require_positive_ev_ci_lower: bool,
    pub require_positive_edge_ci_lower: bool,
    #[serde(default)]
    pub auto_register_paper: bool,
    #[serde(default)]
    pub auto_register_live: bool,
}

impl Default for CrossMarketFusionGovernanceConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            state_path: "logs/cross_market_fusion_state_v3.json".into(),
            min_calibration_events: 300,
            min_calibration_hours: 72,
            min_events_per_utc_session: 50,
            min_future_events: 500,
            min_future_windows: 30,
            max_ece: 0.04,
            min_positive_edge_window_ratio: 0.75,
            require_positive_ev_ci_lower: true,
            require_positive_edge_ci_lower: true,
            auto_register_paper: false,
            auto_register_live: false,
        }
    }
}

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
    fn nomination_defaults() -> Self {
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

    fn review_defaults() -> Self {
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
pub struct TenMinuteCandidateRejectionConfig {
    #[serde(default = "default_ten_minute_candidate_rejection_enabled")]
    pub enabled: bool,
    #[serde(default = "default_ten_minute_candidate_rejection_min_observed_windows")]
    pub min_observed_windows: usize,
    #[serde(default = "default_ten_minute_candidate_rejection_max_edge_ci_upper_r")]
    pub max_edge_ci_upper_r: f64,
    #[serde(default = "default_ten_minute_candidate_rejection_max_edge_vs_baseline_r")]
    pub max_edge_vs_baseline_r: f64,
    #[serde(default = "default_ten_minute_candidate_rejection_max_positive_edge_window_ratio")]
    pub max_positive_edge_window_ratio: f64,
}

impl Default for TenMinuteCandidateRejectionConfig {
    fn default() -> Self {
        Self {
            enabled: default_ten_minute_candidate_rejection_enabled(),
            min_observed_windows: default_ten_minute_candidate_rejection_min_observed_windows(),
            max_edge_ci_upper_r: default_ten_minute_candidate_rejection_max_edge_ci_upper_r(),
            max_edge_vs_baseline_r: default_ten_minute_candidate_rejection_max_edge_vs_baseline_r(),
            max_positive_edge_window_ratio:
                default_ten_minute_candidate_rejection_max_positive_edge_window_ratio(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TenMinuteCandidateMiningConfig {
    #[serde(default = "default_ten_minute_candidate_mining_enabled")]
    pub enabled: bool,
    #[serde(default = "default_ten_minute_candidate_feature_version")]
    pub feature_version: String,
    #[serde(default = "default_ten_minute_candidate_state_path")]
    pub state_path: String,
    #[serde(default = "default_ten_minute_candidate_report_template")]
    pub report_template: String,
    #[serde(default = "default_ten_minute_candidate_calibration_min_events")]
    pub calibration_min_events: usize,
    #[serde(default = "default_ten_minute_candidate_calibration_min_span_hours")]
    pub calibration_min_span_hours: u64,
    #[serde(default = "default_ten_minute_candidate_calibration_min_events_per_session")]
    pub calibration_min_events_per_session: usize,
    #[serde(default = "default_ten_minute_candidate_fair_model_path")]
    pub fair_model_path: String,
    #[serde(default = "default_ten_minute_candidate_model_validation_min_events")]
    pub model_validation_min_events: usize,
    #[serde(default = "default_ten_minute_candidate_model_validation_max_ece")]
    pub model_validation_max_ece: f64,
    #[serde(default = "default_ten_minute_candidate_model_validation_min_actionable_events")]
    pub model_validation_min_actionable_events: usize,
    #[serde(default = "default_ten_minute_candidate_drift_window_count")]
    pub drift_window_count: usize,
    #[serde(default = "default_ten_minute_candidate_drift_watch_psi")]
    pub drift_watch_psi: f64,
    #[serde(default = "default_ten_minute_candidate_drift_block_psi")]
    pub drift_block_psi: f64,
    #[serde(default = "default_ten_minute_candidate_max_interaction_order")]
    pub max_interaction_order: usize,
    #[serde(default = "default_ten_minute_candidate_max_candidates_per_window")]
    pub max_candidates_per_window: usize,
    #[serde(default = "default_ten_minute_candidate_min_samples_per_window")]
    pub min_samples_per_window: usize,
    #[serde(default = "default_ten_minute_candidate_min_window_sample_coverage_ratio")]
    pub min_window_sample_coverage_ratio: f64,
    #[serde(default = "default_ten_minute_candidate_max_active_candidates")]
    pub max_active_candidates: usize,
    #[serde(default = "default_ten_minute_candidate_max_active_contexts_per_family")]
    pub max_active_contexts_per_family: usize,
    #[serde(default = "default_ten_minute_candidate_max_fdr_q")]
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
            enabled: default_ten_minute_candidate_mining_enabled(),
            feature_version: default_ten_minute_candidate_feature_version(),
            state_path: default_ten_minute_candidate_state_path(),
            report_template: default_ten_minute_candidate_report_template(),
            calibration_min_events: default_ten_minute_candidate_calibration_min_events(),
            calibration_min_span_hours: default_ten_minute_candidate_calibration_min_span_hours(),
            calibration_min_events_per_session:
                default_ten_minute_candidate_calibration_min_events_per_session(),
            fair_model_path: default_ten_minute_candidate_fair_model_path(),
            model_validation_min_events: default_ten_minute_candidate_model_validation_min_events(),
            model_validation_max_ece: default_ten_minute_candidate_model_validation_max_ece(),
            model_validation_min_actionable_events:
                default_ten_minute_candidate_model_validation_min_actionable_events(),
            drift_window_count: default_ten_minute_candidate_drift_window_count(),
            drift_watch_psi: default_ten_minute_candidate_drift_watch_psi(),
            drift_block_psi: default_ten_minute_candidate_drift_block_psi(),
            max_interaction_order: default_ten_minute_candidate_max_interaction_order(),
            max_candidates_per_window: default_ten_minute_candidate_max_candidates_per_window(),
            min_samples_per_window: default_ten_minute_candidate_min_samples_per_window(),
            min_window_sample_coverage_ratio:
                default_ten_minute_candidate_min_window_sample_coverage_ratio(),
            max_active_candidates: default_ten_minute_candidate_max_active_candidates(),
            max_active_contexts_per_family:
                default_ten_minute_candidate_max_active_contexts_per_family(),
            max_fdr_q: default_ten_minute_candidate_max_fdr_q(),
            auto_register_paper: false,
            auto_register_live: false,
            nomination: TenMinuteCandidateThresholdConfig::nomination_defaults(),
            review: TenMinuteCandidateThresholdConfig::review_defaults(),
            rejection: TenMinuteCandidateRejectionConfig::default(),
        }
    }
}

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
    fn nomination_defaults() -> Self {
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

    fn review_defaults() -> Self {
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
pub struct MicrostructureFreezeRejectionConfig {
    #[serde(default = "default_microstructure_freeze_rejection_enabled")]
    pub enabled: bool,
    #[serde(default = "default_microstructure_freeze_rejection_min_observed_windows")]
    pub min_observed_windows: usize,
    #[serde(default = "default_microstructure_freeze_rejection_max_edge_ci_upper_r")]
    pub max_edge_ci_upper_r: f64,
    #[serde(default = "default_microstructure_freeze_rejection_max_edge_vs_baseline_r")]
    pub max_edge_vs_baseline_r: f64,
    #[serde(default = "default_microstructure_freeze_rejection_max_positive_edge_window_ratio")]
    pub max_positive_edge_window_ratio: f64,
}

impl Default for MicrostructureFreezeRejectionConfig {
    fn default() -> Self {
        Self {
            enabled: default_microstructure_freeze_rejection_enabled(),
            min_observed_windows: default_microstructure_freeze_rejection_min_observed_windows(),
            max_edge_ci_upper_r: default_microstructure_freeze_rejection_max_edge_ci_upper_r(),
            max_edge_vs_baseline_r: default_microstructure_freeze_rejection_max_edge_vs_baseline_r(
            ),
            max_positive_edge_window_ratio:
                default_microstructure_freeze_rejection_max_positive_edge_window_ratio(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MicrostructureFreezeConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_microstructure_freeze_state_path")]
    pub state_path: String,
    #[serde(default = "default_microstructure_freeze_report_template")]
    pub report_template: String,
    #[serde(default = "default_microstructure_freeze_max_active_candidates")]
    pub max_active_candidates: usize,
    #[serde(default = "default_microstructure_freeze_max_active_contexts_per_family")]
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
            state_path: default_microstructure_freeze_state_path(),
            report_template: default_microstructure_freeze_report_template(),
            max_active_candidates: default_microstructure_freeze_max_active_candidates(),
            max_active_contexts_per_family:
                default_microstructure_freeze_max_active_contexts_per_family(),
            auto_register_paper: false,
            auto_register_live: false,
            nomination: MicrostructureFreezeThresholdConfig::nomination_defaults(),
            review: MicrostructureFreezeThresholdConfig::review_defaults(),
            rejection: MicrostructureFreezeRejectionConfig::default(),
            candidates: Vec::new(),
        }
    }
}

fn default_ten_minute_candidate_mining_enabled() -> bool {
    true
}

fn default_ten_minute_candidate_feature_version() -> String {
    "ten-minute-context-v4-anchor".into()
}

fn default_ten_minute_candidate_state_path() -> String {
    "logs/ten_minute_candidate_validation_v6.json".into()
}

fn default_ten_minute_candidate_report_template() -> String {
    "artifacts/research_runs/ten_minute_candidates/ten_minute_candidates_v6_{timestamp}.json".into()
}

fn default_ten_minute_candidate_calibration_min_events() -> usize {
    600
}

fn default_ten_minute_candidate_calibration_min_span_hours() -> u64 {
    120
}

fn default_ten_minute_candidate_calibration_min_events_per_session() -> usize {
    120
}

fn default_ten_minute_candidate_fair_model_path() -> String {
    "logs/ten_minute_fair_model_v3.json".into()
}

fn default_ten_minute_candidate_model_validation_min_events() -> usize {
    144
}

fn default_ten_minute_candidate_model_validation_max_ece() -> f64 {
    0.04
}

fn default_ten_minute_candidate_model_validation_min_actionable_events() -> usize {
    36
}

fn default_ten_minute_candidate_drift_window_count() -> usize {
    3
}

fn default_ten_minute_candidate_drift_watch_psi() -> f64 {
    0.10
}

fn default_ten_minute_candidate_drift_block_psi() -> f64 {
    0.25
}

fn default_ten_minute_candidate_max_interaction_order() -> usize {
    2
}

fn default_ten_minute_candidate_max_candidates_per_window() -> usize {
    50_000
}

fn default_ten_minute_candidate_min_samples_per_window() -> usize {
    3
}

fn default_ten_minute_candidate_min_window_sample_coverage_ratio() -> f64 {
    1.0
}

fn default_ten_minute_candidate_max_active_candidates() -> usize {
    20
}

fn default_ten_minute_candidate_max_active_contexts_per_family() -> usize {
    2
}

fn default_ten_minute_candidate_max_fdr_q() -> f64 {
    0.10
}

fn default_ten_minute_candidate_rejection_enabled() -> bool {
    true
}

fn default_ten_minute_candidate_rejection_min_observed_windows() -> usize {
    30
}

fn default_ten_minute_candidate_rejection_max_edge_ci_upper_r() -> f64 {
    0.0
}

fn default_ten_minute_candidate_rejection_max_edge_vs_baseline_r() -> f64 {
    0.0
}

fn default_ten_minute_candidate_rejection_max_positive_edge_window_ratio() -> f64 {
    0.25
}

fn default_microstructure_freeze_state_path() -> String {
    "logs/frozen_microstructure_validation_v3.json".into()
}

fn default_microstructure_freeze_report_template() -> String {
    "artifacts/research_runs/frozen_validation/frozen_validation_v3_{timestamp}.json".into()
}

fn default_microstructure_freeze_max_active_candidates() -> usize {
    20
}

fn default_microstructure_freeze_max_active_contexts_per_family() -> usize {
    2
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

fn default_microstructure_freeze_rejection_enabled() -> bool {
    true
}

fn default_microstructure_freeze_rejection_min_observed_windows() -> usize {
    30
}

fn default_microstructure_freeze_rejection_max_edge_ci_upper_r() -> f64 {
    0.0
}

fn default_microstructure_freeze_rejection_max_edge_vs_baseline_r() -> f64 {
    0.0
}

fn default_microstructure_freeze_rejection_max_positive_edge_window_ratio() -> f64 {
    0.25
}
