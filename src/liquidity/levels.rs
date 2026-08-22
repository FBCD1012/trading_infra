pub use trading_runtime::liquidity_levels::*;

use crate::config::Config;
use crate::{
    buffer::rolling::RollingBuffer,
    liquidity::{
        domain::types::{CurrentPriceSource, LiquidityMap},
        orderbook::OrderBook,
    },
    types::Candle,
};

pub fn build_liquidity_map(
    config: &Config,
    futures_1m: &RollingBuffer<Candle>,
    orderbook: Option<&OrderBook>,
    current_price: f64,
    current_price_source: CurrentPriceSource,
    window_open: f64,
    window_high: f64,
    window_low: f64,
) -> LiquidityMap {
    build_liquidity_map_with_policy(
        &policy_from_config(config),
        futures_1m,
        orderbook,
        current_price,
        current_price_source,
        window_open,
        window_high,
        window_low,
    )
}

pub fn policy_from_config(config: &Config) -> LiquidityLevelPolicy {
    let liquidity = &config.liquidity;
    LiquidityLevelPolicy {
        range_window_1m: liquidity.range_window_1m,
        swing_left_right: liquidity.swing_left_right,
        equal_level_tolerance_bps: liquidity.equal_level_tolerance_bps,
        wall_search_bps: liquidity.wall_search_bps,
        orderbook_bucket_usdt: liquidity.orderbook_bucket_usdt,
        min_wall_notional_usdt: liquidity.min_wall_notional_usdt,
        wall_median_multiplier: liquidity.wall_median_multiplier,
        top_n_levels: liquidity.top_n_levels,
        profile_top_n: liquidity.profile_top_n,
        profile_band_bps: liquidity.profile_band_bps.clone(),
    }
}
