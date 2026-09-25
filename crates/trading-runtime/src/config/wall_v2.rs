use anyhow::ensure;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WallV2Config {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_cumulative_notional_shares")]
    pub cumulative_notional_shares: Vec<f64>,
    #[serde(default = "default_gap_median_multiplier")]
    pub gap_median_multiplier: f64,
    #[serde(default = "default_gap_quantile")]
    pub gap_quantile: f64,
    #[serde(default = "default_cluster_gap_quantile")]
    pub cluster_gap_quantile: f64,
    #[serde(default = "default_local_peer_levels")]
    pub local_peer_levels: usize,
    #[serde(default = "default_minimum_peer_levels")]
    pub minimum_peer_levels: usize,
    #[serde(default = "default_vacuum_density_recovery_ratio")]
    pub vacuum_density_recovery_ratio: f64,
    #[serde(default = "default_vacuum_max_density_ratio")]
    pub vacuum_max_density_ratio: f64,
    #[serde(default = "default_vacuum_min_span_local_medians")]
    pub vacuum_min_span_local_medians: f64,
    #[serde(default = "default_vacuum_min_persistent_snapshots")]
    pub vacuum_min_persistent_snapshots: u32,
    #[serde(default = "default_minimum_local_median_multiple")]
    pub minimum_local_median_multiple: f64,
    #[serde(default = "default_minimum_side_notional_share")]
    pub minimum_side_notional_share: f64,
    #[serde(default = "default_minimum_notional_usdt")]
    pub minimum_notional_usdt: f64,
    #[serde(default = "default_minimum_candidate_updates")]
    pub minimum_candidate_updates: u32,
    #[serde(default = "default_maximum_candidate_distance_bps")]
    pub maximum_candidate_distance_bps: f64,
    #[serde(default = "default_spoof_max_lifetime_secs")]
    pub spoof_max_lifetime_secs: u64,
    #[serde(default = "default_spoof_withdrawal_ratio")]
    pub spoof_withdrawal_ratio: f64,
    #[serde(default = "default_spoof_approach_ratio")]
    pub spoof_approach_ratio: f64,
    #[serde(default = "default_spoof_max_execution_ratio")]
    pub spoof_max_execution_ratio: f64,
    #[serde(default = "default_execution_ratio")]
    pub execution_ratio: f64,
    #[serde(default = "default_refill_ratio")]
    pub refill_ratio: f64,
    #[serde(default = "default_iceberg_min_cycles")]
    pub iceberg_min_cycles: u32,
    #[serde(default = "default_iceberg_cumulative_execution_ratio")]
    pub iceberg_cumulative_execution_ratio: f64,
    #[serde(default = "default_confirmed_liquidity_secs")]
    pub confirmed_liquidity_secs: u64,
    #[serde(default = "default_attribution_wait_ms")]
    pub attribution_wait_ms: u64,
    #[serde(default = "default_source_freshness_ms")]
    pub source_freshness_ms: u64,
    #[serde(default = "default_freshness_state_retention_ms")]
    pub freshness_state_retention_ms: u64,
    #[serde(default = "default_warmup_secs")]
    pub warmup_secs: u64,
    #[serde(default = "default_topology_interval_ms")]
    pub topology_interval_ms: u64,
    #[serde(default = "default_depth_context_path")]
    pub depth_context_path: String,
    #[serde(default = "default_agg_trade_evidence_path")]
    pub agg_trade_evidence_path: String,
    #[serde(default = "default_permanent_archive_root")]
    pub permanent_archive_root: String,
    #[serde(default = "default_minimum_free_disk_gib")]
    pub minimum_free_disk_gib: u64,
}

impl WallV2Config {
    pub fn validate(&self) -> anyhow::Result<()> {
        ensure!(
            self.vacuum_min_persistent_snapshots > 0,
            "wall_v2.vacuum_min_persistent_snapshots must be positive"
        );
        ensure!(
            self.cumulative_notional_shares.len() >= 2
                && self
                    .cumulative_notional_shares
                    .iter()
                    .all(|share| share.is_finite() && *share > 0.0 && *share <= 1.0)
                && self
                    .cumulative_notional_shares
                    .windows(2)
                    .all(|pair| pair[0] < pair[1])
                && self.cumulative_notional_shares.last() == Some(&1.0),
            "wall_v2.cumulative_notional_shares must be strictly increasing in (0, 1] and end at 1"
        );
        ensure!(
            self.gap_median_multiplier.is_finite() && self.gap_median_multiplier > 1.0,
            "wall_v2.gap_median_multiplier must be finite and greater than 1"
        );
        for (name, value) in [
            ("gap_quantile", self.gap_quantile),
            ("cluster_gap_quantile", self.cluster_gap_quantile),
            (
                "vacuum_density_recovery_ratio",
                self.vacuum_density_recovery_ratio,
            ),
            ("vacuum_max_density_ratio", self.vacuum_max_density_ratio),
            (
                "minimum_side_notional_share",
                self.minimum_side_notional_share,
            ),
            ("spoof_withdrawal_ratio", self.spoof_withdrawal_ratio),
            ("spoof_approach_ratio", self.spoof_approach_ratio),
            ("spoof_max_execution_ratio", self.spoof_max_execution_ratio),
            ("execution_ratio", self.execution_ratio),
            ("refill_ratio", self.refill_ratio),
        ] {
            ensure!(
                value.is_finite() && value > 0.0 && value <= 1.0,
                "wall_v2.{name} must be finite and in (0, 1]"
            );
        }
        ensure!(
            self.vacuum_min_span_local_medians.is_finite()
                && self.vacuum_min_span_local_medians > 1.0,
            "wall_v2.vacuum_min_span_local_medians must be finite and greater than 1"
        );
        ensure!(
            self.local_peer_levels >= self.minimum_peer_levels && self.minimum_peer_levels > 0,
            "wall_v2 local_peer_levels must be at least minimum_peer_levels > 0"
        );
        ensure!(
            self.minimum_local_median_multiple.is_finite()
                && self.minimum_local_median_multiple > 1.0
                && self.minimum_notional_usdt.is_finite()
                && self.minimum_notional_usdt > 0.0
                && self.maximum_candidate_distance_bps.is_finite()
                && self.maximum_candidate_distance_bps > 0.0,
            "wall_v2 candidate size and distance thresholds must be positive"
        );
        ensure!(
            self.minimum_candidate_updates > 0
                && self.spoof_max_lifetime_secs > 0
                && self.iceberg_min_cycles >= 2
                && self.iceberg_cumulative_execution_ratio >= 1.0
                && self.confirmed_liquidity_secs > 0,
            "wall_v2 lifecycle thresholds must be positive and internally valid"
        );
        ensure!(
            self.attribution_wait_ms > 0,
            "wall_v2.attribution_wait_ms must be positive"
        );
        ensure!(
            self.source_freshness_ms > 0 && self.warmup_secs > 0 && self.topology_interval_ms > 0,
            "wall_v2 freshness, warmup, and topology intervals must be positive"
        );
        ensure!(
            self.freshness_state_retention_ms >= self.source_freshness_ms,
            "wall_v2.freshness_state_retention_ms must be at least source_freshness_ms"
        );
        ensure!(
            self.minimum_free_disk_gib > 0,
            "wall_v2.minimum_free_disk_gib must be positive"
        );
        ensure!(
            !self.depth_context_path.trim().is_empty()
                && !self.agg_trade_evidence_path.trim().is_empty()
                && !self.permanent_archive_root.trim().is_empty(),
            "wall_v2 storage paths must not be empty"
        );
        Ok(())
    }
}

impl Default for WallV2Config {
    fn default() -> Self {
        Self {
            enabled: false,
            cumulative_notional_shares: default_cumulative_notional_shares(),
            gap_median_multiplier: default_gap_median_multiplier(),
            gap_quantile: default_gap_quantile(),
            cluster_gap_quantile: default_cluster_gap_quantile(),
            local_peer_levels: default_local_peer_levels(),
            minimum_peer_levels: default_minimum_peer_levels(),
            vacuum_density_recovery_ratio: default_vacuum_density_recovery_ratio(),
            vacuum_max_density_ratio: default_vacuum_max_density_ratio(),
            vacuum_min_span_local_medians: default_vacuum_min_span_local_medians(),
            vacuum_min_persistent_snapshots: default_vacuum_min_persistent_snapshots(),
            minimum_local_median_multiple: default_minimum_local_median_multiple(),
            minimum_side_notional_share: default_minimum_side_notional_share(),
            minimum_notional_usdt: default_minimum_notional_usdt(),
            minimum_candidate_updates: default_minimum_candidate_updates(),
            maximum_candidate_distance_bps: default_maximum_candidate_distance_bps(),
            spoof_max_lifetime_secs: default_spoof_max_lifetime_secs(),
            spoof_withdrawal_ratio: default_spoof_withdrawal_ratio(),
            spoof_approach_ratio: default_spoof_approach_ratio(),
            spoof_max_execution_ratio: default_spoof_max_execution_ratio(),
            execution_ratio: default_execution_ratio(),
            refill_ratio: default_refill_ratio(),
            iceberg_min_cycles: default_iceberg_min_cycles(),
            iceberg_cumulative_execution_ratio: default_iceberg_cumulative_execution_ratio(),
            confirmed_liquidity_secs: default_confirmed_liquidity_secs(),
            attribution_wait_ms: default_attribution_wait_ms(),
            source_freshness_ms: default_source_freshness_ms(),
            freshness_state_retention_ms: default_freshness_state_retention_ms(),
            warmup_secs: default_warmup_secs(),
            topology_interval_ms: default_topology_interval_ms(),
            depth_context_path: default_depth_context_path(),
            agg_trade_evidence_path: default_agg_trade_evidence_path(),
            permanent_archive_root: default_permanent_archive_root(),
            minimum_free_disk_gib: default_minimum_free_disk_gib(),
        }
    }
}

fn default_cumulative_notional_shares() -> Vec<f64> {
    vec![0.05, 0.15, 0.30, 0.50, 0.70, 0.85, 0.95, 1.0]
}
fn default_gap_median_multiplier() -> f64 {
    3.0
}
fn default_gap_quantile() -> f64 {
    0.95
}
fn default_cluster_gap_quantile() -> f64 {
    0.75
}
fn default_local_peer_levels() -> usize {
    50
}
fn default_minimum_peer_levels() -> usize {
    20
}
fn default_vacuum_density_recovery_ratio() -> f64 {
    0.60
}
fn default_vacuum_max_density_ratio() -> f64 {
    0.50
}
fn default_vacuum_min_span_local_medians() -> f64 {
    6.0
}
fn default_vacuum_min_persistent_snapshots() -> u32 {
    3
}
fn default_minimum_local_median_multiple() -> f64 {
    4.0
}
fn default_minimum_side_notional_share() -> f64 {
    0.01
}
fn default_minimum_notional_usdt() -> f64 {
    100_000.0
}
fn default_minimum_candidate_updates() -> u32 {
    3
}
fn default_maximum_candidate_distance_bps() -> f64 {
    50.0
}
fn default_spoof_max_lifetime_secs() -> u64 {
    10
}
fn default_spoof_withdrawal_ratio() -> f64 {
    0.80
}
fn default_spoof_approach_ratio() -> f64 {
    0.50
}
fn default_spoof_max_execution_ratio() -> f64 {
    0.10
}
fn default_execution_ratio() -> f64 {
    0.20
}
fn default_refill_ratio() -> f64 {
    0.60
}
fn default_iceberg_min_cycles() -> u32 {
    2
}
fn default_iceberg_cumulative_execution_ratio() -> f64 {
    1.0
}
fn default_confirmed_liquidity_secs() -> u64 {
    30
}
fn default_attribution_wait_ms() -> u64 {
    250
}
fn default_source_freshness_ms() -> u64 {
    1_000
}
fn default_freshness_state_retention_ms() -> u64 {
    3_000
}
fn default_warmup_secs() -> u64 {
    30
}
fn default_topology_interval_ms() -> u64 {
    1_000
}
fn default_depth_context_path() -> String {
    "logs/depth_context_v1.csv".into()
}
fn default_agg_trade_evidence_path() -> String {
    "logs/agg_trade_evidence_v1.csv".into()
}
fn default_permanent_archive_root() -> String {
    "logs/liquidity_wall_v2".into()
}
fn default_minimum_free_disk_gib() -> u64 {
    15
}
