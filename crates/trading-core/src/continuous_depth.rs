//! Exact-price evidence for a data-determined radius, not a preset bps ladder.
use crate::{
    adaptive_depth::AdaptiveDepthBandV1,
    range_depth::{RangeDepthSideV1, SnapshotDepthCoverageV1},
};
use serde::{Deserialize, Serialize};

/// Resource bound only. Exceeding it invalidates the payload, never its radius.
pub const MAX_LEVELS_PER_SIDE: usize = 16384;
pub const SCHEMA: &str = "continuous_certified_depth.v1";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ContinuousDepthV1 {
    pub schema_version: String,
    pub max_radius_bps: f64,
    /// Sorted best-to-far [actual price, actual quantity], without interpolation.
    pub bids: Vec<[f64; 2]>,
    pub asks: Vec<[f64; 2]>,
}

pub fn distance_bps(mid: f64, price: f64, bid: bool) -> f64 {
    if bid {
        (mid - price) / mid * 10000.
    } else {
        (price - mid) / mid * 10000.
    }
}

pub fn certified_radius(mid: f64, c: SnapshotDepthCoverageV1) -> Option<f64> {
    if !mid.is_finite() || mid <= 0. || !c.valid() {
        return None;
    }
    let r = distance_bps(mid, c.bid_floor_price, true)
        .min(distance_bps(mid, c.ask_ceiling_price, false))
        .max(0.);
    r.is_finite().then_some(r)
}

impl ContinuousDepthV1 {
    pub fn validate(&self, mid: f64, c: SnapshotDepthCoverageV1) -> Option<()> {
        if self.schema_version != SCHEMA || self.max_radius_bps != certified_radius(mid, c)? {
            return None;
        }
        for (levels, bid) in [(&self.bids, true), (&self.asks, false)] {
            if levels.len() > MAX_LEVELS_PER_SIDE {
                return None;
            }
            let mut previous = None;
            for &[p, q] in levels {
                if !p.is_finite()
                    || !q.is_finite()
                    || p <= 0.
                    || q <= 0.
                    || !(p * q).is_finite()
                    || (if bid { p >= mid } else { p <= mid })
                    || previous.is_some_and(|last| if bid { p >= last } else { p <= last })
                    || distance_bps(mid, p, bid) > self.max_radius_bps
                {
                    return None;
                }
                previous = Some(p);
            }
        }
        Some(())
    }

    pub fn at_radius(
        &self,
        mid: f64,
        c: SnapshotDepthCoverageV1,
        radius: f64,
    ) -> Option<AdaptiveDepthBandV1> {
        self.validate(mid, c)?;
        if !radius.is_finite() || radius <= 0. || radius > self.max_radius_bps {
            return None;
        }
        let sum = |levels: &[[f64; 2]], bid| -> Option<RangeDepthSideV1> {
            let mut s = RangeDepthSideV1 {
                coverage_complete: true,
                ..Default::default()
            };
            for &[p, q] in levels
                .iter()
                .take_while(|[p, _]| distance_bps(mid, *p, bid) <= radius)
            {
                s.level_count += 1;
                s.quantity += q;
                s.notional_usdt += p * q;
            }
            (s.quantity.is_finite() && s.notional_usdt.is_finite()).then_some(s)
        };
        Some(AdaptiveDepthBandV1 {
            radius_bps: radius,
            bid: sum(&self.bids, true)?,
            ask: sum(&self.asks, false)?,
        })
    }
}
