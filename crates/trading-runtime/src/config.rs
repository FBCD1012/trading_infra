use std::{fs, path::Path};

use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};

mod alert;
mod crowd_entry;
mod market_tape;
mod polymarket;
mod research;
mod settlement;
mod strategy;
mod wall_v2;

pub use alert::{AlertConfig, HealthConfig};
pub use crowd_entry::{CrowdEntryForecastConfig, CrowdEntryJointPathMode};
pub use market_tape::MarketTapeConfig;
pub use polymarket::{
    CrossMarketProbabilityConfig, PolymarketAssetConfig, PolymarketAutoMarketConfig,
    PolymarketConfig, PolymarketContractKind, PolymarketSignalDirection,
};
pub use research::{
    CrossMarketFusionGovernanceConfig, DailyReportConfig, FrozenMicrostructureCandidateConfig,
    GovernanceConfig, MicrostructureFreezeConfig, MicrostructureFreezeRejectionConfig,
    MicrostructureFreezeThresholdConfig, MicrostructureSampleConfig, PolyTwoLegResearchConfig,
    ReplayConfig, ResearchOutputConfig, RiskReportingConfig, SloConfig, StorageConfig,
    TenMinuteCandidateMiningConfig, TenMinuteCandidateRejectionConfig,
    TenMinuteCandidateThresholdConfig, TenMinuteM0ProbabilityConfig,
    TenMinutePricingResearchConfig,
};
pub use settlement::{SettlementConfig, SettlementLane, SettlementLaneModes};
pub use strategy::{
    AlphaConfig, AlphaRuleOverrideConfig, AlphaRuleStage, AtrConfig, CandleQualityConfig,
    EmaConfig, EventWindowConfig, FakeoutConfig, KlineStructureConfig, LiquidityConfig,
    LookbackConfig, OiConfig,
};
pub use wall_v2::WallV2Config;

use alert::{
    default_alpha_context_markouts_csv_path, default_alpha_event_liquidity_summary_csv_path,
    default_alpha_event_liquidity_tape_csv_path, default_alpha_paper_settlement_csv_path,
    default_alpha_shadow_log_path, default_depth_behavior_windows_csv_path,
    default_depth_delta_tape_csv_path, default_liquidity_readiness_log_path,
    default_microstructure_markouts_csv_path, default_microstructure_state_samples_csv_path,
    default_microstructure_time_windows_csv_path, default_shadow_queue_orders_csv_path,
};
use strategy::{
    default_agg_trade_rest_fallback_stale_ms, default_agg_trade_rest_fallback_timeout_ms,
    default_agg_trade_ws_idle_timeout_ms, default_book_ticker_rest_fallback_timeout_ms,
    default_book_ticker_ws_idle_timeout_ms, default_depth_ws_idle_timeout_ms,
    default_liquidation_ws_idle_timeout_ms, default_observation_latch_secs,
    default_observation_poll_interval_ms, default_oi_refresh_interval_secs,
    default_oi_refresh_retry_delays_ms, default_oi_refresh_timeout_ms,
    default_path_risk_v2_feature_tape_csv_path, default_path_risk_v2_feature_tape_state_path,
    default_path_risk_v2_max_observation_age_ms, default_path_risk_v2_settlement_grace_ms,
    default_path_risk_v2_settlement_tape_csv_path, default_wall_state_save_interval_secs,
};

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
    pub polymarket: PolymarketConfig,
    #[serde(default)]
    pub cross_market_probability: CrossMarketProbabilityConfig,
    #[serde(default)]
    pub storage: StorageConfig,
    #[serde(default)]
    pub microstructure_samples: MicrostructureSampleConfig,
    #[serde(default)]
    pub ten_minute_pricing: TenMinutePricingResearchConfig,
    #[serde(default)]
    pub ten_minute_m0_probability: TenMinuteM0ProbabilityConfig,
    #[serde(default)]
    pub poly_two_leg_research: PolyTwoLegResearchConfig,
    #[serde(default)]
    pub ten_minute_candidate_mining: TenMinuteCandidateMiningConfig,
    #[serde(default)]
    pub microstructure_freeze: MicrostructureFreezeConfig,
    #[serde(default)]
    pub settlement: SettlementConfig,
    #[serde(default)]
    pub crowd_entry_forecast: CrowdEntryForecastConfig,
    #[serde(default)]
    pub wall_v2: WallV2Config,
    #[serde(default)]
    pub market_tape: MarketTapeConfig,
    pub liquidity: LiquidityConfig,
    pub health: HealthConfig,
    pub alert: AlertConfig,
}

impl Config {
    pub fn load(path: impl AsRef<Path>) -> anyhow::Result<Self> {
        let path = path.as_ref();
        let raw = fs::read_to_string(path)
            .with_context(|| format!("failed to read config at {}", path.display()))?;
        let config: Self = serde_yaml::from_str(&raw)
            .with_context(|| format!("failed to parse config at {}", path.display()))?;
        config
            .validate()
            .with_context(|| format!("invalid configuration at {}", path.display()))?;
        Ok(config)
    }

    pub fn validate(&self) -> anyhow::Result<()> {
        ensure!(
            !self.futures_pair.trim().is_empty(),
            "futures_pair is empty"
        );
        ensure!(
            !self.futures_contract_type.trim().is_empty(),
            "futures_contract_type is empty"
        );
        ensure!(!self.spot_symbol.trim().is_empty(), "spot_symbol is empty");
        ensure!(
            !self.scan_minutes.is_empty(),
            "scan_minutes must not be empty"
        );
        ensure!(
            self.scan_minutes
                .iter()
                .all(|minute| *minute <= self.event_window.no_trade_after_minute),
            "scan_minutes contains a value after event_window.no_trade_after_minute"
        );
        ensure!(
            self.lookback.kline_1m > 0
                && self.lookback.kline_5m > 0
                && self.lookback.kline_15m > 0
                && self.lookback.spot_1m > 0
                && self.lookback.oi_5m > 0,
            "all lookback lengths must be positive"
        );
        ensure!(
            self.alpha.evaluation_interval_ms > 0,
            "alpha.evaluation_interval_ms must be positive"
        );

        let stages = [
            ("live", self.alpha.live.as_slice()),
            ("paper", self.alpha.paper.as_slice()),
            ("research", self.alpha.research.as_slice()),
        ];
        for (stage, labels) in stages {
            ensure!(
                labels.iter().all(|label| !label.trim().is_empty()),
                "Alpha {stage} contains an empty rule label"
            );
            for (other_stage, other_labels) in stages {
                if stage >= other_stage {
                    continue;
                }
                if let Some(label) = labels.iter().find(|label| other_labels.contains(label)) {
                    anyhow::bail!(
                        "Alpha rule `{label}` is assigned to multiple Alpha stages ({stage}, {other_stage})"
                    );
                }
            }
        }

        ensure!(
            self.storage.max_file_bytes > 0
                && self.storage.max_archives > 0
                && self.storage.research_budget_bytes > 0,
            "storage limits must be positive"
        );
        ensure!(
            self.microstructure_samples.depth_compact_retention_days > 0,
            "microstructure_samples.depth_compact_retention_days must be positive"
        );
        if self.microstructure_samples.depth_compact_archive_enabled {
            ensure!(
                !self
                    .microstructure_samples
                    .depth_compact_archive_root
                    .trim()
                    .is_empty(),
                "microstructure_samples.depth_compact_archive_root is empty"
            );
        }
        ensure!(
            !self.settlement.database_path.trim().is_empty(),
            "settlement.database_path is empty"
        );
        ensure!(
            self.settlement.retention_days > 0,
            "settlement.retention_days must be positive"
        );
        ensure!(
            self.settlement.retention_days <= (i64::MAX as u64) / 86_400_000,
            "settlement.retention_days is too large"
        );
        ensure!(
            self.settlement.maintenance_interval_secs > 0,
            "settlement.maintenance_interval_secs must be positive"
        );
        ensure!(
            self.ten_minute_pricing.source_settlement_retention_hours > 0,
            "ten_minute_pricing.source_settlement_retention_hours must be positive"
        );
        ensure!(
            self.ten_minute_pricing
                .source_settlement_maintenance_interval_secs
                > 0,
            "ten_minute_pricing.source_settlement_maintenance_interval_secs must be positive"
        );
        ensure!(
            (1..=100_000).contains(&self.ten_minute_pricing.source_settlement_cleanup_batch_size),
            "ten_minute_pricing.source_settlement_cleanup_batch_size must be between 1 and 100000"
        );
        ensure!(
            (1..=100_000).contains(&self.settlement.cleanup_batch_size),
            "settlement.cleanup_batch_size must be between 1 and 100000"
        );
        ensure!(
            self.settlement.busy_timeout_ms > 0
                && self.settlement.delivery_retry_base_ms > 0
                && self.settlement.delivery_retry_max_ms >= self.settlement.delivery_retry_base_ms,
            "settlement timeouts and retry limits must be valid positive values"
        );
        ensure!(
            self.liquidity.max_signal_latency_ms > 0
                && self.liquidity.max_orderbook_age_ms > 0
                && self.liquidity.depth_ws_idle_timeout_ms > 0
                && self.liquidity.book_ticker_ws_idle_timeout_ms > 0
                && self.liquidity.agg_trade_ws_idle_timeout_ms > 0
                && self.liquidity.agg_trade_rest_fallback_stale_ms > 0
                && self.liquidity.agg_trade_rest_fallback_stale_ms
                    < self.liquidity.agg_trade_ws_idle_timeout_ms
                && self.liquidity.liquidation_ws_idle_timeout_ms > 0,
            "liquidity latency and idle timeouts must be positive"
        );
        if self.liquidity.path_risk_v2_feature_tape_enabled {
            ensure!(
                self.liquidity.path_risk_v2_max_observation_age_ms > 0
                    && self.liquidity.path_risk_v2_settlement_grace_ms >= 0
                    && !self
                        .liquidity
                        .path_risk_v2_feature_tape_csv_path
                        .trim()
                        .is_empty()
                    && !self
                        .liquidity
                        .path_risk_v2_feature_tape_state_path
                        .trim()
                        .is_empty()
                    && !self
                        .liquidity
                        .path_risk_v2_settlement_tape_csv_path
                        .trim()
                        .is_empty()
                    && self.liquidity.path_risk_v2_feature_tape_csv_path
                        != self.liquidity.path_risk_v2_feature_tape_state_path
                    && self.liquidity.path_risk_v2_feature_tape_csv_path
                        != self.liquidity.path_risk_v2_settlement_tape_csv_path
                    && self.liquidity.path_risk_v2_feature_tape_state_path
                        != self.liquidity.path_risk_v2_settlement_tape_csv_path,
                "liquidity Path Risk V2 feature tape configuration is invalid"
            );
        }
        self.market_tape.validate()?;
        if let Some(proxy_url) = self.liquidity.binance_proxy_url.as_deref() {
            ensure!(
                proxy_url.starts_with("http://") && proxy_url.len() > "http://".len(),
                "liquidity.binance_proxy_url must be an http:// URL for HTTP CONNECT"
            );
        }
        self.wall_v2.validate()?;
        if let Some(proxy_url) = self.polymarket.proxy_url.as_deref() {
            ensure!(
                proxy_url.starts_with("http://") && proxy_url.len() > "http://".len(),
                "polymarket.proxy_url must be an http:// URL for HTTP CONNECT"
            );
        }
        ensure!(
            !self.daily_report.artifacts_dir.trim().is_empty()
                && !self.risk_reporting.artifacts_dir.trim().is_empty(),
            "daily/risk report artifact directories must not be empty"
        );
        ensure!(
            self.daily_report.pending_overdue_minutes >= 0,
            "daily_report.pending_overdue_minutes must be non-negative"
        );
        let m0 = &self.ten_minute_m0_probability;
        ensure!(
            m0.sample_minute == 0,
            "ten_minute_m0_probability.sample_minute must be 0"
        );
        ensure!(
            m0.poly_quote_max_age_ms > 0
                && m0.min_future_events > 0
                && m0.min_future_span_hours > 0
                && m0.min_events_per_session > 0
                && m0.min_events_per_volatility_bucket > 0
                && m0.min_high_confidence_events > 0,
            "ten_minute_m0_probability count, span, and age gates must be positive"
        );
        ensure!(
            m0.max_ece.is_finite() && m0.max_ece > 0.0 && m0.max_ece < 1.0,
            "ten_minute_m0_probability.max_ece must be finite and between 0 and 1"
        );
        ensure!(
            !m0.allow_paper && !m0.allow_live && !m0.auto_register,
            "ten_minute_m0_probability must remain research-only"
        );
        Ok(())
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
            polymarket: PolymarketConfig::default(),
            cross_market_probability: CrossMarketProbabilityConfig::default(),
            storage: StorageConfig::default(),
            microstructure_samples: MicrostructureSampleConfig::default(),
            ten_minute_pricing: TenMinutePricingResearchConfig::default(),
            ten_minute_m0_probability: TenMinuteM0ProbabilityConfig::default(),
            poly_two_leg_research: PolyTwoLegResearchConfig::default(),
            ten_minute_candidate_mining: TenMinuteCandidateMiningConfig::default(),
            microstructure_freeze: MicrostructureFreezeConfig::default(),
            settlement: SettlementConfig::default(),
            crowd_entry_forecast: CrowdEntryForecastConfig::default(),
            wall_v2: WallV2Config::default(),
            market_tape: MarketTapeConfig::default(),
            liquidity: LiquidityConfig {
                binance_proxy_url: None,
                depth_speed: "100ms".into(),
                max_signal_latency_ms: 2_000,
                max_orderbook_age_ms: 5_000,
                enable_book_ticker: true,
                depth_ws_idle_timeout_ms: default_depth_ws_idle_timeout_ms(),
                book_ticker_ws_idle_timeout_ms: default_book_ticker_ws_idle_timeout_ms(),
                agg_trade_ws_idle_timeout_ms: default_agg_trade_ws_idle_timeout_ms(),
                agg_trade_rest_fallback_stale_ms: default_agg_trade_rest_fallback_stale_ms(),
                liquidation_ws_idle_timeout_ms: default_liquidation_ws_idle_timeout_ms(),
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
                path_risk_v2_feature_tape_enabled: false,
                path_risk_v2_feature_tape_csv_path: default_path_risk_v2_feature_tape_csv_path(),
                path_risk_v2_feature_tape_state_path: default_path_risk_v2_feature_tape_state_path(
                ),
                path_risk_v2_settlement_tape_csv_path:
                    default_path_risk_v2_settlement_tape_csv_path(),
                path_risk_v2_max_observation_age_ms: default_path_risk_v2_max_observation_age_ms(),
                path_risk_v2_settlement_grace_ms: default_path_risk_v2_settlement_grace_ms(),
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
mod tests;
