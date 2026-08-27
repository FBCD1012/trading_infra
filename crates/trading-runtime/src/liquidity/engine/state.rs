pub use crate::liquidity_engine_state::*;

use crate::config::Config;

pub fn policy_from_config(config: &Config) -> LiquidityEngineStatePolicy {
    LiquidityEngineStatePolicy {
        futures_1m_capacity: config.lookback.kline_1m,
        depth_behavior_window_secs: config
            .microstructure_samples
            .depth_behavior_window_secs
            .clone(),
    }
}
