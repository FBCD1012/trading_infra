use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use trading_core::{
    liquidity_microstructure::{
        DepthDeltaTapeMetadata, DepthDeltaTapeRow, DepthLevel, PriceBucketSide,
        classify_depth_delta_levels,
    },
    rolling_buffer::RollingBuffer,
};
use trading_infra::orderbook::OrderBookLevel;

use crate::liquidity_monitor::AggTradeSample;

pub fn build_depth_delta_tape_rows(
    ts_ms: i64,
    metadata: &DepthDeltaTapeMetadata,
    old_bids: &[OrderBookLevel],
    old_asks: &[OrderBookLevel],
    new_bids: &[OrderBookLevel],
    new_asks: &[OrderBookLevel],
    trades: &RollingBuffer<AggTradeSample>,
    since: DateTime<Utc>,
    until: DateTime<Utc>,
) -> Vec<DepthDeltaTapeRow> {
    let bid_executed = executed_depth_levels(PriceBucketSide::Bid, trades, since, until);
    let ask_executed = executed_depth_levels(PriceBucketSide::Ask, trades, since, until);
    rows_with_executions(
        ts_ms,
        metadata,
        old_bids,
        old_asks,
        new_bids,
        new_asks,
        bid_executed,
        ask_executed,
        (until - since).num_milliseconds(),
    )
}

/// Live delayed attribution must select executions by exchange time, not by
/// arrival time: a trade arriving after its depth frame still consumed liquidity.
pub(crate) fn build_depth_delta_tape_rows_exchange_time(
    ts_ms: i64,
    metadata: &DepthDeltaTapeMetadata,
    old_bids: &[OrderBookLevel],
    old_asks: &[OrderBookLevel],
    new_bids: &[OrderBookLevel],
    new_asks: &[OrderBookLevel],
    trades: &RollingBuffer<AggTradeSample>,
    since_ms: i64,
    until_ms: i64,
) -> Vec<DepthDeltaTapeRow> {
    let executed = |side| {
        let mut quantities = BTreeMap::<i64, f64>::new();
        for trade in trades.iter() {
            let t = trade.ts.timestamp_millis();
            let hits = match side {
                PriceBucketSide::Bid => !trade.aggressive_buy,
                PriceBucketSide::Ask => trade.aggressive_buy,
            };
            if t > since_ms && t <= until_ms && hits {
                *quantities
                    .entry((trade.price * 100.0).round() as i64)
                    .or_default() += trade.quantity;
            }
        }
        quantities
            .into_iter()
            .map(|(price, quantity)| DepthLevel {
                price: price as f64 / 100.0,
                quantity,
            })
            .collect()
    };
    rows_with_executions(
        ts_ms,
        metadata,
        old_bids,
        old_asks,
        new_bids,
        new_asks,
        executed(PriceBucketSide::Bid),
        executed(PriceBucketSide::Ask),
        until_ms.saturating_sub(since_ms),
    )
}

fn rows_with_executions(
    ts_ms: i64,
    metadata: &DepthDeltaTapeMetadata,
    old_bids: &[OrderBookLevel],
    old_asks: &[OrderBookLevel],
    new_bids: &[OrderBookLevel],
    new_asks: &[OrderBookLevel],
    bid_executed: Vec<DepthLevel>,
    ask_executed: Vec<DepthLevel>,
    elapsed_ms: i64,
) -> Vec<DepthDeltaTapeRow> {
    let elapsed_secs = elapsed_ms.max(1) as f64 / 1_000.0;
    let mut rows = DepthDeltaTapeRow::from_deltas_with_metadata(
        ts_ms,
        metadata,
        &classify_depth_delta_levels(
            PriceBucketSide::Bid,
            &depth_levels_from_orderbook(old_bids),
            &depth_levels_from_orderbook(new_bids),
            &bid_executed,
            elapsed_secs,
        ),
    );
    rows.extend(DepthDeltaTapeRow::from_deltas_with_metadata(
        ts_ms,
        metadata,
        &classify_depth_delta_levels(
            PriceBucketSide::Ask,
            &depth_levels_from_orderbook(old_asks),
            &depth_levels_from_orderbook(new_asks),
            &ask_executed,
            elapsed_secs,
        ),
    ));
    rows
}

fn depth_levels_from_orderbook(levels: &[OrderBookLevel]) -> Vec<DepthLevel> {
    levels
        .iter()
        .map(|level| DepthLevel {
            price: level.price,
            quantity: level.quantity,
        })
        .collect()
}

fn executed_depth_levels(
    side: PriceBucketSide,
    trades: &RollingBuffer<AggTradeSample>,
    since: DateTime<Utc>,
    until: DateTime<Utc>,
) -> Vec<DepthLevel> {
    let mut by_price = BTreeMap::<i64, f64>::new();
    for trade in trades.iter().rev() {
        if trade.local_received_at <= since {
            break;
        }
        if trade.local_received_at > until {
            continue;
        }
        let hits_side = match side {
            PriceBucketSide::Bid => !trade.aggressive_buy,
            PriceBucketSide::Ask => trade.aggressive_buy,
        };
        if !hits_side {
            continue;
        }
        let key = (trade.price * 100.0).round() as i64;
        *by_price.entry(key).or_default() += trade.quantity;
    }
    by_price
        .into_iter()
        .map(|(price, quantity)| DepthLevel {
            price: price as f64 / 100.0,
            quantity,
        })
        .collect()
}
