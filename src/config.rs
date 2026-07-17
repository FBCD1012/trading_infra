use std::{collections::BTreeMap, fs, path::Path, str::FromStr};

use anyhow::Context;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub futures_pair: String,
    pub futures_contract_type: String,
    pub spot_symbol: String,
    pub dry_run: bool,
    pub scan_minutes: Vec<u32>,
    pub lookback: LookbackConfig,
    pub candle_quality: CandleQualityConfig,
    pub fakeout: FakeoutConfig,
    pub ema: EmaConfig,
    pub atr: AtrConfig,
    pub oi: OiConfig,
    pub event_window: EventWindowConfig,
    pub kline_structure: KlineStructureConfig,
    #[serde(default)]
    pub alpha: AlphaConfig,
    #[serde(default)]
    pub governance: GovernanceConfig,
    #[serde(default)]
    pub replay: ReplayConfig,
    #[serde(default)]
    pub slo: SloConfig,
    #[serde(default)]
    pub risk_reporting: RiskReportingConfig,
    #[serde(default)]
    pub daily_report: DailyReportConfig,
    #[serde(default)]
    pub research_outputs: ResearchOutputConfig,
    #[serde(default)]
    pub storage: StorageConfig,
    #[serde(default)]
    pub microstructure_samples: MicrostructureSampleConfig,
    pub liquidity: LiquidityConfig,
    pub health: HealthConfig,
    pub alert: AlertConfig,
}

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
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlphaConfig {
    #[serde(default = "default_alpha_evaluation_interval_ms")]
    pub evaluation_interval_ms: u64,
    #[serde(default = "default_alpha_registration_warmup_secs")]
    pub registration_warmup_secs: u64,
    #[serde(default = "default_alpha_restore_pending_on_startup")]
    pub restore_pending_on_startup: bool,
    #[serde(default)]
    pub enabled: Vec<String>,
    #[serde(default)]
    pub live: Vec<String>,
    #[serde(default)]
    pub paper: Vec<String>,
    #[serde(default)]
    pub research: Vec<String>,
    #[serde(default)]
    pub rules: BTreeMap<String, AlphaRuleOverrideConfig>,
}

fn default_alpha_evaluation_interval_ms() -> u64 {
    500
}

fn default_alpha_registration_warmup_secs() -> u64 {
    60
}

fn default_alpha_restore_pending_on_startup() -> bool {
    false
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

fn default_max_markout_lag_ms() -> i64 {
    5_000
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AlphaRuleStage {
    Live,
    Paper,
    Research,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AlphaRuleOverrideConfig {
    pub risk_bps: Option<f64>,
    pub max_hold_minutes: Option<usize>,
    pub min_liquidity_score: Option<u32>,
}

impl AlphaConfig {
    pub fn active_enabled(&self) -> Vec<String> {
        self.active_rule_labels()
    }

    pub fn active_rule_labels(&self) -> Vec<String> {
        let mut active = self.live.clone();
        active.extend(self.paper.iter().cloned());
        let active = dedup_alpha_labels(active);
        if !active.is_empty() || self.has_explicit_layers() {
            active
        } else {
            dedup_alpha_labels(self.enabled.clone())
        }
    }

    pub fn research_rule_labels(&self) -> Vec<String> {
        dedup_alpha_labels(self.research.clone())
    }

    pub fn stage_for_label(&self, label: &str) -> Option<AlphaRuleStage> {
        if self.live.iter().any(|rule| rule == label) {
            Some(AlphaRuleStage::Live)
        } else if self.paper.iter().any(|rule| rule == label) {
            Some(AlphaRuleStage::Paper)
        } else if self.research.iter().any(|rule| rule == label) {
            Some(AlphaRuleStage::Research)
        } else if !self.has_explicit_layers() && self.enabled.iter().any(|rule| rule == label) {
            Some(AlphaRuleStage::Live)
        } else {
            None
        }
    }

    pub fn stage_for_rule_id(&self, rule_id: crate::alpha::AlphaRuleId) -> Option<AlphaRuleStage> {
        self.stage_for_label(rule_id.label())
    }

    fn has_explicit_layers(&self) -> bool {
        !self.live.is_empty() || !self.paper.is_empty() || !self.research.is_empty()
    }

    pub fn rule_overrides_by_id(
        &self,
    ) -> BTreeMap<crate::alpha::AlphaRuleId, AlphaRuleOverrideConfig> {
        self.rules
            .iter()
            .filter_map(|(label, config)| {
                crate::alpha::AlphaRuleId::from_str(label)
                    .ok()
                    .map(|rule_id| (rule_id, config.clone()))
            })
            .collect()
    }
}

impl Default for AlphaConfig {
    fn default() -> Self {
        Self {
            evaluation_interval_ms: default_alpha_evaluation_interval_ms(),
            registration_warmup_secs: default_alpha_registration_warmup_secs(),
            restore_pending_on_startup: default_alpha_restore_pending_on_startup(),
            enabled: Vec::new(),
            live: Vec::new(),
            paper: Vec::new(),
            research: Vec::new(),
            rules: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LookbackConfig {
    pub kline_1m: usize,
    pub kline_5m: usize,
    pub kline_15m: usize,
    pub spot_1m: usize,
    pub oi_5m: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CandleQualityConfig {
    pub window: usize,
    pub body_good: f64,
    pub body_bad: f64,
    pub wick_good: f64,
    pub wick_bad: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FakeoutConfig {
    pub range_window: usize,
    pub confirm_bars: usize,
    pub count_window: usize,
    pub rate_good: f64,
    pub rate_bad: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmaConfig {
    pub fast: usize,
    pub slow: usize,
    pub slope_window: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AtrConfig {
    pub period: usize,
    pub spike_window: usize,
    pub warning: f64,
    pub danger: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OiConfig {
    pub change_window: usize,
    pub accel_window: usize,
    pub stale_after_secs: i64,
    #[serde(default = "default_oi_refresh_interval_secs")]
    pub refresh_interval_secs: u64,
    #[serde(default = "default_oi_refresh_timeout_ms")]
    pub refresh_timeout_ms: u64,
    #[serde(default = "default_oi_refresh_retry_delays_ms")]
    pub refresh_retry_delays_ms: Vec<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventWindowConfig {
    pub length: u32,
    pub no_trade_after_minute: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KlineStructureConfig {
    pub window: usize,
    pub probe_bars: usize,
    pub swing_left_right: usize,
    pub min_sweep_bps: f64,
    pub min_quality_for_b: u32,
    pub min_quality_for_a: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LiquidityConfig {
    pub depth_speed: String,
    pub max_signal_latency_ms: i64,
    pub max_orderbook_age_ms: i64,
    pub enable_book_ticker: bool,
    #[serde(default = "default_depth_ws_idle_timeout_ms")]
    pub depth_ws_idle_timeout_ms: u64,
    #[serde(default = "default_book_ticker_ws_idle_timeout_ms")]
    pub book_ticker_ws_idle_timeout_ms: u64,
    #[serde(default = "default_agg_trade_ws_idle_timeout_ms")]
    pub agg_trade_ws_idle_timeout_ms: u64,
    #[serde(default = "default_agg_trade_rest_fallback_timeout_ms")]
    pub agg_trade_rest_fallback_timeout_ms: u64,
    #[serde(default = "default_book_ticker_rest_fallback_timeout_ms")]
    pub book_ticker_rest_fallback_timeout_ms: u64,
    pub event_driven_signals: bool,
    #[serde(default = "default_observation_latch_secs")]
    pub observation_latch_secs: i64,
    #[serde(default = "default_observation_poll_interval_ms")]
    pub observation_poll_interval_ms: u64,
    pub range_window_1m: usize,
    pub swing_left_right: usize,
    pub equal_level_tolerance_bps: f64,
    pub orderbook_bucket_usdt: f64,
    pub wall_search_bps: f64,
    pub wall_median_multiplier: f64,
    pub min_wall_notional_usdt: f64,
    pub top_n_levels: usize,
    pub profile_band_bps: Vec<f64>,
    pub profile_top_n: usize,
    pub wall_state_path: String,
    #[serde(default = "default_wall_state_save_interval_secs")]
    pub wall_state_save_interval_secs: u64,
    pub wall_persistence_reset_gap_secs: i64,
    pub spoof_short_lived_secs: u64,
    pub confirmed_wall_secs: u64,
    pub absorption_trade_window_secs: i64,
    pub wall_refill_ratio_threshold: f64,
    pub wall_near_touch_bps: f64,
    pub wall_quality_min_trade_qty_btc: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HealthConfig {
    pub spot_stale_after_secs: i64,
    pub futures_stale_after_secs: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlertConfig {
    pub decision_log_path: String,
    #[serde(default = "default_liquidity_readiness_log_path")]
    pub liquidity_readiness_log_path: String,
    #[serde(default = "default_alpha_shadow_log_path")]
    pub alpha_shadow_log_path: String,
    #[serde(default = "default_alpha_context_markouts_csv_path")]
    pub alpha_context_markouts_csv_path: String,
    #[serde(default = "default_alpha_paper_settlement_csv_path")]
    pub alpha_paper_settlement_csv_path: String,
    #[serde(default = "default_alpha_event_liquidity_tape_csv_path")]
    pub alpha_event_liquidity_tape_csv_path: String,
    #[serde(default = "default_alpha_event_liquidity_summary_csv_path")]
    pub alpha_event_liquidity_summary_csv_path: String,
    #[serde(default = "default_microstructure_time_windows_csv_path")]
    pub microstructure_time_windows_csv_path: String,
    #[serde(default = "default_depth_delta_tape_csv_path")]
    pub depth_delta_tape_csv_path: String,
    #[serde(default = "default_shadow_queue_orders_csv_path")]
    pub shadow_queue_orders_csv_path: String,
    #[serde(default = "default_microstructure_state_samples_csv_path")]
    pub microstructure_state_samples_csv_path: String,
    #[serde(default = "default_depth_behavior_windows_csv_path")]
    pub depth_behavior_windows_csv_path: String,
    #[serde(default = "default_microstructure_markouts_csv_path")]
    pub microstructure_markouts_csv_path: String,
}

fn default_liquidity_readiness_log_path() -> String {
    "logs/liquidity_readiness.jsonl".into()
}

fn default_alpha_shadow_log_path() -> String {
    "logs/alpha_shadow.jsonl".into()
}

fn default_alpha_context_markouts_csv_path() -> String {
    "logs/alpha_context_markouts_v3.csv".into()
}

fn default_alpha_paper_settlement_csv_path() -> String {
    "logs/alpha_paper_settlements_microstructure_v2.csv".into()
}

fn default_alpha_event_liquidity_tape_csv_path() -> String {
    "logs/alpha_event_liquidity_tape_microstructure_v2.csv".into()
}

fn default_alpha_event_liquidity_summary_csv_path() -> String {
    "logs/alpha_event_liquidity_summary_microstructure_v2.csv".into()
}

fn default_microstructure_time_windows_csv_path() -> String {
    "logs/microstructure_time_windows_v2.csv".into()
}

fn default_depth_delta_tape_csv_path() -> String {
    "logs/depth_delta_tape_v3.csv".into()
}

fn default_shadow_queue_orders_csv_path() -> String {
    "logs/shadow_queue_orders_v3.csv".into()
}

fn default_microstructure_state_samples_csv_path() -> String {
    "logs/microstructure_state_samples_v3.csv".into()
}

fn default_depth_behavior_windows_csv_path() -> String {
    "logs/depth_behavior_windows_v3.csv".into()
}

fn default_microstructure_markouts_csv_path() -> String {
    "logs/microstructure_markouts_v3.csv".into()
}

fn dedup_alpha_labels(labels: Vec<String>) -> Vec<String> {
    let mut deduped = Vec::new();
    for label in labels {
        if !deduped.iter().any(|existing| existing == &label) {
            deduped.push(label);
        }
    }
    deduped
}

fn default_observation_latch_secs() -> i64 {
    0
}

fn default_observation_poll_interval_ms() -> u64 {
    500
}

fn default_wall_state_save_interval_secs() -> u64 {
    30
}

fn default_book_ticker_rest_fallback_timeout_ms() -> u64 {
    3_000
}

fn default_agg_trade_rest_fallback_timeout_ms() -> u64 {
    3_000
}

fn default_agg_trade_ws_idle_timeout_ms() -> u64 {
    30_000
}

fn default_depth_ws_idle_timeout_ms() -> u64 {
    30_000
}

fn default_book_ticker_ws_idle_timeout_ms() -> u64 {
    30_000
}

fn default_oi_refresh_interval_secs() -> u64 {
    60
}

fn default_oi_refresh_timeout_ms() -> u64 {
    2_000
}

fn default_oi_refresh_retry_delays_ms() -> Vec<u64> {
    vec![200, 800]
}

impl Config {
    pub fn load(path: impl AsRef<Path>) -> anyhow::Result<Self> {
        let path = path.as_ref();
        let raw = fs::read_to_string(path)
            .with_context(|| format!("failed to read config at {}", path.display()))?;
        let config = serde_yaml::from_str(&raw)
            .with_context(|| format!("failed to parse config at {}", path.display()))?;
        Ok(config)
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            futures_pair: "BTCUSDT".into(),
            futures_contract_type: "PERPETUAL".into(),
            spot_symbol: "BTCUSDT".into(),
            dry_run: true,
            scan_minutes: vec![0, 3, 5, 8],
            lookback: LookbackConfig {
                kline_1m: 300,
                kline_5m: 100,
                kline_15m: 50,
                spot_1m: 300,
                oi_5m: 300,
            },
            candle_quality: CandleQualityConfig {
                window: 20,
                body_good: 0.55,
                body_bad: 0.35,
                wick_good: 0.45,
                wick_bad: 0.75,
            },
            fakeout: FakeoutConfig {
                range_window: 20,
                confirm_bars: 3,
                count_window: 60,
                rate_good: 0.2,
                rate_bad: 0.5,
            },
            ema: EmaConfig {
                fast: 20,
                slow: 60,
                slope_window: 5,
            },
            atr: AtrConfig {
                period: 14,
                spike_window: 60,
                warning: 1.5,
                danger: 2.0,
            },
            oi: OiConfig {
                change_window: 1,
                accel_window: 2,
                stale_after_secs: 120,
                refresh_interval_secs: default_oi_refresh_interval_secs(),
                refresh_timeout_ms: default_oi_refresh_timeout_ms(),
                refresh_retry_delays_ms: default_oi_refresh_retry_delays_ms(),
            },
            event_window: EventWindowConfig {
                length: 10,
                no_trade_after_minute: 9,
            },
            kline_structure: KlineStructureConfig {
                window: 35,
                probe_bars: 3,
                swing_left_right: 2,
                min_sweep_bps: 3.0,
                min_quality_for_b: 55,
                min_quality_for_a: 70,
            },
            alpha: AlphaConfig::default(),
            governance: GovernanceConfig::default(),
            replay: ReplayConfig::default(),
            slo: SloConfig::default(),
            risk_reporting: RiskReportingConfig::default(),
            daily_report: DailyReportConfig::default(),
            research_outputs: ResearchOutputConfig::default(),
            storage: StorageConfig::default(),
            microstructure_samples: MicrostructureSampleConfig::default(),
            liquidity: LiquidityConfig {
                depth_speed: "100ms".into(),
                max_signal_latency_ms: 2_000,
                max_orderbook_age_ms: 5_000,
                enable_book_ticker: true,
                depth_ws_idle_timeout_ms: default_depth_ws_idle_timeout_ms(),
                book_ticker_ws_idle_timeout_ms: default_book_ticker_ws_idle_timeout_ms(),
                agg_trade_ws_idle_timeout_ms: default_agg_trade_ws_idle_timeout_ms(),
                agg_trade_rest_fallback_timeout_ms: default_agg_trade_rest_fallback_timeout_ms(),
                book_ticker_rest_fallback_timeout_ms: default_book_ticker_rest_fallback_timeout_ms(
                ),
                event_driven_signals: false,
                observation_latch_secs: default_observation_latch_secs(),
                observation_poll_interval_ms: default_observation_poll_interval_ms(),
                range_window_1m: 20,
                swing_left_right: 2,
                equal_level_tolerance_bps: 5.0,
                orderbook_bucket_usdt: 10.0,
                wall_search_bps: 50.0,
                wall_median_multiplier: 4.0,
                min_wall_notional_usdt: 5_000_000.0,
                top_n_levels: 8,
                profile_band_bps: vec![3.0, 5.0, 10.0],
                profile_top_n: 8,
                wall_state_path: "logs/liquidity_wall_state.json".into(),
                wall_state_save_interval_secs: default_wall_state_save_interval_secs(),
                wall_persistence_reset_gap_secs: 30,
                spoof_short_lived_secs: 10,
                confirmed_wall_secs: 30,
                absorption_trade_window_secs: 30,
                wall_refill_ratio_threshold: 0.6,
                wall_near_touch_bps: 5.0,
                wall_quality_min_trade_qty_btc: 5.0,
            },
            health: HealthConfig {
                spot_stale_after_secs: 90,
                futures_stale_after_secs: 90,
            },
            alert: AlertConfig {
                decision_log_path: "logs/decisions.jsonl".into(),
                liquidity_readiness_log_path: default_liquidity_readiness_log_path(),
                alpha_shadow_log_path: default_alpha_shadow_log_path(),
                alpha_context_markouts_csv_path: default_alpha_context_markouts_csv_path(),
                alpha_paper_settlement_csv_path: default_alpha_paper_settlement_csv_path(),
                alpha_event_liquidity_tape_csv_path: default_alpha_event_liquidity_tape_csv_path(),
                alpha_event_liquidity_summary_csv_path:
                    default_alpha_event_liquidity_summary_csv_path(),
                microstructure_time_windows_csv_path: default_microstructure_time_windows_csv_path(
                ),
                depth_delta_tape_csv_path: default_depth_delta_tape_csv_path(),
                shadow_queue_orders_csv_path: default_shadow_queue_orders_csv_path(),
                microstructure_state_samples_csv_path:
                    default_microstructure_state_samples_csv_path(),
                depth_behavior_windows_csv_path: default_depth_behavior_windows_csv_path(),
                microstructure_markouts_csv_path: default_microstructure_markouts_csv_path(),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{AlphaRuleStage, Config};

    #[test]
    fn default_scan_minutes_include_three_minute_checkpoint() {
        assert_eq!(Config::default().scan_minutes, vec![0, 3, 5, 8]);
    }

    #[test]
    fn sample_config_scan_minutes_include_three_minute_checkpoint() {
        let config = Config::load("config.yaml").expect("config.yaml should load");

        assert_eq!(config.scan_minutes, vec![0, 3, 5, 8]);
    }

    #[test]
    fn default_liquidity_latency_thresholds_match_ten_minute_strategy() {
        let default_config = Config::default();
        assert_eq!(default_config.liquidity.max_signal_latency_ms, 2_000);
        assert_eq!(default_config.liquidity.max_orderbook_age_ms, 5_000);

        let sample_config = Config::load("config.yaml").expect("config.yaml should load");
        assert_eq!(sample_config.liquidity.max_signal_latency_ms, 2_000);
        assert_eq!(sample_config.liquidity.max_orderbook_age_ms, 5_000);
    }

    #[test]
    fn book_ticker_rest_fallback_timeout_is_configurable_for_slow_networks() {
        let default_config = Config::default();
        assert_eq!(
            default_config
                .liquidity
                .book_ticker_rest_fallback_timeout_ms,
            3_000
        );
        assert_eq!(
            default_config.liquidity.agg_trade_rest_fallback_timeout_ms,
            3_000
        );

        let sample_config = Config::load("config.yaml").expect("config.yaml should load");
        assert_eq!(
            sample_config.liquidity.book_ticker_rest_fallback_timeout_ms,
            3_000
        );
        assert_eq!(
            sample_config.liquidity.agg_trade_rest_fallback_timeout_ms,
            3_000
        );
    }

    #[test]
    fn wall_state_save_interval_is_throttled_by_default() {
        let default_config = Config::default();
        assert_eq!(default_config.liquidity.wall_state_save_interval_secs, 30);

        let sample_config = Config::load("config.yaml").expect("config.yaml should load");
        assert_eq!(sample_config.liquidity.wall_state_save_interval_secs, 30);
    }

    #[test]
    fn agg_trade_websocket_idle_timeout_is_separate_from_execution_latency_gate() {
        let default_config = Config::default();
        assert_eq!(default_config.liquidity.max_signal_latency_ms, 2_000);
        assert_eq!(
            default_config.liquidity.agg_trade_ws_idle_timeout_ms,
            30_000
        );

        let sample_config = Config::load("config.yaml").expect("config.yaml should load");
        assert_eq!(sample_config.liquidity.max_signal_latency_ms, 2_000);
        assert_eq!(sample_config.liquidity.agg_trade_ws_idle_timeout_ms, 30_000);
    }

    #[test]
    fn liquidity_websocket_idle_timeouts_are_separate_from_execution_latency_gate() {
        let default_config = Config::default();
        assert_eq!(default_config.liquidity.max_signal_latency_ms, 2_000);
        assert_eq!(default_config.liquidity.depth_ws_idle_timeout_ms, 30_000);
        assert_eq!(
            default_config.liquidity.book_ticker_ws_idle_timeout_ms,
            30_000
        );

        let sample_config = Config::load("config.yaml").expect("config.yaml should load");
        assert_eq!(sample_config.liquidity.max_signal_latency_ms, 2_000);
        assert_eq!(sample_config.liquidity.depth_ws_idle_timeout_ms, 30_000);
        assert_eq!(
            sample_config.liquidity.book_ticker_ws_idle_timeout_ms,
            30_000
        );
    }

    #[test]
    fn liquidity_snapshots_are_coalesced_on_refresh_tick_by_default() {
        let default_config = Config::default();
        assert!(!default_config.liquidity.event_driven_signals);

        let sample_config = Config::load("config.yaml").expect("config.yaml should load");
        assert!(!sample_config.liquidity.event_driven_signals);
    }

    #[test]
    fn open_interest_refresh_uses_background_retry_defaults() {
        let default_config = Config::default();
        assert_eq!(default_config.oi.refresh_interval_secs, 60);
        assert_eq!(default_config.oi.refresh_timeout_ms, 2_000);
        assert_eq!(default_config.oi.refresh_retry_delays_ms, vec![200, 800]);

        let sample_config = Config::load("config.yaml").expect("config.yaml should load");
        assert_eq!(sample_config.oi.refresh_interval_secs, 60);
        assert_eq!(sample_config.oi.refresh_timeout_ms, 2_000);
        assert_eq!(sample_config.oi.refresh_retry_delays_ms, vec![200, 800]);
    }

    #[test]
    fn default_kline_structure_matches_35k_plan() {
        let default_config = Config::default();
        assert_eq!(default_config.kline_structure.window, 35);
        assert_eq!(default_config.kline_structure.probe_bars, 3);
        assert_eq!(default_config.kline_structure.swing_left_right, 2);
        assert_eq!(default_config.kline_structure.min_sweep_bps, 3.0);
        assert_eq!(default_config.kline_structure.min_quality_for_b, 55);
        assert_eq!(default_config.kline_structure.min_quality_for_a, 70);

        let sample_config = Config::load("config.yaml").expect("config.yaml should load");
        assert_eq!(sample_config.kline_structure.window, 35);
        assert_eq!(sample_config.kline_structure.probe_bars, 3);
        assert_eq!(sample_config.kline_structure.swing_left_right, 2);
        assert_eq!(sample_config.kline_structure.min_sweep_bps, 3.0);
        assert_eq!(sample_config.kline_structure.min_quality_for_b, 55);
        assert_eq!(sample_config.kline_structure.min_quality_for_a, 70);
    }

    #[test]
    fn default_alpha_config_is_not_a_strategy_switchboard() {
        let default_config = Config::default();

        assert_eq!(default_config.alpha.evaluation_interval_ms, 500);
        assert_eq!(default_config.alpha.registration_warmup_secs, 60);
        assert!(!default_config.alpha.restore_pending_on_startup);
        assert!(default_config.alpha.live.is_empty());
        assert!(default_config.alpha.paper.is_empty());
        assert!(default_config.alpha.research.is_empty());
        assert!(default_config.alpha.active_enabled().is_empty());
    }

    #[test]
    fn governance_replay_slo_and_risk_reporting_have_config_boundaries() {
        let default_config = Config::default();
        assert_eq!(default_config.storage.max_file_bytes, 268_435_456);
        assert_eq!(default_config.storage.max_archives, 4);
        assert_eq!(default_config.storage.research_budget_bytes, 8_589_934_592);
        assert_eq!(
            default_config.governance.state_path,
            "artifacts/governance/alpha_governance_state.json"
        );
        assert_eq!(default_config.governance.min_win_rate, 0.65);
        assert_eq!(default_config.governance.min_split_win_rate, 0.63);
        assert_eq!(default_config.governance.demote_after_failures, 2);
        assert_eq!(default_config.replay.raw_retention_days, 90);
        assert!(default_config.replay.keep_strategy_snapshots_forever);
        assert_eq!(default_config.replay.strategy_snapshot_interval_ms, 500);
        assert_eq!(default_config.slo.artifacts_dir, "artifacts/slo");
        assert_eq!(default_config.slo.latency_warn_ms, 2_000);
        assert_eq!(
            default_config.risk_reporting.artifacts_dir,
            "artifacts/risk_reports"
        );
        assert_eq!(default_config.risk_reporting.payout_r, 0.8);
        assert_eq!(
            default_config.daily_report.artifacts_dir,
            "artifacts/daily_reports"
        );
        assert_eq!(default_config.daily_report.pending_overdue_minutes, 15);
        assert_eq!(
            default_config.research_outputs.artifacts_dir,
            "artifacts/research_runs"
        );
        assert!(
            default_config
                .research_outputs
                .alpha_context_edge_report_template
                .contains("{timestamp}")
        );
        assert!(
            default_config
                .research_outputs
                .forward_edge_report_template
                .contains("{window_start}")
        );

        let sample_config = Config::load("config.yaml").expect("config.yaml should load");
        assert_eq!(sample_config.governance.min_win_rate, 0.65);
        assert_eq!(sample_config.governance.min_split_win_rate, 0.63);
        assert_eq!(sample_config.governance.demote_after_failures, 2);
        assert_eq!(sample_config.replay.raw_retention_days, 90);
        assert!(sample_config.replay.keep_strategy_snapshots_forever);
        assert_eq!(sample_config.slo.latency_warn_ms, 2_000);
        assert_eq!(sample_config.risk_reporting.payout_r, 0.8);
        assert_eq!(
            sample_config.daily_report.artifacts_dir,
            "artifacts/daily_reports"
        );
        assert_eq!(sample_config.daily_report.pending_overdue_minutes, 15);
        assert_eq!(
            sample_config.research_outputs.artifacts_dir,
            "artifacts/research_runs"
        );
        assert_eq!(
            sample_config.research_outputs.forward_edge_state_path,
            "artifacts/research_runs/microstructure_edge_forward.state"
        );
    }

    #[test]
    fn sample_config_controls_alpha_strategy_layers() {
        let live = vec!["R2S-HQ".to_string()];
        let paper = vec![
            "R2S-ST-FAR".to_string(),
            "S2C-SHORT-OI-DEPTH-CVD".to_string(),
        ];
        let research = vec![
            "E3R-LONG".to_string(),
            "E3R-SHORT".to_string(),
            "E3R-LONG-PB-CONFIRM".to_string(),
            "E3R-SHORT-PB-CONFIRM".to_string(),
            "R2L-HQ-PB-DEEP".to_string(),
            "R2L-HQ-PB-DEEP-CONFIRM".to_string(),
            "R2L-ST-FAR".to_string(),
            "R2L-PB-DEEP".to_string(),
            "R2L-HQ-ST-UPPER".to_string(),
            "SSE-LONG-CONT".to_string(),
            "SSE-SHORT-BREAK".to_string(),
        ];
        let sample_config = Config::load("config.yaml").expect("config.yaml should load");
        assert_eq!(sample_config.alpha.evaluation_interval_ms, 500);
        assert_eq!(sample_config.alpha.registration_warmup_secs, 60);
        assert!(!sample_config.alpha.restore_pending_on_startup);
        assert_eq!(sample_config.alpha.live, live);
        assert_eq!(sample_config.alpha.paper, paper);
        assert_eq!(sample_config.alpha.research, research);
        assert_eq!(
            sample_config.alpha.active_enabled(),
            vec![
                "R2S-HQ".to_string(),
                "R2S-ST-FAR".to_string(),
                "S2C-SHORT-OI-DEPTH-CVD".to_string()
            ]
        );
        assert_eq!(
            sample_config.alpha.active_rule_labels(),
            vec![
                "R2S-HQ".to_string(),
                "R2S-ST-FAR".to_string(),
                "S2C-SHORT-OI-DEPTH-CVD".to_string()
            ]
        );
        assert_eq!(
            sample_config.alpha.research_rule_labels(),
            vec![
                "E3R-LONG".to_string(),
                "E3R-SHORT".to_string(),
                "E3R-LONG-PB-CONFIRM".to_string(),
                "E3R-SHORT-PB-CONFIRM".to_string(),
                "R2L-HQ-PB-DEEP".to_string(),
                "R2L-HQ-PB-DEEP-CONFIRM".to_string(),
                "R2L-ST-FAR".to_string(),
                "R2L-PB-DEEP".to_string(),
                "R2L-HQ-ST-UPPER".to_string(),
                "SSE-LONG-CONT".to_string(),
                "SSE-SHORT-BREAK".to_string(),
            ]
        );
        assert_eq!(
            sample_config.alpha.stage_for_label("R2S-HQ"),
            Some(AlphaRuleStage::Live)
        );
        assert_eq!(
            sample_config.alpha.stage_for_label("R2S-ST-FAR"),
            Some(AlphaRuleStage::Paper)
        );
        assert_eq!(
            sample_config
                .alpha
                .stage_for_label("S2C-SHORT-OI-DEPTH-CVD"),
            Some(AlphaRuleStage::Paper)
        );
        assert_eq!(
            sample_config.alpha.stage_for_label("R2L-HQ-PB-DEEP"),
            Some(AlphaRuleStage::Research)
        );
        assert_eq!(sample_config.alpha.stage_for_label("NO-SUCH-RULE"), None);
        let short = sample_config
            .alpha
            .rules
            .get("R2S-HQ")
            .expect("R2S-HQ override");
        assert_eq!(short.risk_bps, Some(8.0));
        assert_eq!(short.max_hold_minutes, Some(10));
        assert_eq!(
            sample_config
                .alpha
                .rules
                .get("R2S-ST-FAR")
                .expect("R2S-ST-FAR override")
                .max_hold_minutes,
            Some(10)
        );
        assert_eq!(
            sample_config
                .alpha
                .rules
                .get("S2C-SHORT-OI-DEPTH-CVD")
                .expect("S2C-SHORT-OI-DEPTH-CVD override")
                .risk_bps,
            Some(20.0)
        );
        assert_eq!(short.min_liquidity_score, Some(60));
    }

    #[test]
    fn alpha_event_liquidity_tape_paths_have_defaults_and_sample_values() {
        let default_config = Config::default();
        assert_eq!(
            default_config.alert.alpha_paper_settlement_csv_path,
            "logs/alpha_paper_settlements_microstructure_v2.csv"
        );
        assert_eq!(
            default_config.alert.alpha_event_liquidity_tape_csv_path,
            "logs/alpha_event_liquidity_tape_microstructure_v2.csv"
        );
        assert_eq!(
            default_config.alert.alpha_event_liquidity_summary_csv_path,
            "logs/alpha_event_liquidity_summary_microstructure_v2.csv"
        );
        assert_eq!(
            default_config.alert.microstructure_time_windows_csv_path,
            "logs/microstructure_time_windows_v2.csv"
        );
        assert_eq!(
            default_config.alert.depth_delta_tape_csv_path,
            "logs/depth_delta_tape_v3.csv"
        );
        assert_eq!(
            default_config.alert.shadow_queue_orders_csv_path,
            "logs/shadow_queue_orders_v3.csv"
        );
        assert_eq!(
            default_config.alert.microstructure_state_samples_csv_path,
            "logs/microstructure_state_samples_v3.csv"
        );
        assert_eq!(
            default_config.alert.depth_behavior_windows_csv_path,
            "logs/depth_behavior_windows_v3.csv"
        );
        assert_eq!(
            default_config.alert.microstructure_markouts_csv_path,
            "logs/microstructure_markouts_v3.csv"
        );
        assert!(default_config.microstructure_samples.enabled);
        assert_eq!(default_config.microstructure_samples.interval_secs, 5);
        assert_eq!(default_config.microstructure_samples.cycle_hours, 5);
        assert_eq!(
            default_config
                .microstructure_samples
                .depth_behavior_window_secs,
            vec![1, 5, 30, 60]
        );
        assert_eq!(
            default_config
                .microstructure_samples
                .depth_delta_tape_max_bytes,
            268_435_456
        );
        assert_eq!(
            default_config
                .microstructure_samples
                .depth_delta_tape_max_archives,
            4
        );
        assert_eq!(
            default_config.microstructure_samples.markout_horizons_secs,
            vec![30, 60, 180, 300, 600]
        );

        let sample_config = Config::load("config.yaml").expect("config.yaml should load");
        assert_eq!(
            sample_config.alert.alpha_paper_settlement_csv_path,
            "logs/alpha_paper_settlements_microstructure_v2.csv"
        );
        assert_eq!(
            sample_config.alert.alpha_event_liquidity_tape_csv_path,
            "logs/alpha_event_liquidity_tape_microstructure_v2.csv"
        );
        assert_eq!(
            sample_config.alert.alpha_event_liquidity_summary_csv_path,
            "logs/alpha_event_liquidity_summary_microstructure_v2.csv"
        );
        assert_eq!(
            sample_config.alert.microstructure_time_windows_csv_path,
            "logs/microstructure_time_windows_v2.csv"
        );
        assert_eq!(
            sample_config.alert.depth_delta_tape_csv_path,
            "logs/depth_delta_tape_v3.csv"
        );
        assert_eq!(
            sample_config.alert.shadow_queue_orders_csv_path,
            "logs/shadow_queue_orders_v3.csv"
        );
        assert_eq!(
            sample_config.alert.microstructure_state_samples_csv_path,
            "logs/microstructure_state_samples_v3.csv"
        );
        assert_eq!(
            sample_config.alert.depth_behavior_windows_csv_path,
            "logs/depth_behavior_windows_v3.csv"
        );
        assert_eq!(
            sample_config.alert.microstructure_markouts_csv_path,
            "logs/microstructure_markouts_v3.csv"
        );
        assert!(sample_config.microstructure_samples.enabled);
        assert_eq!(sample_config.microstructure_samples.interval_secs, 5);
        assert_eq!(sample_config.microstructure_samples.cycle_hours, 5);
        assert_eq!(
            sample_config
                .microstructure_samples
                .depth_behavior_window_secs,
            vec![1, 5, 30, 60]
        );
        assert_eq!(
            sample_config
                .microstructure_samples
                .depth_delta_tape_max_bytes,
            268_435_456
        );
        assert_eq!(
            sample_config
                .microstructure_samples
                .depth_delta_tape_max_archives,
            4
        );
        assert_eq!(
            sample_config.microstructure_samples.markout_horizons_secs,
            vec![30, 60, 180, 300, 600]
        );
    }

    #[test]
    fn alpha_layers_take_precedence_over_legacy_enabled() {
        let mut config = Config::default();
        config.alpha.enabled = vec!["R2L-PB-DEEP".to_string()];
        config.alpha.live = vec!["R2S-HQ".to_string()];
        config.alpha.paper = vec!["R2S-ST-FAR".to_string()];
        config.alpha.research = vec!["E3R-LONG".to_string()];

        assert_eq!(
            config.alpha.active_rule_labels(),
            vec!["R2S-HQ".to_string(), "R2S-ST-FAR".to_string()]
        );
        assert_eq!(
            config.alpha.stage_for_label("R2L-PB-DEEP"),
            None,
            "legacy enabled must not override explicit live/paper/research layers"
        );
    }

    #[test]
    fn legacy_enabled_still_works_when_layers_are_absent() {
        let mut config = Config::default();
        config.alpha.enabled = vec!["R2S-HQ".to_string()];

        assert_eq!(
            config.alpha.active_rule_labels(),
            vec!["R2S-HQ".to_string()]
        );
        assert_eq!(
            config.alpha.stage_for_label("R2S-HQ"),
            Some(AlphaRuleStage::Live)
        );
    }
}
