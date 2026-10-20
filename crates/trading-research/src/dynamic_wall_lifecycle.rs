//! Same-identity, as-of lifecycle evidence. Never infer participant identity or
//! hidden orders. Sampled cumulative facts are NOT an event-complete execution tape.
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};

pub const FEATURE_PROTOCOL: &str = "same_wall_lifecycle_projection.v1";
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LifecyclePoint {
    pub run_id: String,
    pub config_hash: String,
    pub wall_id: String,
    pub observed_at_ms: i64,
    pub available_at_ms: Option<i64>,
    pub sequence: u64,
    pub bid: bool,
    pub inner_price: f64,
    pub outer_price: f64,
    pub mid_price: f64,
    pub quantity: f64,
    pub peak_quantity: f64,
    pub executed: f64,
    pub cancelled: f64,
    pub refilled: f64,
    pub distance_bps: f64,
    pub healthy: bool,
    pub attribution_complete: bool,
    pub visible: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LifecycleFeatures {
    pub protocol: String,
    pub run_id: String,
    pub wall_id: String,
    pub bid: bool,
    pub first_available_at_ms: i64,
    pub last_available_at_ms: i64,
    pub observations: usize,
    pub executed: f64,
    pub cancelled: f64,
    pub refilled: f64,
    pub sampled_refill_intervals: usize,
    pub signed_price_response_bps: f64,
    pub names: Vec<String>,
    pub values: Vec<f64>,
}
pub fn project_episode(
    points: &[LifecyclePoint],
    cutoff: i64,
    max_gap_ms: i64,
) -> Result<LifecycleFeatures> {
    project_with_terminal(points, cutoff, max_gap_ms, false)
}

/// Collection-only variant: the last completed observation may be a consumed
/// or withdrawn wall. Interior invisible/pending/gap points remain forbidden.
pub fn project_sampled_terminal_episode(
    points: &[LifecyclePoint],
    cutoff: i64,
    max_gap_ms: i64,
) -> Result<LifecycleFeatures> {
    let mut result = project_with_terminal(points, cutoff, max_gap_ms, true)?;
    result.protocol = "sampled_terminal_wall_lifecycle_projection.v1".into();
    Ok(result)
}

fn project_with_terminal(
    points: &[LifecyclePoint],
    cutoff: i64,
    max_gap_ms: i64,
    allow_terminal: bool,
) -> Result<LifecycleFeatures> {
    ensure!(cutoff > 0 && max_gap_ms > 0, "LIFECYCLE_CLOCK");
    let mut included = vec![];
    for p in points {
        if p.observed_at_ms > cutoff {
            continue;
        }
        let available = p
            .available_at_ms
            .context("LIFECYCLE_AVAILABILITY_UNKNOWN")?;
        if available > cutoff {
            continue;
        }
        ensure!(
            p.observed_at_ms > 0
                && available >= p.observed_at_ms
                && available - p.observed_at_ms <= max_gap_ms,
            "LIFECYCLE_CLOCK"
        );
        included.push(p);
    }
    ensure!(included.len() >= 2, "LIFECYCLE_HISTORY_MISSING");
    let a = included[0];
    let b = *included.last().unwrap();
    ensure!(
        cutoff - b.available_at_ms.unwrap() <= max_gap_ms
            && cutoff - b.observed_at_ms <= max_gap_ms,
        "LIFECYCLE_STALE"
    );
    for (index, p) in included.iter().enumerate() {
        ensure!(
            p.healthy
                && p.attribution_complete
                && (p.visible || (allow_terminal && index == included.len() - 1)),
            "LIFECYCLE_INCOMPLETE"
        );
        ensure!(
            !p.run_id.is_empty()
                && !p.wall_id.is_empty()
                && !p.config_hash.is_empty()
                && p.run_id == a.run_id
                && p.config_hash == a.config_hash
                && p.wall_id == a.wall_id
                && p.bid == a.bid
                && p.inner_price.to_bits() == a.inner_price.to_bits()
                && p.outer_price.to_bits() == a.outer_price.to_bits(),
            "LIFECYCLE_IDENTITY_CHANGED"
        );
        ensure!(
            [p.inner_price, p.outer_price, p.mid_price, p.peak_quantity]
                .iter()
                .all(|v| v.is_finite() && *v > 0.)
                && [
                    p.quantity,
                    p.executed,
                    p.cancelled,
                    p.refilled,
                    p.distance_bps
                ]
                .iter()
                .all(|v| v.is_finite() && *v >= 0.),
            "LIFECYCLE_VALUES"
        );
    }
    let mut sampled_refill_intervals = 0;
    for pair in included.windows(2) {
        let (x, y) = (pair[0], pair[1]);
        let dt = y.available_at_ms.unwrap() - x.available_at_ms.unwrap();
        ensure!(
            dt > 0
                && dt <= max_gap_ms
                && y.observed_at_ms >= x.observed_at_ms
                && y.observed_at_ms - x.observed_at_ms <= max_gap_ms
                && y.sequence > x.sequence,
            "LIFECYCLE_SEQUENCE_GAP"
        );
        ensure!(
            y.executed >= x.executed && y.cancelled >= x.cancelled && y.refilled >= x.refilled,
            "LIFECYCLE_COUNTER_RESET"
        );
        sampled_refill_intervals += usize::from(y.refilled > x.refilled);
    }
    lifecycle_features(a, b, included.len(), sampled_refill_intervals)
}

pub(crate) fn lifecycle_features(
    a: &LifecyclePoint,
    b: &LifecyclePoint,
    observations: usize,
    sampled_refill_intervals: usize,
) -> Result<LifecycleFeatures> {
    let executed = b.executed - a.executed;
    let cancelled = b.cancelled - a.cancelled;
    let refilled = b.refilled - a.refilled;
    // Denominator frozen at beginning: never divide by near-zero signed pressure.
    let peak = a.peak_quantity;
    let signed_price_response_bps =
        (b.mid_price / a.mid_price - 1.) * 10000. * if a.bid { -1. } else { 1. };
    let values = vec![
        f64::from(a.bid),
        ((b.available_at_ms.unwrap() - a.available_at_ms.unwrap()) as f64 / 1000.).ln_1p(),
        peak.ln_1p(),
        executed / peak,
        cancelled / peak,
        refilled / peak,
        b.quantity / peak,
        b.distance_bps,
        b.distance_bps - a.distance_bps,
        signed_price_response_bps,
        sampled_refill_intervals as f64,
    ];
    ensure!(
        values.iter().all(|v| v.is_finite()),
        "LIFECYCLE_FEATURE_OVERFLOW"
    );
    Ok(LifecycleFeatures {
        protocol: FEATURE_PROTOCOL.into(),
        run_id: a.run_id.clone(),
        wall_id: a.wall_id.clone(),
        bid: a.bid,
        first_available_at_ms: a.available_at_ms.unwrap(),
        last_available_at_ms: b.available_at_ms.unwrap(),
        observations,
        executed,
        cancelled,
        refilled,
        sampled_refill_intervals,
        signed_price_response_bps,
        names: [
            "bid",
            "log_observed_seconds",
            "log_initial_peak_quantity",
            "executed_per_initial_peak",
            "cancelled_per_initial_peak",
            "refilled_per_initial_peak",
            "remaining_per_initial_peak",
            "distance_bps",
            "distance_change_bps",
            "pressure_aligned_mid_response_bps",
            "sampled_refill_intervals",
        ]
        .map(str::to_string)
        .to_vec(),
        values,
    })
}
