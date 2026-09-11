pub use crate::liquidity_driver_policy::*;

use crate::config::Config;

pub fn policy_from_config(config: &Config) -> LiquidityDriverPolicy {
    let liquidity = &config.liquidity;
    LiquidityDriverPolicy {
        futures_pair: config.futures_pair.clone(),
        futures_contract_type: config.futures_contract_type.clone(),
        depth_speed: liquidity.depth_speed.clone(),
        depth_ws_idle_timeout_ms: liquidity.depth_ws_idle_timeout_ms,
        book_ticker_ws_idle_timeout_ms: liquidity.book_ticker_ws_idle_timeout_ms,
        agg_trade_ws_idle_timeout_ms: liquidity.agg_trade_ws_idle_timeout_ms,
        agg_trade_rest_fallback_stale_ms: liquidity.agg_trade_rest_fallback_stale_ms,
        liquidation_ws_idle_timeout_ms: liquidity.liquidation_ws_idle_timeout_ms,
        book_ticker_rest_fallback_timeout_ms: liquidity.book_ticker_rest_fallback_timeout_ms,
        agg_trade_rest_fallback_timeout_ms: liquidity.agg_trade_rest_fallback_timeout_ms,
    }
}
