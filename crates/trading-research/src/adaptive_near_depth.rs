//! Dynamic common certified radius. The radius is selected using only the
//! three phase books available by M3; it does not rewrite frozen M2 predictions.
use crate::{live_range_depth::ReceivedRangeDepth, wall_candidate_replay::ReplayedRangeEvidence};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use trading_core::adaptive_depth::{AdaptiveDepthV1, RADII_BPS};

pub const FEATURE_PROTOCOL: &str = "joint_adaptive_near_depth_features.v1";
pub const MODEL_PROTOCOL: &str = "joint_adaptive_near_depth_dynamic.v1";
pub const CONTINUOUS_FEATURE_PROTOCOL: &str = "joint_continuous_depth_features.v1";
pub const LOCAL_CONTINUOUS_FEATURE_PROTOCOL: &str = "joint_continuous_depth_features.v2";
pub const CONTINUOUS_MODEL_PROTOCOL: &str = "joint_continuous_depth_dynamic.v1";
const MAX_AGE_MS: i64 = trading_core::adaptive_depth::MAX_FEATURE_AGE_MS;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClockPolicy {
    Legacy,
    LocalAvailability,
}

impl ClockPolicy {
    fn epoch(self, d: &AdaptiveDepthV1) -> Result<u64> {
        match self {
            Self::Legacy => Ok(d.quality_epoch),
            Self::LocalAvailability => {
                let c = d
                    .local_clock
                    .as_ref()
                    .context("ADAPTIVE_LOCAL_CLOCK_EVIDENCE_MISSING")?;
                ensure!(
                    c.schema_version == trading_core::adaptive_depth::LOCAL_CLOCK_SCHEMA,
                    "ADAPTIVE_LOCAL_CLOCK_PROTOCOL"
                );
                Ok(c.quality_epoch)
            }
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AdaptivePhase {
    pub cutoff_ms: i64,
    pub available_by_ms: i64,
    pub source_identity: String,
    pub continuous: bool,
    pub depth: AdaptiveDepthV1,
}

impl AdaptivePhase {
    pub fn from_replay(p: &ReplayedRangeEvidence, source: &str) -> Result<Self> {
        let recovery = p.recovery.as_ref().context("ADAPTIVE_RECOVERY_MISSING")?;
        let bridge = recovery
            .bridge_prerequisite_at_ms
            .context("ADAPTIVE_BRIDGE_MISSING")?;
        let available = p.prerequisite_receipt_bound_ms.max(p.tape_metadata_at_ms);
        ensure!(
            !source.is_empty()
                && p.snapshot_ingress_sequence > 0
                && recovery.snapshot_prerequisite_at_ms > 0
                && recovery.snapshot_prerequisite_at_ms <= bridge
                && bridge <= available,
            "ADAPTIVE_RECOVERY_CLOCK"
        );
        Ok(Self {
            cutoff_ms: p.cutoff_ms,
            available_by_ms: available,
            source_identity: serde_json::to_string(&(
                source,
                p.connection_generation,
                p.snapshot_ingress_sequence,
                recovery.snapshot_prerequisite_at_ms,
                bridge,
            ))?,
            continuous: true,
            depth: p
                .adaptive
                .clone()
                .context("ADAPTIVE_REPLAY_FACTS_MISSING")?,
        })
    }

    fn validate_common(&self) -> Result<()> {
        self.validate_common_with_clock(ClockPolicy::Legacy)
    }

    fn validate_common_with_clock(&self, clock: ClockPolicy) -> Result<()> {
        let d = &self.depth;
        clock.epoch(d)?;
        ensure!(
            self.continuous && !self.source_identity.is_empty(),
            "ADAPTIVE_CONTINUITY"
        );
        ensure!(
            d.exchange_event_at_ms > 0
                && (clock == ClockPolicy::LocalAvailability
                    || d.exchange_event_at_ms <= d.received_at_ms)
                && d.exchange_event_at_ms <= self.cutoff_ms
                && (clock == ClockPolicy::Legacy
                    || (d.received_at_ms > 0
                        && self.cutoff_ms.saturating_sub(d.received_at_ms) <= MAX_AGE_MS))
                && d.received_at_ms <= self.available_by_ms
                && self.available_by_ms <= self.cutoff_ms
                && self.cutoff_ms - d.exchange_event_at_ms <= MAX_AGE_MS,
            "ADAPTIVE_CLOCK_OR_STALE"
        );
        let c = d
            .snapshot_coverage
            .context("ADAPTIVE_CERTIFICATE_MISSING")?;
        ensure!(
            d.schema_version == "adaptive_depth.v1"
                && c.valid()
                && c.snapshot_update_id <= d.depth_update_id
                && d.reference_mid_price.is_finite()
                && d.reference_mid_price > 0.,
            "ADAPTIVE_CONTRACT"
        );
        Ok(())
    }

    fn validate_continuous(&self, clock: ClockPolicy) -> Result<()> {
        self.validate_common_with_clock(clock)?;
        self.depth
            .continuous
            .as_ref()
            .context("CONTINUOUS_EVIDENCE_MISSING")?
            .validate(
                self.depth.reference_mid_price,
                self.depth.snapshot_coverage.unwrap(),
            )
            .context("CONTINUOUS_EVIDENCE_INVALID")?;
        Ok(())
    }

    fn validate(&self) -> Result<()> {
        self.validate_common()?;
        let d = &self.depth;
        let c = d.snapshot_coverage.unwrap();
        ensure!(d.bands.len() == RADII_BPS.len(), "ADAPTIVE_CONTRACT");
        let mut previous = [(0., 0., 0); 2];
        for (b, r) in d.bands.iter().zip(RADII_BPS) {
            ensure!(
                b.radius_bps == r
                    && b.bid.coverage_complete
                        == (c.bid_floor_price <= d.reference_mid_price * (1. - r / 10000.))
                    && b.ask.coverage_complete
                        == (c.ask_ceiling_price >= d.reference_mid_price * (1. + r / 10000.)),
                "ADAPTIVE_COVERAGE_MASK"
            );
            for (i, s) in [b.bid, b.ask].iter().enumerate() {
                ensure!(
                    s.quantity.is_finite()
                        && s.notional_usdt.is_finite()
                        && s.quantity >= previous[i].0
                        && s.notional_usdt >= previous[i].1
                        && s.level_count >= previous[i].2
                        && (s.quantity == 0.) == (s.notional_usdt == 0.)
                        && (s.level_count == 0) == (s.quantity == 0.),
                    "ADAPTIVE_BAND_VALUES"
                );
                previous[i] = (s.quantity, s.notional_usdt, s.level_count);
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ReceivedAdaptiveDepth {
    pub receipt: ReceivedRangeDepth,
    pub depth: Option<AdaptiveDepthV1>,
}
impl ReceivedAdaptiveDepth {
    /// Bounded evidence only. Never changes validation, clocks or eligibility.
    pub(crate) fn barrier_diagnostic(&self, previous: Option<&Self>) -> serde_json::Value {
        let mut transitions = Vec::new();
        if let Some(p) = previous {
            if p.receipt.source_run_id != self.receipt.source_run_id
                || p.receipt.run_id != self.receipt.run_id
                || p.receipt.config_hash != self.receipt.config_hash
            {
                transitions.push("SOURCE_IDENTITY_CHANGED");
            }
            if let (Some(a), Some(b)) = (&p.depth, &self.depth) {
                if a.quality_epoch != b.quality_epoch {
                    transitions.push("QUALITY_EPOCH_CHANGED");
                }
                if a.local_clock.as_ref().map(|c| c.quality_epoch)
                    != b.local_clock.as_ref().map(|c| c.quality_epoch)
                {
                    transitions.push("LOCAL_AVAILABILITY_EPOCH_CHANGED");
                }
                if a.received_at_ms > b.received_at_ms {
                    transitions.push("LOCAL_RECEIPT_TIME_REGRESSION");
                }
                if a.snapshot_coverage != b.snapshot_coverage {
                    transitions.push("SNAPSHOT_CERTIFICATE_CHANGED");
                }
                if a.depth_update_id > b.depth_update_id {
                    transitions.push("DEPTH_UPDATE_ID_REGRESSION");
                }
                if a.exchange_event_at_ms > b.exchange_event_at_ms {
                    transitions.push("EXCHANGE_EVENT_TIME_REGRESSION");
                }
            }
        }
        serde_json::json!({"schema_version":"adaptive_barrier_diagnostic.v1",
            "current":self.clock_diagnostic(self.receipt.received_at_ms),
            "previous":previous.map(|p|p.clock_diagnostic(p.receipt.received_at_ms)),
            "transition_flags":transitions})
    }

    pub(crate) fn clock_diagnostic(&self, cutoff: i64) -> serde_json::Value {
        let r = &self.receipt;
        let mut flags = Vec::new();
        if let Some(d) = &self.depth {
            if d.exchange_event_at_ms > d.received_at_ms {
                flags.push("EXCHANGE_AHEAD_OF_LOCAL_RECEIPT");
            }
            if d.exchange_event_at_ms <= 0 {
                flags.push("EXCHANGE_EVENT_TIME_INVALID");
            }
            if d.exchange_event_at_ms > cutoff {
                flags.push("EXCHANGE_EVENT_AFTER_CUTOFF");
            }
            if d.received_at_ms <= 0 || cutoff.saturating_sub(d.received_at_ms) > MAX_AGE_MS {
                flags.push("LOCAL_RECEIPT_INVALID_OR_STALE");
            }
            if d.received_at_ms > r.generated_at_ms {
                flags.push("DEPTH_RECEIPT_AFTER_PUBLICATION");
            }
            if cutoff.saturating_sub(d.exchange_event_at_ms) > MAX_AGE_MS {
                flags.push("EXCHANGE_EVENT_STALE");
            }
        } else {
            flags.push("DEPTH_UNAVAILABLE");
        }
        if r.generated_at_ms > r.received_at_ms {
            flags.push("PUBLICATION_AFTER_POLL_RECEIPT");
        }
        if r.received_at_ms > cutoff {
            flags.push("POLL_RECEIPT_AFTER_CUTOFF");
        }
        match r.depth_age_ms {
            None => flags.push("DEPTH_AGE_MISSING"),
            Some(age) if age < 0 => flags.push("REPORTED_DEPTH_AGE_NEGATIVE"),
            Some(age) if age > MAX_AGE_MS => flags.push("REPORTED_DEPTH_STALE"),
            _ => {}
        }
        if !r.depth_sequence_continuous {
            flags.push("DEPTH_SEQUENCE_DISCONTINUOUS");
        }
        serde_json::json!({"cutoff_ms":cutoff,"source_run_id":r.source_run_id,"run_id":r.run_id,
            "config_hash":r.config_hash,"generated_at_ms":r.generated_at_ms,"polled_at_ms":r.received_at_ms,
            "reported_depth_age_ms":r.depth_age_ms,"depth_sequence_continuous":r.depth_sequence_continuous,
            "exchange_event_at_ms":self.depth.as_ref().map(|d|d.exchange_event_at_ms),
            "depth_received_at_ms":self.depth.as_ref().map(|d|d.received_at_ms),
            "exchange_minus_receive_ms":self.depth.as_ref().map(|d|d.exchange_event_at_ms.saturating_sub(d.received_at_ms)),
            "local_receipt_age_ms":self.depth.as_ref().map(|d|cutoff.saturating_sub(d.received_at_ms)),
            "exchange_event_age_ms":self.depth.as_ref().map(|d|cutoff.saturating_sub(d.exchange_event_at_ms)),
            "depth_update_id":self.depth.as_ref().map(|d|d.depth_update_id),
            "quality_epoch":self.depth.as_ref().map(|d|d.quality_epoch),
            "local_clock":self.depth.as_ref().and_then(|d|d.local_clock.as_ref()),
            "snapshot_coverage":self.depth.as_ref().and_then(|d|d.snapshot_coverage),"flags":flags})
    }

    pub(crate) fn validate_available(&self, now: i64, clock: ClockPolicy) -> Result<()> {
        let phase = self.phase(now, "BTCUSDT")?;
        phase.validate_continuous(clock)?;
        let depth = &phase.depth;
        let book = depth.continuous.as_ref().unwrap(); // validated above
                                                       // Zero radius is valid raw evidence, but not usable model input.
                                                       // Keep that distinction out of raw validation and phase admission.
        ensure!(book.max_radius_bps > 0., "CONTINUOUS_NO_COMMON_RADIUS");
        let band = book
            .at_radius(
                depth.reference_mid_price,
                depth.snapshot_coverage.unwrap(),
                book.max_radius_bps,
            )
            .context("CONTINUOUS_REACCUMULATION_FAILED")?;
        ensure!(
            band.bid.level_count > 0 && band.ask.level_count > 0,
            "ADAPTIVE_EMPTY_COMMON_BAND"
        );
        let total = band.bid.notional_usdt + band.ask.notional_usdt;
        ensure!(
            total.is_finite() && total > 0.,
            "CONTINUOUS_REACCUMULATION_FAILED"
        );
        Ok(())
    }
    /// Same source/clock/epoch rules as the continuous projection, for a
    /// bounded live collector which retains only selected full phase books.
    pub(crate) fn validate_transition(
        &self,
        previous: Option<&Self>,
        clock: ClockPolicy,
    ) -> Result<()> {
        let p = self.phase(self.receipt.received_at_ms, "BTCUSDT")?;
        p.validate_common_with_clock(clock)?;
        if let Some(previous) = previous {
            let a = previous.phase(previous.receipt.received_at_ms, "BTCUSDT")?;
            a.validate_common_with_clock(clock)?;
            same_lineage(&a, &p, clock)?;
        }
        Ok(())
    }

    pub fn from_sourced_snapshot(
        o: &trading_infra::liquidity_wall_v2_client::SourcedWallSnapshot,
        received_at_ms: i64,
    ) -> Self {
        // Do not duplicate the unused full-range payload in this new ledger.
        let mut receipt = ReceivedRangeDepth::from_sourced_snapshot(o, received_at_ms);
        receipt.depth = None;
        Self {
            receipt,
            depth: o.snapshot.adaptive_depth.clone(),
        }
    }
    fn phase(&self, cutoff: i64, symbol: &str) -> Result<AdaptivePhase> {
        let o = &self.receipt;
        let d = self.depth.as_ref().context("ADAPTIVE_DEPTH_UNAVAILABLE")?;
        ensure!(
            o.source_schema == "liquidity_api_snapshot.v2"
                && o.symbol == symbol
                && !symbol.is_empty()
                && o.source_run_id.as_ref().is_some_and(|s| !s.is_empty())
                && !o.run_id.is_empty()
                && !o.config_hash.is_empty(),
            "ADAPTIVE_SOURCE_IDENTITY"
        );
        ensure!(
            d.received_at_ms <= o.generated_at_ms
                && o.generated_at_ms <= o.received_at_ms
                && o.depth_age_ms
                    .is_some_and(|age| (0..=MAX_AGE_MS).contains(&age)),
            "ADAPTIVE_RECEIPT_CLOCK_OR_STALE"
        );
        Ok(AdaptivePhase {
            cutoff_ms: cutoff,
            available_by_ms: o.received_at_ms,
            source_identity: serde_json::to_string(&(&o.source_run_id, &o.run_id, &o.config_hash))?,
            continuous: o.depth_sequence_continuous,
            depth: d.clone(),
        })
    }
}

pub fn feature_names() -> Vec<String> {
    let mut n = vec!["common_certified_radius_bps".into()];
    for phase in ["t0", "m2", "m3"] {
        for field in [
            "log_bid",
            "log_ask",
            "imbalance",
            "log_bid_levels",
            "log_ask_levels",
        ] {
            n.push(format!("{phase}_{field}_common_radius"));
        }
    }
    for field in ["log_bid", "log_ask", "imbalance"] {
        n.push(format!("m3_minus_m2_{field}_common_radius"));
    }
    n
}
pub fn gate_depth_indices() -> [usize; 5] {
    [0, 13, 16, 17, 18]
}

pub fn continuous_feature_names() -> Vec<String> {
    let mut names = feature_names();
    names[0] = "continuous_common_certified_radius_bps".into();
    names
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AdaptivePrediction {
    pub probability: f64,
    pub weight: f64,
    pub radius_bps: Option<f64>,
    pub rejection: Option<String>,
}

/// Prospective seam only; not a launcher, model promotion or trading decision.
pub fn predict_received(
    model: &crate::observable_depth_training::ObservableModel,
    base_identity: &str,
    start: i64,
    base: f64,
    context: &[f64],
    history: &[ReceivedAdaptiveDepth],
    symbol: &str,
) -> Result<AdaptivePrediction> {
    ensure!(model.is_adaptive(), "ADAPTIVE_MODEL_FAMILY");
    prediction_from_projection(
        model,
        base_identity,
        start,
        base,
        context,
        project_received(history, start, symbol),
    )
}

/// Same prospective contract, but requires exact-price continuous evidence.
pub fn predict_received_continuous(
    model: &crate::observable_depth_training::ObservableModel,
    base_identity: &str,
    start: i64,
    base: f64,
    context: &[f64],
    history: &[ReceivedAdaptiveDepth],
    symbol: &str,
) -> Result<AdaptivePrediction> {
    ensure!(model.is_continuous(), "CONTINUOUS_MODEL_FAMILY");
    prediction_from_projection(
        model,
        base_identity,
        start,
        base,
        context,
        project_received_continuous(history, start, symbol),
    )
}

fn prediction_from_projection(
    model: &crate::observable_depth_training::ObservableModel,
    base_identity: &str,
    start: i64,
    base: f64,
    context: &[f64],
    projection: Result<Vec<f64>>,
) -> Result<AdaptivePrediction> {
    let (depth, rejection) = match projection {
        Ok(x) => (Some(x), None),
        Err(e) => (None, Some(e.to_string())),
    };
    let (probability, weight) =
        model.predict(base_identity, start, base, context, depth.as_deref())?;
    Ok(AdaptivePrediction {
        probability,
        weight,
        radius_bps: depth.as_ref().map(|x| x[0]),
        rejection,
    })
}

fn same_lineage(a: &AdaptivePhase, b: &AdaptivePhase, clock: ClockPolicy) -> Result<()> {
    ensure!(
        clock.epoch(&a.depth)? == clock.epoch(&b.depth)?,
        "ADAPTIVE_QUALITY_BARRIER"
    );
    ensure!(
        a.source_identity == b.source_identity
            && a.depth.snapshot_coverage == b.depth.snapshot_coverage,
        "ADAPTIVE_SOURCE_OR_SNAPSHOT_CHANGED"
    );
    ensure!(
        a.depth.depth_update_id <= b.depth.depth_update_id
            && a.depth.exchange_event_at_ms <= b.depth.exchange_event_at_ms
            && (clock == ClockPolicy::Legacy || a.depth.received_at_ms <= b.depth.received_at_ms),
        "ADAPTIVE_SEQUENCE_REGRESSION"
    );
    Ok(())
}

pub fn project(start: i64, phases: [&AdaptivePhase; 3]) -> Result<Vec<f64>> {
    project_mode(start, phases, false, ClockPolicy::Legacy)
}

pub fn project_continuous(start: i64, phases: [&AdaptivePhase; 3]) -> Result<Vec<f64>> {
    project_mode(start, phases, true, ClockPolicy::Legacy)
}

fn project_mode(
    start: i64,
    phases: [&AdaptivePhase; 3],
    continuous: bool,
    clock: ClockPolicy,
) -> Result<Vec<f64>> {
    ensure!(start > 0 && start % 600000 == 0, "ADAPTIVE_WINDOW_CLOCK");
    for (p, offset) in phases.into_iter().zip([0, 120000, 180000]) {
        ensure!(
            p.cutoff_ms
                == start
                    .checked_add(offset)
                    .context("ADAPTIVE_CLOCK_OVERFLOW")?,
            "ADAPTIVE_PHASE_CLOCK"
        );
        if continuous {
            p.validate_continuous(clock)?;
        } else {
            p.validate()?;
        }
    }
    for pair in phases.windows(2) {
        same_lineage(pair[0], pair[1], clock)?;
    }
    let (radius, bands) = if continuous {
        let radius = phases
            .iter()
            .map(|p| p.depth.continuous.as_ref().unwrap().max_radius_bps)
            .fold(f64::INFINITY, f64::min);
        ensure!(
            radius.is_finite() && radius > 0.,
            "CONTINUOUS_NO_COMMON_RADIUS"
        );
        let bands = phases
            .iter()
            .map(|p| {
                let d = &p.depth;
                d.continuous
                    .as_ref()
                    .unwrap()
                    .at_radius(d.reference_mid_price, d.snapshot_coverage.unwrap(), radius)
                    .context("CONTINUOUS_REACCUMULATION_FAILED")
            })
            .collect::<Result<Vec<_>>>()?;
        (radius, bands)
    } else {
        let i = (0..RADII_BPS.len())
            .rev()
            .find(|&i| {
                phases.iter().all(|p| {
                    let b = &p.depth.bands[i];
                    b.bid.coverage_complete && b.ask.coverage_complete
                })
            })
            .context("ADAPTIVE_NO_COMMON_RADIUS")?;
        (
            RADII_BPS[i],
            phases.iter().map(|p| p.depth.bands[i].clone()).collect(),
        )
    };
    let mut x = vec![radius];
    for b in &bands {
        let total = b.bid.notional_usdt + b.ask.notional_usdt;
        ensure!(
            total.is_finite() && total > 0. && b.bid.level_count > 0 && b.ask.level_count > 0,
            "ADAPTIVE_EMPTY_COMMON_BAND"
        );
        x.extend([
            b.bid.notional_usdt.ln_1p(),
            b.ask.notional_usdt.ln_1p(),
            (b.bid.notional_usdt - b.ask.notional_usdt) / total,
            (b.bid.level_count as f64).ln_1p(),
            (b.ask.level_count as f64).ln_1p(),
        ]);
    }
    for i in 0..3 {
        x.push(x[11 + i] - x[6 + i]);
    }
    ensure!(x.iter().all(|v| v.is_finite()), "ADAPTIVE_FEATURE_VALUES");
    Ok(x)
}

pub fn project_received(
    history: &[ReceivedAdaptiveDepth],
    start: i64,
    symbol: &str,
) -> Result<Vec<f64>> {
    project_received_mode(history, start, symbol, false, ClockPolicy::Legacy)
}

pub fn project_received_continuous(
    history: &[ReceivedAdaptiveDepth],
    start: i64,
    symbol: &str,
) -> Result<Vec<f64>> {
    project_received_mode(history, start, symbol, true, ClockPolicy::Legacy)
}

/// Collection v2 only. Frozen v1 inference retains its original clock policy.
pub fn project_received_continuous_local_clock(
    history: &[ReceivedAdaptiveDepth],
    start: i64,
    symbol: &str,
) -> Result<Vec<f64>> {
    project_received_mode(history, start, symbol, true, ClockPolicy::LocalAvailability)
}

fn project_received_mode(
    history: &[ReceivedAdaptiveDepth],
    start: i64,
    symbol: &str,
    continuous: bool,
    clock: ClockPolicy,
) -> Result<Vec<f64>> {
    ensure!(
        history
            .windows(2)
            .all(|p| p[0].receipt.received_at_ms <= p[1].receipt.received_at_ms),
        "ADAPTIVE_RECEIPT_ORDER"
    );
    let mut phases = vec![];
    let mut indices = vec![];
    for offset in [0, 120000, 180000] {
        let cutoff = start
            .checked_add(offset)
            .context("ADAPTIVE_CLOCK_OVERFLOW")?;
        let at = history
            .partition_point(|p| p.receipt.received_at_ms <= cutoff)
            .checked_sub(1)
            .context("ADAPTIVE_MISSING_PHASE")?;
        phases.push(history[at].phase(cutoff, symbol)?);
        indices.push(at);
    }
    let mut previous = phases[0].clone();
    for o in &history[indices[0]..=indices[2]] {
        let p = o.phase(o.receipt.received_at_ms, symbol)?;
        if continuous {
            // Exact prices are required at the three feature cuts only. A
            // non-cut payload omitted by the resource guard is not a book gap;
            // phase-only causal replay must agree with consumers polling it.
            // Actual source/clock/sequence/epoch barriers still apply here.
            p.validate_common_with_clock(clock)?;
        } else {
            p.validate()?;
        }
        same_lineage(&previous, &p, clock)?;
        previous = p;
    }
    project_mode(
        start,
        [&phases[0], &phases[1], &phases[2]],
        continuous,
        clock,
    )
}
