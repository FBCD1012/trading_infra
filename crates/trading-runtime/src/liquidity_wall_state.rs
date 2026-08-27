//! Read-only V1 wall-state compatibility. No live detection, identity mutation,
//! persistence clock, or score computation belongs to this retired protocol.
use std::path::Path;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use trading_core::liquidity_domain::LiquiditySide;
pub use trading_infra::liquidity_wall_storage::archive_legacy_wall_state;
use trading_infra::storage::atomic_json;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub struct WallStateKey {
    pub symbol: String,
    pub structure_level_price_key: i64,
    pub structure_side: LiquiditySide,
    pub band_bps_key: i64,
    pub wall_side: LiquiditySide,
    pub wall_bucket_price_key: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WallStateEntry {
    pub key: WallStateKey,
    pub active: bool,
    pub current_started_at: Option<DateTime<Utc>>,
    pub last_seen_at: Option<DateTime<Utc>>,
    pub last_continuous_secs: u64,
    #[serde(default)]
    pub current_notional_usdt: f64,
    #[serde(default)]
    pub min_notional_usdt: f64,
    #[serde(default)]
    pub max_notional_usdt: f64,
    #[serde(default)]
    pub disappear_count: u32,
    #[serde(default)]
    pub reappear_count: u32,
    #[serde(default)]
    pub last_absent_was_short_lived: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct WallStateFile {
    pub entries: Vec<WallStateEntry>,
}

pub fn load_historical_wall_state(path: impl AsRef<Path>) -> anyhow::Result<WallStateFile> {
    atomic_json::read(path.as_ref())
}

#[cfg(test)]
mod tests {
    use super::archive_legacy_wall_state;
    use chrono::Utc;

    #[test]
    fn historical_v1_state_preserves_identity_and_optional_defaults() {
        let raw = r#"{"entries":[{"key":{"symbol":"BTCUSDT","structure_level_price_key":10000000,"structure_side":"Above","band_bps_key":500,"wall_side":"Above","wall_bucket_price_key":10001000},"active":true,"current_started_at":"2026-08-26T00:00:00Z","last_seen_at":"2026-08-26T00:00:42Z","last_continuous_secs":42}]}"#;
        let file: super::WallStateFile = serde_json::from_str(raw).unwrap();
        let entry = &file.entries[0];
        assert_eq!(entry.key.symbol, "BTCUSDT");
        assert_eq!(entry.key.band_bps_key, 500);
        assert_eq!(entry.key.wall_bucket_price_key, 10001000);
        assert!(entry.active);
        assert_eq!(entry.last_continuous_secs, 42);
        assert_eq!(entry.reappear_count, 0);
        assert_eq!(entry.current_notional_usdt, 0.0);
        let encoded = serde_json::to_value(&file).unwrap();
        let restored: super::WallStateFile = serde_json::from_value(encoded.clone()).unwrap();
        assert_eq!(serde_json::to_value(restored).unwrap(), encoded);
        assert!(serde_json::from_str::<super::WallStateFile>(r#"{"entries":[{}]}"#).is_err());
    }

    #[test]
    fn archives_legacy_wall_state_once_without_rewriting_contents() {
        let root = std::env::temp_dir().join(format!(
            "trading-wall-v2-retire-{}-{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let state = root.join("liquidity_wall_state.json");
        let original = br#"{"entries":[{"legacy":true}]}"#;
        std::fs::write(&state, original).unwrap();

        let archived = archive_legacy_wall_state(&state)
            .expect("archive legacy state")
            .expect("archive path");

        assert!(!state.exists());
        assert_eq!(std::fs::read(&archived).unwrap(), original);
        assert!(archived.to_string_lossy().contains("retired-v2"));
        assert_eq!(archive_legacy_wall_state(&state).unwrap(), None);
        std::fs::remove_dir_all(root).unwrap();
    }
}
