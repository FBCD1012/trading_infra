use std::collections::HashMap;

use serde::Serialize;

use crate::crowd_entry::monte_carlo_input::{MonteCarloTradeV1, five_second_returns_bps};

pub const TRADE_RESERVOIR_RETENTION_MS: i64 = 60_000;
pub const TRADE_RESERVOIR_CAPACITY: usize = 4_096;

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct TradeReservoirDiagnosticsV1 {
    pub retained_trade_count: usize,
    pub residual_count: usize,
    pub aggressive_buy_count: usize,
    pub aggressive_sell_count: usize,
    pub aggressive_buy_quantity: f64,
    pub aggressive_sell_quantity: f64,
    pub history_span_ms: i64,
    pub newest_trade_age_ms: Option<i64>,
    pub duplicate_count: u64,
    pub invalid_rejection_count: u64,
    pub future_rejection_count: u64,
    pub identity_conflict_count: u64,
    pub expired_count: u64,
    pub capacity_eviction_count: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TradeReservoirSnapshotV1 {
    pub observed_at_ms: i64,
    pub trades: Vec<MonteCarloTradeV1>,
    pub diagnostics: TradeReservoirDiagnosticsV1,
}

#[derive(Debug, Default)]
struct TradeReservoirCounters {
    duplicate_count: u64,
    invalid_rejection_count: u64,
    future_rejection_count: u64,
    identity_conflict_count: u64,
    expired_count: u64,
    capacity_eviction_count: u64,
}

#[derive(Debug)]
pub struct TradeReservoir {
    retention_ms: i64,
    capacity: usize,
    trades_by_id: HashMap<u64, MonteCarloTradeV1>,
    counters: TradeReservoirCounters,
}

impl Default for TradeReservoir {
    fn default() -> Self {
        Self::new(TRADE_RESERVOIR_RETENTION_MS, TRADE_RESERVOIR_CAPACITY)
    }
}

impl TradeReservoir {
    pub fn new(retention_ms: i64, capacity: usize) -> Self {
        assert!(
            retention_ms > 0,
            "trade reservoir retention must be positive"
        );
        assert!(capacity > 0, "trade reservoir capacity must be positive");
        Self {
            retention_ms,
            capacity,
            trades_by_id: HashMap::with_capacity(capacity),
            counters: TradeReservoirCounters::default(),
        }
    }

    pub fn observe(
        &mut self,
        observed_at_ms: i64,
        trades: impl IntoIterator<Item = MonteCarloTradeV1>,
    ) -> TradeReservoirSnapshotV1 {
        for trade in trades {
            if !valid_trade(&trade) {
                self.counters.invalid_rejection_count =
                    self.counters.invalid_rejection_count.saturating_add(1);
                continue;
            }
            if trade.ts_ms > observed_at_ms {
                self.counters.future_rejection_count =
                    self.counters.future_rejection_count.saturating_add(1);
                continue;
            }
            match self.trades_by_id.get(&trade.aggregate_trade_id) {
                Some(existing) if existing == &trade => {
                    self.counters.duplicate_count = self.counters.duplicate_count.saturating_add(1);
                }
                Some(_) => {
                    self.counters.identity_conflict_count =
                        self.counters.identity_conflict_count.saturating_add(1);
                }
                None => {
                    self.trades_by_id.insert(trade.aggregate_trade_id, trade);
                }
            }
        }
        self.prune(observed_at_ms);
        self.snapshot(observed_at_ms)
    }

    pub fn snapshot(&self, observed_at_ms: i64) -> TradeReservoirSnapshotV1 {
        let mut trades = self.trades_by_id.values().cloned().collect::<Vec<_>>();
        trades.sort_by_key(|trade| (trade.ts_ms, trade.aggregate_trade_id));
        let aggressive_buy_count = trades.iter().filter(|trade| trade.aggressive_buy).count();
        let aggressive_sell_count = trades.len().saturating_sub(aggressive_buy_count);
        let aggressive_buy_quantity = trades
            .iter()
            .filter(|trade| trade.aggressive_buy)
            .map(|trade| trade.quantity)
            .sum();
        let aggressive_sell_quantity = trades
            .iter()
            .filter(|trade| !trade.aggressive_buy)
            .map(|trade| trade.quantity)
            .sum();
        let history_span_ms = trades
            .first()
            .zip(trades.last())
            .map_or(0, |(first, last)| last.ts_ms.saturating_sub(first.ts_ms));
        let newest_trade_age_ms = trades
            .last()
            .map(|trade| observed_at_ms.saturating_sub(trade.ts_ms));
        TradeReservoirSnapshotV1 {
            observed_at_ms,
            diagnostics: TradeReservoirDiagnosticsV1 {
                retained_trade_count: trades.len(),
                residual_count: five_second_returns_bps(&trades).len(),
                aggressive_buy_count,
                aggressive_sell_count,
                aggressive_buy_quantity,
                aggressive_sell_quantity,
                history_span_ms,
                newest_trade_age_ms,
                duplicate_count: self.counters.duplicate_count,
                invalid_rejection_count: self.counters.invalid_rejection_count,
                future_rejection_count: self.counters.future_rejection_count,
                identity_conflict_count: self.counters.identity_conflict_count,
                expired_count: self.counters.expired_count,
                capacity_eviction_count: self.counters.capacity_eviction_count,
            },
            trades,
        }
    }

    fn prune(&mut self, observed_at_ms: i64) {
        let cutoff = observed_at_ms.saturating_sub(self.retention_ms);
        let expired_ids = self
            .trades_by_id
            .values()
            .filter(|trade| trade.ts_ms < cutoff)
            .map(|trade| trade.aggregate_trade_id)
            .collect::<Vec<_>>();
        for id in expired_ids {
            if self.trades_by_id.remove(&id).is_some() {
                self.counters.expired_count = self.counters.expired_count.saturating_add(1);
            }
        }

        if self.trades_by_id.len() <= self.capacity {
            return;
        }
        let mut oldest = self
            .trades_by_id
            .values()
            .map(|trade| (trade.ts_ms, trade.aggregate_trade_id))
            .collect::<Vec<_>>();
        oldest.sort_unstable();
        let remove_count = oldest.len().saturating_sub(self.capacity);
        for (_, id) in oldest.into_iter().take(remove_count) {
            if self.trades_by_id.remove(&id).is_some() {
                self.counters.capacity_eviction_count =
                    self.counters.capacity_eviction_count.saturating_add(1);
            }
        }
    }
}

fn valid_trade(trade: &MonteCarloTradeV1) -> bool {
    trade.ts_ms >= 0
        && trade.price.is_finite()
        && trade.price > 0.0
        && trade.quantity.is_finite()
        && trade.quantity > 0.0
}

#[cfg(test)]
mod tests {
    use crate::crowd_entry::monte_carlo_input::MonteCarloTradeV1;

    use super::TradeReservoir;

    fn trade(aggregate_trade_id: u64, ts_ms: i64, aggressive_buy: bool) -> MonteCarloTradeV1 {
        MonteCarloTradeV1 {
            aggregate_trade_id,
            ts_ms,
            price: 100_000.0 + aggregate_trade_id as f64,
            quantity: aggregate_trade_id as f64,
            aggressive_buy,
        }
    }

    #[test]
    fn overlapping_short_snapshots_accumulate_without_duplicates() {
        let mut reservoir = TradeReservoir::default();
        reservoir.observe(10_000, vec![trade(1, 8_500, false), trade(2, 9_000, true)]);
        let snapshot =
            reservoir.observe(11_000, vec![trade(2, 9_000, true), trade(3, 10_500, false)]);

        assert_eq!(
            snapshot
                .trades
                .iter()
                .map(|trade| trade.aggregate_trade_id)
                .collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
        assert_eq!(snapshot.diagnostics.retained_trade_count, 3);
        assert_eq!(snapshot.diagnostics.residual_count, 1);
        assert_eq!(snapshot.diagnostics.aggressive_buy_count, 1);
        assert_eq!(snapshot.diagnostics.aggressive_sell_count, 2);
        assert_eq!(snapshot.diagnostics.aggressive_buy_quantity, 2.0);
        assert_eq!(snapshot.diagnostics.aggressive_sell_quantity, 4.0);
        assert_eq!(snapshot.diagnostics.history_span_ms, 2_000);
        assert_eq!(snapshot.diagnostics.newest_trade_age_ms, Some(500));
        assert_eq!(snapshot.diagnostics.duplicate_count, 1);
    }

    #[test]
    fn retention_and_capacity_remove_the_oldest_trades() {
        let mut reservoir = TradeReservoir::new(60_000, 3);
        reservoir.observe(
            100_000,
            vec![
                trade(1, 39_999, false),
                trade(2, 40_000, true),
                trade(3, 80_000, false),
                trade(4, 90_000, true),
                trade(5, 99_000, false),
            ],
        );

        let snapshot = reservoir.snapshot(100_000);
        assert_eq!(
            snapshot
                .trades
                .iter()
                .map(|trade| trade.aggregate_trade_id)
                .collect::<Vec<_>>(),
            vec![3, 4, 5]
        );
        assert_eq!(snapshot.diagnostics.expired_count, 1);
        assert_eq!(snapshot.diagnostics.capacity_eviction_count, 1);
    }

    #[test]
    fn invalid_future_and_conflicting_identity_records_are_rejected() {
        let mut reservoir = TradeReservoir::default();
        reservoir.observe(
            10_000,
            vec![
                trade(1, 9_000, true),
                trade(2, 10_001, false),
                MonteCarloTradeV1 {
                    price: f64::NAN,
                    ..trade(3, 9_500, false)
                },
            ],
        );
        let snapshot = reservoir.observe(11_000, vec![trade(1, 10_500, false)]);

        assert_eq!(snapshot.trades.len(), 1);
        assert_eq!(snapshot.diagnostics.future_rejection_count, 1);
        assert_eq!(snapshot.diagnostics.invalid_rejection_count, 1);
        assert_eq!(snapshot.diagnostics.identity_conflict_count, 1);
    }

    #[test]
    fn out_of_order_input_is_sorted_by_timestamp_then_identity() {
        let mut reservoir = TradeReservoir::default();
        let snapshot = reservoir.observe(
            10_000,
            vec![
                trade(3, 9_000, false),
                trade(2, 8_000, true),
                trade(1, 9_000, false),
            ],
        );

        assert_eq!(
            snapshot
                .trades
                .iter()
                .map(|trade| trade.aggregate_trade_id)
                .collect::<Vec<_>>(),
            vec![2, 1, 3]
        );
    }
}
