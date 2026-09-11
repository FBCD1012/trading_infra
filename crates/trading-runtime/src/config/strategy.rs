use std::{collections::BTreeMap, str::FromStr};

use serde::{Deserialize, Serialize};
use trading_core::alpha_rule::AlphaRuleId;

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AlphaRuleStage {
    Live,
    Paper,
    Research,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AlphaRuleOverrideConfig {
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
        if AlphaRuleId::from_str(label).is_ok_and(AlphaRuleId::is_retired) {
            return None;
        }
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

    pub fn stage_for_rule_id(&self, rule_id: AlphaRuleId) -> Option<AlphaRuleStage> {
        self.stage_for_label(rule_id.label())
    }

    fn has_explicit_layers(&self) -> bool {
        !self.live.is_empty() || !self.paper.is_empty() || !self.research.is_empty()
    }

    pub fn rule_overrides_by_id(&self) -> BTreeMap<AlphaRuleId, AlphaRuleOverrideConfig> {
        self.rules
            .iter()
            .filter_map(|(label, config)| {
                AlphaRuleId::from_str(label)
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
    #[serde(default)]
    pub binance_proxy_url: Option<String>,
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
    #[serde(default = "default_agg_trade_rest_fallback_stale_ms")]
    pub agg_trade_rest_fallback_stale_ms: u64,
    #[serde(default = "default_liquidation_ws_idle_timeout_ms")]
    pub liquidation_ws_idle_timeout_ms: u64,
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
    #[serde(default)]
    pub path_risk_v2_feature_tape_enabled: bool,
    #[serde(default = "default_path_risk_v2_feature_tape_csv_path")]
    pub path_risk_v2_feature_tape_csv_path: String,
    #[serde(default = "default_path_risk_v2_feature_tape_state_path")]
    pub path_risk_v2_feature_tape_state_path: String,
    #[serde(default = "default_path_risk_v2_settlement_tape_csv_path")]
    pub path_risk_v2_settlement_tape_csv_path: String,
    #[serde(default = "default_path_risk_v2_max_observation_age_ms")]
    pub path_risk_v2_max_observation_age_ms: i64,
    #[serde(default = "default_path_risk_v2_settlement_grace_ms")]
    pub path_risk_v2_settlement_grace_ms: i64,
}

fn dedup_alpha_labels(labels: Vec<String>) -> Vec<String> {
    let mut deduped = Vec::new();
    for label in labels {
        if AlphaRuleId::from_str(&label).is_ok_and(AlphaRuleId::is_retired) {
            continue;
        }
        if !deduped.iter().any(|existing| existing == &label) {
            deduped.push(label);
        }
    }
    deduped
}

pub(super) fn default_observation_latch_secs() -> i64 {
    0
}

pub(super) fn default_observation_poll_interval_ms() -> u64 {
    500
}

pub(super) fn default_path_risk_v2_feature_tape_csv_path() -> String {
    "logs/path_risk_v2_feature_tape_v1.csv".to_string()
}

pub(super) fn default_path_risk_v2_feature_tape_state_path() -> String {
    "logs/path_risk_v2_feature_tape_state_v1.json".to_string()
}

pub(super) fn default_path_risk_v2_settlement_tape_csv_path() -> String {
    "logs/path_risk_v2_settlement_tape_v1.csv".to_string()
}

pub(super) fn default_path_risk_v2_max_observation_age_ms() -> i64 {
    2_000
}

pub(super) fn default_path_risk_v2_settlement_grace_ms() -> i64 {
    5_000
}

pub(super) fn default_wall_state_save_interval_secs() -> u64 {
    30
}

pub(super) fn default_book_ticker_rest_fallback_timeout_ms() -> u64 {
    3_000
}

pub(super) fn default_agg_trade_rest_fallback_timeout_ms() -> u64 {
    3_000
}

pub(super) fn default_agg_trade_rest_fallback_stale_ms() -> u64 {
    2_000
}

pub(super) fn default_agg_trade_ws_idle_timeout_ms() -> u64 {
    30_000
}

pub(super) fn default_liquidation_ws_idle_timeout_ms() -> u64 {
    600_000
}

pub(super) fn default_depth_ws_idle_timeout_ms() -> u64 {
    30_000
}

pub(super) fn default_book_ticker_ws_idle_timeout_ms() -> u64 {
    30_000
}

pub(super) fn default_oi_refresh_interval_secs() -> u64 {
    60
}

pub(super) fn default_oi_refresh_timeout_ms() -> u64 {
    8_000
}

pub(super) fn default_oi_refresh_retry_delays_ms() -> Vec<u64> {
    vec![1_000, 2_000, 5_000]
}
