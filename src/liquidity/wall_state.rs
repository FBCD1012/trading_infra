pub use trading_runtime::liquidity_wall_state::*;

use crate::config::Config;

pub fn policy_from_config(config: &Config) -> WallStatePolicy {
    let liquidity = &config.liquidity;
    WallStatePolicy {
        spoof_short_lived_secs: liquidity.spoof_short_lived_secs,
        persistence_reset_gap_secs: liquidity.wall_persistence_reset_gap_secs,
    }
}
