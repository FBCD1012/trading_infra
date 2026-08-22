use std::time::Instant;

use trading_core::{
    liquidity_engine::PinnedHighSignal,
    liquidity_microstructure::{DepthBehaviorSnapshotV1, DepthBehaviorWindowAccumulator},
    market_data::Candle,
    realized_volatility::RealizedVolatilityTracker,
    rolling_buffer::RollingBuffer,
};
use trading_infra::{binance_ws::BookTickerEvent, orderbook::OrderBook};

use crate::{
    liquidity_monitor::{AggTradeSample, DepthSample, LiquidationSample, MinuteVolumeBuckets},
    liquidity_wall_state::WallStateStore,
    open_interest::OpenInterestFeedState,
};

pub struct LiquidityEngineState {
    pub futures_1m: RollingBuffer<Candle>,
    pub live_candle: Option<Candle>,
    pub orderbook: Option<OrderBook>,
    pub needs_orderbook_resync: bool,
    pub last_resync_attempt: Instant,
    pub orderbook_resync_failures: u32,
    pub last_agg_trade_rest_attempt: Instant,
    pub last_book_ticker_rest_attempt: Instant,
    pub last_wall_state_save_attempt: Instant,
    pub wall_state: WallStateStore,
    pub trade_buffer: RollingBuffer<AggTradeSample>,
    pub realized_volatility: RealizedVolatilityTracker,
    pub minute_volume_buckets: MinuteVolumeBuckets,
    pub liquidation_buffer: RollingBuffer<LiquidationSample>,
    pub depth_history: RollingBuffer<DepthSample>,
    pub last_depth_delta_tape_at: Option<chrono::DateTime<chrono::Utc>>,
    pub depth_behavior_windows: DepthBehaviorWindowAccumulator,
    pub latest_depth_behavior: Option<DepthBehaviorSnapshotV1>,
    pub pinned_signal: Option<PinnedHighSignal>,
    pub latest_book_ticker: Option<BookTickerEvent>,
    pub open_interest: OpenInterestFeedState,
}
