use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum ShadowOrderMode {
    Passive,
    QueueJoin,
    QueueImprove,
    TakerBaseline,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum ShadowOrderSide {
    Buy,
    Sell,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ShadowQueueOrder {
    pub mode: ShadowOrderMode,
    pub side: ShadowOrderSide,
    pub intended_price: f64,
    pub quantity: f64,
    pub queue_ahead_qty: f64,
    pub created_at_ms: i64,
    pub filled_qty: f64,
    pub fill_time_ms: Option<i64>,
    pub fill_price: Option<f64>,
}

impl ShadowQueueOrder {
    pub fn new(
        mode: ShadowOrderMode,
        side: ShadowOrderSide,
        intended_price: f64,
        quantity: f64,
        queue_ahead_qty: f64,
        created_at_ms: i64,
    ) -> Self {
        let mut order = Self {
            mode,
            side,
            intended_price,
            quantity,
            queue_ahead_qty,
            created_at_ms,
            filled_qty: 0.0,
            fill_time_ms: None,
            fill_price: None,
        };
        if mode == ShadowOrderMode::TakerBaseline {
            order.filled_qty = quantity.max(0.0);
            order.fill_time_ms = Some(0);
            order.fill_price = Some(intended_price);
        }
        order
    }

    pub fn apply_trade(
        &mut self,
        trade_price: f64,
        trade_qty: f64,
        aggressive_buy: bool,
        trade_ts_ms: i64,
    ) {
        if self.fill_time_ms.is_some()
            || trade_qty <= 0.0
            || !self.trade_hits_order(trade_price, aggressive_buy)
        {
            return;
        }

        let mut remaining_trade = trade_qty;
        let queue_consumed = self.queue_ahead_qty.min(remaining_trade);
        self.queue_ahead_qty -= queue_consumed;
        remaining_trade -= queue_consumed;

        if self.queue_ahead_qty <= f64::EPSILON && remaining_trade > 0.0 {
            let fill = (self.quantity - self.filled_qty).min(remaining_trade);
            self.filled_qty += fill;
            if self.filled_qty + f64::EPSILON >= self.quantity {
                self.fill_time_ms = Some((trade_ts_ms - self.created_at_ms).max(0));
                self.fill_price = Some(self.intended_price);
            }
        }
    }

    pub fn fill_rate(&self) -> f64 {
        if self.quantity <= f64::EPSILON {
            0.0
        } else {
            (self.filled_qty / self.quantity).clamp(0.0, 1.0)
        }
    }

    pub fn markout_bps(&self, future_price: f64) -> Option<f64> {
        let fill_price = self.fill_price?;
        if fill_price <= f64::EPSILON || !future_price.is_finite() {
            return None;
        }
        let raw = (future_price / fill_price - 1.0) * 10_000.0;
        Some(match self.side {
            ShadowOrderSide::Buy => raw,
            ShadowOrderSide::Sell => -raw,
        })
    }

    pub fn is_toxic_fill(&self, future_price: f64) -> bool {
        self.markout_bps(future_price)
            .is_some_and(|markout| markout < 0.0)
    }

    fn trade_hits_order(&self, trade_price: f64, aggressive_buy: bool) -> bool {
        match self.side {
            ShadowOrderSide::Buy => !aggressive_buy && trade_price <= self.intended_price,
            ShadowOrderSide::Sell => aggressive_buy && trade_price >= self.intended_price,
        }
    }
}
