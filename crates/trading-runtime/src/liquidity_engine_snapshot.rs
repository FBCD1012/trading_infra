use chrono::{DateTime, Utc};
use trading_core::{
    liquidity_domain::{CurrentPriceSource, LiquidityMap, OrderBookSummary},
    liquidity_engine::LiquidityEngineSnapshot,
    liquidity_service::{
        AggTradeSnapshot, BookTickerSnapshot, ClosedKlineHealthV1, FeedLatencySnapshot,
        LiquidityFeedKind, LiquidityLatencySnapshot, MarketClockSnapshot,
    },
    market_data::Candle,
    rolling_buffer::RollingBuffer,
};
use trading_infra::{binance_ws::BookTickerEvent, orderbook::OrderBook};

use crate::{
    features::ten_minute_pricing::build_ten_minute_base_features,
    liquidity_engine_state::LiquidityEngineState,
    liquidity_ingest::closed_candle_history_quality,
    liquidity_levels::{LiquidityLevelPolicy, build_liquidity_map_with_policy},
    liquidity_monitor::{
        AggTradeSample, LiquidityMonitorPolicy, build_monitor_snapshot_with_policy, sample_depth,
    },
};

const RECENT_AGG_TRADES_WINDOW_MS: i64 = 15_000;
const MAX_RECENT_AGG_TRADES: usize = 4_096;

#[derive(Debug, Clone, PartialEq)]
pub struct LiquiditySnapshotPolicy {
    pub symbol: String,
    pub levels: LiquidityLevelPolicy,
    pub monitor: LiquidityMonitorPolicy,
    pub max_signal_latency_ms: i64,
    pub max_orderbook_age_ms: i64,
    pub open_interest_stale_after_secs: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FeedTiming {
    feed: LiquidityFeedKind,
    exchange_event_time: Option<DateTime<Utc>>,
    transaction_time: Option<DateTime<Utc>>,
    local_received_at: Option<DateTime<Utc>>,
}

pub fn build_engine_snapshot_with_policy(
    policy: &LiquiditySnapshotPolicy,
    refresh_ms: u64,
    state: &mut LiquidityEngineState,
) -> LiquidityEngineSnapshot {
    let mut map = current_liquidity_map_with_policy(
        policy,
        &state.futures_1m,
        state.live_candle.as_ref(),
        state.orderbook.as_ref(),
        latest_trade_price(&state.trade_buffer),
    );
    apply_book_ticker_to_map(&mut map, state.latest_book_ticker.as_ref());
    let now = Utc::now();
    if let Some(depth_sample) = sample_depth(state.orderbook.as_ref(), map.current_price, now) {
        state.depth_history.push(depth_sample);
    }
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
    let emitted_at = Utc::now();
    let mut latency = build_latency_snapshot_with_policy(
        policy,
        state.orderbook.as_ref(),
        state.trade_buffer.last(),
        state.latest_book_ticker.as_ref(),
        now,
        emitted_at,
    );
    state.processing_timings.apply_to(
        &mut latency,
        [
            state.orderbook.as_ref().map(|book| book.last_update_id()),
            state
                .trade_buffer
                .last()
                .and_then(|sample| sample.aggregate_trade_id),
            state
                .latest_book_ticker
                .as_ref()
                .map(|event| event.update_id),
        ],
    );
    let candle_quality =
        closed_candle_history_quality(&state.futures_1m, emitted_at.timestamp_millis());
    let ten_minute_pricing = build_liquidity_ten_minute_facts(
        &state.futures_1m,
        state.live_candle.as_ref(),
        &map,
        emitted_at,
    );

    LiquidityEngineSnapshot {
        generated_at: emitted_at,
        symbol: policy.symbol.clone(),
        refresh_ms,
        map,
        // Historical V1 signal fields stay readable, but are never generated.
        high_signal: None,
        pinned_high_signal: None,
        market_clock: build_market_clock(&latency, now, emitted_at),
        closed_kline_health: ClosedKlineHealthV1 {
            closed_count_10m: candle_quality.closed_count_10m,
            last_closed_age_ms: candle_quality.last_closed_age_ms,
            gap_count_10m: candle_quality.gap_count_10m,
            seed_in_flight: state.kline_seed_in_flight,
            seed_last_success_at: state.kline_seed_last_success_at,
            seed_last_error: state.kline_seed_last_error.clone(),
        },
        signal_age_ms: None,
        is_execution_grade: latency.is_execution_grade,
        book_ticker: state
            .latest_book_ticker
            .as_ref()
            .and_then(book_ticker_snapshot_from_event),
        latency,
        recent_agg_trades: recent_agg_trade_snapshots(&state.trade_buffer, emitted_at),
        depth_behavior: state.latest_depth_behavior.clone(),
        depth_behavior_health: state.depth_behavior_health.clone(),
        open_interest: state
            .open_interest
            .snapshot(emitted_at, policy.open_interest_stale_after_secs),
        ten_minute_pricing: Some(ten_minute_pricing),
    }
}

fn build_liquidity_ten_minute_facts(
    futures_1m: &RollingBuffer<Candle>,
    live_candle: Option<&Candle>,
    map: &LiquidityMap,
    generated_at: DateTime<Utc>,
) -> trading_core::ten_minute_context::TenMinuteBaseFeaturesV1 {
    let generated_at_ms = generated_at.timestamp_millis();
    let window_ms = trading_core::event_contract::SETTLEMENT_HORIZON_SECS as i64 * 1_000;
    let window_start_ms = generated_at_ms.div_euclid(window_ms) * window_ms;
    let anchor = live_candle
        .filter(|candle| candle.open_time == window_start_ms)
        .or_else(|| {
            futures_1m
                .iter()
                .rev()
                .find(|candle| candle.open_time == window_start_ms)
        });
    let current_price = map.current_price;
    let window_open = anchor.map(|candle| candle.open).unwrap_or(0.0);
    let anchor_update = if anchor.is_some() {
        generated_at
    } else {
        DateTime::<Utc>::from_timestamp_millis(window_start_ms.saturating_sub(1))
            .unwrap_or(generated_at)
    };
    let live_window = trading_core::feature_facts::LiveWindowState {
        window_open,
        current_price,
        window_ret: if window_open > 0.0 && current_price > 0.0 {
            current_price / window_open - 1.0
        } else {
            0.0
        },
        window_cross_count: reconstructed_window_cross_count(
            futures_1m,
            live_candle,
            window_start_ms,
            window_open,
            current_price,
        ),
        minute_in_window: ((generated_at_ms - window_start_ms) / 60_000) as u32,
        last_update: anchor_update,
        price_last_update: generated_at,
        price_source: map.current_price_source,
        liquidity_last_update: Some(generated_at),
    };
    build_ten_minute_base_features(
        &futures_1m.values(),
        &[],
        &[],
        &live_window,
        generated_at_ms,
    )
}

fn reconstructed_window_cross_count(
    futures_1m: &RollingBuffer<Candle>,
    live_candle: Option<&Candle>,
    window_start_ms: i64,
    window_open: f64,
    current_price: f64,
) -> usize {
    if window_open <= 0.0 {
        return 0;
    }
    let mut prices = futures_1m
        .iter()
        .filter(|candle| candle.open_time >= window_start_ms)
        .map(|candle| candle.close)
        .collect::<Vec<_>>();
    if let Some(candle) = live_candle.filter(|candle| candle.open_time >= window_start_ms) {
        prices.push(candle.close);
    }
    if current_price > 0.0 && prices.last().is_none_or(|price| *price != current_price) {
        prices.push(current_price);
    }
    prices
        .windows(2)
        .filter(|pair| {
            let left = pair[0] - window_open;
            let right = pair[1] - window_open;
            left.abs() > f64::EPSILON
                && right.abs() > f64::EPSILON
                && left.signum() != right.signum()
        })
        .count()
}

pub fn recent_agg_trade_snapshots(
    trade_buffer: &RollingBuffer<AggTradeSample>,
    now: DateTime<Utc>,
) -> Vec<AggTradeSnapshot> {
    let cutoff = now - chrono::Duration::milliseconds(RECENT_AGG_TRADES_WINDOW_MS);
    let mut trades: Vec<_> = trade_buffer
        .iter()
        .rev()
        .filter(|trade| {
            trade.ts <= now
                && (trade.ts >= cutoff
                    || (trade.local_received_at >= cutoff && trade.local_received_at <= now))
        })
        .take(MAX_RECENT_AGG_TRADES)
        .map(|trade| AggTradeSnapshot {
            aggregate_trade_id: trade.aggregate_trade_id,
            first_trade_id: trade.first_trade_id,
            last_trade_id: trade.last_trade_id,
            ts: trade.ts,
            price: trade.price,
            quantity: trade.quantity,
            aggressive_buy: trade.aggressive_buy,
            exchange_event_time: trade.exchange_event_time,
            transaction_time: trade.transaction_time,
            local_received_at: trade.local_received_at,
            committed_frame: trade.committed_frame.clone(),
        })
        .collect();
    trades.reverse();
    trades
}

pub fn latest_trade_price(trade_buffer: &RollingBuffer<AggTradeSample>) -> Option<f64> {
    trade_buffer.last().map(|trade| trade.price)
}

pub fn current_liquidity_map_with_policy(
    policy: &LiquiditySnapshotPolicy,
    futures_1m: &RollingBuffer<Candle>,
    live_candle: Option<&Candle>,
    orderbook: Option<&OrderBook>,
    latest_trade_price: Option<f64>,
) -> LiquidityMap {
    let (current_price, current_price_source) =
        if let Some(price) = latest_trade_price.filter(|price| *price > 0.0) {
            (price, CurrentPriceSource::AggTradeLast)
        } else if let Some(price) = live_candle
            .map(|candle| candle.close)
            .filter(|price| *price > 0.0)
        {
            (price, CurrentPriceSource::ContinuousKlineLiveClose)
        } else if let Some(price) = futures_1m
            .last()
            .map(|candle| candle.close)
            .filter(|price| *price > 0.0)
        {
            (price, CurrentPriceSource::ContinuousKlineClosedClose)
        } else {
            (0.0, CurrentPriceSource::Unavailable)
        };
    let window_open = find_window_open(futures_1m, live_candle).unwrap_or(current_price);
    let (window_high, window_low) =
        find_window_extremes(futures_1m, live_candle).unwrap_or((current_price, current_price));

    build_liquidity_map_with_policy(
        &policy.levels,
        futures_1m,
        orderbook,
        current_price,
        current_price_source,
        window_open,
        window_high,
        window_low,
    )
}

#[cfg(test)]
mod tests {
    use chrono::{Duration, TimeZone, Utc};

    use trading_core::{
        liquidity_domain::{CurrentPriceSource, LiquidityMap, LiquidityStatus, OrderBookStatus},
        liquidity_service::AggTradeSnapshot,
        market_data::Candle,
        rolling_buffer::RollingBuffer,
    };

    use crate::liquidity_monitor::AggTradeSample;

    use super::{build_liquidity_ten_minute_facts, recent_agg_trade_snapshots};

    #[test]
    fn replays_20260917_agg_trade_age_gate_crossing_without_transport_delay_change() {
        // Original evidence ID 3453581700: T=...02733, E=...02883,
        // local receive=...02896. Only the snapshot clock advances here.
        let at = |ms| Utc.timestamp_millis_opt(ms).single().unwrap();
        let timing = super::FeedTiming {
            feed: trading_core::liquidity_service::LiquidityFeedKind::AggTrade,
            exchange_event_time: Some(at(1789617002883)),
            transaction_time: Some(at(1789617002733)),
            local_received_at: Some(at(1789617002896)),
        };
        let before =
            super::feed_latency_snapshot(timing.clone(), at(1789617004387), at(1789617004387));
        let after = super::feed_latency_snapshot(timing, at(1789617004888), at(1789617004888));
        assert_eq!(before.feed_latency_ms, Some(13));
        assert_eq!(after.feed_latency_ms, Some(13));
        assert_eq!(before.event_age_ms(), Some(1504));
        assert_eq!(after.event_age_ms(), Some(2005));
        // The historical 2000ms predicate switches even though this received
        // trade has no new transmission delay. Only fact age advances.
        assert!(before.event_age_ms().unwrap() <= 2000);
        assert!(after.event_age_ms().unwrap() > 2000);
        assert_eq!(after.total_latency_ms, None);
        assert_eq!(
            after.engine_latency_ms, None,
            "snapshot age is not a measured processing delay"
        );
    }

    #[test]
    fn sub_millisecond_clock_regression_is_not_reported_as_zero_age() {
        let now = Utc.timestamp_millis_opt(1000).single().unwrap();
        let future = now + Duration::microseconds(500);
        let feed = super::feed_latency_snapshot(
            super::FeedTiming {
                feed: trading_core::liquidity_service::LiquidityFeedKind::AggTrade,
                exchange_event_time: Some(future),
                transaction_time: None,
                local_received_at: Some(now),
            },
            now,
            now,
        );
        assert_eq!(feed.feed_latency_ms, None);
        assert_eq!(feed.event_age_ms(), None);
        assert_eq!(feed.timing_v2.unwrap().received_age_ms, Some(0));
    }

    fn trade(id: u64, ts: chrono::DateTime<Utc>) -> AggTradeSample {
        AggTradeSample {
            aggregate_trade_id: Some(id),
            first_trade_id: Some(id * 10),
            last_trade_id: Some(id * 10 + 1),
            ts,
            price: 100_000.0,
            quantity: 1.0,
            aggressive_buy: id % 2 == 0,
            exchange_event_time: Some(ts),
            transaction_time: Some(ts),
            local_received_at: ts,
            committed_frame: None,
        }
    }

    #[test]
    fn recent_snapshot_preserves_committed_frame_evidence_and_legacy_json_omits_it() {
        use trading_core::market_ingress::{
            CommittedMarketFrameEvidenceV1, MarketFeedKind, MarketFrameIdentityV1,
            MarketFrameSourceV1,
        };

        let now = Utc.timestamp_millis_opt(1_800_000).single().unwrap();
        let mut committed_trade = trade(1, now - Duration::milliseconds(250));
        committed_trade.committed_frame = Some(
            CommittedMarketFrameEvidenceV1::new(
                MarketFrameIdentityV1::new(
                    MarketFeedKind::AggTrade,
                    "BTCUSDT",
                    9,
                    3,
                    committed_trade.local_received_at,
                )
                .unwrap(),
                committed_trade.local_received_at + Duration::milliseconds(5),
                MarketFrameSourceV1::WebSocket,
                "b".repeat(64),
            )
            .unwrap(),
        );
        let mut buffer = RollingBuffer::new(8);
        buffer.push(committed_trade);

        let snapshots = recent_agg_trade_snapshots(&buffer, now);
        assert_eq!(
            snapshots[0]
                .committed_frame
                .as_ref()
                .unwrap()
                .identity
                .ingress_sequence,
            9
        );

        let mut json = serde_json::to_value(&snapshots[0]).unwrap();
        json.as_object_mut().unwrap().remove("committed_frame");
        let decoded: AggTradeSnapshot = serde_json::from_value(json).unwrap();
        assert!(decoded.committed_frame.is_none());
    }

    #[test]
    fn recent_agg_trade_snapshot_preserves_recovery_window() {
        let now = Utc.timestamp_millis_opt(1_800_000).single().unwrap();
        let mut buffer = RollingBuffer::new(8);
        buffer.push(trade(1, now - Duration::milliseconds(15_001)));
        buffer.push(trade(2, now - Duration::milliseconds(15_000)));
        buffer.push(trade(3, now - Duration::milliseconds(250)));

        let snapshots = recent_agg_trade_snapshots(&buffer, now);
        let ids = snapshots
            .iter()
            .into_iter()
            .map(|trade| trade.aggregate_trade_id.unwrap())
            .collect::<Vec<_>>();

        assert_eq!(ids, vec![2, 3]);
        assert_eq!(snapshots[0].first_trade_id, Some(20));
        assert_eq!(snapshots[0].last_trade_id, Some(21));
    }

    #[test]
    fn recently_received_recovery_trade_remains_visible_after_its_event_time_is_old() {
        let now = Utc.timestamp_millis_opt(1_800_000).single().unwrap();
        let mut buffer = RollingBuffer::new(8);
        let mut recovered = trade(1, now - Duration::seconds(90));
        recovered.local_received_at = now - Duration::milliseconds(100);
        buffer.push(recovered);
        buffer.push(trade(2, now - Duration::milliseconds(250)));

        let ids = recent_agg_trade_snapshots(&buffer, now)
            .into_iter()
            .map(|trade| trade.aggregate_trade_id.unwrap())
            .collect::<Vec<_>>();
        assert_eq!(ids, vec![1, 2]);
    }

    #[test]
    fn liquidity_exposes_causal_ten_minute_facts_without_model_probability() {
        let generated_at = Utc.timestamp_millis_opt(780_000).single().unwrap();
        let mut futures = RollingBuffer::new(16);
        for minute in 0..=11 {
            let open_time = minute * 60_000;
            let open = 100.0 + minute as f64 * 0.1;
            let close = open + if minute % 2 == 0 { 0.15 } else { -0.08 };
            futures.push(Candle {
                open_time,
                close_time: open_time + 59_999,
                open,
                high: open.max(close) + 0.05,
                low: open.min(close) - 0.05,
                close,
                volume: 10.0,
                is_closed: true,
            });
        }
        let map = LiquidityMap {
            status: LiquidityStatus::Ready,
            orderbook_status: OrderBookStatus::Ready,
            current_price: 101.35,
            current_price_source: CurrentPriceSource::AggTradeLast,
            range_high: None,
            range_low: None,
            window_open: 101.0,
            window_high: Some(101.4),
            window_low: Some(100.95),
            orderbook_summary: None,
            above: Vec::new(),
            below: Vec::new(),
            structure_profiles: Vec::new(),
            monitor: None,
        };

        let facts = build_liquidity_ten_minute_facts(&futures, None, &map, generated_at);

        assert!(facts.ready, "{:?}", facts.blockers);
        assert_eq!(facts.window_start_ms, 600_000);
        assert_eq!(facts.target_settlement_ms, 1_200_000);
        assert_eq!(facts.strike_price, Some(101.0));
        assert_eq!(facts.current_price, Some(101.35));
        assert!(facts.distance_to_strike_bps.is_some());
        assert!(facts.remaining_volatility_bps.is_some());
        assert!(facts.z_to_strike.is_some());
        assert_eq!(facts.spot_perp_lead_bps, None);
        assert_eq!(facts.basis_change_bps, None);
    }

    #[test]
    fn liquidity_does_not_fabricate_a_missing_window_anchor() {
        let generated_at = Utc.timestamp_millis_opt(780_000).single().unwrap();
        let mut futures = RollingBuffer::new(4);
        futures.push(Candle {
            open_time: 660_000,
            close_time: 719_999,
            open: 101.0,
            high: 101.2,
            low: 100.9,
            close: 101.1,
            volume: 10.0,
            is_closed: true,
        });
        let map = LiquidityMap {
            status: LiquidityStatus::CandleOnly,
            orderbook_status: OrderBookStatus::Unavailable,
            current_price: 101.1,
            current_price_source: CurrentPriceSource::ContinuousKlineClosedClose,
            range_high: None,
            range_low: None,
            window_open: 101.0,
            window_high: None,
            window_low: None,
            orderbook_summary: None,
            above: Vec::new(),
            below: Vec::new(),
            structure_profiles: Vec::new(),
            monitor: None,
        };

        let facts = build_liquidity_ten_minute_facts(&futures, None, &map, generated_at);

        assert!(!facts.ready);
        assert!(
            facts
                .blockers
                .iter()
                .any(|reason| reason == "window_anchor_unverified")
        );
        assert_eq!(facts.strike_price, None);
    }
}

pub fn apply_book_ticker_to_map(map: &mut LiquidityMap, book_ticker: Option<&BookTickerEvent>) {
    let Some(snapshot) = book_ticker.and_then(book_ticker_snapshot_from_event) else {
        return;
    };

    match map.orderbook_summary.as_mut() {
        Some(summary) => {
            summary.best_bid = Some(snapshot.bid_price);
            summary.best_ask = Some(snapshot.ask_price);
            summary.spread = Some(snapshot.spread);
            summary.spread_bps = Some(snapshot.spread_bps);
        }
        None => {
            map.orderbook_summary = Some(OrderBookSummary {
                last_update_id: 0,
                best_bid: Some(snapshot.bid_price),
                best_ask: Some(snapshot.ask_price),
                spread: Some(snapshot.spread),
                spread_bps: Some(snapshot.spread_bps),
                visible_bid_notional_usdt: 0.0,
                visible_ask_notional_usdt: 0.0,
                visible_bid_quantity: 0.0,
                visible_ask_quantity: 0.0,
                visible_bid_levels: 0,
                visible_ask_levels: 0,
                top_bids: Vec::new(),
                top_asks: Vec::new(),
            });
        }
    }
}

pub fn book_ticker_snapshot_from_event(event: &BookTickerEvent) -> Option<BookTickerSnapshot> {
    let bid_price: f64 = event.bid_price.parse().ok()?;
    let bid_qty: f64 = event.bid_qty.parse().ok()?;
    let ask_price: f64 = event.ask_price.parse().ok()?;
    let ask_qty: f64 = event.ask_qty.parse().ok()?;
    if bid_price <= 0.0 || ask_price <= 0.0 {
        return None;
    }
    let mid = (bid_price + ask_price) / 2.0;
    let spread = ask_price - bid_price;
    Some(BookTickerSnapshot {
        update_id: event.update_id,
        symbol: event.symbol.clone(),
        bid_price,
        bid_qty,
        ask_price,
        ask_qty,
        spread,
        spread_bps: if mid > 0.0 {
            (spread / mid) * 10_000.0
        } else {
            0.0
        },
    })
}

pub fn build_latency_snapshot_with_policy(
    policy: &LiquiditySnapshotPolicy,
    orderbook: Option<&OrderBook>,
    latest_trade: Option<&AggTradeSample>,
    latest_book_ticker: Option<&BookTickerEvent>,
    engine_processed_at: DateTime<Utc>,
    emitted_at: DateTime<Utc>,
) -> LiquidityLatencySnapshot {
    let depth = orderbook.map(|book| {
        feed_latency_snapshot(
            FeedTiming {
                feed: LiquidityFeedKind::Depth,
                exchange_event_time: book.exchange_event_time(),
                transaction_time: book.transaction_time(),
                local_received_at: book.local_received_at(),
            },
            engine_processed_at,
            emitted_at,
        )
    });
    let agg_trade = latest_trade.map(|trade| {
        feed_latency_snapshot(
            FeedTiming {
                feed: LiquidityFeedKind::AggTrade,
                exchange_event_time: trade.exchange_event_time,
                transaction_time: trade.transaction_time,
                local_received_at: Some(trade.local_received_at),
            },
            engine_processed_at,
            emitted_at,
        )
    });
    let book_ticker = latest_book_ticker.map(|event| {
        feed_latency_snapshot(
            FeedTiming {
                feed: LiquidityFeedKind::BookTicker,
                exchange_event_time: chrono::DateTime::<Utc>::from_timestamp_millis(
                    event.event_time,
                ),
                transaction_time: chrono::DateTime::<Utc>::from_timestamp_millis(
                    event.transaction_time,
                ),
                local_received_at: Some(event.local_received_at),
            },
            engine_processed_at,
            emitted_at,
        )
    });

    let freshest = [&depth, &agg_trade, &book_ticker]
        .into_iter()
        .flatten()
        .filter(|latency| latency.event_age_ms().is_some())
        .min_by_key(|latency| latency.event_age_ms())
        .cloned();
    let max_total_latency_ms = [&depth, &agg_trade, &book_ticker]
        .into_iter()
        .flatten()
        .filter_map(|latency| latency.total_latency_ms)
        .max();
    let max_orderbook_age_ms = orderbook.map(|book| {
        (engine_processed_at - book.updated_at())
            .num_milliseconds()
            .max(0)
    });
    let latency_ok = [&depth, &agg_trade, &book_ticker].into_iter().all(|feed| {
        feed.as_ref()
            .and_then(|feed| feed.event_age_ms())
            .is_some_and(|value| value <= policy.max_signal_latency_ms)
    });
    let orderbook_ok = max_orderbook_age_ms
        .map(|value| value <= policy.max_orderbook_age_ms)
        .unwrap_or(false);

    LiquidityLatencySnapshot {
        depth,
        agg_trade,
        book_ticker,
        freshest,
        max_total_latency_ms,
        max_orderbook_age_ms,
        is_execution_grade: latency_ok && orderbook_ok,
    }
}

pub fn feed_latency_snapshot(
    timing: FeedTiming,
    engine_processed_at: DateTime<Utc>,
    emitted_at: DateTime<Utc>,
) -> FeedLatencySnapshot {
    let feed_latency_ms = match (timing.local_received_at, timing.exchange_event_time) {
        (Some(local_received_at), Some(exchange_event_time)) => {
            let delta = (local_received_at - exchange_event_time).num_milliseconds();
            (local_received_at >= exchange_event_time).then_some(delta)
        }
        _ => None,
    };
    let received_age_ms = timing.local_received_at.and_then(|at| {
        let age = (emitted_at - at).num_milliseconds();
        (emitted_at >= at).then_some(age)
    });
    let event_age_ms = timing.exchange_event_time.and_then(|at| {
        let age = (emitted_at - at).num_milliseconds();
        (emitted_at >= at).then_some(age)
    });

    FeedLatencySnapshot {
        feed: timing.feed,
        exchange_event_time: timing.exchange_event_time,
        transaction_time: timing.transaction_time,
        local_received_at: timing.local_received_at,
        engine_processed_at,
        emitted_at,
        feed_latency_ms,
        engine_latency_ms: None,
        total_latency_ms: None,
        timing_v2: Some(trading_core::liquidity_service::FeedTimingMetricsV2 {
            schema_version: "feed_timing.v2".into(),
            snapshot_started_at: engine_processed_at,
            event_age_ms,
            received_age_ms,
            queue_delay_ms: None,
            processing_latency_us: None,
            processing_completed_at: None,
        }),
    }
}

pub fn build_market_clock(
    latency: &LiquidityLatencySnapshot,
    engine_processed_at: DateTime<Utc>,
    emitted_at: DateTime<Utc>,
) -> MarketClockSnapshot {
    let feeds = [
        latency.depth.as_ref(),
        latency.agg_trade.as_ref(),
        latency.book_ticker.as_ref(),
    ];
    MarketClockSnapshot {
        latest_exchange_event_time: feeds
            .iter()
            .flatten()
            .filter_map(|feed| feed.exchange_event_time)
            .max(),
        latest_transaction_time: feeds
            .iter()
            .flatten()
            .filter_map(|feed| feed.transaction_time)
            .max(),
        latest_local_received_at: feeds
            .iter()
            .flatten()
            .filter_map(|feed| feed.local_received_at)
            .max(),
        engine_processed_at,
        emitted_at,
    }
}

fn find_window_open(
    futures_1m: &RollingBuffer<Candle>,
    live_candle: Option<&Candle>,
) -> Option<f64> {
    if let Some(candle) = live_candle {
        if is_window_anchor(candle.open_time) {
            return Some(candle.open);
        }
    }

    futures_1m
        .iter()
        .rev()
        .find(|c| is_window_anchor(c.open_time))
        .map(|c| c.open)
        .or_else(|| live_candle.map(|c| c.open))
        .or_else(|| futures_1m.last().map(|c| c.open))
}

fn find_window_extremes(
    futures_1m: &RollingBuffer<Candle>,
    live_candle: Option<&Candle>,
) -> Option<(f64, f64)> {
    let reference_open_time = live_candle
        .map(|candle| candle.open_time)
        .or_else(|| futures_1m.last().map(|candle| candle.open_time))?;
    let current_window = window_index(reference_open_time);

    let mut high = f64::MIN;
    let mut low = f64::MAX;
    let mut found = false;

    if let Some(candle) =
        live_candle.filter(|candle| window_index(candle.open_time) == current_window)
    {
        high = high.max(candle.high);
        low = low.min(candle.low);
        found = true;
    }

    for candle in futures_1m.iter().rev() {
        if window_index(candle.open_time) != current_window {
            break;
        }
        high = high.max(candle.high);
        low = low.min(candle.low);
        found = true;
    }

    found.then_some((high, low))
}

fn is_window_anchor(open_time: i64) -> bool {
    ((open_time / 60_000) % trading_core::event_contract::EVENT_WINDOW_MINUTES as i64) == 0
}

fn window_index(open_time: i64) -> i64 {
    open_time / 60_000 / trading_core::event_contract::EVENT_WINDOW_MINUTES as i64
}
