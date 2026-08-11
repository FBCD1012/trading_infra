use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorageConfig {
    #[serde(default = "default_storage_max_file_bytes")]
    pub max_file_bytes: u64,
    #[serde(default = "default_storage_max_archives")]
    pub max_archives: usize,
    #[serde(default = "default_storage_research_budget_bytes")]
    pub research_budget_bytes: u64,
}

impl Default for StorageConfig {
    fn default() -> Self {
        Self {
            max_file_bytes: default_storage_max_file_bytes(),
            max_archives: default_storage_max_archives(),
            research_budget_bytes: default_storage_research_budget_bytes(),
        }
    }
}

fn default_storage_max_file_bytes() -> u64 {
    268_435_456
}

fn default_storage_max_archives() -> usize {
    4
}

fn default_storage_research_budget_bytes() -> u64 {
    8_589_934_592
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GovernanceConfig {
    #[serde(default = "default_governance_state_path")]
    pub state_path: String,
    #[serde(default = "default_governance_min_research_samples")]
    pub min_research_samples: usize,
    #[serde(default = "default_governance_min_paper_samples")]
    pub min_paper_samples: usize,
    #[serde(default = "default_governance_min_win_rate")]
    pub min_win_rate: f64,
    #[serde(default = "default_governance_min_split_win_rate")]
    pub min_split_win_rate: f64,
    #[serde(default = "default_governance_min_expectancy_r")]
    pub min_expectancy_r: f64,
    #[serde(default = "default_governance_max_losing_streak")]
    pub max_losing_streak: usize,
    #[serde(default = "default_governance_demote_after_failures")]
    pub demote_after_failures: usize,
}

impl Default for GovernanceConfig {
    fn default() -> Self {
        Self {
            state_path: default_governance_state_path(),
            min_research_samples: default_governance_min_research_samples(),
            min_paper_samples: default_governance_min_paper_samples(),
            min_win_rate: default_governance_min_win_rate(),
            min_split_win_rate: default_governance_min_split_win_rate(),
            min_expectancy_r: default_governance_min_expectancy_r(),
            max_losing_streak: default_governance_max_losing_streak(),
            demote_after_failures: default_governance_demote_after_failures(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReplayConfig {
    #[serde(default = "default_replay_raw_dir")]
    pub raw_dir: String,
    #[serde(default = "default_replay_strategy_dir")]
    pub strategy_dir: String,
    #[serde(default = "default_replay_raw_retention_days")]
    pub raw_retention_days: u32,
    #[serde(default)]
    pub keep_strategy_snapshots_forever: bool,
    #[serde(default = "default_replay_strategy_snapshot_interval_ms")]
    pub strategy_snapshot_interval_ms: u64,
}

impl Default for ReplayConfig {
    fn default() -> Self {
        Self {
            raw_dir: default_replay_raw_dir(),
            strategy_dir: default_replay_strategy_dir(),
            raw_retention_days: default_replay_raw_retention_days(),
            keep_strategy_snapshots_forever: true,
            strategy_snapshot_interval_ms: default_replay_strategy_snapshot_interval_ms(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SloConfig {
    #[serde(default = "default_slo_artifacts_dir")]
    pub artifacts_dir: String,
    #[serde(default = "default_slo_latency_warn_ms")]
    pub latency_warn_ms: u64,
    #[serde(default = "default_slo_availability_warn")]
    pub availability_warn: f64,
}

impl Default for SloConfig {
    fn default() -> Self {
        Self {
            artifacts_dir: default_slo_artifacts_dir(),
            latency_warn_ms: default_slo_latency_warn_ms(),
            availability_warn: default_slo_availability_warn(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RiskReportingConfig {
    #[serde(default = "default_risk_report_artifacts_dir")]
    pub artifacts_dir: String,
    #[serde(default)]
    pub include_group_breakdowns: bool,
}

impl Default for RiskReportingConfig {
    fn default() -> Self {
        Self {
            artifacts_dir: default_risk_report_artifacts_dir(),
            include_group_breakdowns: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DailyReportConfig {
    #[serde(default = "default_daily_report_artifacts_dir")]
    pub artifacts_dir: String,
    #[serde(default = "default_daily_report_pending_overdue_minutes")]
    pub pending_overdue_minutes: i64,
}

impl Default for DailyReportConfig {
    fn default() -> Self {
        Self {
            artifacts_dir: default_daily_report_artifacts_dir(),
            pending_overdue_minutes: default_daily_report_pending_overdue_minutes(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResearchOutputConfig {
    #[serde(default = "default_research_artifacts_dir")]
    pub artifacts_dir: String,
    #[serde(default = "default_alpha_context_edge_report_template")]
    pub alpha_context_edge_report_template: String,
    #[serde(default = "default_microstructure_edge_report_template")]
    pub microstructure_edge_report_template: String,
    #[serde(default = "default_microstructure_asof_reversal_report_template")]
    pub microstructure_asof_reversal_report_template: String,
    #[serde(default = "default_three_state_backtest_report_template")]
    pub three_state_backtest_report_template: String,
    #[serde(default = "default_ten_minute_pricing_report_template")]
    pub ten_minute_pricing_report_template: String,
    #[serde(default = "default_poly_two_leg_report_template")]
    pub poly_two_leg_report_template: String,
    #[serde(default = "default_forward_edge_report_template")]
    pub forward_edge_report_template: String,
    #[serde(default = "default_forward_asof_reversal_report_template")]
    pub forward_asof_reversal_report_template: String,
    #[serde(default = "default_forward_edge_state_path")]
    pub forward_edge_state_path: String,
}

impl Default for ResearchOutputConfig {
    fn default() -> Self {
        Self {
            artifacts_dir: default_research_artifacts_dir(),
            alpha_context_edge_report_template: default_alpha_context_edge_report_template(),
            microstructure_edge_report_template: default_microstructure_edge_report_template(),
            microstructure_asof_reversal_report_template:
                default_microstructure_asof_reversal_report_template(),
            three_state_backtest_report_template: default_three_state_backtest_report_template(),
            ten_minute_pricing_report_template: default_ten_minute_pricing_report_template(),
            poly_two_leg_report_template: default_poly_two_leg_report_template(),
            forward_edge_report_template: default_forward_edge_report_template(),
            forward_asof_reversal_report_template: default_forward_asof_reversal_report_template(),
            forward_edge_state_path: default_forward_edge_state_path(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MicrostructureSampleConfig {
    #[serde(default = "default_microstructure_samples_enabled")]
    pub enabled: bool,
    #[serde(default = "default_microstructure_sample_interval_secs")]
    pub interval_secs: u64,
    #[serde(default = "default_microstructure_sample_cycle_hours")]
    pub cycle_hours: u64,
    #[serde(default = "default_depth_behavior_window_secs")]
    pub depth_behavior_window_secs: Vec<u64>,
    #[serde(default = "default_depth_delta_tape_max_bytes")]
    pub depth_delta_tape_max_bytes: u64,
    #[serde(default = "default_depth_delta_tape_max_archives")]
    pub depth_delta_tape_max_archives: usize,
    #[serde(default = "default_depth_compact_archive_enabled")]
    pub depth_compact_archive_enabled: bool,
    #[serde(default = "default_depth_compact_archive_root")]
    pub depth_compact_archive_root: String,
    #[serde(default = "default_depth_compact_retention_days")]
    pub depth_compact_retention_days: u32,
    #[serde(default = "default_microstructure_markout_horizons_secs")]
    pub markout_horizons_secs: Vec<u64>,
    #[serde(default = "default_max_markout_lag_ms")]
    pub max_markout_lag_ms: i64,
    #[serde(default = "default_pending_markout_checkpoint_interval_secs")]
    pub pending_checkpoint_interval_secs: u64,
    #[serde(default = "default_pending_markout_checkpoint_max_mutations")]
    pub pending_checkpoint_max_mutations: usize,
}

impl Default for MicrostructureSampleConfig {
    fn default() -> Self {
        Self {
            enabled: default_microstructure_samples_enabled(),
            interval_secs: default_microstructure_sample_interval_secs(),
            cycle_hours: default_microstructure_sample_cycle_hours(),
            depth_behavior_window_secs: default_depth_behavior_window_secs(),
            depth_delta_tape_max_bytes: default_depth_delta_tape_max_bytes(),
            depth_delta_tape_max_archives: default_depth_delta_tape_max_archives(),
            depth_compact_archive_enabled: default_depth_compact_archive_enabled(),
            depth_compact_archive_root: default_depth_compact_archive_root(),
            depth_compact_retention_days: default_depth_compact_retention_days(),
            markout_horizons_secs: default_microstructure_markout_horizons_secs(),
            max_markout_lag_ms: default_max_markout_lag_ms(),
            pending_checkpoint_interval_secs: default_pending_markout_checkpoint_interval_secs(),
            pending_checkpoint_max_mutations: default_pending_markout_checkpoint_max_mutations(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TenMinutePricingResearchConfig {
    #[serde(default = "default_ten_minute_pricing_enabled")]
    pub enabled: bool,
    #[serde(default = "default_ten_minute_pricing_sample_minutes")]
    pub sample_minutes: Vec<u32>,
    #[serde(default = "default_ten_minute_pricing_sample_capture_max_delay_ms")]
    pub sample_capture_max_delay_ms: i64,
    #[serde(default = "default_ten_minute_pricing_samples_path")]
    pub samples_path: String,
    #[serde(default = "default_ten_minute_pricing_markouts_path")]
    pub markouts_path: String,
    #[serde(default = "default_ten_minute_pricing_pending_path")]
    pub pending_path: String,
    #[serde(default = "default_max_markout_lag_ms")]
    pub max_markout_lag_ms: i64,
    #[serde(default)]
    pub allow_paper: bool,
    #[serde(default)]
    pub allow_live: bool,
}

impl Default for TenMinutePricingResearchConfig {
    fn default() -> Self {
        Self {
            enabled: default_ten_minute_pricing_enabled(),
            sample_minutes: default_ten_minute_pricing_sample_minutes(),
            sample_capture_max_delay_ms: default_ten_minute_pricing_sample_capture_max_delay_ms(),
            samples_path: default_ten_minute_pricing_samples_path(),
            markouts_path: default_ten_minute_pricing_markouts_path(),
            pending_path: default_ten_minute_pricing_pending_path(),
            max_markout_lag_ms: default_max_markout_lag_ms(),
            allow_paper: false,
            allow_live: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TenMinuteM0ProbabilityConfig {
    #[serde(default = "default_ten_minute_m0_probability_enabled")]
    pub enabled: bool,
    #[serde(default = "default_ten_minute_m0_sample_minute")]
    pub sample_minute: u32,
    #[serde(default = "default_ten_minute_m0_internal_model_path")]
    pub internal_model_path: String,
    #[serde(default = "default_ten_minute_m0_poly_model_path")]
    pub poly_model_path: String,
    #[serde(default = "default_ten_minute_m0_validation_state_path")]
    pub validation_state_path: String,
    #[serde(default = "default_ten_minute_m0_predictions_path")]
    pub predictions_path: String,
    #[serde(default = "default_ten_minute_m0_runtime_state_path")]
    pub runtime_state_path: String,
    #[serde(default = "default_ten_minute_m0_poly_quote_max_age_ms")]
    pub poly_quote_max_age_ms: i64,
    #[serde(default = "default_ten_minute_m0_min_future_events")]
    pub min_future_events: usize,
    #[serde(default = "default_ten_minute_m0_min_future_span_hours")]
    pub min_future_span_hours: u64,
    #[serde(default = "default_ten_minute_m0_min_events_per_session")]
    pub min_events_per_session: usize,
    #[serde(default = "default_ten_minute_m0_min_events_per_volatility_bucket")]
    pub min_events_per_volatility_bucket: usize,
    #[serde(default = "default_ten_minute_m0_min_high_confidence_events")]
    pub min_high_confidence_events: usize,
    #[serde(default = "default_ten_minute_m0_max_ece")]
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
            enabled: default_ten_minute_m0_probability_enabled(),
            sample_minute: default_ten_minute_m0_sample_minute(),
            internal_model_path: default_ten_minute_m0_internal_model_path(),
            poly_model_path: default_ten_minute_m0_poly_model_path(),
            validation_state_path: default_ten_minute_m0_validation_state_path(),
            predictions_path: default_ten_minute_m0_predictions_path(),
            runtime_state_path: default_ten_minute_m0_runtime_state_path(),
            poly_quote_max_age_ms: default_ten_minute_m0_poly_quote_max_age_ms(),
            min_future_events: default_ten_minute_m0_min_future_events(),
            min_future_span_hours: default_ten_minute_m0_min_future_span_hours(),
            min_events_per_session: default_ten_minute_m0_min_events_per_session(),
            min_events_per_volatility_bucket:
                default_ten_minute_m0_min_events_per_volatility_bucket(),
            min_high_confidence_events: default_ten_minute_m0_min_high_confidence_events(),
            max_ece: default_ten_minute_m0_max_ece(),
            allow_paper: false,
            allow_live: false,
            auto_register: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PolyTwoLegResearchConfig {
    #[serde(default = "default_poly_two_leg_research_enabled")]
    pub enabled: bool,
    #[serde(default = "default_ten_minute_pricing_sample_minutes")]
    pub sample_minutes: Vec<u32>,
    #[serde(default = "default_poly_two_leg_samples_path")]
    pub samples_path: String,
    #[serde(default = "default_poly_two_leg_markouts_path")]
    pub markouts_path: String,
    #[serde(default = "default_poly_two_leg_pending_path")]
    pub pending_path: String,
    #[serde(default = "default_poly_markov_model_path")]
    pub markov_model_path: String,
    #[serde(default = "default_cross_market_fusion_model_path")]
    pub fusion_model_path: String,
    #[serde(default = "default_poly_two_leg_quote_max_age_ms")]
    pub quote_max_age_ms: i64,
    #[serde(default = "default_poly_two_leg_phase_capture_delay_ms")]
    pub phase_capture_delay_ms: i64,
    #[serde(default = "default_poly_two_leg_phase_finalize_after_ms")]
    pub phase_finalize_after_ms: i64,
    #[serde(default = "default_poly_two_leg_contract_clock_tolerance_ms")]
    pub contract_clock_tolerance_ms: i64,
    #[serde(default = "default_poly_two_leg_max_spread")]
    pub max_spread: f64,
    #[serde(default = "default_max_markout_lag_ms")]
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
            enabled: default_poly_two_leg_research_enabled(),
            sample_minutes: default_ten_minute_pricing_sample_minutes(),
            samples_path: default_poly_two_leg_samples_path(),
            markouts_path: default_poly_two_leg_markouts_path(),
            pending_path: default_poly_two_leg_pending_path(),
            markov_model_path: default_poly_markov_model_path(),
            fusion_model_path: default_cross_market_fusion_model_path(),
            quote_max_age_ms: default_poly_two_leg_quote_max_age_ms(),
            phase_capture_delay_ms: default_poly_two_leg_phase_capture_delay_ms(),
            phase_finalize_after_ms: default_poly_two_leg_phase_finalize_after_ms(),
            contract_clock_tolerance_ms: default_poly_two_leg_contract_clock_tolerance_ms(),
            max_spread: default_poly_two_leg_max_spread(),
            max_markout_lag_ms: default_max_markout_lag_ms(),
            governance: CrossMarketFusionGovernanceConfig::default(),
            allow_paper: false,
            allow_live: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CrossMarketFusionGovernanceConfig {
    #[serde(default = "default_cross_market_fusion_governance_enabled")]
    pub enabled: bool,
    #[serde(default = "default_cross_market_fusion_state_path")]
    pub state_path: String,
    #[serde(default = "default_cross_market_fusion_min_calibration_events")]
    pub min_calibration_events: usize,
    #[serde(default = "default_cross_market_fusion_min_calibration_hours")]
    pub min_calibration_hours: u64,
    #[serde(default = "default_cross_market_fusion_min_events_per_utc_session")]
    pub min_events_per_utc_session: usize,
    #[serde(default = "default_cross_market_fusion_min_future_events")]
    pub min_future_events: usize,
    #[serde(default = "default_cross_market_fusion_min_future_windows")]
    pub min_future_windows: usize,
    #[serde(default = "default_cross_market_fusion_max_ece")]
    pub max_ece: f64,
    #[serde(default = "default_cross_market_fusion_min_positive_edge_window_ratio")]
    pub min_positive_edge_window_ratio: f64,
    #[serde(default = "default_true")]
    pub require_positive_ev_ci_lower: bool,
    #[serde(default = "default_true")]
    pub require_positive_edge_ci_lower: bool,
    #[serde(default)]
    pub auto_register_paper: bool,
    #[serde(default)]
    pub auto_register_live: bool,
}

impl Default for CrossMarketFusionGovernanceConfig {
    fn default() -> Self {
        Self {
            enabled: default_cross_market_fusion_governance_enabled(),
            state_path: default_cross_market_fusion_state_path(),
            min_calibration_events: default_cross_market_fusion_min_calibration_events(),
            min_calibration_hours: default_cross_market_fusion_min_calibration_hours(),
            min_events_per_utc_session: default_cross_market_fusion_min_events_per_utc_session(),
            min_future_events: default_cross_market_fusion_min_future_events(),
            min_future_windows: default_cross_market_fusion_min_future_windows(),
            max_ece: default_cross_market_fusion_max_ece(),
            min_positive_edge_window_ratio:
                default_cross_market_fusion_min_positive_edge_window_ratio(),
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

fn default_microstructure_samples_enabled() -> bool {
    true
}

fn default_microstructure_sample_interval_secs() -> u64 {
    5
}

fn default_microstructure_sample_cycle_hours() -> u64 {
    5
}

fn default_ten_minute_pricing_enabled() -> bool {
    true
}

fn default_ten_minute_pricing_sample_minutes() -> Vec<u32> {
    vec![0, 3, 5, 8]
}

fn default_ten_minute_pricing_sample_capture_max_delay_ms() -> i64 {
    10_000
}

fn default_ten_minute_pricing_samples_path() -> String {
    "logs/ten_minute_pricing_samples_v4.csv".into()
}

fn default_ten_minute_pricing_markouts_path() -> String {
    "logs/ten_minute_pricing_markouts_v4.csv".into()
}

fn default_ten_minute_pricing_pending_path() -> String {
    "logs/ten_minute_pricing_pending_v4.json".into()
}

fn default_ten_minute_m0_probability_enabled() -> bool {
    true
}

fn default_ten_minute_m0_sample_minute() -> u32 {
    0
}

fn default_ten_minute_m0_internal_model_path() -> String {
    "logs/ten_minute_m0_internal_model_v1.json".into()
}

fn default_ten_minute_m0_poly_model_path() -> String {
    "logs/ten_minute_m0_poly_challenger_v1.json".into()
}

fn default_ten_minute_m0_validation_state_path() -> String {
    "logs/ten_minute_m0_validation_v1.json".into()
}

fn default_ten_minute_m0_predictions_path() -> String {
    "logs/ten_minute_m0_predictions_v1.csv".into()
}

fn default_ten_minute_m0_runtime_state_path() -> String {
    "logs/ten_minute_m0_runtime_v1.json".into()
}

fn default_ten_minute_m0_poly_quote_max_age_ms() -> i64 {
    2_000
}

fn default_ten_minute_m0_min_future_events() -> usize {
    240
}

fn default_ten_minute_m0_min_future_span_hours() -> u64 {
    48
}

fn default_ten_minute_m0_min_events_per_session() -> usize {
    50
}

fn default_ten_minute_m0_min_events_per_volatility_bucket() -> usize {
    50
}

fn default_ten_minute_m0_min_high_confidence_events() -> usize {
    50
}

fn default_ten_minute_m0_max_ece() -> f64 {
    0.04
}

fn default_poly_two_leg_research_enabled() -> bool {
    true
}

fn default_poly_two_leg_samples_path() -> String {
    "logs/poly_two_leg_samples_v4.csv".into()
}

fn default_poly_two_leg_markouts_path() -> String {
    "logs/poly_two_leg_markouts_v4.csv".into()
}

fn default_poly_two_leg_pending_path() -> String {
    "logs/poly_two_leg_pending_v3.json".into()
}

fn default_poly_markov_model_path() -> String {
    "logs/poly_markov_model_v3.json".into()
}

fn default_cross_market_fusion_model_path() -> String {
    "logs/cross_market_fusion_model_v3.json".into()
}

fn default_cross_market_fusion_governance_enabled() -> bool {
    true
}

fn default_cross_market_fusion_state_path() -> String {
    "logs/cross_market_fusion_state_v3.json".into()
}

fn default_cross_market_fusion_min_calibration_events() -> usize {
    300
}

fn default_cross_market_fusion_min_calibration_hours() -> u64 {
    72
}

fn default_cross_market_fusion_min_events_per_utc_session() -> usize {
    50
}

fn default_cross_market_fusion_min_future_events() -> usize {
    500
}

fn default_cross_market_fusion_min_future_windows() -> usize {
    30
}

fn default_cross_market_fusion_max_ece() -> f64 {
    0.04
}

fn default_cross_market_fusion_min_positive_edge_window_ratio() -> f64 {
    0.75
}

fn default_true() -> bool {
    true
}

fn default_poly_two_leg_quote_max_age_ms() -> i64 {
    2_000
}

fn default_poly_two_leg_phase_capture_delay_ms() -> i64 {
    5_000
}

fn default_poly_two_leg_phase_finalize_after_ms() -> i64 {
    50_000
}

fn default_poly_two_leg_contract_clock_tolerance_ms() -> i64 {
    1_000
}

fn default_poly_two_leg_max_spread() -> f64 {
    0.10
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

fn default_depth_behavior_window_secs() -> Vec<u64> {
    vec![1, 5, 30, 60]
}

fn default_depth_delta_tape_max_bytes() -> u64 {
    default_storage_max_file_bytes()
}

fn default_depth_delta_tape_max_archives() -> usize {
    default_storage_max_archives()
}

fn default_depth_compact_archive_enabled() -> bool {
    true
}

fn default_depth_compact_archive_root() -> String {
    "artifacts/research_streams/depth_compact_v1".into()
}

fn default_depth_compact_retention_days() -> u32 {
    7
}

fn default_microstructure_markout_horizons_secs() -> Vec<u64> {
    vec![30, 60, 180, 300, 600]
}

pub(super) fn default_max_markout_lag_ms() -> i64 {
    5_000
}

fn default_pending_markout_checkpoint_interval_secs() -> u64 {
    30
}

fn default_pending_markout_checkpoint_max_mutations() -> usize {
    100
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

fn default_governance_state_path() -> String {
    "artifacts/governance/alpha_governance_state.json".into()
}

fn default_governance_min_research_samples() -> usize {
    300
}

fn default_governance_min_paper_samples() -> usize {
    80
}

fn default_governance_min_win_rate() -> f64 {
    0.65
}

fn default_governance_min_split_win_rate() -> f64 {
    0.63
}

fn default_governance_min_expectancy_r() -> f64 {
    0.12
}

fn default_governance_max_losing_streak() -> usize {
    5
}

fn default_governance_demote_after_failures() -> usize {
    2
}

fn default_replay_raw_dir() -> String {
    "logs/replay/raw".into()
}

fn default_replay_strategy_dir() -> String {
    "logs/replay/strategy".into()
}

fn default_replay_raw_retention_days() -> u32 {
    90
}

fn default_replay_strategy_snapshot_interval_ms() -> u64 {
    500
}

fn default_slo_artifacts_dir() -> String {
    "artifacts/slo".into()
}

fn default_slo_latency_warn_ms() -> u64 {
    2_000
}

fn default_slo_availability_warn() -> f64 {
    0.995
}

fn default_risk_report_artifacts_dir() -> String {
    "artifacts/risk_reports".into()
}

fn default_daily_report_artifacts_dir() -> String {
    "artifacts/daily_reports".into()
}

fn default_daily_report_pending_overdue_minutes() -> i64 {
    15
}

fn default_research_artifacts_dir() -> String {
    "artifacts/research_runs".into()
}

fn default_alpha_context_edge_report_template() -> String {
    "artifacts/research_runs/alpha_strategy_test_{timestamp}.json".into()
}

fn default_microstructure_edge_report_template() -> String {
    "artifacts/research_runs/microstructure_edge_{timestamp}.json".into()
}

fn default_microstructure_asof_reversal_report_template() -> String {
    "artifacts/research_runs/microstructure_asof_reversal_{timestamp}.json".into()
}

fn default_three_state_backtest_report_template() -> String {
    "artifacts/research_runs/three_state_backtest_{timestamp}.json.gz".into()
}

fn default_ten_minute_pricing_report_template() -> String {
    "artifacts/research_runs/ten_minute_pricing_{timestamp}.json.gz".into()
}

fn default_poly_two_leg_report_template() -> String {
    "artifacts/research_runs/poly_two_leg_report_{timestamp}.json.gz".into()
}

fn default_forward_edge_report_template() -> String {
    "artifacts/research_runs/microstructure_edge_forward_{window_start}_{window_end}.json".into()
}

fn default_forward_asof_reversal_report_template() -> String {
    "artifacts/research_runs/microstructure_asof_reversal_{window_start}_{window_end}.json".into()
}

fn default_forward_edge_state_path() -> String {
    "artifacts/research_runs/microstructure_edge_forward.state".into()
}
