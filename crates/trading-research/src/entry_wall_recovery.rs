//! Streaming, read-only recovery of entry-plus-ten-minute wall pairs from
//! committed aggregate-trade tape. Only active ten-minute spans retain trades.
use crate::{
    entry_wall_pair::{build_entry_wall_pair, CommittedTradeEvidence, EntryWallPairV1},
    rolling_entry::contracts::{DECISION_OFFSET_MS, REFERENCE_TOLERANCE_MS},
    wall_process_collection::ProcessFeatures,
};
use anyhow::{ensure, Context, Result};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use trading_core::market_ingress::{MarketFeedKind, MarketFrameSourceV1};
use trading_infra::market_tape::{
    CommittedMarketRawFrame, MarketRawRecordKindV1, RawMarketPayload,
};

const RECENT_IDENTITIES: usize = 16_384;

#[derive(Clone, Debug)]
pub struct RecoveryCandidate {
    pub window_start_ms: i64,
    pub process_evidence_sha256: String,
    pub process: ProcessFeatures,
    pub fixed_window_probability_comparator: Option<f64>,
    pub original_rejection: Option<String>,
}

struct ActiveWindow {
    candidate: RecoveryCandidate,
    rows: Vec<CommittedTradeEvidence>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CanonicalTrade {
    event_time_ms: i64,
    price: u64,
    quantity: u64,
    buyer_is_maker: bool,
}

impl From<&CommittedTradeEvidence> for CanonicalTrade {
    fn from(value: &CommittedTradeEvidence) -> Self {
        Self {
            event_time_ms: value.reference.event_time_ms,
            price: value.reference.price.to_bits(),
            quantity: value.reference.quantity.to_bits(),
            buyer_is_maker: value.reference.buyer_is_maker,
        }
    }
}

#[derive(Default)]
pub struct RecoveryResult {
    pub pairs: Vec<EntryWallPairV1>,
    pub rejections: BTreeMap<i64, String>,
    pub duplicate_trades: usize,
    pub gap_count: usize,
    pub gap_reasons: BTreeMap<String, usize>,
}

pub struct EntryWallRecovery {
    pending: VecDeque<RecoveryCandidate>,
    active: Vec<ActiveWindow>,
    pairs: Vec<EntryWallPairV1>,
    rejections: BTreeMap<i64, String>,
    recent: BTreeMap<i64, CanonicalTrade>,
    last_trade: Option<CommittedTradeEvidence>,
    last_gap: Option<(i64, i64)>,
    duplicate_trades: usize,
    gap_count: usize,
    gap_reasons: BTreeMap<String, usize>,
}

impl EntryWallRecovery {
    pub fn new(mut candidates: Vec<RecoveryCandidate>) -> Result<Self> {
        candidates.sort_by_key(|candidate| candidate.window_start_ms);
        let mut starts = BTreeSet::new();
        ensure!(
            candidates.iter().all(|candidate| {
                candidate.window_start_ms > 0
                    && candidate.window_start_ms % 600_000 == 0
                    && starts.insert(candidate.window_start_ms)
            }),
            "ENTRY_WALL_CANDIDATE_IDENTITY"
        );
        Ok(Self {
            pending: candidates.into(),
            active: vec![],
            pairs: vec![],
            rejections: BTreeMap::new(),
            recent: BTreeMap::new(),
            last_trade: None,
            last_gap: None,
            duplicate_trades: 0,
            gap_count: 0,
            gap_reasons: BTreeMap::new(),
        })
    }

    pub fn is_complete(&self) -> bool {
        self.pending.is_empty() && self.active.is_empty()
    }

    fn reject(&mut self, start: i64, reason: impl Into<String>) {
        self.rejections
            .entry(start)
            .or_insert_with(|| reason.into());
    }

    pub fn observe_external_gap(&mut self, at_ms: i64, reason: &str) {
        let from = self
            .last_trade
            .as_ref()
            .map_or(at_ms, |trade| trade.reference.event_time_ms);
        self.last_gap = Some((from.min(at_ms), from.max(at_ms)));
        self.gap_count += 1;
        *self.gap_reasons.entry(reason.to_string()).or_default() += 1;
        let active = std::mem::take(&mut self.active);
        for window in active {
            self.reject(
                window.candidate.window_start_ms,
                format!("ENTRY_WALL_EXTERNAL_GAP:{reason}"),
            );
        }
    }

    pub fn accept_trade(&mut self, trade: CommittedTradeEvidence) -> Result<()> {
        let id = trade.reference.aggregate_trade_id;
        let canonical = CanonicalTrade::from(&trade);
        if let Some(previous) = self.recent.get(&id) {
            ensure!(*previous == canonical, "ENTRY_WALL_DUPLICATE_CONFLICT");
            self.duplicate_trades += 1;
            return Ok(());
        }
        if let Some(previous) = &self.last_trade {
            if id <= previous.reference.aggregate_trade_id {
                self.observe_external_gap(trade.reference.event_time_ms, "ENTRY_WALL_TRADE_ORDER");
                return Ok(());
            }
            if previous.reference.aggregate_trade_id.checked_add(1) != Some(id) {
                self.observe_external_gap(trade.reference.event_time_ms, "ENTRY_WALL_TRADE_GAP");
            } else if previous.connection_generation != trade.connection_generation {
                self.observe_external_gap(
                    trade.reference.event_time_ms,
                    "ENTRY_WALL_GENERATION_CHANGED",
                );
            }
        }

        let mut retained = Vec::with_capacity(self.active.len());
        for mut window in std::mem::take(&mut self.active) {
            window.rows.push(trade.clone());
            let entry_ms = window.rows[0].reference.event_time_ms;
            let target_ms = entry_ms + 600_000;
            if trade.reference.event_time_ms < target_ms {
                retained.push(window);
                continue;
            }
            if trade.reference.event_time_ms - target_ms > REFERENCE_TOLERANCE_MS {
                self.reject(
                    window.candidate.window_start_ms,
                    "ROLLING_REFERENCE_LATE:TARGET",
                );
                continue;
            }
            let candidate = window.candidate;
            match build_entry_wall_pair(
                candidate.window_start_ms,
                &candidate.process_evidence_sha256,
                candidate.process,
                candidate.fixed_window_probability_comparator,
                &window.rows,
            ) {
                Ok(pair) => self.pairs.push(pair),
                Err(error) => self.reject(candidate.window_start_ms, error.to_string()),
            }
        }
        self.active = retained;

        while self.pending.front().is_some_and(|candidate| {
            candidate.window_start_ms + DECISION_OFFSET_MS <= trade.reference.event_time_ms
        }) {
            let candidate = self.pending.pop_front().unwrap();
            let decision = candidate.window_start_ms + DECISION_OFFSET_MS;
            if trade.reference.event_time_ms - decision > REFERENCE_TOLERANCE_MS {
                self.reject(candidate.window_start_ms, "ROLLING_REFERENCE_LATE:ENTRY");
                continue;
            }
            if self
                .last_gap
                .is_some_and(|(from, through)| (from..=through).contains(&decision))
            {
                self.reject(candidate.window_start_ms, "ENTRY_WALL_GAP_AT_ENTRY");
                continue;
            }
            self.active.push(ActiveWindow {
                candidate,
                rows: vec![trade.clone()],
            });
        }

        self.recent.insert(id, canonical);
        while self.recent.len() > RECENT_IDENTITIES {
            self.recent.pop_first();
        }
        self.last_trade = Some(trade);
        Ok(())
    }

    pub fn accept_frame(&mut self, frame: CommittedMarketRawFrame) -> Result<()> {
        ensure!(
            frame.feed == MarketFeedKind::AggTrade && frame.symbol == "BTCUSDT",
            "ENTRY_WALL_FRAME_IDENTITY"
        );
        if frame.kind != MarketRawRecordKindV1::Data {
            if matches!(
                frame.kind,
                MarketRawRecordKindV1::ExternalGap
                    | MarketRawRecordKindV1::GenerationStarted
                    | MarketRawRecordKindV1::GenerationEnded
            ) {
                self.observe_external_gap(
                    frame.durable_at.timestamp_millis(),
                    &format!("{:?}", frame.kind),
                );
            }
            return Ok(());
        }
        let identity = frame
            .identity
            .context("ENTRY_WALL_FRAME_INGRESS_IDENTITY")?;
        ensure!(
            identity.feed == frame.feed
                && identity.symbol == frame.symbol
                && identity.connection_generation == frame.connection_generation,
            "ENTRY_WALL_FRAME_INGRESS_IDENTITY"
        );
        let bytes = match frame.payload {
            RawMarketPayload::Text(bytes) | RawMarketPayload::Binary(bytes) => bytes,
            RawMarketPayload::None => anyhow::bail!("ENTRY_WALL_PAYLOAD_MISSING"),
        };
        let wrapper: Value = serde_json::from_slice(&bytes)?;
        let row = wrapper.get("data").unwrap_or(&wrapper);
        ensure!(
            row["s"] == "BTCUSDT"
                && (row["e"] == "aggTrade"
                    || (row.get("e").is_none()
                        && frame.source == Some(MarketFrameSourceV1::RestRecovery))),
            "ENTRY_WALL_PAYLOAD_PROTOCOL"
        );
        let source = frame.source.context("ENTRY_WALL_FRAME_SOURCE")?;
        ensure!(
            matches!(
                source,
                MarketFrameSourceV1::WebSocket | MarketFrameSourceV1::RestRecovery
            ),
            "ENTRY_WALL_FRAME_SOURCE"
        );
        let reference = crate::rolling_entry::contracts::TradeReference {
            aggregate_trade_id: row["a"].as_i64().context("ENTRY_WALL_AGG_ID")?,
            event_time_ms: row["T"].as_i64().context("ENTRY_WALL_EVENT_TIME")?,
            received_at_ms: identity.received_at.timestamp_millis(),
            price: row["p"].as_str().context("ENTRY_WALL_PRICE")?.parse()?,
            quantity: row["q"].as_str().context("ENTRY_WALL_QUANTITY")?.parse()?,
            buyer_is_maker: row["m"].as_bool().context("ENTRY_WALL_MAKER")?,
        };
        self.accept_trade(CommittedTradeEvidence {
            reference,
            connection_generation: frame.connection_generation,
            ingress_sequence: identity.ingress_sequence,
            durable_sequence: identity.ingress_sequence,
            durable_at_ms: frame.durable_at.timestamp_millis(),
            payload_sha256: frame.payload_sha256,
            source: format!("{source:?}").to_uppercase(),
        })
    }

    pub fn finish(mut self) -> RecoveryResult {
        for window in std::mem::take(&mut self.active) {
            self.reject(
                window.candidate.window_start_ms,
                "ROLLING_REFERENCE_MISSING:TARGET",
            );
        }
        while let Some(candidate) = self.pending.pop_front() {
            self.reject(candidate.window_start_ms, "ROLLING_REFERENCE_MISSING:ENTRY");
        }
        self.pairs.sort_by_key(|pair| pair.window_start_ms);
        RecoveryResult {
            pairs: self.pairs,
            rejections: self.rejections,
            duplicate_trades: self.duplicate_trades,
            gap_count: self.gap_count,
            gap_reasons: self.gap_reasons,
        }
    }
}
