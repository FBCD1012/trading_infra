use chrono::Utc;

use trading_core::{
    liquidity_engine::LiquidityEngineSnapshot, liquidity_service::ClosedKlineHealthV1,
    market_data::Candle, open_interest::OpenInterestSnapshotV1,
    realized_volatility::RealizedVolatilityTracker, rolling_buffer::RollingBuffer,
};
use trading_infra::orderbook::OrderBook;

use crate::{
    liquidity_engine_snapshot::{
        LiquiditySnapshotPolicy, book_ticker_snapshot_from_event,
        build_latency_snapshot_with_policy, build_market_clock, current_liquidity_map_with_policy,
        latest_trade_price, recent_agg_trade_snapshots,
    },
    liquidity_engine_state::LiquidityEngineState,
    liquidity_monitor::{MinuteVolumeBuckets, build_monitor_snapshot_with_policy, sample_depth},
    liquidity_signals::{detect_high_signal, update_pinned_signal},
    liquidity_wall_state::WallStateStore,
};

pub fn build_single_snapshot_from_seed(
    policy: &LiquiditySnapshotPolicy,
    refresh_ms: u64,
    seed_capacity: usize,
    futures_seed: Vec<Candle>,
    orderbook: Option<OrderBook>,
    mut wall_state: WallStateStore,
) -> LiquidityEngineSnapshot {
    let mut futures_1m = RollingBuffer::new(seed_capacity);
    for candle in futures_seed {
        futures_1m.push(candle);
    }

    let mut map =
        current_liquidity_map_with_policy(policy, &futures_1m, None, orderbook.as_ref(), None);
    let now = Utc::now();
    wall_state.apply_snapshot(
        policy.walls,
        &policy.symbol,
        &mut map.structure_profiles,
        now,
    );
    let trade_buffer = RollingBuffer::new(1);
    let realized_volatility = RealizedVolatilityTracker::default();
    let minute_volume_buckets = MinuteVolumeBuckets::new(24 * 60 + 1);
    let liquidation_buffer = RollingBuffer::new(1);
    let depth_history = RollingBuffer::new(1);
    map.monitor = Some(build_monitor_snapshot_with_policy(
        policy.monitor,
        &map,
        orderbook.as_ref(),
        &trade_buffer,
        &realized_volatility,
        &minute_volume_buckets,
        &liquidation_buffer,
        &depth_history,
        now,
    ));
    let latency = build_latency_snapshot_with_policy(
        policy,
        orderbook.as_ref(),
        trade_buffer.last(),
        None,
        now,
        now,
    );
    let market_clock = build_market_clock(&latency, now, now);
    let high_signal = detect_high_signal(&map, &latency, now);
    let pinned_high_signal =
        high_signal
            .as_ref()
            .map(|signal| trading_core::liquidity_engine::PinnedHighSignal {
                signal_type: signal.signal_type,
                message: signal.message.clone(),
                snapshot_map: map.clone(),
                api_snapshot: signal.api_snapshot.clone(),
            });

    LiquidityEngineSnapshot {
        generated_at: now,
        symbol: policy.symbol.clone(),
        refresh_ms,
        map,
        high_signal: high_signal.map(|signal| signal.api_snapshot),
        pinned_high_signal,
        signal_age_ms: None,
        is_execution_grade: latency.is_execution_grade,
        latency,
        market_clock,
        closed_kline_health: ClosedKlineHealthV1::default(),
        book_ticker: None,
        recent_agg_trades: recent_agg_trade_snapshots(&trade_buffer, now),
        depth_behavior: None,
        open_interest: OpenInterestSnapshotV1::default(),
        ten_minute_pricing: None,
    }
}

pub fn build_initial_snapshot_with_policy(
    policy: &LiquiditySnapshotPolicy,
    state: &mut LiquidityEngineState,
    refresh_ms: u64,
) -> LiquidityEngineSnapshot {
    let mut map = current_liquidity_map_with_policy(
        policy,
        &state.futures_1m,
        state.live_candle.as_ref(),
        state.orderbook.as_ref(),
        latest_trade_price(&state.trade_buffer),
    );
    let now = Utc::now();
    if let Some(depth_sample) = sample_depth(state.orderbook.as_ref(), map.current_price, now) {
        state.depth_history.push(depth_sample);
    }
    state.wall_state.apply_watch(
        policy.walls,
        &policy.symbol,
        &mut map.structure_profiles,
        now,
    );
    map.monitor = Some(build_monitor_snapshot_with_policy(
        policy.monitor,
        &map,
        state.orderbook.as_ref(),
        &state.trade_buffer,
        &state.realized_volatility,
        &state.minute_volume_buckets,
        &state.liquidation_buffer,
        &state.depth_history,
        now,
    ));
    let latency = build_latency_snapshot_with_policy(
        policy,
        state.orderbook.as_ref(),
        state.trade_buffer.last(),
        state.latest_book_ticker.as_ref(),
        now,
        now,
    );
    update_pinned_signal(&mut state.pinned_signal, &map, &latency, now);

    LiquidityEngineSnapshot {
        generated_at: now,
        symbol: policy.symbol.clone(),
        refresh_ms,
        map,
        high_signal: latency
            .is_execution_grade
            .then(|| {
                state
                    .pinned_signal
                    .as_ref()
                    .map(|signal| signal.api_snapshot.clone())
            })
            .flatten(),
        pinned_high_signal: state.pinned_signal.clone(),
        latency: latency.clone(),
        market_clock: build_market_clock(&latency, now, now),
        closed_kline_health: ClosedKlineHealthV1::default(),
        signal_age_ms: state
            .pinned_signal
            .as_ref()
            .and_then(|signal| signal.api_snapshot.signal_age_ms),
        is_execution_grade: latency.is_execution_grade,
        book_ticker: state
            .latest_book_ticker
            .as_ref()
            .and_then(book_ticker_snapshot_from_event),
        recent_agg_trades: recent_agg_trade_snapshots(&state.trade_buffer, now),
        depth_behavior: state.latest_depth_behavior.clone(),
        open_interest: state
            .open_interest
            .snapshot(now, policy.open_interest_stale_after_secs),
        ten_minute_pricing: None,
    }
}
