use serde::{Deserialize, Serialize};

use super::research::default_max_markout_lag_ms;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum PolymarketSignalDirection {
    Long,
    Short,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum PolymarketContractKind {
    #[default]
    Unknown,
    Directional,
    TerminalAbove,
    TerminalBelow,
    Touch,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct PolymarketAssetConfig {
    pub asset_id: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub market_key: String,
    #[serde(default)]
    pub question: String,
    #[serde(default)]
    pub outcome_label: String,
    #[serde(default)]
    pub contract_kind: PolymarketContractKind,
    #[serde(default)]
    pub target_price: Option<f64>,
    #[serde(default)]
    pub supports_direction: Option<PolymarketSignalDirection>,
    #[serde(default)]
    pub contract_horizon_secs: Option<u64>,
    #[serde(default)]
    pub contract_start_time_ms: Option<i64>,
    #[serde(default)]
    pub contract_end_time_ms: Option<i64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct PolymarketAutoMarketConfig {
    pub event_slug_prefix: String,
    pub contract_horizon_secs: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PolymarketConfig {
    #[serde(default = "default_polymarket_websocket_url")]
    pub websocket_url: String,
    #[serde(default)]
    pub assets: Vec<PolymarketAssetConfig>,
    #[serde(default)]
    pub auto_markets: Vec<PolymarketAutoMarketConfig>,
    #[serde(default = "default_polymarket_target_discovery_enabled")]
    pub target_discovery_enabled: bool,
    #[serde(default = "default_polymarket_target_search_query")]
    pub target_search_query: String,
    #[serde(default = "default_polymarket_target_discovery_limit")]
    pub target_discovery_limit: usize,
    #[serde(default = "default_polymarket_target_max_expiry_secs")]
    pub target_max_expiry_secs: u64,
    #[serde(default = "default_polymarket_gamma_api_url")]
    pub gamma_api_url: String,
    #[serde(default = "default_polymarket_clob_api_url")]
    pub clob_api_url: String,
    #[serde(default = "default_polymarket_resolved_assets_path")]
    pub resolved_assets_path: String,
    #[serde(default = "default_polymarket_discovery_refresh_secs")]
    pub discovery_refresh_secs: u64,
    #[serde(default = "default_polymarket_discovery_rollover_refresh_secs")]
    pub discovery_rollover_refresh_secs: u64,
    #[serde(default = "default_polymarket_discovery_rollover_lead_secs")]
    pub discovery_rollover_lead_secs: u64,
    #[serde(default = "default_polymarket_discovery_rollover_grace_secs")]
    pub discovery_rollover_grace_secs: u64,
    #[serde(default = "default_polymarket_latest_snapshot_interval_ms")]
    pub latest_snapshot_interval_ms: u64,
    #[serde(default = "default_polymarket_max_event_lag_ms")]
    pub max_event_lag_ms: u64,
    #[serde(default = "default_polymarket_rest_midpoint_interval_ms")]
    pub rest_midpoint_interval_ms: u64,
    #[serde(default = "default_polymarket_rest_timeout_ms")]
    pub rest_timeout_ms: u64,
    #[serde(default = "default_polymarket_rest_batch_initial_size")]
    pub rest_batch_initial_size: usize,
    #[serde(default = "default_polymarket_rest_batch_min_size")]
    pub rest_batch_min_size: usize,
    #[serde(default = "default_polymarket_rest_batch_max_size")]
    pub rest_batch_max_size: usize,
    #[serde(default = "default_polymarket_rest_max_concurrency")]
    pub rest_max_concurrency: usize,
    #[serde(default = "default_polymarket_rest_next_interval_ms")]
    pub rest_next_interval_ms: u64,
    #[serde(default = "default_polymarket_rest_target_interval_ms")]
    pub rest_target_interval_ms: u64,
    #[serde(default = "default_polymarket_rest_ws_fresh_ms")]
    pub rest_ws_fresh_ms: u64,
    #[serde(default = "default_polymarket_rest_degraded_latency_ms")]
    pub rest_degraded_latency_ms: u64,
    #[serde(default = "default_polymarket_rest_recovery_successes")]
    pub rest_recovery_successes: u64,
    #[serde(default = "default_polymarket_output_csv_path")]
    pub output_csv_path: String,
    #[serde(default = "default_polymarket_latest_quotes_path")]
    pub latest_quotes_path: String,
    #[serde(default = "default_polymarket_research_context_csv_path")]
    pub research_context_csv_path: String,
    #[serde(default = "default_polymarket_max_research_quote_age_ms")]
    pub max_research_quote_age_ms: i64,
    #[serde(default = "default_polymarket_high_probability_threshold")]
    pub high_probability_threshold: f64,
    #[serde(default = "default_polymarket_research_join_enabled")]
    pub research_join_enabled: bool,
    #[serde(default)]
    pub record_depth_levels: bool,
    #[serde(default = "default_polymarket_idle_timeout_ms")]
    pub idle_timeout_ms: u64,
    #[serde(default = "default_polymarket_reconnect_initial_secs")]
    pub reconnect_initial_secs: u64,
    #[serde(default = "default_polymarket_reconnect_max_secs")]
    pub reconnect_max_secs: u64,
}

impl Default for PolymarketConfig {
    fn default() -> Self {
        Self {
            websocket_url: default_polymarket_websocket_url(),
            assets: Vec::new(),
            auto_markets: Vec::new(),
            target_discovery_enabled: default_polymarket_target_discovery_enabled(),
            target_search_query: default_polymarket_target_search_query(),
            target_discovery_limit: default_polymarket_target_discovery_limit(),
            target_max_expiry_secs: default_polymarket_target_max_expiry_secs(),
            gamma_api_url: default_polymarket_gamma_api_url(),
            clob_api_url: default_polymarket_clob_api_url(),
            resolved_assets_path: default_polymarket_resolved_assets_path(),
            discovery_refresh_secs: default_polymarket_discovery_refresh_secs(),
            discovery_rollover_refresh_secs: default_polymarket_discovery_rollover_refresh_secs(),
            discovery_rollover_lead_secs: default_polymarket_discovery_rollover_lead_secs(),
            discovery_rollover_grace_secs: default_polymarket_discovery_rollover_grace_secs(),
            latest_snapshot_interval_ms: default_polymarket_latest_snapshot_interval_ms(),
            max_event_lag_ms: default_polymarket_max_event_lag_ms(),
            rest_midpoint_interval_ms: default_polymarket_rest_midpoint_interval_ms(),
            rest_timeout_ms: default_polymarket_rest_timeout_ms(),
            rest_batch_initial_size: default_polymarket_rest_batch_initial_size(),
            rest_batch_min_size: default_polymarket_rest_batch_min_size(),
            rest_batch_max_size: default_polymarket_rest_batch_max_size(),
            rest_max_concurrency: default_polymarket_rest_max_concurrency(),
            rest_next_interval_ms: default_polymarket_rest_next_interval_ms(),
            rest_target_interval_ms: default_polymarket_rest_target_interval_ms(),
            rest_ws_fresh_ms: default_polymarket_rest_ws_fresh_ms(),
            rest_degraded_latency_ms: default_polymarket_rest_degraded_latency_ms(),
            rest_recovery_successes: default_polymarket_rest_recovery_successes(),
            output_csv_path: default_polymarket_output_csv_path(),
            latest_quotes_path: default_polymarket_latest_quotes_path(),
            research_context_csv_path: default_polymarket_research_context_csv_path(),
            max_research_quote_age_ms: default_polymarket_max_research_quote_age_ms(),
            high_probability_threshold: default_polymarket_high_probability_threshold(),
            research_join_enabled: true,
            record_depth_levels: false,
            idle_timeout_ms: default_polymarket_idle_timeout_ms(),
            reconnect_initial_secs: default_polymarket_reconnect_initial_secs(),
            reconnect_max_secs: default_polymarket_reconnect_max_secs(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CrossMarketProbabilityConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub live_enabled: bool,
    #[serde(default = "default_cross_market_horizon_secs")]
    pub horizon_secs: u64,
    #[serde(default = "default_cross_market_signals_csv_path")]
    pub signals_csv_path: String,
    #[serde(default = "default_cross_market_pending_path")]
    pub pending_path: String,
    #[serde(default)]
    pub seed_fair_from_alpha_history: bool,
    #[serde(default = "default_cross_market_min_samples")]
    pub min_fair_independent_samples: usize,
    #[serde(default = "default_cross_market_min_samples")]
    pub min_consensus_independent_samples: usize,
    #[serde(default = "default_cross_market_prior_strength")]
    pub fair_prior_strength: f64,
    #[serde(default = "default_cross_market_prior_strength")]
    pub consensus_prior_strength: f64,
    #[serde(default = "default_cross_market_probability_bin_width")]
    pub probability_bin_width: f64,
    #[serde(default = "default_cross_market_min_fair_probability")]
    pub min_fair_probability: f64,
    #[serde(default = "default_cross_market_min_edge")]
    pub min_edge: f64,
    #[serde(default = "default_cross_market_min_expectancy_r")]
    pub min_expectancy_r: f64,
    #[serde(default = "default_cross_market_extreme_probability")]
    pub extreme_probability: f64,
    #[serde(default = "default_polymarket_max_research_quote_age_ms")]
    pub max_quote_age_ms: i64,
    #[serde(default = "default_cross_market_max_spread")]
    pub max_spread: f64,
    #[serde(default = "default_max_markout_lag_ms")]
    pub max_markout_lag_ms: i64,
}

impl Default for CrossMarketProbabilityConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            live_enabled: false,
            horizon_secs: default_cross_market_horizon_secs(),
            signals_csv_path: default_cross_market_signals_csv_path(),
            pending_path: default_cross_market_pending_path(),
            seed_fair_from_alpha_history: false,
            min_fair_independent_samples: default_cross_market_min_samples(),
            min_consensus_independent_samples: default_cross_market_min_samples(),
            fair_prior_strength: default_cross_market_prior_strength(),
            consensus_prior_strength: default_cross_market_prior_strength(),
            probability_bin_width: default_cross_market_probability_bin_width(),
            min_fair_probability: default_cross_market_min_fair_probability(),
            min_edge: default_cross_market_min_edge(),
            min_expectancy_r: default_cross_market_min_expectancy_r(),
            extreme_probability: default_cross_market_extreme_probability(),
            max_quote_age_ms: default_polymarket_max_research_quote_age_ms(),
            max_spread: default_cross_market_max_spread(),
            max_markout_lag_ms: default_max_markout_lag_ms(),
        }
    }
}

fn default_true() -> bool {
    true
}

fn default_cross_market_horizon_secs() -> u64 {
    600
}

fn default_cross_market_signals_csv_path() -> String {
    "logs/cross_market_probability_signals_v1.csv".into()
}

fn default_cross_market_pending_path() -> String {
    "logs/cross_market_probability_pending_v1.json".into()
}

fn default_cross_market_min_samples() -> usize {
    80
}

fn default_cross_market_prior_strength() -> f64 {
    12.0
}

fn default_cross_market_probability_bin_width() -> f64 {
    0.10
}

fn default_cross_market_min_fair_probability() -> f64 {
    0.60
}

fn default_cross_market_min_edge() -> f64 {
    0.05
}

fn default_cross_market_min_expectancy_r() -> f64 {
    0.08
}

fn default_cross_market_extreme_probability() -> f64 {
    0.95
}

fn default_cross_market_max_spread() -> f64 {
    0.05
}

fn default_polymarket_websocket_url() -> String {
    "wss://ws-subscriptions-clob.polymarket.com/ws/market".into()
}

fn default_polymarket_gamma_api_url() -> String {
    "https://gamma-api.polymarket.com".into()
}

fn default_polymarket_target_discovery_enabled() -> bool {
    true
}

fn default_polymarket_target_search_query() -> String {
    "Bitcoin".into()
}

fn default_polymarket_target_discovery_limit() -> usize {
    16
}

fn default_polymarket_target_max_expiry_secs() -> u64 {
    86_400
}

fn default_polymarket_clob_api_url() -> String {
    "https://clob.polymarket.com".into()
}

fn default_polymarket_resolved_assets_path() -> String {
    "logs/polymarket_resolved_assets_v1.json".into()
}

fn default_polymarket_discovery_refresh_secs() -> u64 {
    60
}

fn default_polymarket_discovery_rollover_refresh_secs() -> u64 {
    5
}

fn default_polymarket_discovery_rollover_lead_secs() -> u64 {
    45
}

fn default_polymarket_discovery_rollover_grace_secs() -> u64 {
    30
}

fn default_polymarket_latest_snapshot_interval_ms() -> u64 {
    250
}

fn default_polymarket_max_event_lag_ms() -> u64 {
    5_000
}

fn default_polymarket_rest_midpoint_interval_ms() -> u64 {
    1_000
}

fn default_polymarket_rest_timeout_ms() -> u64 {
    3_000
}

fn default_polymarket_rest_batch_initial_size() -> usize {
    8
}

fn default_polymarket_rest_batch_min_size() -> usize {
    4
}

fn default_polymarket_rest_batch_max_size() -> usize {
    12
}

fn default_polymarket_rest_max_concurrency() -> usize {
    2
}

fn default_polymarket_rest_next_interval_ms() -> u64 {
    3_000
}

fn default_polymarket_rest_target_interval_ms() -> u64 {
    7_500
}

fn default_polymarket_rest_ws_fresh_ms() -> u64 {
    1_500
}

fn default_polymarket_rest_degraded_latency_ms() -> u64 {
    2_000
}

fn default_polymarket_rest_recovery_successes() -> u64 {
    5
}

fn default_polymarket_output_csv_path() -> String {
    "logs/polymarket_probability_tape_v1.csv".into()
}

fn default_polymarket_latest_quotes_path() -> String {
    "logs/polymarket_latest_quotes_v2.json".into()
}

fn default_polymarket_research_context_csv_path() -> String {
    "logs/polymarket_research_context_v2.csv".into()
}

fn default_polymarket_max_research_quote_age_ms() -> i64 {
    2_000
}

fn default_polymarket_high_probability_threshold() -> f64 {
    0.65
}

fn default_polymarket_research_join_enabled() -> bool {
    true
}

fn default_polymarket_idle_timeout_ms() -> u64 {
    30_000
}

fn default_polymarket_reconnect_initial_secs() -> u64 {
    1
}

fn default_polymarket_reconnect_max_secs() -> u64 {
    30
}
