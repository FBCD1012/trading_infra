use super::{
    contracts::{TradeReference, DECISION_OFFSET_MS},
    dataset::{build_row, FrozenRollingContext, RollingEntryRowV1},
};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use trading_core::historical_market::HistoricalAggTrade;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct HistoricalContextRow {
    pub window_start_ms: i64,
    pub fixed_window_probability: f64,
    pub fixed_context: Vec<f64>,
    pub provenance: String,
}

pub fn reconstruct_row(
    context: &HistoricalContextRow,
    trades: &[HistoricalAggTrade],
) -> Result<RollingEntryRowV1> {
    ensure!(!trades.is_empty(), "ROLLING_HISTORICAL_EMPTY");
    for (index, trade) in trades.iter().enumerate() {
        trade.validate()?;
        if index > 0 {
            ensure!(
                trades[index - 1].aggregate_id.checked_add(1) == Some(trade.aggregate_id)
                    && trades[index - 1].event_time_ms <= trade.event_time_ms,
                "ROLLING_HISTORICAL_AGG_ID_GAP"
            );
        }
    }
    let decision_ms = context.window_start_ms + DECISION_OFFSET_MS;
    let closed_end_ms = decision_ms.div_euclid(60_000) * 60_000;
    let history_start_ms = closed_end_ms - 20 * 60_000;
    ensure!(
        trades
            .first()
            .is_some_and(|trade| trade.event_time_ms <= history_start_ms + 1_000),
        "ROLLING_HISTORICAL_HISTORY_START"
    );
    let strike = trades
        .iter()
        .find(|trade| trade.event_time_ms >= context.window_start_ms)
        .context("ROLLING_HISTORICAL_STRIKE_MISSING")?;
    ensure!(
        strike.event_time_ms - context.window_start_ms <= 2_000,
        "ROLLING_HISTORICAL_STRIKE_LATE"
    );
    let observed = trades
        .iter()
        .filter(|trade| {
            trade.event_time_ms >= context.window_start_ms && trade.event_time_ms <= decision_ms
        })
        .collect::<Vec<_>>();
    ensure!(!observed.is_empty(), "ROLLING_HISTORICAL_OBSERVED_EMPTY");
    let high = observed
        .iter()
        .map(|trade| trade.price)
        .fold(strike.price, f64::max);
    let low = observed
        .iter()
        .map(|trade| trade.price)
        .fold(strike.price, f64::min);
    let references = trades
        .iter()
        .map(|trade| {
            Ok(TradeReference {
                aggregate_trade_id: i64::try_from(trade.aggregate_id)
                    .context("ROLLING_HISTORICAL_ID_RANGE")?,
                event_time_ms: trade.event_time_ms,
                received_at_ms: trade.event_time_ms,
                price: trade.price,
                quantity: trade.quantity,
                buyer_is_maker: !trade.aggressive_buy,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    build_row(
        FrozenRollingContext {
            window_start_ms: context.window_start_ms,
            feature_as_of_ms: decision_ms,
            fixed_window_probability: context.fixed_window_probability,
            fixed_context: context.fixed_context.clone(),
            depth: None,
            depth_rejection: Some("PUBLIC_ARCHIVE_NO_EXACT_LOCAL_DEPTH".into()),
            strike_price: strike.price,
            observed_high: high,
            observed_low: low,
            trade_history_contiguous_from_ms: history_start_ms,
            provenance: context.provenance.clone(),
        },
        &references,
    )
}
