//! Read-only historical depth reconstruction. Receipt-time evidence is not
//! proof of historical consumer availability, and never a Future OOS result.
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};
use trading_core::{
    liquidity_candidates_v3::{
        detect_liquidity_candidates_v3, linear_peer_quantile, nearest_price_peer_notionals_into,
        CandidateLevelV3, CandidatePeerStatisticsV3, CandidatePolicyV3,
        LiquidityCandidateEvidenceV3, LiquidityCandidatesSideV3, CANDIDATE_POLICY_V3,
    },
    liquidity_domain::LiquiditySide,
    market_ingress::{MarketFeedKind, MarketFrameSourceV1},
    range_depth::{ObservableDepthV1, RangeDepthV1},
};
use trading_infra::{
    binance_depth::parse_depth_stream_event,
    market_tape::{CommittedMarketRawFrame, MarketRawRecordKindV1, RawMarketPayload},
    orderbook::{DepthSnapshot, DepthUpdate, OrderBook, OrderBookLevel},
};

pub const REPLAY_PROTOCOL: &str = "wall_candidate_receipt_reconstruction.v1";
const MAX_AGE_MS: i64 = 2000;
const MAX_BUFFER: usize = 1024;
const MAX_BRIDGE_BYTES: usize = 64 * 1024 * 1024;
const MAX_DIAGNOSTICS: usize = 8192;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RangeRecoveryClocks {
    pub snapshot_received_at_ms: i64,
    pub snapshot_prerequisite_at_ms: i64,
    pub bridge_prerequisite_at_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DepthReplayDiagnostic {
    SnapshotReceived {
        generation: u64,
        ingress_sequence: u64,
        received_at_ms: i64,
        prerequisite_at_ms: i64,
        snapshot_update_id: u64,
        prior_book_update_id: Option<u64>,
        prior_book_bridged: bool,
        pending_frames: usize,
        pending_overflow: bool,
    },
    ExchangeGap {
        generation: u64,
        snapshot_sequence: u64,
        ingress_sequence: u64,
        received_at_ms: i64,
        book_update_id: u64,
        book_bridged: bool,
        first_update_id: u64,
        final_update_id: u64,
        previous_final_update_id: Option<u64>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CandidatePhaseEvidence {
    pub cutoff_ms: i64,
    pub observed_at_ms: i64,
    /// Legacy field stamped BEFORE writer sync. Deliberately not called availability.
    pub tape_metadata_at_ms: i64,
    pub prerequisite_receipt_bound_ms: i64,
    pub ingress_sequence: u64,
    pub connection_generation: u64,
    pub snapshot_ingress_sequence: u64,
    pub depth_update_id: u64,
    pub mid_price: f64,
    pub bid_observed_extent_bps: f64,
    pub ask_observed_extent_bps: f64,
    pub candidates: LiquidityCandidateEvidenceV3,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CandidatePhaseResult {
    pub window_start_ms: i64,
    pub cutoff_ms: i64,
    pub phase_seconds: i64,
    pub evidence: Option<CandidatePhaseEvidence>,
    pub rejection: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReplayedRangeEvidence {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adaptive: Option<trading_core::adaptive_depth::AdaptiveDepthV1>,
    pub cutoff_ms: i64,
    pub prerequisite_receipt_bound_ms: i64,
    pub tape_metadata_at_ms: i64,
    pub ingress_sequence: u64,
    pub connection_generation: u64,
    pub snapshot_ingress_sequence: u64,
    #[serde(default)]
    pub recovery: Option<RangeRecoveryClocks>,
    #[serde(default)]
    pub observable: Option<ObservableDepthV1>,
    pub bid_observed_extent_bps: f64,
    pub ask_observed_extent_bps: f64,
    pub depth: RangeDepthV1,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReplayedRangeResult {
    pub cutoff_ms: i64,
    pub evidence: Option<ReplayedRangeEvidence>,
    pub rejection: Option<String>,
}
#[derive(Clone)]
struct PendingDelta {
    update: DepthUpdate,
    sequence: u64,
    metadata_ms: i64,
}
#[derive(Default)]
pub struct DepthCandidateReplay {
    adaptive_quality_epoch: u64,
    book: Option<OrderBook>,
    pending: VecDeque<PendingDelta>,
    // REST responses can be behind the already-applied WS cursor. Retain the
    // received bridge, not old book levels, within this continuity epoch only.
    recent: VecDeque<PendingDelta>,
    recent_bytes: usize,
    pending_overflow: bool,
    generation: Option<u64>,
    previous_sequence: Option<u64>,
    previous_data_at_ms: Option<i64>,
    snapshot_sequence: u64,
    recovery: Option<RangeRecoveryClocks>,
    last_applied_sequence: u64,
    metadata_ms: i64,
    prerequisite_ms: i64,
    timeline_ms: Option<i64>,
    next_cut: Option<i64>,
    last_unavailable: Option<String>,
    range_cuts: Option<VecDeque<i64>>,
    pub range_phases: Vec<ReplayedRangeResult>,
    pub phases: Vec<CandidatePhaseResult>,
    pub counters: BTreeMap<String, u64>,
    pub diagnostics: Vec<DepthReplayDiagnostic>,
}
impl DepthCandidateReplay {
    /// Range-only observer of the SAME continuity state, not another book engine.
    pub fn for_range_cuts(cuts: Vec<i64>) -> Result<Self> {
        ensure!(
            !cuts.is_empty()
                && cuts.len() <= 100_000
                && cuts.iter().all(|t| *t > 0)
                && cuts.windows(2).all(|p| p[0] < p[1]),
            "RANGE_CUT_SCHEDULE"
        );
        Ok(Self {
            range_cuts: Some(cuts.into()),
            ..Self::default()
        })
    }

    pub fn close_archive(&mut self, last_sequence: u64) -> Result<()> {
        ensure!(
            self.previous_sequence.is_none_or(|s| s == last_sequence),
            "ARCHIVE_ENDPOINT_MISMATCH"
        );
        self.previous_sequence = Some(last_sequence);
        Ok(())
    }
    /// Missing control-only archives may not consume a data sequence. Never
    /// infer continuity from the next numeric ID across a known missing file.
    pub fn note_missing_partition(&mut self) {
        self.invalidate("MISSING_RETAINED_PARTITION");
    }
    fn count(&mut self, reason: &str) {
        *self.counters.entry(reason.into()).or_default() += 1;
    }
    fn diagnose(&mut self, diagnostic: DepthReplayDiagnostic) {
        if self.diagnostics.len() < MAX_DIAGNOSTICS {
            self.diagnostics.push(diagnostic);
        } else {
            self.count("diagnostic_records_truncated");
        }
    }
    fn invalidate(&mut self, reason: &str) {
        self.adaptive_quality_epoch = self.adaptive_quality_epoch.saturating_add(1);
        self.count(reason);
        self.book = None;
        self.recovery = None;
        self.pending.clear();
        self.recent.clear();
        self.recent_bytes = 0;
        self.pending_overflow = false;
        self.last_unavailable = Some(reason.into());
    }
    fn advance_cuts(&mut self, now: i64) {
        if self.range_cuts.is_some() {
            while self
                .range_cuts
                .as_ref()
                .unwrap()
                .front()
                .is_some_and(|t| *t < now)
            {
                let cut = self.range_cuts.as_mut().unwrap().pop_front().unwrap();
                let result = self.range_at(cut);
                self.range_phases.push(ReplayedRangeResult {
                    cutoff_ms: cut,
                    rejection: result.as_ref().err().map(ToString::to_string),
                    evidence: result.ok(),
                });
            }
            return;
        }
        let next = |at: i64| {
            let start = at.div_euclid(600000) * 600000;
            [start + 120000, start + 180000, start + 720000]
                .into_iter()
                .find(|&t| t >= at)
                .unwrap()
        };
        if self.next_cut.is_none() {
            self.next_cut = Some(next(now));
        }
        while self.next_cut.is_some_and(|cut| cut < now) {
            let cut = self.next_cut.unwrap();
            let result = self.phase_at(cut);
            self.phases.push(CandidatePhaseResult {
                window_start_ms: cut.div_euclid(600000) * 600000,
                cutoff_ms: cut,
                phase_seconds: cut.rem_euclid(600000) / 1000,
                rejection: result.as_ref().err().map(ToString::to_string),
                evidence: result.ok(),
            });
            self.next_cut = Some(next(cut + 1));
        }
    }
    pub fn accept(&mut self, frame: CommittedMarketRawFrame) -> Result<()> {
        ensure!(
            frame.feed == MarketFeedKind::Depth && frame.symbol == "BTCUSDT",
            "DEPTH_ARCHIVE_IDENTITY"
        );
        let metadata_ms = frame.durable_at.timestamp_millis();
        let received_ms = frame
            .identity
            .as_ref()
            .map_or(metadata_ms, |i| i.received_at.timestamp_millis());
        let at = received_ms.max(metadata_ms);
        ensure!(at > 0, "INVALID_RECEIPT_CLOCK");
        if frame.kind == MarketRawRecordKindV1::Data {
            let identity = frame.identity.as_ref().context("DATA_IDENTITY_MISSING")?;
            ensure!(
                identity.feed == frame.feed
                    && identity.symbol == frame.symbol
                    && identity.connection_generation == frame.connection_generation,
                "DATA_IDENTITY_MISMATCH"
            );
            if let Some(previous) = self.previous_sequence {
                ensure!(
                    identity.ingress_sequence > previous,
                    "ARCHIVE_SEQUENCE_OVERLAP"
                );
                if previous.checked_add(1) != Some(identity.ingress_sequence) {
                    // A missing local frame can have changed the book anywhere
                    // since the previous data frame, including a phase sealed by
                    // an intervening control marker. Nothing is published yet.
                    let from = self.previous_data_at_ms.unwrap_or(at);
                    for phase in &mut self.phases {
                        if (from..=at.max(self.timeline_ms.unwrap_or(at)))
                            .contains(&phase.cutoff_ms)
                        {
                            phase.evidence = None;
                            phase.rejection = Some("ARCHIVE_SEQUENCE_GAP".into());
                        }
                    }
                    for phase in &mut self.range_phases {
                        if (from..=at.max(self.timeline_ms.unwrap_or(at)))
                            .contains(&phase.cutoff_ms)
                        {
                            phase.evidence = None;
                            phase.rejection = Some("ARCHIVE_SEQUENCE_GAP".into());
                        }
                    }
                    self.invalidate("ARCHIVE_SEQUENCE_GAP");
                }
            }
            self.previous_sequence = Some(identity.ingress_sequence);
            self.previous_data_at_ms = Some(at);
        }
        // Clock regressions must not retrospectively alter a sealed phase.
        let watermark = at.max(self.timeline_ms.unwrap_or(at));
        self.advance_cuts(watermark);
        if self.timeline_ms.is_some_and(|old| at < old) {
            self.invalidate("TAPE_CLOCK_REGRESSION");
        }
        self.timeline_ms = Some(watermark);
        self.count("frames");
        if self.generation != Some(frame.connection_generation) {
            self.invalidate("GENERATION_CHANGED");
            self.generation = Some(frame.connection_generation);
        }
        if frame.kind != MarketRawRecordKindV1::Data {
            match frame.kind {
                MarketRawRecordKindV1::ExternalGap => self.invalidate("EXTERNAL_GAP"),
                MarketRawRecordKindV1::GenerationStarted => self.invalidate("GENERATION_STARTED"),
                MarketRawRecordKindV1::GenerationEnded => self.invalidate("GENERATION_ENDED"),
                MarketRawRecordKindV1::Recovery => self.count("recovery_markers"),
                MarketRawRecordKindV1::Data => unreachable!(),
            }
            return Ok(());
        }
        let identity = frame.identity.context("DATA_IDENTITY_MISSING")?;
        let seq = identity.ingress_sequence;
        let bytes = match frame.payload {
            RawMarketPayload::Text(bytes) | RawMarketPayload::Binary(bytes) => bytes,
            RawMarketPayload::None => {
                self.invalidate("DATA_PAYLOAD_MISSING");
                return Ok(());
            }
        };
        let result = match frame.source {
            Some(MarketFrameSourceV1::RestStateRecovery) => {
                self.restore(&bytes, seq, at, received_ms)
            }
            Some(MarketFrameSourceV1::WebSocket) => (|| -> Result<()> {
                let text = std::str::from_utf8(&bytes)?;
                let mut update = parse_depth_stream_event(text)?;
                update.local_received_at = identity.received_at;
                validate_levels(&update.bids, true)?;
                validate_levels(&update.asks, true)?;
                ensure!(
                    update.first_update_id <= update.final_update_id,
                    "INVALID_DEPTH_IDS"
                );
                let delta = PendingDelta {
                    update,
                    sequence: seq,
                    metadata_ms,
                };
                if self.book.is_some() {
                    self.apply(delta)?;
                } else if self.pending.len() < MAX_BUFFER && !self.pending_overflow {
                    self.pending.push_back(delta);
                } else {
                    self.pending_overflow = true;
                    self.count("pending_overflow_frames");
                }
                Ok(())
            })(),
            _ => anyhow::bail!("UNSUPPORTED_DEPTH_SOURCE"),
        };
        if let Err(error) = result {
            self.invalidate(&format!("REJECTED:{error}"));
        }
        Ok(())
    }
    fn restore(&mut self, bytes: &[u8], sequence: u64, at: i64, received: i64) -> Result<()> {
        let snapshot: DepthSnapshot = serde_json::from_slice(bytes)?;
        validate_levels(&snapshot.bids, false)?;
        validate_levels(&snapshot.asks, false)?;
        ensure!(
            !snapshot.bids.is_empty() && !snapshot.asks.is_empty(),
            "EMPTY_SNAPSHOT"
        );
        self.diagnose(DepthReplayDiagnostic::SnapshotReceived {
            generation: self.generation.context("GENERATION_MISSING")?,
            ingress_sequence: sequence,
            received_at_ms: received,
            prerequisite_at_ms: at,
            snapshot_update_id: snapshot.last_update_id,
            prior_book_update_id: self.book.as_ref().map(OrderBook::last_update_id),
            prior_book_bridged: self
                .book
                .as_ref()
                .is_some_and(|b| b.local_received_at().is_some()),
            pending_frames: self.pending.len(),
            pending_overflow: self.pending_overflow,
        });
        ensure!(!self.pending_overflow, "SNAPSHOT_BUFFER_OVERFLOW");
        let last = snapshot.last_update_id;
        let recent = std::mem::take(&mut self.recent);
        self.recent_bytes = 0;
        let recent_last_sequence = recent.back().map(|d| d.sequence);
        let updates = recent.into_iter().chain(std::mem::take(&mut self.pending));
        self.book = Some(OrderBook::from_snapshot(snapshot));
        self.snapshot_sequence = sequence;
        self.recovery = Some(RangeRecoveryClocks {
            snapshot_received_at_ms: received,
            snapshot_prerequisite_at_ms: at,
            bridge_prerequisite_at_ms: None,
        });
        self.last_applied_sequence = 0;
        self.prerequisite_ms = at;
        self.metadata_ms = at;
        for delta in updates.filter(|d| d.update.final_update_id >= last) {
            let previously_applied = recent_last_sequence.is_some_and(|s| delta.sequence <= s);
            self.apply(delta)?;
            if previously_applied {
                self.count("snapshot_bridge_reapplied_deltas");
            }
        }
        self.count("snapshots");
        Ok(())
    }
    fn apply(&mut self, delta: PendingDelta) -> Result<()> {
        let book = self.book.as_mut().context("SNAPSHOT_MISSING")?;
        // Older duplicates are not observations of the current book.
        if delta.update.final_update_id < book.last_update_id() {
            self.count("older_deltas_ignored");
            return Ok(());
        }
        if book.local_received_at().is_some()
            && delta.update.final_update_id == book.last_update_id()
        {
            self.count("duplicate_deltas_ignored");
            return Ok(());
        }
        let received = delta.update.local_received_at.timestamp_millis();
        if trading_core::adaptive_depth::clock_quality_barrier(
            book.exchange_event_time().map(|t| t.timestamp_millis()),
            received,
            delta.update.event_time,
        ) {
            self.adaptive_quality_epoch = self.adaptive_quality_epoch.saturating_add(1);
        }
        let failure = DepthReplayDiagnostic::ExchangeGap {
            generation: self.generation.context("GENERATION_MISSING")?,
            snapshot_sequence: self.snapshot_sequence,
            ingress_sequence: delta.sequence,
            received_at_ms: received,
            book_update_id: book.last_update_id(),
            book_bridged: book.local_received_at().is_some(),
            first_update_id: delta.update.first_update_id,
            final_update_id: delta.update.final_update_id,
            previous_final_update_id: delta.update.previous_final_update_id,
        };
        let remembered = delta.clone();
        if !book.apply_update(delta.update) {
            self.diagnose(failure);
            anyhow::bail!("EXCHANGE_DEPTH_GAP");
        }
        // Match the live producer's invalid aggregate barrier even if the book
        // recovers before the next phase is sampled. Keep frozen replay facts.
        if !matches!((book.best_bid(), book.best_ask()), (Some(bid), Some(ask))
            if bid.price.is_finite() && ask.price.is_finite()
                && bid.price > 0. && bid.price < ask.price)
        {
            self.adaptive_quality_epoch = self.adaptive_quality_epoch.saturating_add(1);
        }
        self.last_applied_sequence = delta.sequence;
        self.metadata_ms = delta.metadata_ms;
        self.prerequisite_ms = self.prerequisite_ms.max(received).max(delta.metadata_ms);
        if let Some(recovery) = self.recovery.as_mut() {
            recovery
                .bridge_prerequisite_at_ms
                .get_or_insert(self.prerequisite_ms);
        }
        self.last_unavailable = None;
        self.count("deltas_applied");
        self.remember_bridge(remembered);
        Ok(())
    }
    fn remember_bridge(&mut self, delta: PendingDelta) {
        let bytes = |d: &PendingDelta| {
            std::mem::size_of::<PendingDelta>()
                + (d.update.bids.capacity() + d.update.asks.capacity())
                    * std::mem::size_of::<OrderBookLevel>()
        };
        self.recent_bytes += bytes(&delta);
        self.recent.push_back(delta);
        while self.recent.len() > MAX_BUFFER || self.recent_bytes > MAX_BRIDGE_BYTES {
            self.recent_bytes -= bytes(&self.recent.pop_front().unwrap());
            self.count("bridge_history_evicted");
        }
    }
    pub fn phase_at(&self, cutoff: i64) -> Result<CandidatePhaseEvidence> {
        let book = self.book.as_ref().with_context(|| {
            self.last_unavailable
                .clone()
                .unwrap_or("SNAPSHOT_MISSING".into())
        })?;
        let observed = book
            .local_received_at()
            .context("SNAPSHOT_NOT_BRIDGED")?
            .timestamp_millis();
        ensure!(
            self.prerequisite_ms <= cutoff && observed <= cutoff,
            "INPUT_AFTER_CUTOFF"
        );
        ensure!(cutoff - observed <= MAX_AGE_MS, "DEPTH_STALE");
        let bids = book.bids();
        let asks = book.asks();
        let bid = bids.first().context("EMPTY_BID")?;
        let ask = asks.first().context("EMPTY_ASK")?;
        ensure!(bid.price < ask.price, "CROSSED_BOOK");
        let mid = (bid.price + ask.price) / 2.;
        let policy = CandidatePolicyV3::default();
        let (bid, bid_extent) = candidates_from_side(LiquiditySide::Below, mid, &bids, &policy)?;
        let (ask, ask_extent) = candidates_from_side(LiquiditySide::Above, mid, &asks, &policy)?;
        Ok(CandidatePhaseEvidence {
            cutoff_ms: cutoff,
            observed_at_ms: observed,
            tape_metadata_at_ms: self.metadata_ms,
            prerequisite_receipt_bound_ms: self.prerequisite_ms,
            ingress_sequence: self.last_applied_sequence,
            connection_generation: self.generation.context("GENERATION_MISSING")?,
            snapshot_ingress_sequence: self.snapshot_sequence,
            depth_update_id: book.last_update_id(),
            mid_price: mid,
            bid_observed_extent_bps: bid_extent,
            ask_observed_extent_bps: ask_extent,
            candidates: LiquidityCandidateEvidenceV3 {
                schema_version: "liquidity_candidate_evidence.v3".into(),
                policy_version: CANDIDATE_POLICY_V3.into(),
                policy,
                peer_statistics: CandidatePeerStatisticsV3 {
                    method: "nearest_price_excluding_self_linear_median.v1".into(),
                    local_peer_levels: 50,
                    minimum_peer_levels: 20,
                },
                bid: Some(bid),
                ask: Some(ask),
                rejections: vec![],
            },
        })
    }

    pub fn range_at(&self, cutoff: i64) -> Result<ReplayedRangeEvidence> {
        let book = self.book.as_ref().with_context(|| {
            self.last_unavailable
                .clone()
                .unwrap_or("SNAPSHOT_MISSING".into())
        })?;
        let received = book
            .local_received_at()
            .context("SNAPSHOT_NOT_BRIDGED")?
            .timestamp_millis();
        let event = book
            .exchange_event_time()
            .context("DEPTH_EVENT_CLOCK_MISSING")?
            .timestamp_millis();
        ensure!(
            self.prerequisite_ms <= cutoff && received <= cutoff,
            "INPUT_AFTER_CUTOFF"
        );
        ensure!(
            event <= received && cutoff - event <= MAX_AGE_MS,
            "DEPTH_EVENT_STALE_OR_FUTURE"
        );
        let bids = book.bids();
        let asks = book.asks();
        let depth = RangeDepthV1::from_book(
            book.last_update_id(),
            received,
            event,
            book.snapshot_depth_coverage(),
            bids.iter().map(|l| (l.price, l.quantity)),
            asks.iter().map(|l| (l.price, l.quantity)),
        )
        .context("INVALID_RANGE_BOOK")?;
        let mid = depth.reference_mid_price;
        Ok(ReplayedRangeEvidence {
            adaptive: trading_core::adaptive_depth::AdaptiveDepthV1::from_book(
                book.last_update_id(),
                received,
                event,
                book.snapshot_depth_coverage(),
                bids.iter().map(|l| (l.price, l.quantity)),
                asks.iter().map(|l| (l.price, l.quantity)),
            )
            .map(|mut d| {
                d.quality_epoch = self.adaptive_quality_epoch;
                d
            }),
            cutoff_ms: cutoff,
            prerequisite_receipt_bound_ms: self.prerequisite_ms,
            tape_metadata_at_ms: self.metadata_ms,
            ingress_sequence: self.last_applied_sequence,
            connection_generation: self.generation.context("GENERATION_MISSING")?,
            snapshot_ingress_sequence: self.snapshot_sequence,
            recovery: self.recovery.clone(),
            observable: ObservableDepthV1::from_book(
                book.last_update_id(),
                received,
                event,
                book.snapshot_depth_coverage(),
                bids.iter().map(|l| (l.price, l.quantity)),
                asks.iter().map(|l| (l.price, l.quantity)),
            ),
            bid_observed_extent_bps: (mid - bids.last().context("EMPTY_BID")?.price) / mid * 10000.,
            ask_observed_extent_bps: (asks.last().context("EMPTY_ASK")?.price - mid) / mid * 10000.,
            depth,
        })
    }
}
fn validate_levels(levels: &[OrderBookLevel], allow_zero: bool) -> Result<()> {
    ensure!(
        levels.iter().all(|l| l.price.is_finite()
            && l.price > 0.
            && l.price < i64::MAX as f64 / 100.
            && l.quantity.is_finite()
            && (l.quantity > 0. || allow_zero && l.quantity == 0.)
            && (l.price * l.quantity).is_finite()),
        "INVALID_DEPTH_LEVEL"
    );
    Ok(())
}
fn candidates_from_side(
    side: LiquiditySide,
    mid: f64,
    levels: &[OrderBookLevel],
    policy: &CandidatePolicyV3,
) -> Result<(LiquidityCandidatesSideV3, f64)> {
    let distance = |i: usize| 10_000. * (levels[i].price - mid).abs() / mid;
    let total = levels.iter().map(|l| l.price * l.quantity).sum::<f64>();
    let extent = distance(levels.len() - 1);
    let mut scratch = Vec::with_capacity(50);
    let prepared = levels
        .iter()
        .enumerate()
        .take_while(|(i, _)| distance(*i) <= policy.maximum_distance_bps)
        .map(|(i, l)| {
            nearest_price_peer_notionals_into(
                levels.len(),
                i,
                50,
                |j| (distance(j), levels[j].price * levels[j].quantity),
                &mut scratch,
            );
            let peer = (scratch.len() >= 20).then(|| linear_peer_quantile(&mut scratch, 0.5));
            CandidateLevelV3 {
                price: l.price,
                quantity: l.quantity,
                peer_median_notional: peer,
            }
        })
        .collect::<Vec<_>>();
    Ok((
        detect_liquidity_candidates_v3(side, mid, total, &prepared, policy)?,
        extent,
    ))
}

/// Never opens the mutable active segment or any writer/checkpoint. The list of
/// closed inputs is frozen once; concurrent new archives are for the next run.
pub fn archive_order_key(path: &std::path::Path) -> Result<(u64, String, u64)> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .context("ARCHIVE_FILENAME")?;
    let stem = name
        .strip_prefix("segment-")
        .and_then(|n| n.strip_suffix(".market-tape-v1.gz"))
        .context("ARCHIVE_FILENAME")?;
    let (epoch, rest) = stem.split_once('-').context("ARCHIVE_EPOCH")?;
    let (closed, sequence) = rest.rsplit_once('-').context("ARCHIVE_SEQUENCE")?;
    ensure!(!closed.is_empty(), "ARCHIVE_CLOSE_TIME");
    Ok((sequence.parse()?, closed.into(), epoch.parse()?))
}

pub fn build_depth_candidates(closed: &std::path::Path, output: &std::path::Path) -> Result<()> {
    use crate::raw_joint_model::sha;
    use serde_json::{json, Value};
    use std::{
        fs,
        io::{BufWriter, Write},
    };
    use trading_infra::{market_tape::visit_archived_market_frames, storage::atomic_json};
    ensure!(!output.exists(), "IMMUTABLE_OUTPUT_EXISTS");
    let mut sources = Vec::new();
    for entry in fs::read_dir(closed)? {
        let path = entry?.path();
        let Some(name) = path
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|n| n.starts_with("segment-") && n.ends_with(".manifest.json"))
        else {
            continue;
        };
        let manifest: Value = serde_json::from_slice(&fs::read(&path)?)?;
        ensure!(
            manifest["schema_version"] == "market_tape_segment_manifest.v1"
                && manifest["feed"] == "depth"
                && manifest["symbol"] == "BTCUSDT",
            "MANIFEST_IDENTITY"
        );
        let sequence = manifest["last_sequence"]
            .as_u64()
            .context("MANIFEST_SEQUENCE")?;
        let gzip = path.with_file_name(format!(
            "{}.market-tape-v1.gz",
            name.trim_end_matches(".manifest.json")
        ));
        ensure!(gzip.is_file(), "MISSING_CLOSED_SEGMENT:{}", gzip.display());
        let key = archive_order_key(&gzip)?;
        ensure!(key.0 == sequence, "MANIFEST_FILENAME_SEQUENCE_MISMATCH");
        sources.push((key, gzip, path.clone(), sha(&path)?, manifest));
    }
    ensure!(!sources.is_empty(), "NO_CLOSED_DEPTH_ARCHIVES");
    sources.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
    // Control-only partitions may share an endpoint. Actual data identities
    // are checked strictly across every partition by accept().
    // create_dir is exclusive. A partial directory never has a COMPLETE report.
    fs::create_dir_all(output.parent().context("OUTPUT_PARENT")?)?;
    fs::create_dir(output)?;
    let mut replay = DepthCandidateReplay::default();
    let mut provenance = Vec::new();
    for (key, gzip, manifest_path, manifest_sha, manifest) in &sources {
        ensure!(
            sha(manifest_path)? == *manifest_sha,
            "MANIFEST_CHANGED_DURING_REPLAY"
        );
        let records = visit_archived_market_frames(gzip, MarketFeedKind::Depth, "BTCUSDT", |f| {
            replay.accept(f)
        })?;
        ensure!(
            replay
                .previous_sequence
                .is_none_or(|sequence| sequence == key.0),
            "ARCHIVE_ENDPOINT_MISMATCH:{} expected={} observed={:?}",
            gzip.display(),
            key.0,
            replay.previous_sequence
        );
        // If retention left a control-only leading partition, establish its
        // cursor but no book or usable phase. Later data still needs a snapshot.
        replay.previous_sequence = Some(key.0);
        ensure!(
            sha(manifest_path)? == *manifest_sha,
            "MANIFEST_CHANGED_DURING_REPLAY"
        );
        provenance.push(json!({"path":gzip,"manifest_path":manifest_path,"manifest_sha256":manifest_sha,"manifest":manifest,"verified_records":records}));
        tracing::info!(
            event_code = "research.wall_v3.archive_replayed",
            module = "replay-wall-candidates",
            partitions = provenance.len(),
            total_partitions = sources.len(),
            frames = replay.counters.get("frames"),
            phases = replay.phases.len(),
            "V3 depth candidate reconstruction"
        );
    }
    let data_path = output.join("phases.jsonl");
    let mut data = BufWriter::new(
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&data_path)?,
    );
    let mut rejected = BTreeMap::<String, usize>::new();
    let mut daily = BTreeMap::<String, [usize; 3]>::new();
    let mut paired = BTreeMap::<i64, usize>::new();
    let mut accepted = 0;
    for row in &replay.phases {
        serde_json::to_writer(&mut data, row)?;
        data.write_all(b"\n")?;
        let date = chrono::DateTime::from_timestamp_millis(row.window_start_ms)
            .context("INVALID_PHASE_DATE")?
            .format("%Y-%m-%d")
            .to_string();
        let day = daily.entry(date).or_default();
        day[0] += 1;
        if row.evidence.is_some() {
            accepted += 1;
            day[1] += 1;
            *paired.entry(row.window_start_ms).or_default() += 1;
        }
        if let Some(reason) = &row.rejection {
            *rejected.entry(reason.clone()).or_default() += 1;
        }
    }
    data.flush()?;
    data.get_ref().sync_all()?;
    for (&start, &count) in &paired {
        if count == 2 {
            let date = chrono::DateTime::from_timestamp_millis(start)
                .unwrap()
                .format("%Y-%m-%d")
                .to_string();
            daily.get_mut(&date).unwrap()[2] += 1;
        }
    }
    atomic_json::write_pretty_durable_new(&output.join("sources.json"), &provenance)?;
    atomic_json::write_pretty_durable_new(
        &output.join("report.json"),
        &json!({
            "schema_version":REPLAY_PROTOCOL,"status":"COMPLETE_RECONSTRUCTION_ONLY","actionable":false,"future_oos":false,
            "online_availability_verified":false,"limitations":["tape durable_at is metadata creation before sync, not actual commit completion","original analysis publication/consumer timing is not reconstructed","observed extent is not proof of complete exchange book coverage","no lifecycle cancellation/execution/refill inference from static phases"],
            "policy":CandidatePolicyV3::default(),"local_peer_levels":50,"minimum_peer_levels":20,"maximum_depth_age_ms":MAX_AGE_MS,
            "source_tier":"CLOSED_RAW_TAPE_RECEIPT_TIME_DEPTH_RECONSTRUCTION","cuts":"T0+120s and T0+180s; all prerequisites received and metadata-stamped no later than cutoff",
            "partitions":sources.len(),"attempted_phases":replay.phases.len(),"accepted_phases":accepted,
            "paired_windows":paired.values().filter(|&&n|n==2).count(),"rejected_phases":rejected,"daily_columns":["attempted_phases","accepted_phases","paired_windows"],"daily_utc":daily,
            "counters":replay.counters,"first_cutoff_ms":replay.phases.first().map(|r|r.cutoff_ms),"last_cutoff_ms":replay.phases.last().map(|r|r.cutoff_ms),
            "phases_sha256":sha(&data_path)?,"sources_sha256":sha(&output.join("sources.json"))?,"builder_binary_sha256":sha(&std::env::current_exe()?)?
        }),
    )?;
    Ok(())
}
