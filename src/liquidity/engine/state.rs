use std::time::Instant;

use crate::{
    buffer::rolling::RollingBuffer,
    liquidity::{
        microstructure::{DepthBehaviorSnapshotV1, DepthBehaviorWindowAccumulator},
        monitor::{AggTradeSample, DepthSample, LiquidationSample, MinuteVolumeBuckets},
        orderbook::OrderBook,
        volatility::RealizedVolatilityTracker,
        wall_state::WallStateStore,
    },
    types::Candle,
};

use super::PinnedHighSignal;
use crate::exchange::binance_ws::BookTickerEvent;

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
    pub open_interest: crate::open_interest::OpenInterestFeedState,
}
