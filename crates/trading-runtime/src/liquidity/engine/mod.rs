mod bootstrap;
mod driver_policy;
mod snapshot;
mod state;

use std::path::PathBuf;

use crate::{
    config::Config,
    liquidity::{service::contracts::LiquidityApiSnapshotV1, tape_recorder::config_from_config},
    open_interest_policy::{oi_refresh_retry_delays, oi_refresh_timeout},
};
use trading_infra::storage_maintenance::StorageRetention;

pub use crate::liquidity_watch::*;
use bootstrap::snapshot_once_detailed as snapshot_once_detailed_impl;
pub use trading_core::liquidity_engine::{LiquidityEngineSnapshot, PinnedHighSignal};

const DEPTH_LIMIT: usize = 1000;

pub async fn snapshot_once(config: Config) -> anyhow::Result<LiquidityApiSnapshotV1> {
    let snapshot = snapshot_once_detailed(config, 0).await?;
    Ok(snapshot.to_api_snapshot())
}

pub async fn snapshot_once_detailed(
    config: Config,
    refresh_ms: u64,
) -> anyhow::Result<LiquidityEngineSnapshot> {
    snapshot_once_detailed_impl(config, refresh_ms, DEPTH_LIMIT).await
}

pub(crate) fn watch_policy_from_config(
    config: &Config,
) -> crate::liquidity_driver::LiquidityWatchPolicy {
    crate::liquidity_driver::LiquidityWatchPolicy {
        driver: driver_policy::policy_from_config(config),
        snapshot: snapshot::policy_from_config(config),
        state: state::policy_from_config(config),
        binance_proxy_url: config.liquidity.binance_proxy_url.clone(),
        enable_book_ticker: config.liquidity.enable_book_ticker,
        event_driven_signals: config.liquidity.event_driven_signals,
        kline_1m_lookback: config.lookback.kline_1m,
        tape_recorder: config_from_config(config),
        depth_delta_tape_path: PathBuf::from(&config.alert.depth_delta_tape_csv_path),
        depth_behavior_windows_path: PathBuf::from(&config.alert.depth_behavior_windows_csv_path),
        storage_retention: StorageRetention {
            max_file_bytes: config.storage.max_file_bytes,
            max_archives: config.storage.max_archives,
        },
        research_budget_bytes: config.storage.research_budget_bytes,
        slo_artifacts_dir: PathBuf::from(&config.slo.artifacts_dir),
        oi_refresh_interval_secs: config.oi.refresh_interval_secs,
        oi_refresh_timeout: oi_refresh_timeout(config),
        oi_refresh_retry_delays: oi_refresh_retry_delays(config),
        path_risk_v2_feature_tape: config.liquidity.path_risk_v2_feature_tape_enabled.then(|| {
            crate::path_risk_v2_feature_tape::PathRiskV2FeatureTapeConfig {
                feature_path: PathBuf::from(&config.liquidity.path_risk_v2_feature_tape_csv_path),
                state_path: PathBuf::from(&config.liquidity.path_risk_v2_feature_tape_state_path),
                settlement_path: PathBuf::from(
                    &config.liquidity.path_risk_v2_settlement_tape_csv_path,
                ),
                max_observation_age_ms: config.liquidity.path_risk_v2_max_observation_age_ms,
                settlement_grace_ms: config.liquidity.path_risk_v2_settlement_grace_ms,
            }
        }),
        wall_v2: config
            .wall_v2
            .enabled
            .then(|| {
                crate::liquidity_wall_v2::engine::LiquidityWallV2EnginePolicy::from_config(
                    &config.wall_v2,
                )
            })
            .transpose()
            .expect("validated wall_v2 configuration"),
        wall_v2_recorder: config.wall_v2.enabled.then(|| {
            crate::liquidity_driver::WallV2RecorderPolicy {
                depth_context_path: PathBuf::from(&config.wall_v2.depth_context_path),
                agg_trade_evidence_path: PathBuf::from(&config.wall_v2.agg_trade_evidence_path),
                permanent_archive_root: PathBuf::from(&config.wall_v2.permanent_archive_root),
                minimum_free_disk_gib: config.wall_v2.minimum_free_disk_gib,
                channel_capacity: 8_192,
            }
        }),
        market_tape: config.market_tape.enabled.then(|| {
            crate::liquidity_driver::MarketTapeRuntimePolicy {
                settings: config.market_tape.to_settings(),
                fair_read_batch: config.market_tape.fair_read_batch,
            }
        }),
    }
}

pub async fn watch(config: Config, interval_ms: u64) -> anyhow::Result<LiquidityWatchHandle> {
    archive_legacy_state_at_startup(&config.liquidity.wall_state_path);
    crate::liquidity_driver::watch(watch_policy_from_config(&config), interval_ms).await
}

fn archive_legacy_state_at_startup(path: &str) {
    match crate::liquidity_wall_state::archive_legacy_wall_state(path) {
        Ok(Some(archive)) => {
            tracing::info!(path = %archive.display(), "V1 wall state archived; V2 starts with fresh identities")
        }
        Ok(None) => {}
        Err(error) => {
            tracing::warn!(path, error = %error, "V1 wall archive incomplete; inspect original/archive, V1 state ignored and V2 starts fresh")
        }
    }
}

#[cfg(test)]
use crate::{liquidity_depth_delta::build_depth_delta_tape_rows, liquidity_driver_policy::*};
#[cfg(test)]
use trading_core::liquidity_engine::build_api_events;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod retirement_tests {
    #[test]
    fn archive_failure_preserves_source_and_does_not_abort_startup() {
        let root = std::env::temp_dir().join(format!(
            "wall-v2-archive-error-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap()
        ));
        std::fs::create_dir(&root).unwrap();
        // A directory cannot be read as a state file: simulate an archive I/O failure.
        super::archive_legacy_state_at_startup(root.to_str().unwrap());
        assert!(root.is_dir());
        std::fs::remove_dir(root).unwrap();
    }
}
