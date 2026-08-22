pub use trading_runtime::liquidity_engine_snapshot::*;

use crate::{
    config::Config,
    liquidity::{
        levels::policy_from_config as level_policy_from_config,
        monitor::policy_from_config as monitor_policy_from_config,
        wall_state::policy_from_config as wall_policy_from_config,
    },
};

pub fn policy_from_config(config: &Config) -> LiquiditySnapshotPolicy {
    LiquiditySnapshotPolicy {
        symbol: config.futures_pair.clone(),
        levels: level_policy_from_config(config),
        monitor: monitor_policy_from_config(config),
        walls: wall_policy_from_config(config),
        wall_state_path: config.liquidity.wall_state_path.clone(),
        wall_state_save_interval_secs: config.liquidity.wall_state_save_interval_secs,
        max_signal_latency_ms: config.liquidity.max_signal_latency_ms,
        max_orderbook_age_ms: config.liquidity.max_orderbook_age_ms,
        open_interest_stale_after_secs: config.oi.stale_after_secs,
    }
}
