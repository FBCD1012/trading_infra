//! Legacy cumulative ladder plus optional exact-price continuous evidence.
//! New continuous consumers never select from the legacy fixed bands.
use crate::range_depth::{RangeDepthSideV1, SnapshotDepthCoverageV1};
use serde::{Deserialize, Serialize};

pub const RADII_BPS: [f64; 11] = [0.1, 0.25, 0.5, 1., 2., 3., 5., 8., 10., 13., 20.];
pub const MAX_FEATURE_AGE_MS: i64 = 2000;
pub const LOCAL_CLOCK_SCHEMA: &str = "depth_local_availability_clock.v1";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct DepthClockPair {
    pub depth_update_id: u64,
    pub received_at_ms: i64,
    pub exchange_event_at_ms: i64,
}

/// Producer evidence, not a clock correction. Old records must omit it rather
/// than manufacture a clean epoch. Counts/last observation have bounded size.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct LocalDepthClockV1 {
    pub schema_version: String,
    pub quality_epoch: u64,
    pub ahead_count: u64,
    pub last_ahead: Option<DepthClockPair>,
}

impl Default for LocalDepthClockV1 {
    fn default() -> Self {
        Self {
            schema_version: LOCAL_CLOCK_SCHEMA.into(),
            quality_epoch: 0,
            ahead_count: 0,
            last_ahead: None,
        }
    }
}

pub fn clock_quality_barrier(previous_event: Option<i64>, received: i64, event: i64) -> bool {
    event <= 0
        || received < event
        || received.saturating_sub(event) > MAX_FEATURE_AGE_MS
        || previous_event.is_some_and(|previous| event < previous)
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct AdaptiveDepthBandV1 {
    pub radius_bps: f64,
    pub bid: RangeDepthSideV1,
    pub ask: RangeDepthSideV1,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct AdaptiveDepthV1 {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_clock: Option<LocalDepthClockV1>,
    /// Optional versioned exact prices. Legacy band artifacts omit this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continuous: Option<crate::continuous_depth::ContinuousDepthV1>,
    /// Producer-maintained epoch; changes after an invalid intermediate clock
    /// or continuity break, including frames missed by consumer polling.
    pub quality_epoch: u64,
    pub schema_version: String,
    pub reference_mid_price: f64,
    pub depth_update_id: u64,
    pub received_at_ms: i64,
    pub exchange_event_at_ms: i64,
    pub snapshot_coverage: Option<SnapshotDepthCoverageV1>,
    pub bands: Vec<AdaptiveDepthBandV1>,
}

impl AdaptiveDepthV1 {
    /// Full local price-sorted sides, after snapshot+delta bridging. Preserve
    /// exchange/local clock disagreement as evidence; consumers gate clocks.
    pub fn from_book(
        depth_update_id: u64,
        received_at_ms: i64,
        exchange_event_at_ms: i64,
        coverage: Option<SnapshotDepthCoverageV1>,
        bids: impl IntoIterator<Item = (f64, f64)>,
        asks: impl IntoIterator<Item = (f64, f64)>,
    ) -> Option<Self> {
        if received_at_ms < 0
            || exchange_event_at_ms < 0
            || coverage.is_some_and(|c| !c.valid() || c.snapshot_update_id > depth_update_id)
        {
            return None;
        }
        let mut bids = bids.into_iter().peekable();
        let mut asks = asks.into_iter().peekable();
        let (bid, ask) = (bids.peek()?.0, asks.peek()?.0);
        let mid = bid / 2. + ask / 2.;
        if !mid.is_finite() || bid <= 0. || ask <= bid {
            return None;
        }
        let mut bands = RADII_BPS
            .into_iter()
            .map(|radius_bps| AdaptiveDepthBandV1 {
                radius_bps,
                bid: Default::default(),
                ask: Default::default(),
            })
            .collect::<Vec<_>>();
        let radius = coverage.and_then(|c| crate::continuous_depth::certified_radius(mid, c));
        let (bid_levels, bid_overflow) = accumulate(bids, true, mid, &mut bands, radius)?;
        let (ask_levels, ask_overflow) = accumulate(asks, false, mid, &mut bands, radius)?;
        if let Some(c) = coverage {
            for b in &mut bands {
                b.bid.coverage_complete = c.bid_floor_price <= mid * (1. - b.radius_bps / 10000.);
                b.ask.coverage_complete = c.ask_ceiling_price >= mid * (1. + b.radius_bps / 10000.);
            }
        }
        Some(Self {
            local_clock: None,
            continuous: radius.filter(|_| !bid_overflow && !ask_overflow).map(|r| {
                crate::continuous_depth::ContinuousDepthV1 {
                    schema_version: crate::continuous_depth::SCHEMA.into(),
                    max_radius_bps: r,
                    bids: bid_levels,
                    asks: ask_levels,
                }
            }),
            quality_epoch: 0,
            schema_version: "adaptive_depth.v1".into(),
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
    bid: bool,
    mid: f64,
    bands: &mut [AdaptiveDepthBandV1],
    radius: Option<f64>,
) -> Option<(Vec<[f64; 2]>, bool)> {
    let mut previous = None;
    let mut exact = Vec::new();
    let mut overflow = false;
    for (price, quantity) in levels {
        if !price.is_finite()
            || price <= 0.
            || !quantity.is_finite()
            || quantity <= 0.
            || previous.is_some_and(|p| if bid { price >= p } else { price <= p })
        {
            return None;
        }
        previous = Some(price);
        let notional = price * quantity;
        if !notional.is_finite() {
            return None;
        }
        if radius.is_some_and(|r| crate::continuous_depth::distance_bps(mid, price, bid) <= r) {
            if exact.len() < crate::continuous_depth::MAX_LEVELS_PER_SIDE {
                exact.push([price, quantity]);
            } else {
                overflow = true;
            }
        }
        for b in bands.iter_mut() {
            let inside = if bid {
                price >= mid * (1. - b.radius_bps / 10000.)
            } else {
                price <= mid * (1. + b.radius_bps / 10000.)
            };
            if inside {
                let side = if bid { &mut b.bid } else { &mut b.ask };
                side.level_count += 1;
                side.quantity += quantity;
                side.notional_usdt += notional;
                if !side.quantity.is_finite() || !side.notional_usdt.is_finite() {
                    return None;
                }
            }
        }
    }
    Some((exact, overflow))
}
