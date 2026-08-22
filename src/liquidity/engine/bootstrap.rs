use chrono::Utc;
use tracing::warn;

use crate::{
    buffer::rolling::RollingBuffer,
    config::Config,
    exchange::binance_rest::BinanceRestClient,
    liquidity::{
        monitor::{MinuteVolumeBuckets, build_monitor_snapshot},
        orderbook::OrderBook,
        volatility::RealizedVolatilityTracker,
        wall_state::{WallStateStore, policy_from_config},
    },
};

use super::{LiquidityEngineSnapshot, state::LiquidityEngineState, update_pinned_signal};
use crate::liquidity::engine::snapshot::{
    book_ticker_snapshot_from_event, build_latency_snapshot, build_market_clock,
    current_liquidity_map, latest_trade_price,
};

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

    let mut futures_1m = RollingBuffer::new(config.lookback.kline_1m);
    for candle in futures_seed {
        futures_1m.push(candle);
    }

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

    let mut map = current_liquidity_map(&config, &futures_1m, None, orderbook.as_ref(), None);
    let now = Utc::now();
    let mut wall_state = WallStateStore::load(&config.liquidity.wall_state_path);
    wall_state.apply_snapshot(
        policy_from_config(&config),
        &config.futures_pair,
        &mut map.structure_profiles,
        now,
    );
    let trade_buffer = RollingBuffer::new(1);
    let realized_volatility = RealizedVolatilityTracker::default();
    let minute_volume_buckets = MinuteVolumeBuckets::new(24 * 60 + 1);
    let liquidation_buffer = RollingBuffer::new(1);
    let depth_history = RollingBuffer::new(1);
    map.monitor = Some(build_monitor_snapshot(
        &config,
        &map,
        orderbook.as_ref(),
        &trade_buffer,
        &realized_volatility,
        &minute_volume_buckets,
        &liquidation_buffer,
        &depth_history,
        now,
    ));
    let emitted_at = now;
    let latency = build_latency_snapshot(
        &config,
        orderbook.as_ref(),
        trade_buffer.last(),
        None,
        now,
        emitted_at,
    );
    let market_clock = build_market_clock(&latency, now, emitted_at);
    let high_signal = super::detect_high_signal(&map, &latency, now);
    let pinned_high_signal = high_signal.as_ref().map(|signal| super::PinnedHighSignal {
        signal_type: signal.signal_type,
        message: signal.message.clone(),
        snapshot_map: map.clone(),
        api_snapshot: signal.api_snapshot.clone(),
    });

    Ok(LiquidityEngineSnapshot {
        generated_at: now,
        symbol: config.futures_pair.clone(),
        refresh_ms,
        map,
        high_signal: high_signal.map(|signal| signal.api_snapshot),
        pinned_high_signal,
        signal_age_ms: None,
        is_execution_grade: latency.is_execution_grade,
        latency,
        market_clock,
        book_ticker: None,
        recent_agg_trades: super::snapshot::recent_agg_trade_snapshots(&trade_buffer, emitted_at),
        depth_behavior: None,
        open_interest: crate::open_interest::OpenInterestSnapshotV1::default(),
    })
}

pub fn build_initial_snapshot(
    config: &Config,
    state: &mut LiquidityEngineState,
    refresh_ms: u64,
) -> LiquidityEngineSnapshot {
    let mut initial_map = current_liquidity_map(
        config,
        &state.futures_1m,
        state.live_candle.as_ref(),
        state.orderbook.as_ref(),
        latest_trade_price(&state.trade_buffer),
    );
    let initial_now = Utc::now();
    if let Some(depth_sample) = crate::liquidity::monitor::sample_depth(
        state.orderbook.as_ref(),
        initial_map.current_price,
        initial_now,
    ) {
        state.depth_history.push(depth_sample);
    }
    state.wall_state.apply_watch(
        policy_from_config(config),
        &config.futures_pair,
        &mut initial_map.structure_profiles,
        initial_now,
    );
    initial_map.monitor = Some(build_monitor_snapshot(
        config,
        &initial_map,
        state.orderbook.as_ref(),
        &state.trade_buffer,
        &state.realized_volatility,
        &state.minute_volume_buckets,
        &state.liquidation_buffer,
        &state.depth_history,
        initial_now,
    ));
    let initial_latency = build_latency_snapshot(
        config,
        state.orderbook.as_ref(),
        state.trade_buffer.last(),
        state.latest_book_ticker.as_ref(),
        initial_now,
        initial_now,
    );
    update_pinned_signal(
        &mut state.pinned_signal,
        &initial_map,
        &initial_latency,
        initial_now,
    );
    LiquidityEngineSnapshot {
        generated_at: initial_now,
        symbol: config.futures_pair.clone(),
        refresh_ms,
        map: initial_map.clone(),
        high_signal: initial_latency
            .is_execution_grade
            .then(|| {
                state
                    .pinned_signal
                    .as_ref()
                    .map(|signal| signal.api_snapshot.clone())
            })
            .flatten(),
        pinned_high_signal: state.pinned_signal.clone(),
        latency: initial_latency.clone(),
        market_clock: build_market_clock(&initial_latency, initial_now, initial_now),
        signal_age_ms: state
            .pinned_signal
            .as_ref()
            .and_then(|signal| signal.api_snapshot.signal_age_ms),
        is_execution_grade: initial_latency.is_execution_grade,
        book_ticker: state
            .latest_book_ticker
            .as_ref()
            .and_then(book_ticker_snapshot_from_event),
        recent_agg_trades: super::snapshot::recent_agg_trade_snapshots(
            &state.trade_buffer,
            initial_now,
        ),
        depth_behavior: state.latest_depth_behavior.clone(),
        open_interest: state
            .open_interest
            .snapshot(initial_now, config.oi.stale_after_secs),
    }
}
