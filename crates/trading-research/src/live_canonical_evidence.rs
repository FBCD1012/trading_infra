//! Causal live inputs for canonical microstructure evidence.
//!
//! This module owns no model and performs no historical backfill. A process
//! starts with an empty lineage, deduplicates the overlapping live HTTP view,
//! and resets all retained history at an unbridgeable source boundary.

use crate::rolling_entry::{
    contracts::TradeReference,
    dataset::{
        candle_feature_names, project_candle_features, project_timeline_features,
        timeline_feature_names,
    },
};
use crate::{
    microstructure_evidence::{EvidenceAssemblyInputV1, SourceEvidenceInputV1, assemble},
    wall_process_collection::ProcessFeatures,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};
use trading_core::{
    market_ingress::MarketFeedKind,
    microstructure_evidence::{EvidenceClockV1, MicrostructureEvidenceV1},
};
use trading_infra::{
    path_structure_sources::PathStructureLiquidityFacts,
    storage::atomic_file::{self, Durability, WritePolicy},
};

pub const PROTOCOL: &str = "live_canonical_trade_history.v1";
pub const TRADE_HISTORY_WARMUP_REASON: &str = "INSUFFICIENT_180S_HISTORY";
pub const WAITING_FIRST_DURABLE_TRADE_REASON: &str = "WAITING_FIRST_DURABLE_AGG_TRADE";
pub const REGIME_WARMUP_REASON: &str = "INSUFFICIENT_20M_HISTORY";

const TRADE_HISTORY_MS: i64 = 180_000;
const REGIME_HISTORY_MS: i64 = 20 * 60_000;
const RETENTION_MS: i64 = REGIME_HISTORY_MS + TRADE_HISTORY_MS + 60_000;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Lineage {
    source_session_id: String,
    source_run_id: String,
    connected_at_ms: i64,
    connection_generation: u64,
    gap_count: u64,
    parse_rejections: u64,
}

impl Lineage {
    fn identity(&self) -> String {
        format!(
            "{}:{}:{}:{}",
            self.source_session_id,
            self.source_run_id,
            self.connected_at_ms,
            self.connection_generation
        )
    }
}

#[derive(Clone, Debug, PartialEq)]
struct StoredTrade {
    reference: TradeReference,
    durable_at_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct IngestionFrontier {
    received_sequence: u64,
    durable_sequence: u64,
    consumed_sequence: u64,
    applied_trade_id: Option<u64>,
}

impl IngestionFrontier {
    fn from_ingestion(ingestion: &trading_core::liquidity_service::AggTradeIngestionV1) -> Self {
        Self {
            received_sequence: ingestion.received_sequence,
            durable_sequence: ingestion.durable_sequence,
            consumed_sequence: ingestion.consumed_sequence,
            applied_trade_id: ingestion.applied_trade_id,
        }
    }

    fn follows(&self, previous: &Self) -> bool {
        self.received_sequence >= previous.received_sequence
            && self.durable_sequence >= previous.durable_sequence
            && self.consumed_sequence >= previous.consumed_sequence
            && self.applied_trade_id >= previous.applied_trade_id
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LiveCanonicalFeatureSnapshotV1 {
    pub protocol: String,
    pub as_of_ms: i64,
    pub source_identity: String,
    pub lineage_identity: String,
    pub quality_epoch: u64,
    pub continuity_from_ms: i64,
    pub clock: EvidenceClockV1,
    pub timeline_features: Vec<f64>,
    pub candle_features: Option<Vec<f64>>,
    pub regime_rejection: Option<String>,
}

pub struct LiveCanonicalTradeHistory {
    process_started_at_ms: i64,
    continuity_from_ms: i64,
    lineage: Option<Lineage>,
    trades: BTreeMap<u64, StoredTrade>,
    last_ingestion_frontier: Option<IngestionFrontier>,
    quality_epoch: u64,
    last_observed_at_ms: i64,
    last_rejection: Option<String>,
}

#[derive(Clone, Debug)]
pub struct CanonicalDepthInputV1 {
    pub source: SourceEvidenceInputV1,
    pub feature_names: Vec<String>,
    pub features: Option<Vec<f64>>,
    pub rejection: Option<String>,
}

#[derive(Clone, Debug)]
pub struct CanonicalWallInputV1 {
    pub source: SourceEvidenceInputV1,
    pub process: Option<ProcessFeatures>,
    pub rejection: Option<String>,
}

#[derive(Clone, Debug)]
pub struct LiveCanonicalPublicationInputV1 {
    pub symbol: String,
    pub as_of_ms: i64,
    pub depth: CanonicalDepthInputV1,
    pub wall: CanonicalWallInputV1,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PublicationDispositionV1 {
    Published,
    Existing,
}

#[derive(Clone, Debug)]
pub struct LiveCanonicalPublicationV1 {
    pub evidence: MicrostructureEvidenceV1,
    pub disposition: PublicationDispositionV1,
    pub path: PathBuf,
}

/// Single-writer, immutable bridge from causal live inputs to the existing
/// evidence sidecar inbox. It owns no model and performs no backfill.
pub struct LiveCanonicalEvidenceProducer {
    history: LiveCanonicalTradeHistory,
    inbox: PathBuf,
    published: BTreeMap<i64, String>,
}

impl LiveCanonicalEvidenceProducer {
    pub fn open(inbox: &Path, process_started_at_ms: i64) -> Result<Self> {
        fs::create_dir_all(inbox)?;
        let mut published = BTreeMap::new();
        for entry in fs::read_dir(inbox)? {
            let entry = entry?;
            ensure!(entry.file_type()?.is_file(), "LIVE_CANONICAL_INBOX_ENTRY");
            let path = entry.path();
            ensure!(
                path.extension()
                    .is_some_and(|extension| extension == "json"),
                "LIVE_CANONICAL_INBOX_ENTRY"
            );
            let stem = path
                .file_stem()
                .and_then(|value| value.to_str())
                .context("LIVE_CANONICAL_INBOX_NAME")?;
            let as_of_ms = stem.parse::<i64>().context("LIVE_CANONICAL_INBOX_NAME")?;
            let evidence: MicrostructureEvidenceV1 = serde_json::from_slice(&fs::read(&path)?)?;
            evidence.validate()?;
            ensure!(
                evidence.as_of_ms == as_of_ms,
                "LIVE_CANONICAL_INBOX_IDENTITY"
            );
            ensure!(
                published
                    .insert(as_of_ms, evidence.identity_sha256)
                    .is_none(),
                "LIVE_CANONICAL_INBOX_DUPLICATE"
            );
        }
        Ok(Self {
            history: LiveCanonicalTradeHistory::new(process_started_at_ms)?,
            inbox: inbox.into(),
            published,
        })
    }

    pub fn observe(&mut self, facts: &PathStructureLiquidityFacts, now_ms: i64) -> Result<()> {
        self.history.observe(facts, now_ms)
    }

    pub fn observe_gap(&mut self, reason: &str, at_ms: i64) -> Result<()> {
        self.history.observe_gap(reason, at_ms)
    }

    pub fn history(&self) -> &LiveCanonicalTradeHistory {
        &self.history
    }

    pub fn published_count(&self) -> usize {
        self.published.len()
    }

    pub fn publish(
        &mut self,
        input: LiveCanonicalPublicationInputV1,
    ) -> Result<LiveCanonicalPublicationV1> {
        ensure!(
            !input.symbol.trim().is_empty() && input.as_of_ms > 0,
            "LIVE_CANONICAL_PUBLICATION_IDENTITY"
        );
        ensure!(
            input.depth.features.is_some() != input.depth.rejection.is_some(),
            "LIVE_CANONICAL_DEPTH_AVAILABILITY"
        );
        ensure!(
            input.wall.process.is_some() != input.wall.rejection.is_some(),
            "LIVE_CANONICAL_WALL_AVAILABILITY"
        );
        if let Some(process) = input.wall.process.as_ref() {
            ensure!(
                process.quality_epoch == Some(input.wall.source.quality_epoch),
                "LIVE_CANONICAL_WALL_EPOCH"
            );
        }

        let frozen = self.history.freeze(input.as_of_ms)?;
        let trade_source = SourceEvidenceInputV1 {
            source_identity: frozen.source_identity.clone(),
            lineage_identity: frozen.lineage_identity.clone(),
            quality_epoch: frozen.quality_epoch,
            clock: frozen.clock.clone(),
        };
        let regime_source = trade_source.clone();
        let timeline_names = timeline_feature_names();
        let candle_names = candle_feature_names();
        let evidence = assemble(EvidenceAssemblyInputV1 {
            symbol: &input.symbol,
            as_of_ms: input.as_of_ms,
            trade_source,
            timeline_feature_names: &timeline_names,
            timeline_features: &frozen.timeline_features,
            depth_source: input.depth.source,
            depth_feature_names: &input.depth.feature_names,
            depth_features: input.depth.features.as_deref(),
            depth_rejection: input.depth.rejection.as_deref(),
            wall_source: input.wall.source,
            wall_process: input.wall.process.as_ref(),
            wall_rejection: input.wall.rejection.as_deref(),
            regime_source,
            candle_feature_names: &candle_names,
            candle_features: frozen.candle_features.as_deref(),
            regime_rejection: frozen.regime_rejection.as_deref(),
        })?;

        let path = self.inbox.join(format!("{}.json", input.as_of_ms));
        let disposition = if let Some(identity) = self.published.get(&input.as_of_ms) {
            ensure!(
                identity == &evidence.identity_sha256,
                "LIVE_CANONICAL_EVIDENCE_CONFLICT"
            );
            let saved: MicrostructureEvidenceV1 = serde_json::from_slice(&fs::read(&path)?)?;
            saved.validate()?;
            ensure!(saved == evidence, "LIVE_CANONICAL_EVIDENCE_CONFLICT");
            PublicationDispositionV1::Existing
        } else {
            let mut bytes = serde_json::to_vec_pretty(&evidence)?;
            bytes.push(b'\n');
            atomic_file::write_bytes(
                &path,
                &bytes,
                WritePolicy::RejectExisting,
                Durability::FileAndParentSync,
            )?;
            self.published
                .insert(input.as_of_ms, evidence.identity_sha256.clone());
            PublicationDispositionV1::Published
        };
        Ok(LiveCanonicalPublicationV1 {
            evidence,
            disposition,
            path,
        })
    }
}

impl LiveCanonicalTradeHistory {
    pub fn new(process_started_at_ms: i64) -> Result<Self> {
        ensure!(process_started_at_ms > 0, "LIVE_EVIDENCE_START_CLOCK");
        Ok(Self {
            process_started_at_ms,
            continuity_from_ms: process_started_at_ms,
            lineage: None,
            trades: BTreeMap::new(),
            last_ingestion_frontier: None,
            quality_epoch: 1,
            last_observed_at_ms: process_started_at_ms,
            last_rejection: Some(TRADE_HISTORY_WARMUP_REASON.into()),
        })
    }

    pub fn trade_count(&self) -> usize {
        self.trades.len()
    }

    pub fn quality_epoch(&self) -> u64 {
        self.quality_epoch
    }

    pub fn source_identity(&self) -> Option<&str> {
        self.lineage
            .as_ref()
            .map(|lineage| lineage.source_run_id.as_str())
    }

    pub fn warmup_reason(&self) -> &str {
        self.last_rejection
            .as_deref()
            .unwrap_or(TRADE_HISTORY_WARMUP_REASON)
    }

    fn reset(&mut self, at_ms: i64, reason: &str) {
        let invalidated_accepted_history = self.lineage.is_some() || !self.trades.is_empty();
        self.trades.clear();
        self.lineage = None;
        self.last_ingestion_frontier = None;
        self.continuity_from_ms = at_ms.max(self.process_started_at_ms);
        self.last_observed_at_ms = at_ms.max(self.last_observed_at_ms);
        if invalidated_accepted_history {
            self.quality_epoch = self.quality_epoch.saturating_add(1);
        }
        self.last_rejection = Some(reason.into());
    }

    pub fn observe_gap(&mut self, reason: &str, at_ms: i64) -> Result<()> {
        ensure!(
            !reason.trim().is_empty() && at_ms >= self.process_started_at_ms,
            "LIVE_EVIDENCE_GAP"
        );
        self.reset(at_ms, reason);
        Ok(())
    }

    pub fn observe(&mut self, facts: &PathStructureLiquidityFacts, now_ms: i64) -> Result<()> {
        ensure!(
            now_ms >= self.process_started_at_ms
                && now_ms >= self.last_observed_at_ms
                && facts.symbol == "BTCUSDT"
                && facts.generated_at_ms <= now_ms,
            "LIVE_EVIDENCE_OBSERVATION_CLOCK"
        );
        self.last_observed_at_ms = now_ms;

        let transport = match facts.agg_trade_transport.as_ref() {
            Some(transport)
                if transport.schema_version == "agg_trade_transport.v1"
                    && transport.connected
                    && transport.outage_started_ms.is_none()
                    && transport.observed_at_ms <= now_ms
                    && now_ms - transport.observed_at_ms <= 2_000 =>
            {
                transport
            }
            _ => {
                self.reset(now_ms, "AGG_TRADE_TRANSPORT_UNAVAILABLE");
                return Ok(());
            }
        };
        let ingestion = match transport.ingestion.as_ref() {
            Some(ingestion)
                if ingestion.schema_version == "agg_trade_ingestion.v1"
                    && ingestion.healthy
                    && ingestion.observed_at_ms <= now_ms
                    && now_ms - ingestion.observed_at_ms <= 2_000
                    && ingestion.received_sequence > 0
                    && ingestion.durable_sequence <= ingestion.received_sequence
                    && ingestion.consumed_sequence <= ingestion.durable_sequence =>
            {
                ingestion
            }
            _ => {
                self.reset(now_ms, "AGG_TRADE_INGESTION_UNHEALTHY");
                return Ok(());
            }
        };
        let source_run_id = facts
            .source_run_id
            .as_deref()
            .filter(|value| !value.trim().is_empty())
            .context("LIVE_EVIDENCE_SOURCE_RUN_MISSING")?;
        let source_session_id = facts
            .source_session_id
            .as_deref()
            .filter(|value| !value.trim().is_empty())
            .context("LIVE_EVIDENCE_SOURCE_SESSION_MISSING")?;
        let connected_at_ms = transport
            .connected_at_ms
            .context("LIVE_EVIDENCE_CONNECTED_AT_MISSING")?;
        ensure!(
            connected_at_ms <= transport.observed_at_ms,
            "LIVE_EVIDENCE_CONNECTED_AT_CLOCK"
        );

        let mut incoming = BTreeMap::<u64, StoredTrade>::new();
        let mut connection_generation = None;
        for row in &facts.recent_agg_trades {
            let id = row
                .aggregate_trade_id
                .context("LIVE_EVIDENCE_TRADE_ID_MISSING")?;
            let received_at_ms = row.local_received_at.timestamp_millis();
            let event_time_ms = row.ts.timestamp_millis();
            ensure!(
                event_time_ms > 0
                    && event_time_ms <= facts.generated_at_ms
                    && received_at_ms > 0
                    && received_at_ms <= facts.generated_at_ms
                    && row.price.is_finite()
                    && row.price > 0.0
                    && row.quantity.is_finite()
                    && row.quantity > 0.0,
                "LIVE_EVIDENCE_TRADE_INVALID"
            );
            let committed = row
                .committed_frame
                .as_ref()
                .context("LIVE_EVIDENCE_DURABLE_FRAME_MISSING")?;
            committed.validate()?;
            ensure!(
                committed.identity.feed == MarketFeedKind::AggTrade
                    && committed.identity.symbol == facts.symbol
                    && committed.identity.received_at.timestamp_millis() == received_at_ms
                    && committed.durable_at.timestamp_millis() <= facts.generated_at_ms,
                "LIVE_EVIDENCE_DURABLE_FRAME_IDENTITY"
            );
            if let Some(generation) = connection_generation {
                ensure!(
                    generation == committed.identity.connection_generation,
                    "LIVE_EVIDENCE_BATCH_GENERATION_CHANGED"
                );
            } else {
                connection_generation = Some(committed.identity.connection_generation);
            }
            let stored = StoredTrade {
                reference: TradeReference {
                    aggregate_trade_id: id.try_into().context("LIVE_EVIDENCE_TRADE_ID_RANGE")?,
                    event_time_ms,
                    received_at_ms,
                    price: row.price,
                    quantity: row.quantity,
                    buyer_is_maker: !row.aggressive_buy,
                },
                durable_at_ms: committed.durable_at.timestamp_millis(),
            };
            if let Some(previous) = incoming.insert(id, stored.clone()) {
                ensure!(previous == stored, "LIVE_EVIDENCE_CONFLICTING_TRADE_ID");
            }
        }

        let Some(connection_generation) = connection_generation.or_else(|| {
            self.lineage
                .as_ref()
                .map(|lineage| lineage.connection_generation)
        }) else {
            // A reconnect can become transport-healthy before the first frame of
            // the new generation is durably visible in the overlapping HTTP
            // view.  Without that frame there is no trustworthy generation to
            // invent, so remain unavailable and let the next observation bind
            // the lineage.
            self.continuity_from_ms = self
                .continuity_from_ms
                .max(self.process_started_at_ms)
                .max(connected_at_ms);
            self.last_rejection = Some(WAITING_FIRST_DURABLE_TRADE_REASON.into());
            return Ok(());
        };
        let next = Lineage {
            source_session_id: source_session_id.into(),
            source_run_id: source_run_id.into(),
            connected_at_ms,
            connection_generation,
            gap_count: ingestion.gap_count,
            parse_rejections: ingestion.parse_rejections,
        };

        if let Some(current) = &self.lineage {
            if ingestion.gap_count != current.gap_count
                || ingestion.parse_rejections != current.parse_rejections
            {
                self.reset(now_ms, "AGG_TRADE_INGESTION_EPOCH_CHANGED");
                return Ok(());
            }
            if current.source_session_id != next.source_session_id
                || current.source_run_id != next.source_run_id
                || current.connected_at_ms != next.connected_at_ms
                || current.connection_generation != next.connection_generation
            {
                self.trades.clear();
                self.last_ingestion_frontier = None;
                self.quality_epoch = self.quality_epoch.saturating_add(1);
                self.continuity_from_ms = self.process_started_at_ms.max(next.connected_at_ms);
                self.last_rejection = Some(TRADE_HISTORY_WARMUP_REASON.into());
                self.lineage = Some(next.clone());
            }
        } else {
            self.continuity_from_ms = self
                .continuity_from_ms
                .max(self.process_started_at_ms)
                .max(next.connected_at_ms);
            self.lineage = Some(next.clone());
        }

        // The V1 trade rows and transport diagnostics are sampled from two
        // independently published views.  A newly committed row can therefore
        // appear before the periodic `applied_trade_id` diagnostic catches up.
        // Compare diagnostics with their own previous frontier instead of
        // rejecting stronger per-row durable evidence from the same snapshot.
        let frontier = IngestionFrontier::from_ingestion(ingestion);
        ensure!(
            self.last_ingestion_frontier
                .as_ref()
                .is_none_or(|previous| frontier.follows(previous)),
            "LIVE_EVIDENCE_INGESTION_FRONTIER_REGRESSION"
        );

        let admission_floor_ms = self.continuity_from_ms;
        let mut max_id = self.trades.keys().next_back().copied();
        for (id, stored) in incoming {
            if stored.reference.received_at_ms < admission_floor_ms {
                continue;
            }
            if let Some(previous) = self.trades.get(&id) {
                ensure!(previous == &stored, "LIVE_EVIDENCE_CONFLICTING_TRADE_ID");
                continue;
            }
            if max_id.is_some_and(|previous| id > previous.saturating_add(1)) {
                self.reset(now_ms, "AGG_TRADE_SEQUENCE_GAP");
                return Ok(());
            }
            if max_id.is_some_and(|previous| id <= previous) {
                continue;
            }
            self.trades.insert(id, stored);
            max_id = Some(id);
        }

        self.last_ingestion_frontier = Some(frontier);
        let oldest = now_ms.saturating_sub(RETENTION_MS);
        self.trades
            .retain(|_, row| row.reference.received_at_ms >= oldest);
        self.last_rejection = Some(if now_ms - self.continuity_from_ms < TRADE_HISTORY_MS {
            TRADE_HISTORY_WARMUP_REASON.into()
        } else if now_ms - self.continuity_from_ms < REGIME_HISTORY_MS {
            REGIME_WARMUP_REASON.into()
        } else {
            String::new()
        });
        if self.last_rejection.as_deref() == Some("") {
            self.last_rejection = None;
        }
        Ok(())
    }

    pub fn freeze(&self, as_of_ms: i64) -> Result<LiveCanonicalFeatureSnapshotV1> {
        ensure!(as_of_ms > 0, "LIVE_EVIDENCE_AS_OF_CLOCK");
        let lineage = self.lineage.as_ref().context(TRADE_HISTORY_WARMUP_REASON)?;
        ensure!(
            self.continuity_from_ms <= as_of_ms - TRADE_HISTORY_MS,
            "{TRADE_HISTORY_WARMUP_REASON}"
        );
        let selected = self
            .trades
            .values()
            .filter(|row| {
                row.reference.event_time_ms <= as_of_ms
                    && row.reference.received_at_ms <= as_of_ms
                    && row.durable_at_ms <= as_of_ms
            })
            .collect::<Vec<_>>();
        ensure!(!selected.is_empty(), "LIVE_EVIDENCE_NO_CAUSAL_TRADES");
        let references = selected
            .iter()
            .map(|row| row.reference.clone())
            .collect::<Vec<_>>();
        let timeline_features = project_timeline_features(&references, as_of_ms)?;

        let closed_end_ms = as_of_ms.div_euclid(60_000) * 60_000;
        let regime_ready = self.continuity_from_ms <= closed_end_ms - REGIME_HISTORY_MS;
        let (candle_features, regime_rejection) = if regime_ready {
            match project_candle_features(&references, as_of_ms) {
                Ok(values) => (Some(values), None),
                Err(error) if error.to_string().contains("ROLLING_TIMELINE_HISTORY") => {
                    (None, Some(REGIME_WARMUP_REASON.into()))
                }
                Err(error) => return Err(error),
            }
        } else {
            (None, Some(REGIME_WARMUP_REASON.into()))
        };
        let maximum_event_at_ms = selected
            .iter()
            .map(|row| row.reference.event_time_ms)
            .max()
            .context("LIVE_EVIDENCE_NO_CAUSAL_TRADES")?;
        let maximum_received_at_ms = selected
            .iter()
            .map(|row| row.reference.received_at_ms)
            .max()
            .context("LIVE_EVIDENCE_NO_CAUSAL_TRADES")?;
        let maximum_durable_at_ms = selected
            .iter()
            .map(|row| row.durable_at_ms)
            .max()
            .context("LIVE_EVIDENCE_NO_CAUSAL_TRADES")?;
        Ok(LiveCanonicalFeatureSnapshotV1 {
            protocol: PROTOCOL.into(),
            as_of_ms,
            source_identity: lineage.source_run_id.clone(),
            lineage_identity: lineage.identity(),
            quality_epoch: self.quality_epoch,
            continuity_from_ms: self.continuity_from_ms,
            clock: EvidenceClockV1 {
                exchange_event_at_ms: Some(maximum_event_at_ms),
                received_at_ms: maximum_received_at_ms,
                durable_at_ms: maximum_durable_at_ms,
                available_at_ms: as_of_ms,
            },
            timeline_features,
            candle_features,
            regime_rejection,
        })
    }
}
