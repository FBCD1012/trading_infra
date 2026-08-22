use serde::{Deserialize, Serialize};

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
#[serde(default)]
pub struct PolymarketConfig {
    pub proxy_url: Option<String>,
    pub websocket_url: String,
    pub assets: Vec<PolymarketAssetConfig>,
    pub auto_markets: Vec<PolymarketAutoMarketConfig>,
    pub target_discovery_enabled: bool,
    pub target_search_query: String,
    pub target_discovery_limit: usize,
    pub target_max_expiry_secs: u64,
    pub gamma_api_url: String,
    pub clob_api_url: String,
    pub resolved_assets_path: String,
    pub discovery_refresh_secs: u64,
    pub discovery_rollover_refresh_secs: u64,
    pub discovery_rollover_lead_secs: u64,
    pub discovery_rollover_grace_secs: u64,
    pub latest_snapshot_interval_ms: u64,
    pub max_event_lag_ms: u64,
    pub rest_midpoint_interval_ms: u64,
    pub rest_timeout_ms: u64,
    pub rest_batch_initial_size: usize,
    pub rest_batch_min_size: usize,
    pub rest_batch_max_size: usize,
    pub rest_max_concurrency: usize,
    pub rest_next_interval_ms: u64,
    pub rest_target_interval_ms: u64,
    pub rest_ws_fresh_ms: u64,
    pub rest_degraded_latency_ms: u64,
    pub rest_recovery_successes: u64,
    pub output_csv_path: String,
    pub latest_quotes_path: String,
    pub research_context_csv_path: String,
    pub max_research_quote_age_ms: i64,
    pub high_probability_threshold: f64,
    pub research_join_enabled: bool,
    pub record_depth_levels: bool,
    pub idle_timeout_ms: u64,
    pub reconnect_initial_secs: u64,
    pub reconnect_max_secs: u64,
}

impl Default for PolymarketConfig {
    fn default() -> Self {
        Self {
            proxy_url: None,
            websocket_url: "wss://ws-subscriptions-clob.polymarket.com/ws/market".into(),
            assets: Vec::new(),
            auto_markets: Vec::new(),
            target_discovery_enabled: true,
            target_search_query: "Bitcoin".into(),
            target_discovery_limit: 16,
            target_max_expiry_secs: 86_400,
            gamma_api_url: "https://gamma-api.polymarket.com".into(),
            clob_api_url: "https://clob.polymarket.com".into(),
            resolved_assets_path: "logs/polymarket_resolved_assets_v1.json".into(),
            discovery_refresh_secs: 60,
            discovery_rollover_refresh_secs: 5,
            discovery_rollover_lead_secs: 45,
            discovery_rollover_grace_secs: 30,
            latest_snapshot_interval_ms: 250,
            max_event_lag_ms: 5_000,
            rest_midpoint_interval_ms: 1_000,
            rest_timeout_ms: 3_000,
            rest_batch_initial_size: 8,
            rest_batch_min_size: 4,
            rest_batch_max_size: 12,
            rest_max_concurrency: 2,
            rest_next_interval_ms: 3_000,
            rest_target_interval_ms: 7_500,
            rest_ws_fresh_ms: 1_500,
            rest_degraded_latency_ms: 2_000,
            rest_recovery_successes: 5,
            output_csv_path: "logs/polymarket_probability_tape_v1.csv".into(),
            latest_quotes_path: "logs/polymarket_latest_quotes_v2.json".into(),
            research_context_csv_path: "logs/polymarket_research_context_v2.csv".into(),
            max_research_quote_age_ms: 2_000,
            high_probability_threshold: 0.65,
            research_join_enabled: true,
            record_depth_levels: false,
            idle_timeout_ms: 30_000,
            reconnect_initial_secs: 1,
            reconnect_max_secs: 30,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct CrossMarketProbabilityConfig {
    pub enabled: bool,
    pub live_enabled: bool,
    pub signals_csv_path: String,
    pub pending_path: String,
    pub seed_fair_from_alpha_history: bool,
    pub min_fair_independent_samples: usize,
    pub min_consensus_independent_samples: usize,
    pub fair_prior_strength: f64,
    pub consensus_prior_strength: f64,
    pub probability_bin_width: f64,
    pub min_fair_probability: f64,
    pub min_edge: f64,
    pub min_expectancy_r: f64,
    pub extreme_probability: f64,
    pub max_quote_age_ms: i64,
    pub max_spread: f64,
    pub max_markout_lag_ms: i64,
}

impl Default for CrossMarketProbabilityConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            live_enabled: false,
            signals_csv_path: "logs/cross_market_probability_signals_v4.csv".into(),
            pending_path: "logs/cross_market_probability_pending_v1.json".into(),
            seed_fair_from_alpha_history: false,
            min_fair_independent_samples: 80,
            min_consensus_independent_samples: 80,
            fair_prior_strength: 12.0,
            consensus_prior_strength: 12.0,
            probability_bin_width: 0.10,
            min_fair_probability: 0.60,
            min_edge: 0.05,
            min_expectancy_r: 0.08,
            extreme_probability: 0.95,
            max_quote_age_ms: 2_000,
            max_spread: 0.05,
            max_markout_lag_ms: 5_000,
        }
    }
}
