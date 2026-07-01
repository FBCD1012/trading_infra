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
    pub liquidity: LiquidityConfig,
    pub health: HealthConfig,
    pub alert: AlertConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlphaConfig {
    #[serde(default = "default_alpha_evaluation_interval_ms")]
    pub evaluation_interval_ms: u64,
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
    #[serde(default = "default_alpha_paper_settlement_csv_path")]
    pub alpha_paper_settlement_csv_path: String,
    #[serde(default = "default_alpha_event_liquidity_tape_csv_path")]
    pub alpha_event_liquidity_tape_csv_path: String,
    #[serde(default = "default_alpha_event_liquidity_summary_csv_path")]
    pub alpha_event_liquidity_summary_csv_path: String,
}

fn default_liquidity_readiness_log_path() -> String {
    "logs/liquidity_readiness.jsonl".into()
}

fn default_alpha_shadow_log_path() -> String {
    "logs/alpha_shadow.jsonl".into()
}

fn default_alpha_paper_settlement_csv_path() -> String {
    "logs/alpha_paper_settlements.csv".into()
}

fn default_alpha_event_liquidity_tape_csv_path() -> String {
    "logs/alpha_event_liquidity_tape.csv".into()
}

fn default_alpha_event_liquidity_summary_csv_path() -> String {
    "logs/alpha_event_liquidity_summary.csv".into()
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
                alpha_paper_settlement_csv_path: default_alpha_paper_settlement_csv_path(),
                alpha_event_liquidity_tape_csv_path: default_alpha_event_liquidity_tape_csv_path(),
                alpha_event_liquidity_summary_csv_path:
                    default_alpha_event_liquidity_summary_csv_path(),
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
        assert!(default_config.alpha.live.is_empty());
        assert!(default_config.alpha.paper.is_empty());
        assert!(default_config.alpha.research.is_empty());
        assert!(default_config.alpha.active_enabled().is_empty());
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
            default_config.alert.alpha_event_liquidity_tape_csv_path,
            "logs/alpha_event_liquidity_tape.csv"
        );
        assert_eq!(
            default_config.alert.alpha_event_liquidity_summary_csv_path,
            "logs/alpha_event_liquidity_summary.csv"
        );

        let sample_config = Config::load("config.yaml").expect("config.yaml should load");
        assert_eq!(
            sample_config.alert.alpha_event_liquidity_tape_csv_path,
            "logs/alpha_event_liquidity_tape.csv"
        );
        assert_eq!(
            sample_config.alert.alpha_event_liquidity_summary_csv_path,
            "logs/alpha_event_liquidity_summary.csv"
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
