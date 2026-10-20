use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use trading_core::liquidity_domain::OrderBookStatus;
use trading_core::range_depth::SnapshotDepthCoverageV1;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct OrderBookLevel {
    pub price: f64,
    pub quantity: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DepthSnapshot {
    pub last_update_id: u64,
    pub bids: Vec<OrderBookLevel>,
    pub asks: Vec<OrderBookLevel>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DepthUpdate {
    pub event_time: i64,
    pub transaction_time: Option<i64>,
    pub local_received_at: DateTime<Utc>,
    pub first_update_id: u64,
    pub final_update_id: u64,
    pub previous_final_update_id: Option<u64>,
    pub bids: Vec<OrderBookLevel>,
    pub asks: Vec<OrderBookLevel>,
}

#[derive(Debug, Clone)]
pub struct OrderBook {
    snapshot_depth_coverage: Option<SnapshotDepthCoverageV1>,
    bids: BTreeMap<i64, f64>,
    asks: BTreeMap<i64, f64>,
    last_update_id: u64,
    status: OrderBookStatus,
    updated_at: DateTime<Utc>,
    exchange_event_time: Option<DateTime<Utc>>,
    transaction_time: Option<DateTime<Utc>>,
    local_received_at: Option<DateTime<Utc>>,
}

impl OrderBook {
    pub fn from_snapshot(snapshot: DepthSnapshot) -> Self {
        let snapshot_depth_coverage = snapshot_coverage(&snapshot);
        let mut book = Self {
            snapshot_depth_coverage,
            bids: BTreeMap::new(),
            asks: BTreeMap::new(),
            last_update_id: snapshot.last_update_id,
            status: OrderBookStatus::Ready,
            updated_at: Utc::now(),
            exchange_event_time: None,
            transaction_time: None,
            local_received_at: None,
        };
        for level in snapshot.bids {
            book.set_bid(level);
        }
        for level in snapshot.asks {
            book.set_ask(level);
        }
        book
    }

    pub fn apply_update(&mut self, update: DepthUpdate) -> bool {
        if self.status == OrderBookStatus::Stale {
            return false;
        }

        if update.final_update_id < self.last_update_id {
            return true;
        }

        if let Some(previous) = update.previous_final_update_id {
            let bridges_rest_snapshot = self.local_received_at.is_none()
                && update.first_update_id <= self.last_update_id
                && update.final_update_id >= self.last_update_id;
            if previous != self.last_update_id && !bridges_rest_snapshot {
                self.status = OrderBookStatus::Stale;
                return false;
            }
        } else if !(update.first_update_id <= self.last_update_id
            && update.final_update_id >= self.last_update_id)
        {
            self.status = OrderBookStatus::Stale;
            return false;
        }

        for level in update.bids {
            self.set_bid(level);
        }
        for level in update.asks {
            self.set_ask(level);
        }
        self.last_update_id = update.final_update_id;
        self.exchange_event_time =
            chrono::DateTime::<Utc>::from_timestamp_millis(update.event_time);
        self.transaction_time = update
            .transaction_time
            .and_then(chrono::DateTime::<Utc>::from_timestamp_millis);
        self.local_received_at = Some(update.local_received_at);
        self.updated_at = update.local_received_at;
        true
    }

    pub fn status(&self) -> OrderBookStatus {
        self.status
    }

    /// A successful apply can be an ignored old delta; bind facts to the
    /// identity actually applied, not merely a received frame.
    pub fn matches_applied_depth(&self, update_id: u64, event_ms: i64, received_ms: i64) -> bool {
        self.status == OrderBookStatus::Ready
            && self.last_update_id == update_id
            && self.exchange_event_time.map(|t| t.timestamp_millis()) == Some(event_ms)
            && self.local_received_at.map(|t| t.timestamp_millis()) == Some(received_ms)
    }

    /// A distant delta is not proof of completeness between it and the snapshot.
    pub fn snapshot_depth_coverage(&self) -> Option<SnapshotDepthCoverageV1> {
        (self.status == OrderBookStatus::Ready)
            .then_some(self.snapshot_depth_coverage)
            .flatten()
    }

    pub fn last_update_id(&self) -> u64 {
        self.last_update_id
    }

    pub fn updated_at(&self) -> DateTime<Utc> {
        self.updated_at
    }

    pub fn exchange_event_time(&self) -> Option<DateTime<Utc>> {
        self.exchange_event_time
    }

    pub fn transaction_time(&self) -> Option<DateTime<Utc>> {
        self.transaction_time
    }

    pub fn local_received_at(&self) -> Option<DateTime<Utc>> {
        self.local_received_at
    }

    pub fn bid_quantity(&self, price: f64) -> Option<f64> {
        self.bids.get(&price_key(price)).copied()
    }

    pub fn ask_quantity(&self, price: f64) -> Option<f64> {
        self.asks.get(&price_key(price)).copied()
    }

    pub fn bids(&self) -> Vec<OrderBookLevel> {
        self.bids
            .iter()
            .rev()
            .map(|(price, quantity)| OrderBookLevel {
                price: key_price(*price),
                quantity: *quantity,
            })
            .collect()
    }

    pub fn asks(&self) -> Vec<OrderBookLevel> {
        self.asks
            .iter()
            .map(|(price, quantity)| OrderBookLevel {
                price: key_price(*price),
                quantity: *quantity,
            })
            .collect()
    }

    pub fn best_bid(&self) -> Option<OrderBookLevel> {
        self.bids
            .iter()
            .next_back()
            .map(|(price, quantity)| OrderBookLevel {
                price: key_price(*price),
                quantity: *quantity,
            })
    }

    pub fn best_ask(&self) -> Option<OrderBookLevel> {
        self.asks
            .iter()
            .next()
            .map(|(price, quantity)| OrderBookLevel {
                price: key_price(*price),
                quantity: *quantity,
            })
    }

    fn set_bid(&mut self, level: OrderBookLevel) {
        set_level(&mut self.bids, level);
    }

    fn set_ask(&mut self, level: OrderBookLevel) {
        set_level(&mut self.asks, level);
    }
}

fn snapshot_coverage(snapshot: &DepthSnapshot) -> Option<SnapshotDepthCoverageV1> {
    let valid = |levels: &[OrderBookLevel], bid: bool| {
        !levels.is_empty()
            && levels.iter().all(|l| {
                l.price.is_finite() && l.price > 0.0 && l.quantity.is_finite() && l.quantity > 0.0
            })
            && levels.windows(2).all(|p| {
                if bid {
                    p[0].price > p[1].price
                } else {
                    p[0].price < p[1].price
                }
            })
    };
    if !valid(&snapshot.bids, true)
        || !valid(&snapshot.asks, false)
        || snapshot.bids.first()?.price >= snapshot.asks.first()?.price
    {
        return None;
    }
    Some(SnapshotDepthCoverageV1 {
        snapshot_update_id: snapshot.last_update_id,
        bid_floor_price: snapshot.bids.last()?.price,
        ask_ceiling_price: snapshot.asks.last()?.price,
    })
}

fn set_level(levels: &mut BTreeMap<i64, f64>, level: OrderBookLevel) {
    let key = price_key(level.price);
    if level.quantity <= 0.0 {
        levels.remove(&key);
    } else {
        levels.insert(key, level.quantity);
    }
}

fn price_key(price: f64) -> i64 {
    (price * 100.0).round() as i64
}

fn key_price(key: i64) -> f64 {
    key as f64 / 100.0
}
