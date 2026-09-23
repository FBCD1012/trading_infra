use std::{collections::HashSet, path::PathBuf, time::Duration};

use anyhow::ensure;
use serde::{Deserialize, Serialize};
use trading_core::market_ingress::MarketFeedKind;
use trading_infra::market_tape::MarketTapeSettings;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MarketTapeConfig {
    #[serde(default = "enabled_by_default")]
    pub enabled: bool,
    #[serde(default = "default_root")]
    pub root: String,
    #[serde(default = "default_enabled_feeds")]
    pub enabled_feeds: Vec<MarketFeedKind>,
    #[serde(default = "default_fair_read_batch")]
    pub fair_read_batch: usize,
    #[serde(default = "default_commit_interval_ms")]
    pub commit_interval_ms: u64,
    #[serde(default = "default_batch_max_frames")]
    pub batch_max_frames: usize,
    #[serde(default = "default_batch_max_bytes")]
    pub batch_max_bytes: usize,
    #[serde(default = "default_per_feed_queue_max_bytes")]
    pub per_feed_queue_max_bytes: usize,
    #[serde(default = "default_max_frame_bytes")]
    pub max_frame_bytes: usize,
    #[serde(default = "default_max_uncommitted_age_ms")]
    pub max_uncommitted_age_ms: u64,
    #[serde(default = "default_segment_max_bytes")]
    pub segment_max_bytes: u64,
    #[serde(default = "default_segment_max_minutes")]
    pub segment_max_minutes: u64,
    #[serde(default = "default_retention_days")]
    pub retention_days: u64,
    #[serde(default = "default_budget_bytes")]
    pub budget_bytes: u64,
    #[serde(default = "default_minimum_free_disk_gib")]
    pub minimum_free_disk_gib: u64,
}

impl Default for MarketTapeConfig {
    fn default() -> Self {
        Self {
            enabled: enabled_by_default(),
            root: default_root(),
            enabled_feeds: default_enabled_feeds(),
            fair_read_batch: default_fair_read_batch(),
            commit_interval_ms: default_commit_interval_ms(),
            batch_max_frames: default_batch_max_frames(),
            batch_max_bytes: default_batch_max_bytes(),
            per_feed_queue_max_bytes: default_per_feed_queue_max_bytes(),
            max_frame_bytes: default_max_frame_bytes(),
            max_uncommitted_age_ms: default_max_uncommitted_age_ms(),
            segment_max_bytes: default_segment_max_bytes(),
            segment_max_minutes: default_segment_max_minutes(),
            retention_days: default_retention_days(),
            budget_bytes: default_budget_bytes(),
            minimum_free_disk_gib: default_minimum_free_disk_gib(),
        }
    }
}

impl MarketTapeConfig {
    pub fn validate(&self) -> anyhow::Result<()> {
        ensure!(
            (1..=4096).contains(&self.fair_read_batch),
            "market_tape.fair_read_batch must be in 1..=4096"
        );
        ensure!(
            self.enabled_feeds
                .iter()
                .copied()
                .collect::<HashSet<_>>()
                .len()
                == self.enabled_feeds.len(),
            "market_tape.enabled_feeds contains duplicates"
        );
        self.to_settings().validate()
    }

    pub fn to_settings(&self) -> MarketTapeSettings {
        MarketTapeSettings {
            root: PathBuf::from(&self.root),
            enabled_feeds: self.enabled_feeds.iter().copied().collect(),
            commit_interval: Duration::from_millis(self.commit_interval_ms),
            batch_max_frames: self.batch_max_frames,
            batch_max_bytes: self.batch_max_bytes,
            per_feed_queue_max_bytes: self.per_feed_queue_max_bytes,
            max_frame_bytes: self.max_frame_bytes,
            max_uncommitted_age: Duration::from_millis(self.max_uncommitted_age_ms),
            segment_max_bytes: self.segment_max_bytes,
            segment_max_age: Duration::from_secs(self.segment_max_minutes.saturating_mul(60)),
            retention_days: self.retention_days,
            budget_bytes: self.budget_bytes,
            minimum_free_disk_bytes: self
                .minimum_free_disk_gib
                .saturating_mul(1024 * 1024 * 1024),
        }
    }
}

fn enabled_by_default() -> bool {
    true
}
fn default_root() -> String {
    "artifacts/market_tape_v1".to_string()
}
fn default_enabled_feeds() -> Vec<MarketFeedKind> {
    MarketFeedKind::ALL.to_vec()
}
fn default_fair_read_batch() -> usize {
    64
}
fn default_commit_interval_ms() -> u64 {
    5
}
fn default_batch_max_frames() -> usize {
    256
}
fn default_batch_max_bytes() -> usize {
    1_048_576
}
fn default_per_feed_queue_max_bytes() -> usize {
    67_108_864
}
fn default_max_frame_bytes() -> usize {
    8_388_608
}
fn default_max_uncommitted_age_ms() -> u64 {
    1_000
}
fn default_segment_max_bytes() -> u64 {
    268_435_456
}
fn default_segment_max_minutes() -> u64 {
    60
}
fn default_retention_days() -> u64 {
    7
}
fn default_budget_bytes() -> u64 {
    42_949_672_960
}
fn default_minimum_free_disk_gib() -> u64 {
    15
}
