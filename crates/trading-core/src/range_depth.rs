//! Cumulative visible depth, not inferred wall identity or hidden liquidity.
use serde::{Deserialize, Serialize};

/// Immutable outer prices from a finite, reconciled REST snapshot. Deltas may
/// remove these levels but must never expand the certified interval.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SnapshotDepthCoverageV1 {
    pub snapshot_update_id: u64,
    pub bid_floor_price: f64,
    pub ask_ceiling_price: f64,
}

impl SnapshotDepthCoverageV1 {
    pub fn valid(&self) -> bool {
        self.bid_floor_price.is_finite()
            && self.ask_ceiling_price.is_finite()
            && self.bid_floor_price > 0.0
            && self.ask_ceiling_price > self.bid_floor_price
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
pub struct RangeDepthSideV1 {
    /// False means the sums below describe only observed levels, not all depth.
    pub coverage_complete: bool,
    pub level_count: usize,
    pub quantity: f64,
    pub notional_usdt: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RangeDepthBandV1 {
    pub radius_bps: u16,
    pub bid: RangeDepthSideV1,
    pub ask: RangeDepthSideV1,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RangeDepthV1 {
    pub schema_version: String,
    /// Explicit local contract; not a claim about Binance archive generation.
    pub reference_price_kind: String,
    pub reference_mid_price: f64,
    pub depth_update_id: u64,
    pub received_at_ms: i64,
    pub exchange_event_at_ms: i64,
    pub snapshot_coverage: Option<SnapshotDepthCoverageV1>,
    pub bands: [RangeDepthBandV1; 3],
}

/// Distinct contract: observed sums may be partial. Never substitute this for
/// the complete 20/100/200 bps inputs of an already-frozen model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ObservableDepthV1 {
    pub schema_version: String,
    pub reference_mid_price: f64,
    pub depth_update_id: u64,
    pub received_at_ms: i64,
    pub exchange_event_at_ms: i64,
    pub snapshot_coverage: Option<SnapshotDepthCoverageV1>,
    pub bands: [RangeDepthBandV1; 4],
}

impl ObservableDepthV1 {
    pub fn from_book(
        depth_update_id: u64,
        received_at_ms: i64,
        exchange_event_at_ms: i64,
        coverage: Option<SnapshotDepthCoverageV1>,
        bids: impl IntoIterator<Item = (f64, f64)>,
        asks: impl IntoIterator<Item = (f64, f64)>,
    ) -> Option<Self> {
        if exchange_event_at_ms < 0
            || received_at_ms < exchange_event_at_ms
            || coverage.is_some_and(|c| !c.valid() || c.snapshot_update_id > depth_update_id)
        {
            return None;
        }
        let mut bids = bids.into_iter().peekable();
        let mut asks = asks.into_iter().peekable();
        let (best_bid, best_ask) = (bids.peek()?.0, asks.peek()?.0);
        let mid = best_bid / 2. + best_ask / 2.;
        if !mid.is_finite() || best_bid <= 0. || best_ask <= best_bid {
            return None;
        }
        let mut bands = [10, 20, 100, 200].map(|radius_bps| RangeDepthBandV1 {
            radius_bps,
            bid: Default::default(),
            ask: Default::default(),
        });
        accumulate(bids, mid, true, &mut bands)?;
        accumulate(asks, mid, false, &mut bands)?;
        if let Some(c) = coverage {
            for b in &mut bands {
                let fraction = f64::from(b.radius_bps) / 10_000.;
                b.bid.coverage_complete = c.bid_floor_price <= mid * (1. - fraction);
                b.ask.coverage_complete = c.ask_ceiling_price >= mid * (1. + fraction);
            }
        }
        Some(Self {
            schema_version: "observable_depth.v1".into(),
            reference_mid_price: mid,
            depth_update_id,
            received_at_ms,
            exchange_event_at_ms,
            snapshot_coverage: coverage,
            bands,
        })
    }
}

impl RangeDepthV1 {
    /// Input must be the complete *local* book, bids descending / asks ascending.
    /// Call only after snapshot/delta bridging, never across a sequence gap.
    /// Preserve the independent exchange/local clocks as evidence, even when
    /// their ordering disagrees. Consumers still enforce their admission gates;
    /// this factual constructor must not silently erase the book on clock skew.
    pub fn from_book(
        depth_update_id: u64,
        received_at_ms: i64,
        exchange_event_at_ms: i64,
        coverage: Option<SnapshotDepthCoverageV1>,
        bids: impl IntoIterator<Item = (f64, f64)>,
        asks: impl IntoIterator<Item = (f64, f64)>,
    ) -> Option<Self> {
        if exchange_event_at_ms < 0
            || received_at_ms < 0
            || coverage.is_some_and(|c| !c.valid() || c.snapshot_update_id > depth_update_id)
        {
            return None;
        }
        let mut bids = bids.into_iter().peekable();
        let mut asks = asks.into_iter().peekable();
        let best_bid = bids.peek()?.0;
        let best_ask = asks.peek()?.0;
        let mid = best_bid / 2.0 + best_ask / 2.0;
        if !mid.is_finite() || best_bid <= 0.0 || best_ask <= best_bid {
            return None;
        }
        let mut bands = [20, 100, 200].map(|radius_bps| RangeDepthBandV1 {
            radius_bps,
            bid: Default::default(),
            ask: Default::default(),
        });
        accumulate(bids, mid, true, &mut bands)?;
        accumulate(asks, mid, false, &mut bands)?;
        if let Some(c) = coverage {
            for b in &mut bands {
                let fraction = f64::from(b.radius_bps) / 10_000.0;
                b.bid.coverage_complete = c.bid_floor_price <= mid * (1.0 - fraction);
                b.ask.coverage_complete = c.ask_ceiling_price >= mid * (1.0 + fraction);
            }
        }
        Some(Self {
            schema_version: "range_depth.v1".into(),
            reference_price_kind: "best_bid_ask_midpoint".into(),
            reference_mid_price: mid,
            depth_update_id,
            received_at_ms,
            exchange_event_at_ms,
            snapshot_coverage: coverage,
            bands,
        })
    }
}

fn accumulate(
    levels: impl Iterator<Item = (f64, f64)>,
    mid: f64,
    bid: bool,
    bands: &mut [RangeDepthBandV1],
) -> Option<()> {
    let mut previous = None;
    for (price, quantity) in levels {
        if !price.is_finite()
            || price <= 0.0
            || !quantity.is_finite()
            || quantity <= 0.0
            || previous.is_some_and(|p| if bid { price >= p } else { price <= p })
        {
            return None;
        }
        previous = Some(price);
        let notional = price * quantity;
        if !notional.is_finite() {
            return None;
        }
        for band in bands.iter_mut() {
            let radius = f64::from(band.radius_bps) / 10_000.0;
            let inside = if bid {
                price >= mid * (1.0 - radius)
            } else {
                price <= mid * (1.0 + radius)
            };
            if inside {
                let side = if bid { &mut band.bid } else { &mut band.ask };
                side.level_count += 1;
                side.quantity += quantity;
                side.notional_usdt += notional;
                if !side.quantity.is_finite() || !side.notional_usdt.is_finite() {
                    return None;
                }
            }
        }
    }
    Some(())
}
