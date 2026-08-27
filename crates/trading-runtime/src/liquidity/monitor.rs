pub use crate::liquidity_monitor::*;

use crate::{
    buffer::rolling::RollingBuffer,
    config::Config,
    liquidity::{
        domain::types::{LiquidityMap, MonitorSnapshot},
        orderbook::OrderBook,
        volatility::RealizedVolatilityTracker,
    },
};
use chrono::{DateTime, Utc};

pub fn build_monitor_snapshot(
    config: &Config,
    map: &LiquidityMap,
    orderbook: Option<&OrderBook>,
    trade_buffer: &RollingBuffer<AggTradeSample>,
    realized_volatility: &RealizedVolatilityTracker,
    minute_volume_buckets: &MinuteVolumeBuckets,
    liquidation_buffer: &RollingBuffer<LiquidationSample>,
    depth_history: &RollingBuffer<DepthSample>,
    now: DateTime<Utc>,
) -> MonitorSnapshot {
    build_monitor_snapshot_with_policy(
        policy_from_config(config),
        map,
        orderbook,
        trade_buffer,
        realized_volatility,
        minute_volume_buckets,
        liquidation_buffer,
        depth_history,
        now,
    )
}

pub fn policy_from_config(config: &Config) -> LiquidityMonitorPolicy {
    let liquidity = &config.liquidity;
    LiquidityMonitorPolicy {
        agg_trade_idle_timeout_ms: liquidity.agg_trade_ws_idle_timeout_ms,
    }
}
