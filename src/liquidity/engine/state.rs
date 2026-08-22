pub use trading_runtime::liquidity_engine_state::*;

use crate::config::Config;

pub fn policy_from_config(config: &Config) -> LiquidityEngineStatePolicy {
    LiquidityEngineStatePolicy {
        futures_1m_capacity: config.lookback.kline_1m,
        wall_state_save_interval_secs: config.liquidity.wall_state_save_interval_secs,
        depth_behavior_window_secs: config
            .microstructure_samples
            .depth_behavior_window_secs
            .clone(),
    }
}
