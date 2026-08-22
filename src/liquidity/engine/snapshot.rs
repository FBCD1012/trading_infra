pub use trading_runtime::liquidity_engine_snapshot::*;

use chrono::{DateTime, Utc};
use trading_core::liquidity_engine::LiquidityEngineSnapshot;

use crate::{
    buffer::rolling::RollingBuffer,
    config::Config,
    exchange::binance_ws::BookTickerEvent,
    liquidity::{
        domain::types::LiquidityMap,
        levels::policy_from_config as level_policy_from_config,
        monitor::{AggTradeSample, policy_from_config as monitor_policy_from_config},
        orderbook::OrderBook,
        wall_state::policy_from_config as wall_policy_from_config,
    },
    types::Candle,
};

use super::state::LiquidityEngineState;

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

pub fn build_engine_snapshot(
    config: &Config,
    refresh_ms: u64,
    state: &mut LiquidityEngineState,
) -> LiquidityEngineSnapshot {
    build_engine_snapshot_with_policy(&policy_from_config(config), refresh_ms, state)
}

pub fn current_liquidity_map(
    config: &Config,
    futures_1m: &RollingBuffer<Candle>,
    live_candle: Option<&Candle>,
    orderbook: Option<&OrderBook>,
    latest_trade_price: Option<f64>,
) -> LiquidityMap {
    current_liquidity_map_with_policy(
        &policy_from_config(config),
        futures_1m,
        live_candle,
        orderbook,
        latest_trade_price,
    )
}

pub fn build_latency_snapshot(
    config: &Config,
    orderbook: Option<&OrderBook>,
    latest_trade: Option<&AggTradeSample>,
    latest_book_ticker: Option<&BookTickerEvent>,
    engine_processed_at: DateTime<Utc>,
    emitted_at: DateTime<Utc>,
) -> trading_core::liquidity_service::LiquidityLatencySnapshot {
    build_latency_snapshot_with_policy(
        &policy_from_config(config),
        orderbook,
        latest_trade,
        latest_book_ticker,
        engine_processed_at,
        emitted_at,
    )
}
