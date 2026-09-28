use std::time::Instant;

use trading_core::{
    liquidity_microstructure::{
        DepthBehaviorHealthV1, DepthBehaviorSnapshotV1, DepthBehaviorWindowAccumulator,
    },
    market_data::Candle,
    realized_volatility::RealizedVolatilityTracker,
    rolling_buffer::RollingBuffer,
};
use trading_infra::{binance_ws::BookTickerEvent, orderbook::OrderBook};

use crate::{
    liquidity_monitor::{AggTradeSample, DepthSample, LiquidationSample, MinuteVolumeBuckets},
    liquidity_wall_v2::engine::LiquidityWallV2Engine,
    open_interest::OpenInterestFeedState,
};

pub struct LiquidityEngineState {
    pub(crate) processing_timings: crate::liquidity_processing_timing::ProcessingTimings,
    pub futures_1m: RollingBuffer<Candle>,
    pub live_candle: Option<Candle>,
    pub orderbook: Option<OrderBook>,
    pub needs_orderbook_resync: bool,
    pub last_resync_attempt: Instant,
    pub orderbook_resync_failures: u32,
    pub last_agg_trade_rest_attempt: Instant,
    pub last_book_ticker_rest_attempt: Instant,
    pub wall_v2: Option<LiquidityWallV2Engine>,
    pub trade_buffer: RollingBuffer<AggTradeSample>,
    pub realized_volatility: RealizedVolatilityTracker,
    pub minute_volume_buckets: MinuteVolumeBuckets,
    pub liquidation_buffer: RollingBuffer<LiquidationSample>,
    pub depth_history: RollingBuffer<DepthSample>,
    pub last_depth_delta_tape_at: Option<chrono::DateTime<chrono::Utc>>,
    pub depth_behavior_windows: DepthBehaviorWindowAccumulator,
    pub latest_depth_behavior: Option<DepthBehaviorSnapshotV1>,
    pub depth_behavior_health: DepthBehaviorHealthV1,
    pub latest_book_ticker: Option<BookTickerEvent>,
    pub open_interest: OpenInterestFeedState,
    pub kline_seed_in_flight: bool,
    pub kline_seed_last_success_at: Option<chrono::DateTime<chrono::Utc>>,
    pub kline_seed_last_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiquidityEngineStatePolicy {
    pub futures_1m_capacity: usize,
    pub depth_behavior_window_secs: Vec<u64>,
}

impl LiquidityEngineState {
    pub fn new(
        policy: &LiquidityEngineStatePolicy,
        wall_v2: Option<LiquidityWallV2Engine>,
    ) -> Self {
        Self {
            processing_timings: Default::default(),
            futures_1m: RollingBuffer::new(policy.futures_1m_capacity),
            live_candle: None,
            orderbook: None,
            needs_orderbook_resync: true,
            last_resync_attempt: Instant::now(),
            orderbook_resync_failures: 0,
            last_agg_trade_rest_attempt: Instant::now(),
            last_book_ticker_rest_attempt: Instant::now(),
            wall_v2,
            trade_buffer: RollingBuffer::new(20_000),
            realized_volatility: RealizedVolatilityTracker::default(),
            minute_volume_buckets: MinuteVolumeBuckets::new(24 * 60 + 1),
            liquidation_buffer: RollingBuffer::new(2_000),
            depth_history: RollingBuffer::new(600),
            last_depth_delta_tape_at: None,
            depth_behavior_windows: DepthBehaviorWindowAccumulator::new(
                policy.depth_behavior_window_secs.clone(),
            ),
            latest_depth_behavior: None,
            depth_behavior_health: DepthBehaviorHealthV1::default(),
            latest_book_ticker: None,
            open_interest: OpenInterestFeedState::default(),
            kline_seed_in_flight: false,
            kline_seed_last_success_at: None,
            kline_seed_last_error: None,
        }
    }
}
