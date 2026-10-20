use std::collections::HashSet;

use chrono::{DateTime, Utc};

use crate::{
    liquidity::microstructure::{ShadowOrderMode, ShadowOrderSide, ShadowQueueOrder},
    liquidity::service::contracts::AggTradeSnapshot,
    types::MarketDirection,
};

use super::{
    SHADOW_POST_WINDOW_MS,
    csv::{ShadowQueueCsvRow, format_local_time_ms},
    directional_bps,
    point::LiquidityTapePoint,
};

#[derive(Debug, Clone)]
pub(super) struct ShadowQueueEvent {
    event_id: String,
    alpha: String,
    direction: MarketDirection,
    signal_ts: i64,
    pub(super) end_ts: i64,
    entry_price: f64,
    orders: Vec<ShadowQueueOrder>,
    applied_trade_keys: HashSet<String>,
}

impl ShadowQueueEvent {
    pub(super) fn new(
        event_id: String,
        alpha: String,
        direction: MarketDirection,
        signal_ts: i64,
        entry_price: f64,
    ) -> Self {
        let side = match direction {
            MarketDirection::Long => ShadowOrderSide::Buy,
            MarketDirection::Short => ShadowOrderSide::Sell,
            MarketDirection::Range => ShadowOrderSide::Buy,
        };
        let improve_tick = 0.5;
        let improve_price = match side {
            ShadowOrderSide::Buy => entry_price - improve_tick,
            ShadowOrderSide::Sell => entry_price + improve_tick,
        };
        Self {
            event_id,
            alpha,
            direction,
            signal_ts,
            end_ts: signal_ts + SHADOW_POST_WINDOW_MS,
            entry_price,
            orders: vec![
                ShadowQueueOrder::new(
                    ShadowOrderMode::Passive,
                    side,
                    entry_price,
                    1.0,
                    5.0,
                    signal_ts,
                ),
                ShadowQueueOrder::new(
                    ShadowOrderMode::QueueJoin,
                    side,
                    entry_price,
                    1.0,
                    2.0,
                    signal_ts,
                ),
                ShadowQueueOrder::new(
                    ShadowOrderMode::QueueImprove,
                    side,
                    improve_price,
                    1.0,
                    0.5,
                    signal_ts,
                ),
                ShadowQueueOrder::new(
                    ShadowOrderMode::TakerBaseline,
                    side,
                    entry_price,
                    1.0,
                    0.0,
                    signal_ts,
                ),
            ],
            applied_trade_keys: HashSet::new(),
        }
    }

    pub(super) fn contains(&self, ts: DateTime<Utc>) -> bool {
        let ts = ts.timestamp_millis();
        ts >= self.signal_ts && ts <= self.end_ts
    }

    pub(super) fn initial_rows(&self) -> Vec<ShadowQueueCsvRow> {
        self.orders
            .iter()
            .map(|order| self.row_for_order(order, self.signal_ts, self.entry_price))
            .collect()
    }

    pub(super) fn observe(&mut self, point: &LiquidityTapePoint) -> Vec<ShadowQueueCsvRow> {
        let ts_ms = point.ts.timestamp_millis();
        for trade in &point.recent_agg_trades {
            let trade_ts_ms = trade.ts.timestamp_millis();
            if trade_ts_ms <= self.signal_ts || trade_ts_ms > ts_ms {
                continue;
            }
            if self.applied_trade_keys.insert(trade_key(trade)) {
                for order in &mut self.orders {
                    order.apply_trade(
                        trade.price,
                        trade.quantity,
                        trade.aggressive_buy,
                        trade_ts_ms,
                    );
                }
            }
        }
        self.orders
            .iter()
            .map(|order| self.row_for_order(order, ts_ms, point.price))
            .collect()
    }

    fn row_for_order(
        &self,
        order: &ShadowQueueOrder,
        point_ts_ms: i64,
        point_price: f64,
    ) -> ShadowQueueCsvRow {
        let markout_bps = order.markout_bps(point_price);
        ShadowQueueCsvRow {
            event_id: self.event_id.clone(),
            alpha: self.alpha.clone(),
            direction: crate::app::display::cn_direction(self.direction).to_string(),
            signal_time: format_local_time_ms(self.signal_ts),
            point_time: format_local_time_ms(point_ts_ms),
            horizon_sec: (point_ts_ms - self.signal_ts) / 1_000,
            mode: format!("{:?}", order.mode),
            side: format!("{:?}", order.side),
            intended_price: order.intended_price,
            remaining_queue_ahead_qty: order.queue_ahead_qty,
            filled_qty: order.filled_qty,
            fill_model: match order.mode {
                ShadowOrderMode::TakerBaseline => "ImmediateBaseline".to_string(),
                _ => "AggTradeQueue".to_string(),
            },
            estimated_fill_time_ms: order.fill_time_ms,
            fill_rate: order.fill_rate(),
            missed_move_rate: missed_move_rate(
                self.direction,
                self.entry_price,
                point_price,
                order,
            ),
            markout_bps,
            toxic_fill: markout_bps.is_some_and(|markout| markout < 0.0),
        }
    }
}

fn trade_key(trade: &AggTradeSnapshot) -> String {
    if let Some(aggregate_trade_id) = trade.aggregate_trade_id {
        return format!("id:{aggregate_trade_id}");
    }
    format!(
        "fallback:{}:{:.8}:{:.8}:{}:{}",
        trade.ts.timestamp_millis(),
        trade.price,
        trade.quantity,
        trade.aggressive_buy,
        trade.local_received_at.timestamp_millis()
    )
}

fn missed_move_rate(
    direction: MarketDirection,
    entry_price: f64,
    point_price: f64,
    order: &ShadowQueueOrder,
) -> f64 {
    if order.fill_rate() > 0.0 {
        return 0.0;
    }
    directional_bps(direction, entry_price, point_price).max(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::liquidity::{domain::types::DataConfidence, service::contracts::AggTradeSnapshot};

    fn point_at(ts_ms: i64, trades: Vec<AggTradeSnapshot>) -> LiquidityTapePoint {
        LiquidityTapePoint {
            ts: DateTime::<Utc>::from_timestamp_millis(ts_ms).expect("valid timestamp"),
            price: 100.0,
            price_source: "AggTradeLast".to_string(),
            data_confidence: DataConfidence::High,
            execution_grade: true,
            cvd_trend: "Down".to_string(),
            cvd_delta_10s: Some(-1.0),
            cvd_delta_60s: Some(-1.0),
            flow_state: "EffectiveImpulse".to_string(),
            flow_decay_score: Some(1.0),
            price_change_10s_bps: Some(-1.0),
            price_change_30s_bps: Some(-1.0),
            price_change_60s_bps: Some(-1.0),
            price_change_180s_bps: Some(-1.0),
            price_change_300s_bps: Some(-1.0),
            price_change_600s_bps: Some(-1.0),
            depth_pressure: "BuyStrengthening".to_string(),
            max_latency_ms: Some(10),
            orderbook_age_ms: Some(10),
            liq_long_10m: 0.0,
            liq_short_10m: 0.0,
            liq_net_10m: 0.0,
            liq_events_10m: 0,
            vp_10m_poc: Some(100.0),
            vp_10m_position: "AtPoc".to_string(),
            vp_10m_delta: Some(0.0),
            recent_agg_trades: trades,
        }
    }

    fn trade(trade_id: u64, ts_ms: i64, quantity: f64, aggressive_buy: bool) -> AggTradeSnapshot {
        AggTradeSnapshot {
            aggregate_trade_id: Some(trade_id),
            first_trade_id: None,
            last_trade_id: None,
            ts: DateTime::<Utc>::from_timestamp_millis(ts_ms).expect("valid timestamp"),
            price: 100.0,
            quantity,
            aggressive_buy,
            exchange_event_time: None,
            transaction_time: None,
            local_received_at: DateTime::<Utc>::from_timestamp_millis(ts_ms)
                .expect("valid timestamp"),
            committed_frame: None,
        }
    }

    #[test]
    fn observe_consumes_matching_agg_trades_once_and_respects_queue_ahead() {
        let signal_ts = 1_000_000;
        let mut event = ShadowQueueEvent::new(
            "event-1".to_string(),
            "R2S-HQ".to_string(),
            MarketDirection::Short,
            signal_ts,
            100.0,
        );

        let first_trade = trade(1, signal_ts + 1_000, 1.0, true);
        event.observe(&point_at(signal_ts + 1_000, vec![first_trade.clone()]));
        let queue_join = event
            .orders
            .iter()
            .find(|order| order.mode == ShadowOrderMode::QueueJoin)
            .expect("queue join order");
        assert_eq!(queue_join.queue_ahead_qty, 1.0);
        assert_eq!(queue_join.fill_rate(), 0.0);

        event.observe(&point_at(signal_ts + 2_000, vec![first_trade]));
        let queue_join = event
            .orders
            .iter()
            .find(|order| order.mode == ShadowOrderMode::QueueJoin)
            .expect("queue join order");
        assert_eq!(queue_join.queue_ahead_qty, 1.0);

        event.observe(&point_at(
            signal_ts + 3_000,
            vec![trade(2, signal_ts + 3_000, 2.0, true)],
        ));
        let queue_join = event
            .orders
            .iter()
            .find(|order| order.mode == ShadowOrderMode::QueueJoin)
            .expect("queue join order");
        assert_eq!(queue_join.fill_rate(), 1.0);
        assert_eq!(queue_join.fill_time_ms, Some(3_000));
    }

    #[test]
    fn observe_ignores_wrong_aggressor_for_passive_side() {
        let signal_ts = 1_000_000;
        let mut event = ShadowQueueEvent::new(
            "event-2".to_string(),
            "R2S-HQ".to_string(),
            MarketDirection::Short,
            signal_ts,
            100.0,
        );

        event.observe(&point_at(
            signal_ts + 1_000,
            vec![trade(1, signal_ts + 1_000, 100.0, false)],
        ));
        let queue_join = event
            .orders
            .iter()
            .find(|order| order.mode == ShadowOrderMode::QueueJoin)
            .expect("queue join order");
        assert_eq!(queue_join.fill_rate(), 0.0);
        assert_eq!(queue_join.queue_ahead_qty, 2.0);
    }

    #[test]
    fn shadow_queue_event_runs_for_600_seconds() {
        let signal_ts = 1_000_000;
        let event = ShadowQueueEvent::new(
            "event-3".to_string(),
            "R2S-HQ".to_string(),
            MarketDirection::Long,
            signal_ts,
            100.0,
        );

        assert!(
            event.contains(DateTime::<Utc>::from_timestamp_millis(signal_ts + 600_000).unwrap())
        );
        assert!(
            !event.contains(DateTime::<Utc>::from_timestamp_millis(signal_ts + 600_001).unwrap())
        );
    }
}
