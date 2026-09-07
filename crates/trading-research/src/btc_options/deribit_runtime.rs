use std::collections::{BTreeMap, BTreeSet};

use anyhow::ensure;
use trading_infra::deribit_options_rest::DeribitOptionTradeWire;

use super::{BtcOptionContractV1, BtcOptionQuoteV1};

const TRADE_BACKFILL_OVERLAP_MS: i64 = 100;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeribitSubscriptionPlanV1 {
    pub channels: Vec<String>,
    pub ticker_contracts: usize,
    pub book_contracts: usize,
}

pub fn build_subscription_plan(
    contracts: &[BtcOptionContractV1],
    quotes: &[BtcOptionQuoteV1],
    maximum_book_contracts: usize,
) -> anyhow::Result<DeribitSubscriptionPlanV1> {
    ensure!(
        !contracts.is_empty(),
        "Deribit BTC option catalogue is empty"
    );
    let quote_by_symbol = quotes
        .iter()
        .map(|quote| (quote.symbol.as_str(), quote))
        .collect::<BTreeMap<_, _>>();
    let mut symbols = contracts
        .iter()
        .map(|contract| contract.symbol.clone())
        .collect::<Vec<_>>();
    symbols.sort();
    symbols.dedup();
    ensure!(
        symbols.len() == contracts.len(),
        "duplicate Deribit option contract"
    );

    let mut ranked_books = contracts
        .iter()
        .map(|contract| {
            let quote = quote_by_symbol.get(contract.symbol.as_str()).copied();
            let gamma_oi = quote
                .and_then(|quote| Some(quote.gamma?.abs() * quote.open_interest?))
                .unwrap_or(0.0);
            let distance = quote
                .and_then(|quote| quote.underlying_price)
                .map(|underlying| (contract.strike - underlying).abs() / underlying)
                .unwrap_or(f64::INFINITY);
            (contract.symbol.clone(), gamma_oi, distance)
        })
        .collect::<Vec<_>>();
    ranked_books.sort_by(|left, right| {
        right
            .1
            .total_cmp(&left.1)
            .then_with(|| left.2.total_cmp(&right.2))
            .then_with(|| left.0.cmp(&right.0))
    });

    let book_symbols = ranked_books
        .into_iter()
        .take(maximum_book_contracts.min(contracts.len()))
        .map(|row| row.0)
        .collect::<BTreeSet<_>>();
    let mut channels = vec![
        "trades.option.BTC.100ms".into(),
        "deribit_price_index.btc_usd".into(),
    ];
    for symbol in &symbols {
        channels.push(format!("ticker.{symbol}.100ms"));
        if book_symbols.contains(symbol) {
            channels.push(format!("book.{symbol}.100ms"));
        }
    }
    Ok(DeribitSubscriptionPlanV1 {
        channels,
        ticker_contracts: symbols.len(),
        book_contracts: book_symbols.len(),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeribitFeedHealthV1 {
    pub last_rest_exchange_ms: Option<i64>,
    pub last_rest_receive_ms: Option<i64>,
    pub last_stream_exchange_ms: Option<i64>,
    pub last_stream_receive_ms: Option<i64>,
    pub maximum_rest_age_ms: i64,
    pub maximum_stream_age_ms: i64,
    pub maximum_future_skew_ms: i64,
}

impl DeribitFeedHealthV1 {
    pub fn is_execution_grade(&self, now_ms: i64) -> bool {
        if now_ms < 0
            || self.maximum_rest_age_ms <= 0
            || self.maximum_stream_age_ms <= 0
            || self.maximum_future_skew_ms < 0
        {
            return false;
        }
        clocks_are_fresh(
            self.last_rest_exchange_ms,
            self.last_rest_receive_ms,
            now_ms,
            self.maximum_rest_age_ms,
            self.maximum_future_skew_ms,
        ) && clocks_are_fresh(
            self.last_stream_exchange_ms,
            self.last_stream_receive_ms,
            now_ms,
            self.maximum_stream_age_ms,
            self.maximum_future_skew_ms,
        )
    }
}

fn clocks_are_fresh(
    exchange_ms: Option<i64>,
    receive_ms: Option<i64>,
    now_ms: i64,
    maximum_age_ms: i64,
    maximum_future_skew_ms: i64,
) -> bool {
    let (Some(exchange_ms), Some(receive_ms)) = (exchange_ms, receive_ms) else {
        return false;
    };
    exchange_ms >= 0
        && receive_ms >= exchange_ms
        && exchange_ms <= now_ms.saturating_add(maximum_future_skew_ms)
        && receive_ms <= now_ms.saturating_add(maximum_future_skew_ms)
        && now_ms.saturating_sub(exchange_ms) <= maximum_age_ms
        && now_ms.saturating_sub(receive_ms) <= maximum_age_ms
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct DeribitTradeCursorV1 {
    high_watermarks: BTreeMap<String, u64>,
    latest_trade_time_ms: Option<i64>,
}

impl DeribitTradeCursorV1 {
    pub fn accept_batch(
        &mut self,
        mut rows: Vec<DeribitOptionTradeWire>,
    ) -> Vec<DeribitOptionTradeWire> {
        rows.sort_by_key(|row| (row.timestamp_ms, row.instrument_name.clone(), row.trade_seq));
        let mut accepted = Vec::with_capacity(rows.len());
        for row in rows {
            let seen = self
                .high_watermarks
                .get(&row.instrument_name)
                .copied()
                .unwrap_or(0);
            if row.trade_seq <= seen {
                continue;
            }
            self.high_watermarks
                .insert(row.instrument_name.clone(), row.trade_seq);
            self.latest_trade_time_ms = Some(
                self.latest_trade_time_ms
                    .unwrap_or(row.timestamp_ms)
                    .max(row.timestamp_ms),
            );
            accepted.push(row);
        }
        accepted
    }

    pub fn backfill_start_ms(&self) -> Option<i64> {
        self.latest_trade_time_ms
            .map(|value| value.saturating_sub(TRADE_BACKFILL_OVERLAP_MS))
    }
}
