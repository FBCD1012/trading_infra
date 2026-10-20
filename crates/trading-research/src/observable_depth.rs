//! Receipt-causal observable depth. Partial sums are facts, not full-book totals
//! or same-wall absorption/cancellation/refill lifecycle evidence.
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use trading_core::range_depth::ObservableDepthV1;

pub const FEATURE_PROTOCOL: &str = "joint_observable_depth_features.v1";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ObservablePhase {
    pub cutoff_ms: i64,
    /// Live: consumer receipt of all prerequisites. Replay: conservative Tape
    /// receipt/metadata bound only, NOT proof of actual historical publication.
    pub available_by_ms: i64,
    pub source_identity: String,
    pub generation: u64,
    pub snapshot_sequence: u64,
    pub snapshot_at_ms: i64,
    pub bridge_at_ms: i64,
    pub continuous: bool,
    pub depth: ObservableDepthV1,
}

impl ObservablePhase {
    pub fn from_replay(
        p: &crate::wall_candidate_replay::ReplayedRangeEvidence,
        source: &str,
    ) -> Result<Self> {
        let r = p
            .recovery
            .as_ref()
            .context("OBSERVABLE_RECOVERY_CLOCK_MISSING")?;
        Ok(Self {
            cutoff_ms: p.cutoff_ms,
            available_by_ms: p.prerequisite_receipt_bound_ms.max(p.tape_metadata_at_ms),
            source_identity: source.into(),
            generation: p.connection_generation,
            snapshot_sequence: p.snapshot_ingress_sequence,
            snapshot_at_ms: r.snapshot_prerequisite_at_ms,
            bridge_at_ms: r
                .bridge_prerequisite_at_ms
                .context("OBSERVABLE_BRIDGE_CLOCK_MISSING")?,
            continuous: true,
            depth: p
                .observable
                .clone()
                .context("OBSERVABLE_PROJECTION_MISSING")?,
        })
    }
}

pub fn feature_names() -> Vec<String> {
    let mut names = vec![];
    for phase in ["t0", "m2", "m3"] {
        for b in [10, 20, 100, 200] {
            for field in [
                "log_observed_total",
                "observed_imbalance",
                "bid_complete",
                "ask_complete",
            ] {
                names.push(format!("{phase}_{field}_{b}bps"));
            }
        }
        for field in [
            "log_snapshot_age_ms",
            "log_bridge_age_ms",
            "log_depth_age_ms",
            "bid_certified_extent_bps",
            "ask_certified_extent_bps",
        ] {
            names.push(format!("{phase}_{field}"));
        }
    }
    names
}

/// Stateless shared inference projection: no labels, reference archive or
/// future-error estimates. A missing phase is unavailable, never zero depth.
pub fn project(start: i64, phases: [&ObservablePhase; 3]) -> Result<Vec<f64>> {
    ensure!(start > 0 && start % 600000 == 0, "OBSERVABLE_WINDOW_CLOCK");
    let first = phases[0];
    let mut values = vec![];
    for (p, offset) in phases.into_iter().zip([0, 120000, 180000]) {
        let d = &p.depth;
        let c = d
            .snapshot_coverage
            .context("OBSERVABLE_CERTIFICATE_MISSING")?;
        ensure!(
            p.cutoff_ms == start + offset
                && p.continuous
                && !p.source_identity.is_empty()
                && p.source_identity == first.source_identity
                && p.generation == first.generation
                && p.snapshot_sequence == first.snapshot_sequence
                && p.snapshot_sequence > 0
                && p.snapshot_at_ms == first.snapshot_at_ms
                && p.bridge_at_ms == first.bridge_at_ms
                && d.snapshot_coverage == first.depth.snapshot_coverage,
            "OBSERVABLE_CONTINUITY"
        );
        ensure!(
            p.snapshot_at_ms > 0
                && p.snapshot_at_ms <= p.bridge_at_ms
                && p.bridge_at_ms <= p.available_by_ms
                && d.exchange_event_at_ms > 0
                && d.exchange_event_at_ms <= d.received_at_ms
                && d.received_at_ms <= p.available_by_ms
                && p.available_by_ms <= p.cutoff_ms
                && p.cutoff_ms - d.exchange_event_at_ms <= 2000,
            "OBSERVABLE_CLOCK_OR_STALE"
        );
        ensure!(
            d.schema_version == "observable_depth.v1"
                && d.reference_mid_price.is_finite()
                && d.reference_mid_price > 0.
                && c.valid()
                && c.snapshot_update_id <= d.depth_update_id
                && d.bands.map(|b| b.radius_bps) == [10, 20, 100, 200],
            "OBSERVABLE_DEPTH_CONTRACT"
        );
        let mid = d.reference_mid_price;
        let mut previous = [0.; 2];
        for b in d.bands {
            let r = f64::from(b.radius_bps) / 10000.;
            ensure!(
                b.bid.coverage_complete == (c.bid_floor_price <= mid * (1. - r))
                    && b.ask.coverage_complete == (c.ask_ceiling_price >= mid * (1. + r)),
                "OBSERVABLE_COVERAGE_MASK"
            );
            for (j, s) in [b.bid, b.ask].into_iter().enumerate() {
                ensure!(
                    s.quantity.is_finite()
                        && s.quantity >= 0.
                        && s.notional_usdt.is_finite()
                        && s.notional_usdt >= previous[j]
                        && (s.level_count == 0) == (s.quantity == 0.)
                        && (s.quantity == 0.) == (s.notional_usdt == 0.),
                    "OBSERVABLE_DEPTH_VALUES"
                );
                previous[j] = s.notional_usdt;
            }
            let total = b.bid.notional_usdt + b.ask.notional_usdt;
            ensure!(total.is_finite() && total > 0., "OBSERVABLE_EMPTY_BAND");
            values.extend([
                total.ln_1p(),
                (b.bid.notional_usdt - b.ask.notional_usdt) / total,
                f64::from(b.bid.coverage_complete),
                f64::from(b.ask.coverage_complete),
            ]);
        }
        values.extend([
            ((p.cutoff_ms - p.snapshot_at_ms) as f64).ln_1p(),
            ((p.cutoff_ms - p.bridge_at_ms) as f64).ln_1p(),
            ((p.cutoff_ms - d.exchange_event_at_ms) as f64).ln_1p(),
            ((mid - c.bid_floor_price) / mid * 10000.).max(0.),
            ((c.ask_ceiling_price - mid) / mid * 10000.).max(0.),
        ]);
    }
    ensure!(
        phases
            .windows(2)
            .all(|p| p[0].depth.depth_update_id <= p[1].depth.depth_update_id
                && p[0].depth.exchange_event_at_ms <= p[1].depth.exchange_event_at_ms)
            && values.iter().all(|v| v.is_finite()),
        "OBSERVABLE_ORDER"
    );
    Ok(values)
}
