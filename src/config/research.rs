use serde::{Deserialize, Serialize};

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
    #[serde(default = "default_risk_report_payout_r")]
    pub payout_r: f64,
    #[serde(default)]
    pub include_group_breakdowns: bool,
}

impl Default for RiskReportingConfig {
    fn default() -> Self {
        Self {
            artifacts_dir: default_risk_report_artifacts_dir(),
            payout_r: default_risk_report_payout_r(),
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
    #[serde(default = "default_three_state_backtest_report_template")]
    pub three_state_backtest_report_template: String,
    #[serde(default = "default_forward_edge_report_template")]
    pub forward_edge_report_template: String,
    #[serde(default = "default_forward_edge_state_path")]
    pub forward_edge_state_path: String,
}

impl Default for ResearchOutputConfig {
    fn default() -> Self {
        Self {
            artifacts_dir: default_research_artifacts_dir(),
            alpha_context_edge_report_template: default_alpha_context_edge_report_template(),
            microstructure_edge_report_template: default_microstructure_edge_report_template(),
            three_state_backtest_report_template: default_three_state_backtest_report_template(),
            forward_edge_report_template: default_forward_edge_report_template(),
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
            markout_horizons_secs: default_microstructure_markout_horizons_secs(),
            max_markout_lag_ms: default_max_markout_lag_ms(),
            pending_checkpoint_interval_secs: default_pending_markout_checkpoint_interval_secs(),
            pending_checkpoint_max_mutations: default_pending_markout_checkpoint_max_mutations(),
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
    #[serde(default = "default_frozen_candidate_horizon_sec")]
    pub horizon_sec: u64,
    #[serde(default = "default_frozen_candidate_payout_r")]
    pub payout_r: f64,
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

fn default_depth_behavior_window_secs() -> Vec<u64> {
    vec![1, 5, 30, 60]
}

fn default_depth_delta_tape_max_bytes() -> u64 {
    default_storage_max_file_bytes()
}

fn default_depth_delta_tape_max_archives() -> usize {
    default_storage_max_archives()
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

fn default_frozen_candidate_horizon_sec() -> u64 {
    600
}

fn default_frozen_candidate_payout_r() -> f64 {
    0.8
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

fn default_risk_report_payout_r() -> f64 {
    0.8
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

fn default_three_state_backtest_report_template() -> String {
    "artifacts/research_runs/three_state_backtest_{timestamp}.json.gz".into()
}

fn default_forward_edge_report_template() -> String {
    "artifacts/research_runs/microstructure_edge_forward_{window_start}_{window_end}.json".into()
}

fn default_forward_edge_state_path() -> String {
    "artifacts/research_runs/microstructure_edge_forward.state".into()
}
