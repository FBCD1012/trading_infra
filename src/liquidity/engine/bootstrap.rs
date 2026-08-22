pub use trading_runtime::liquidity_bootstrap::*;

use tracing::warn;

use crate::{
    config::Config,
    exchange::binance_rest::BinanceRestClient,
    liquidity::{orderbook::OrderBook, wall_state::WallStateStore},
};

use super::{LiquidityEngineSnapshot, state::LiquidityEngineState};

pub async fn snapshot_once_detailed(
    config: Config,
    refresh_ms: u64,
    depth_limit: usize,
) -> anyhow::Result<LiquidityEngineSnapshot> {
    let rest = BinanceRestClient::with_proxy(config.liquidity.binance_proxy_url.as_deref());
    let futures_seed = rest
        .fetch_continuous_klines(
            &config.futures_pair,
            &config.futures_contract_type,
            "1m",
            config.lookback.kline_1m,
        )
        .await
        .unwrap_or_default();

    let orderbook = match rest
        .fetch_depth_snapshot(&config.futures_pair, depth_limit)
        .await
    {
        Ok(snapshot) => Some(OrderBook::from_snapshot(snapshot)),
        Err(err) => {
            warn!("depth snapshot unavailable for single liquidity snapshot: {err:#}");
            None
        }
    };
    let wall_state = WallStateStore::load(&config.liquidity.wall_state_path);
    let policy = super::snapshot::policy_from_config(&config);

    Ok(build_single_snapshot_from_seed(
        &policy,
        refresh_ms,
        config.lookback.kline_1m,
        futures_seed,
        orderbook,
        wall_state,
    ))
}

pub fn build_initial_snapshot(
    config: &Config,
    state: &mut LiquidityEngineState,
    refresh_ms: u64,
) -> LiquidityEngineSnapshot {
    build_initial_snapshot_with_policy(
        &super::snapshot::policy_from_config(config),
        state,
        refresh_ms,
    )
}
