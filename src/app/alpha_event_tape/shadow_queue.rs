use chrono::{DateTime, Utc};

use crate::{
    liquidity::microstructure::{ShadowOrderMode, ShadowOrderSide, ShadowQueueOrder},
    types::MarketDirection,
};

use super::{
    POST_WINDOW_MS,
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
            end_ts: signal_ts + POST_WINDOW_MS,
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
        for order in &mut self.orders {
            if order.fill_time_ms.is_none() && shadow_order_touched(order, point.price) {
                order.filled_qty = order.quantity;
                order.fill_time_ms = Some((ts_ms - order.created_at_ms).max(0));
                order.fill_price = Some(order.intended_price);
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

fn shadow_order_touched(order: &ShadowQueueOrder, price: f64) -> bool {
    match order.side {
        ShadowOrderSide::Buy => price <= order.intended_price,
        ShadowOrderSide::Sell => price >= order.intended_price,
    }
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
