//! Observed near-book facts for a separately trained enhancement. Not complete
//! exchange depth, nor cancellation/execution attribution for an individual wall.
use crate::{live_range_depth::ReceivedRangeDepth, observable_depth::ObservablePhase};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use trading_core::range_depth::{RangeDepthBandV1, SnapshotDepthCoverageV1};

pub const FEATURE_PROTOCOL: &str = "joint_near_observed_depth_features.v1";
pub const MODEL_PROTOCOL: &str = "joint_near_observed_depth_dynamic.v1";
const MAX_AGE_MS: i64 = 2000;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NearDepthPhase {
    cutoff_ms: i64,
    available_by_ms: i64,
    source_identity: String,
    continuous: bool,
    update_id: u64,
    event_at_ms: i64,
    received_at_ms: i64,
    mid: f64,
    certificate: SnapshotDepthCoverageV1,
    band: RangeDepthBandV1,
}

impl NearDepthPhase {
    pub fn from_replay(p: &ObservablePhase) -> Result<Self> {
        ensure!(
            !p.source_identity.is_empty()
                && p.snapshot_sequence > 0
                && p.snapshot_at_ms > 0
                && p.snapshot_at_ms <= p.bridge_at_ms
                && p.bridge_at_ms <= p.available_by_ms
                && p.depth.schema_version == "observable_depth.v1",
            "NEAR_REPLAY_PREREQUISITES"
        );
        let bands = p
            .depth
            .bands
            .iter()
            .filter(|b| b.radius_bps == 20)
            .collect::<Vec<_>>();
        ensure!(bands.len() == 1, "NEAR_BAND_MISSING_OR_DUPLICATE");
        Ok(Self {
            cutoff_ms: p.cutoff_ms,
            available_by_ms: p.available_by_ms,
            source_identity: serde_json::to_string(&(
                &p.source_identity,
                p.generation,
                p.snapshot_sequence,
                p.snapshot_at_ms,
                p.bridge_at_ms,
            ))?,
            continuous: p.continuous,
            update_id: p.depth.depth_update_id,
            event_at_ms: p.depth.exchange_event_at_ms,
            received_at_ms: p.depth.received_at_ms,
            mid: p.depth.reference_mid_price,
            certificate: p
                .depth
                .snapshot_coverage
                .context("NEAR_CERTIFICATE_MISSING")?,
            band: *bands[0],
        })
    }

    pub fn from_received(o: &ReceivedRangeDepth, cutoff_ms: i64, symbol: &str) -> Result<Self> {
        ensure!(
            o.source_schema == "liquidity_api_snapshot.v2"
                && o.symbol == symbol
                && !symbol.is_empty()
                && !o.run_id.is_empty()
                && !o.config_hash.is_empty()
                && o.source_run_id.as_ref().is_some_and(|s| !s.is_empty()),
            "NEAR_SOURCE_IDENTITY"
        );
        let d = o.depth.as_ref().context("NEAR_DEPTH_UNAVAILABLE")?;
        ensure!(
            d.schema_version == "range_depth.v1"
                && d.reference_price_kind == "best_bid_ask_midpoint"
                && d.received_at_ms <= o.generated_at_ms
                && o.generated_at_ms <= o.received_at_ms
                && o.depth_age_ms
                    .is_some_and(|a| (0..=MAX_AGE_MS).contains(&a)),
            "NEAR_LIVE_CLOCK_OR_CONTRACT"
        );
        let bands = d
            .bands
            .iter()
            .filter(|b| b.radius_bps == 20)
            .collect::<Vec<_>>();
        ensure!(bands.len() == 1, "NEAR_BAND_MISSING_OR_DUPLICATE");
        Ok(Self {
            cutoff_ms,
            available_by_ms: o.received_at_ms,
            source_identity: serde_json::to_string(&(&o.source_run_id, &o.run_id, &o.config_hash))?,
            continuous: o.depth_sequence_continuous,
            update_id: d.depth_update_id,
            event_at_ms: d.exchange_event_at_ms,
            received_at_ms: d.received_at_ms,
            mid: d.reference_mid_price,
            certificate: d.snapshot_coverage.context("NEAR_CERTIFICATE_MISSING")?,
            band: *bands[0],
        })
    }

    fn values(&self) -> Result<[f64; 7]> {
        ensure!(
            self.continuous && !self.source_identity.is_empty(),
            "NEAR_CONTINUITY"
        );
        ensure!(
            self.event_at_ms > 0
                && self.event_at_ms <= self.received_at_ms
                && self.received_at_ms <= self.available_by_ms
                && self.available_by_ms <= self.cutoff_ms
                && self.cutoff_ms - self.event_at_ms <= MAX_AGE_MS,
            "NEAR_CLOCK_OR_STALE"
        );
        let (b, c, mid) = (self.band, self.certificate, self.mid);
        ensure!(
            mid.is_finite()
                && mid > 0.
                && c.valid()
                && c.snapshot_update_id <= self.update_id
                && b.radius_bps == 20,
            "NEAR_DEPTH_CONTRACT"
        );
        ensure!(
            b.bid.coverage_complete == (c.bid_floor_price <= mid * (1. - 0.002))
                && b.ask.coverage_complete == (c.ask_ceiling_price >= mid * (1. + 0.002)),
            "NEAR_COVERAGE_MASK"
        );
        ensure!(
            [b.bid, b.ask].iter().all(|s| s.notional_usdt.is_finite()
                && s.notional_usdt >= 0.
                && s.quantity.is_finite()
                && s.quantity >= 0.
                && (s.quantity == 0.) == (s.notional_usdt == 0.)
                && (s.level_count == 0) == (s.quantity == 0.)),
            "NEAR_DEPTH_VALUES"
        );
        let total = b.bid.notional_usdt + b.ask.notional_usdt;
        ensure!(total.is_finite() && total > 0., "NEAR_EMPTY_BAND");
        Ok([
            b.bid.notional_usdt.ln_1p(),
            b.ask.notional_usdt.ln_1p(),
            (b.bid.notional_usdt - b.ask.notional_usdt) / total,
            f64::from(b.bid.coverage_complete),
            f64::from(b.ask.coverage_complete),
            ((mid - c.bid_floor_price) / mid * 10000.).clamp(0., 20.),
            ((c.ask_ceiling_price - mid) / mid * 10000.).clamp(0., 20.),
        ])
    }
}

pub fn feature_names() -> Vec<String> {
    let mut names = Vec::new();
    for phase in ["t0", "m2", "m3"] {
        for field in [
            "log_observed_bid",
            "log_observed_ask",
            "observed_imbalance",
            "bid_complete",
            "ask_complete",
            "bid_certified_extent",
            "ask_certified_extent",
        ] {
            names.push(format!("{phase}_{field}_20bps"));
        }
    }
    for field in ["log_observed_bid", "log_observed_ask", "observed_imbalance"] {
        names.push(format!("m3_minus_m2_{field}_20bps"));
    }
    names
}

/// Only market features enter the conditional weight. Measurement age remains
/// an admission check; coverage masks/extents remain explicit expert inputs.
pub fn gate_depth_indices() -> [usize; 4] {
    [16, 21, 22, 23]
}

fn same_lineage(a: &NearDepthPhase, b: &NearDepthPhase) -> Result<()> {
    ensure!(
        a.source_identity == b.source_identity && a.certificate == b.certificate,
        "NEAR_SOURCE_OR_SNAPSHOT_CHANGED"
    );
    ensure!(
        a.update_id <= b.update_id && a.event_at_ms <= b.event_at_ms,
        "NEAR_SEQUENCE_REGRESSION"
    );
    Ok(())
}

/// Used by both historical reconstruction and prospective receipt inference.
pub fn project(start: i64, phases: [&NearDepthPhase; 3]) -> Result<Vec<f64>> {
    ensure!(start > 0 && start % 600000 == 0, "NEAR_WINDOW_CLOCK");
    let mut x = Vec::with_capacity(24);
    for (p, offset) in phases.into_iter().zip([0, 120000, 180000]) {
        ensure!(
            p.cutoff_ms == start.checked_add(offset).context("NEAR_CLOCK_OVERFLOW")?,
            "NEAR_PHASE_CLOCK"
        );
        x.extend(p.values()?);
    }
    for pair in phases.windows(2) {
        same_lineage(pair[0], pair[1])?;
    }
    for i in 0..3 {
        x.push(x[14 + i] - x[7 + i]);
    }
    ensure!(x.iter().all(|v| v.is_finite()), "NEAR_FEATURE_VALUES");
    Ok(x)
}

/// All receipts (including unavailable/gap snapshots) must be retained. Never
/// search backwards for a good snapshot after encountering a bad one.
pub fn project_received(
    history: &[ReceivedRangeDepth],
    start: i64,
    symbol: &str,
) -> Result<Vec<f64>> {
    ensure!(
        history
            .windows(2)
            .all(|p| p[0].received_at_ms <= p[1].received_at_ms),
        "NEAR_RECEIPT_ORDER"
    );
    let mut phases = Vec::new();
    let mut indices = Vec::new();
    for offset in [0, 120000, 180000] {
        let cutoff = start.checked_add(offset).context("NEAR_CLOCK_OVERFLOW")?;
        let at = history
            .partition_point(|p| p.received_at_ms <= cutoff)
            .checked_sub(1)
            .context("NEAR_MISSING_PHASE")?;
        phases.push(NearDepthPhase::from_received(&history[at], cutoff, symbol)?);
        indices.push(at);
    }
    let mut previous = phases[0].clone();
    for o in &history[indices[0]..=indices[2]] {
        let p = NearDepthPhase::from_received(o, o.received_at_ms, symbol)?;
        p.values()?;
        same_lineage(&previous, &p)?;
        previous = p;
    }
    project(start, [&phases[0], &phases[1], &phases[2]])
}
