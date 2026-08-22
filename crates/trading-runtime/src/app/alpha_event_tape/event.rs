use chrono::{DateTime, Utc};

use crate::types::MarketDirection;

use super::{POST_WINDOW_MS, PRE_WINDOW_MS, directional_bps, point::LiquidityTapePoint};

#[derive(Debug, Clone)]
pub(super) struct AlphaLiquidityEvent {
    pub(super) event_id: String,
    pub(super) signal_ts: i64,
    pub(super) end_ts: i64,
    pub(super) alpha: String,
    pub(super) direction: MarketDirection,
    pub(super) entry_price: f64,
    pub(super) pre_points: usize,
    pub(super) post_points: usize,
    pub(super) first_price: Option<f64>,
    pub(super) last_price: Option<f64>,
    pub(super) max_favorable_bps: f64,
    pub(super) max_adverse_bps: f64,
    pub(super) cvd_start: Option<f64>,
    pub(super) cvd_last: Option<f64>,
    pub(super) depth_start: String,
    pub(super) depth_last: String,
    pub(super) liq_net_start: Option<f64>,
    pub(super) liq_net_last: Option<f64>,
}

impl AlphaLiquidityEvent {
    pub(super) fn new(
        event_id: String,
        signal_ts: i64,
        alpha: String,
        direction: MarketDirection,
        entry_price: f64,
    ) -> Self {
        Self {
            event_id,
            signal_ts,
            end_ts: signal_ts + POST_WINDOW_MS,
            alpha,
            direction,
            entry_price,
            pre_points: 0,
            post_points: 0,
            first_price: None,
            last_price: None,
            max_favorable_bps: 0.0,
            max_adverse_bps: 0.0,
            cvd_start: None,
            cvd_last: None,
            depth_start: "-".to_string(),
            depth_last: "-".to_string(),
            liq_net_start: None,
            liq_net_last: None,
        }
    }

    pub(super) fn contains(&self, ts: DateTime<Utc>) -> bool {
        let ts = ts.timestamp_millis();
        ts >= self.signal_ts - PRE_WINDOW_MS && ts <= self.end_ts
    }

    pub(super) fn observe(&mut self, point: &LiquidityTapePoint) {
        if point.ts.timestamp_millis() < self.signal_ts {
            self.pre_points += 1;
        } else {
            self.post_points += 1;
        }
        if self.first_price.is_none() {
            self.first_price = Some(point.price);
            self.cvd_start = point.cvd_delta_60s;
            self.depth_start = point.depth_pressure.clone();
            self.liq_net_start = Some(point.liq_net_10m);
        }
        self.last_price = Some(point.price);
        self.cvd_last = point.cvd_delta_60s;
        self.depth_last = point.depth_pressure.clone();
        self.liq_net_last = Some(point.liq_net_10m);
        let directional_bps = directional_bps(self.direction, self.entry_price, point.price);
        self.max_favorable_bps = self.max_favorable_bps.max(directional_bps);
        self.max_adverse_bps = self.max_adverse_bps.min(directional_bps);
    }
}
