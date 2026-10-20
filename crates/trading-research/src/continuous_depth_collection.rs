//! Indefinite, phase-level exact-depth evidence. This is not a full tick tape
//! and never fits, promotes, or changes a model. Each window is self-contained.
use crate::{
    adaptive_near_depth::{
        ClockPolicy, ReceivedAdaptiveDepth, continuous_feature_names, project_received_continuous,
        project_received_continuous_local_clock,
    },
    available_joint_data::context_from_prediction,
    entry_wall_live::{EntryWallLiveCandidate, EntryWallLiveCollector, EntryWallLiveProgress},
    fixed_joint_oos::{FrozenJoint, Prediction, Settlement},
    joint_microstructure_rebuild::live_wall::{check_seal, seal},
    live_canonical_evidence::{
        CanonicalDepthInputV1, CanonicalWallInputV1, LiveCanonicalEvidenceProducer,
        LiveCanonicalPublicationInputV1, PublicationDispositionV1, TRADE_HISTORY_WARMUP_REASON,
    },
    microstructure_evidence::SourceEvidenceInputV1,
};
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};
use trading_core::{
    liquidity_service::{AggTradeSnapshot, AggTradeTransportV1},
    microstructure_evidence::EvidenceClockV1,
};
use trading_infra::{
    liquidity_wall_storage::available_space_bytes,
    path_structure_sources::PathStructureLiquidityFacts,
    process_lock::AdvisoryFileLock,
    storage::{
        atomic_file::{self, Durability, WritePolicy},
        atomic_json,
    },
};

pub const PROTOCOL: &str = "continuous_depth_collection.v1";
pub const LOCAL_CLOCK_PROTOCOL: &str = "continuous_depth_collection.v2";
const WINDOW: i64 = 600000;
const OFFSETS: [i64; 3] = [0, 120000, 180000];
const MAX_BARRIERS: usize = 64;

#[derive(Default, Clone, Debug, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct TrainingSampleCounts {
    pub settled: usize,
    pub pending: usize,
    pub rejected: usize,
    pub flat: usize,
    pub unavailable: usize,
}

#[derive(Default, Clone, Debug, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct TrainingProgress {
    pub trade: TrainingSampleCounts,
    pub continuous: TrainingSampleCounts,
}

impl TrainingProgress {
    fn context_eligibility(row: &Value) -> [bool; 2] {
        let trade = row["context_rejection"].is_null()
            && row["context"].as_array().is_some_and(|x| {
                x.len() == crate::observable_depth_training::context_names().len()
                    && x.iter().all(|v| v.as_f64().is_some_and(f64::is_finite))
            });
        [trade, trade && row["joint_eligible"] == true]
    }

    fn context(&mut self, row: &Value) {
        for (counts, eligible) in [&mut self.trade, &mut self.continuous]
            .into_iter()
            .zip(Self::context_eligibility(row))
        {
            if eligible {
                counts.pending += 1;
            } else {
                counts.rejected += 1;
            }
        }
    }

    fn settlement(&mut self, row: &Value, context: &Value) {
        let s = &row["settlement"];
        let flat = s["flat"] == true && s["settled_up"].is_null();
        let binary = s["flat"] == false && s["settled_up"].is_boolean();
        let valid = s["unavailable_reason"].is_null()
            && s["price"].as_f64().is_some_and(|p| p.is_finite() && p > 0.)
            && (flat || binary);
        for (counts, eligible) in [&mut self.trade, &mut self.continuous]
            .into_iter()
            .zip(Self::context_eligibility(context))
        {
            if !eligible {
                continue;
            }
            counts.pending = counts.pending.saturating_sub(1);
            if !valid {
                counts.unavailable += 1;
            } else if flat {
                counts.flat += 1;
            } else {
                counts.settled += 1;
            }
        }
    }
}

#[derive(Default, Clone, Serialize)]
pub struct CollectionStats {
    pub depth_windows: usize,
    pub depth_eligible: usize,
    pub depth_rejected: usize,
    pub phase_records: usize,
    pub last_radius_bps: Option<f64>,
    pub last_receipt_ms: Option<i64>,
    pub last_exchange_ms: Option<i64>,
    pub contexts: usize,
    pub joint_eligible: usize,
    pub paired_settled: usize,
    pub settled_unusable: usize,
    pub flat_settlements: usize,
    pub unavailable_settlements: usize,
    pub pending: usize,
}

#[derive(Default, Clone, Debug, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct CanonicalEvidenceProgress {
    pub published: usize,
    pub existing: usize,
    pub warmup_skipped: usize,
    pub last_rejection: Option<String>,
}

pub struct ContinuousCollection {
    process: crate::wall_process_worker::ProcessWorker,
    entry_wall: EntryWallLiveCollector,
    canonical: LiveCanonicalEvidenceProducer,
    canonical_progress: CanonicalEvidenceProgress,
    clock: ClockPolicy,
    root: PathBuf,
    _lock: AdvisoryFileLock,
    reserve: u64,
    start: i64,
    phase_index: usize,
    last_now: i64,
    latest: Option<ReceivedAdaptiveDepth>,
    phases: Vec<ReceivedAdaptiveDepth>,
    barriers: Vec<Value>,
    barrier_count: usize,
    barrier_reason_counts: BTreeMap<String, usize>,
    barrier_diagnostic_counts: BTreeMap<String, usize>,
    latest_barrier: Option<Value>,
    clock_observation_count: usize,
    latest_clock_observation: Option<Value>,
    stats: CollectionStats,
    training_progress: TrainingProgress,
    last_agg_trade_gap_count: Option<u64>,
    entry_input_degraded: bool,
}

impl ContinuousCollection {
    pub fn open(root: &Path, now: i64, reserve: u64) -> Result<Self> {
        Self::open_with_clock(root, now, reserve, ClockPolicy::Legacy)
    }

    pub fn open_local_clock(root: &Path, now: i64, reserve: u64) -> Result<Self> {
        Self::open_with_clock(root, now, reserve, ClockPolicy::LocalAvailability)
    }

    fn open_with_clock(root: &Path, now: i64, reserve: u64, clock: ClockPolicy) -> Result<Self> {
        let protocol = if clock == ClockPolicy::Legacy {
            PROTOCOL
        } else {
            LOCAL_CLOCK_PROTOCOL
        };
        ensure!(now > 0 && now < i64::MAX - WINDOW, "COLLECTION_START_CLOCK");
        fs::create_dir_all(root.join("windows"))?;
        let lock = AdvisoryFileLock::acquire(
            &root.join("writer.lock"),
            "continuous depth collector already running",
        )?;
        ensure!(
            available_space_bytes(root)? >= reserve,
            "CONTINUOUS_COLLECTION_LOW_DISK"
        );
        let mut identity = json!({"schema_version":protocol,"symbol":"BTCUSDT",
            "phase_offsets_ms":OFFSETS,"settlement_offset_ms":WINDOW,
            "features":continuous_feature_names(),"retention":"no_automatic_deletion",
            "source_tier":"live_received_phase_snapshots","actionable":false});
        if clock == ClockPolicy::LocalAvailability {
            identity["feature_protocol"] =
                crate::adaptive_near_depth::LOCAL_CONTINUOUS_FEATURE_PROTOCOL.into();
            identity["clock_policy"] = "local_receive_publish_poll_cutoff.v1".into();
        }
        let ip = root.join("identity.json");
        if ip.exists() {
            ensure!(
                atomic_json::read::<Value>(&ip)? == identity,
                "CONTINUOUS_COLLECTION_IDENTITY_CHANGED"
            );
        } else {
            atomic_file::write_bytes(
                &ip,
                &serde_json::to_vec(&identity)?,
                WritePolicy::RejectExisting,
                Durability::FileAndParentSync,
            )?;
        }
        let mut this = Self {
            process: crate::wall_process_worker::ProcessWorker::open(
                &root.join("process_v1"),
                now,
                reserve,
            )?,
            entry_wall: EntryWallLiveCollector::open(&root.join("entry_wall_v1"), now)?,
            canonical: LiveCanonicalEvidenceProducer::open(
                &root.join("canonical_evidence_inbox"),
                now,
            )?,
            canonical_progress: CanonicalEvidenceProgress::default(),
            clock,
            root: root.into(),
            _lock: lock,
            reserve,
            start: (now / WINDOW + 1) * WINDOW,
            phase_index: 0,
            last_now: now,
            latest: None,
            phases: vec![],
            barriers: vec![],
            barrier_count: 0,
            barrier_reason_counts: BTreeMap::new(),
            barrier_diagnostic_counts: BTreeMap::new(),
            latest_barrier: None,
            clock_observation_count: 0,
            latest_clock_observation: None,
            stats: CollectionStats::default(),
            training_progress: TrainingProgress::default(),
            last_agg_trade_gap_count: None,
            entry_input_degraded: true,
        };
        let mut starts = Vec::new();
        for e in fs::read_dir(root.join("windows"))? {
            let e = e?;
            ensure!(
                e.file_type()?.is_dir(),
                "COLLECTION_UNEXPECTED_WINDOW_ENTRY"
            );
            let start = e
                .file_name()
                .to_str()
                .context("COLLECTION_WINDOW_NAME")?
                .parse::<i64>()?;
            ensure!(
                start > 0 && start % WINDOW == 0 && start <= now,
                "COLLECTION_WINDOW_CLOCK"
            );
            starts.push(start);
        }
        starts.sort();
        for start in starts {
            let mut phases = vec![];
            for offset in OFFSETS {
                let p = this.file(start, &format!("phase_{offset}.json"));
                if !p.exists() {
                    continue;
                }
                let v = read_sealed(&p)?;
                ensure!(
                    v["schema_version"] == protocol
                        && v["window_start_ms"] == start
                        && v["cutoff_ms"] == start + offset,
                    "COLLECTION_PHASE_IDENTITY"
                );
                if !v["observation"].is_null() {
                    let o: ReceivedAdaptiveDepth =
                        serde_json::from_value(v["observation"].clone())?;
                    ensure!(
                        o.receipt.received_at_ms <= start + offset,
                        "COLLECTION_FUTURE_PHASE"
                    );
                    phases.push(o);
                }
                this.stats.phase_records += 1;
            }
            let dp = this.file(start, "depth.json");
            if !dp.exists() {
                this.save(
                    start,
                    "depth.json",
                    json!({"schema_version":protocol,"window_start_ms":start,
                    "features":null,"rejection":"COLLECTOR_RESTART_DURING_WINDOW",
                    "barriers":[{"at_ms":now,"reason":"COLLECTOR_RESTART_DURING_WINDOW"}],
                    "barrier_count":1,"barriers_truncated":false,"actionable":false}),
                )?;
            }
            let row = read_sealed(&dp)?;
            ensure!(
                row["schema_version"] == protocol && row["window_start_ms"] == start,
                "COLLECTION_DEPTH_IDENTITY"
            );
            if row["features"].is_array() {
                ensure!(
                    phases.len() == 3 && row["barrier_count"] == 0,
                    "COLLECTION_MISSING_EVIDENCE"
                );
                let x = this.project(&phases, start)?;
                ensure!(row["features"] == json!(x), "COLLECTION_REPLAY_MISMATCH");
            }
            this.add_summary(start, row);
            let cp = this.file(start, "context.json");
            let sp = this.file(start, "settlement.json");
            if cp.exists() {
                this.process.mark_legacy(start);
                let context = read_sealed(&cp)?;
                ensure!(
                    context["schema_version"] == protocol && context["window_start_ms"] == start,
                    "COLLECTION_CONTEXT_IDENTITY"
                );
                this.count_context(&context);
                if sp.exists() {
                    let settlement = read_sealed(&sp)?;
                    ensure!(
                        settlement["schema_version"] == protocol
                            && settlement["window_start_ms"] == start
                            && settlement["settlement"]["event_id"]
                                == context["prediction"]["event_id"],
                        "COLLECTION_SETTLEMENT_IDENTITY"
                    );
                    this.count_settlement(&settlement, &context);
                }
            } else {
                ensure!(!sp.exists(), "COLLECTION_ORPHAN_SETTLEMENT");
            }
        }
        this.process.pair_available(root, now)?;
        Ok(this)
    }

    fn protocol(&self) -> &'static str {
        if self.clock == ClockPolicy::Legacy {
            PROTOCOL
        } else {
            LOCAL_CLOCK_PROTOCOL
        }
    }

    fn project(&self, phases: &[ReceivedAdaptiveDepth], start: i64) -> Result<Vec<f64>> {
        match self.clock {
            ClockPolicy::Legacy => project_received_continuous(phases, start, "BTCUSDT"),
            ClockPolicy::LocalAvailability => {
                project_received_continuous_local_clock(phases, start, "BTCUSDT")
            }
        }
    }

    fn file(&self, start: i64, name: &str) -> PathBuf {
        self.root.join("windows").join(start.to_string()).join(name)
    }

    fn save(&self, start: i64, name: &str, mut row: Value) -> Result<()> {
        ensure!(
            available_space_bytes(&self.root)? >= self.reserve,
            "CONTINUOUS_COLLECTION_LOW_DISK"
        );
        seal(&mut row)?;
        let path = self.file(start, name);
        if path.exists() {
            ensure!(read_sealed(&path)? == row, "COLLECTION_IMMUTABLE_CONFLICT");
        } else {
            atomic_file::write_bytes(
                &path,
                &serde_json::to_vec(&row)?,
                WritePolicy::RejectExisting,
                Durability::FileAndParentSync,
            )?;
        }
        Ok(())
    }

    fn barrier(&mut self, at: i64, reason: &str) {
        self.barrier_with_diagnostic(at, reason, None);
    }

    fn barrier_with_diagnostic(&mut self, at: i64, reason: &str, diagnostic: Option<Value>) {
        if at < self.start || at > self.start + 180000 {
            return;
        }
        self.barrier_count += 1;
        *self
            .barrier_reason_counts
            .entry(reason.to_owned())
            .or_default() += 1;
        let entry = json!({"at_ms":at,"window_start_ms":self.start,"reason":reason,"diagnostic":diagnostic});
        // Count each diagnostic flag once per barrier, even when both frames
        // have it. Counts survive detail truncation; flags are fixed code keys.
        let d = &entry["diagnostic"];
        let flags: BTreeSet<&str> = [
            &d["current"]["flags"],
            &d["previous"]["flags"],
            &d["transition_flags"],
        ]
        .into_iter()
        .filter_map(Value::as_array)
        .flatten()
        .filter_map(Value::as_str)
        .collect();
        for flag in flags {
            *self
                .barrier_diagnostic_counts
                .entry(flag.to_owned())
                .or_default() += 1;
        }
        if self.barriers.len() < MAX_BARRIERS {
            self.barriers.push(entry.clone());
        }
        self.latest_barrier = Some(entry);
    }

    /// Full receipt batches are consumed in receive order before advancing the
    /// exclusive atomic poll watermark. Only pre-cut observations can fill a phase. Poll failures invalidate
    /// the batch because their position within that bounded batch is unknown.
    pub fn ingest(
        &mut self,
        batch: Vec<ReceivedAdaptiveDepth>,
        failed: bool,
        overflow: bool,
        now: i64,
    ) -> Result<()> {
        ensure!(
            now >= self.last_now && now - self.last_now <= 86400000,
            "COLLECTION_CLOCK_JUMP"
        );
        if failed || overflow {
            // Mark the current feature interval before crossing any cuts.
            let at = now.min(self.start + 180000);
            self.barrier(
                at,
                if overflow {
                    "CONTINUOUS_POLL_OVERFLOW"
                } else {
                    "CONTINUOUS_POLL_FAILED"
                },
            );
            self.latest = None;
        } else {
            for row in batch {
                let t = row.receipt.received_at_ms;
                ensure!(
                    t <= now
                        && t >= self.last_now
                        && self
                            .latest
                            .as_ref()
                            .is_none_or(|p| p.receipt.received_at_ms <= t),
                    "COLLECTION_RECEIPT_ORDER"
                );
                self.advance(t, false)?;
                if (self.start..=self.start + 180000).contains(&t) {
                    let previous = if self.phase_index > 0 {
                        self.latest.as_ref()
                    } else {
                        None
                    };
                    // Keep benign skew as evidence too, including producer
                    // observations missed between two API polls. Bounded size;
                    // counts are poll observations, not unique market frames.
                    if self.clock == ClockPolicy::LocalAvailability
                        && row.depth.as_ref().is_some_and(|d| {
                            d.exchange_event_at_ms > d.received_at_ms
                                || d.local_clock.as_ref().is_some_and(|c| {
                                    c.last_ahead.as_ref().is_some_and(|pair| {
                                        (self.start..=t).contains(&pair.received_at_ms)
                                    }) && c.ahead_count
                                        > self
                                            .latest
                                            .as_ref()
                                            .and_then(|p| p.depth.as_ref())
                                            .and_then(|d| d.local_clock.as_ref())
                                            .map_or(0, |p| p.ahead_count)
                                })
                        })
                    {
                        self.clock_observation_count += 1;
                        let mut diagnostic = row.clock_diagnostic(t);
                        diagnostic["window_start_ms"] = self.start.into();
                        self.latest_clock_observation = Some(diagnostic);
                    }
                    if let Err(e) = row.validate_transition(previous, self.clock) {
                        let diagnostic = row.barrier_diagnostic(previous);
                        self.barrier_with_diagnostic(t, &e.to_string(), Some(diagnostic));
                    }
                }
                self.stats.last_receipt_ms = Some(t);
                self.stats.last_exchange_ms = row.depth.as_ref().map(|d| d.exchange_event_at_ms);
                self.latest = Some(row);
            }
        }
        // A later enqueue may have the same millisecond as the watermark.
        // Therefore only strictly earlier phase cuts are final.
        self.advance(now, false)?;
        self.last_now = now;
        Ok(())
    }

    /// One existing poll supplies both protocols; no additional source or API requests.
    pub fn ingest_sourced(
        &mut self,
        batch: Vec<(
            i64,
            trading_infra::liquidity_wall_v2_client::SourcedWallSnapshot,
        )>,
        failed: bool,
        overflow: bool,
        now: i64,
    ) -> Result<()> {
        self.process.ingest(
            batch
                .iter()
                .map(|(at, s)| crate::wall_process_collection::ProcessFrame::from_snapshot(s, *at))
                .collect(),
            failed || overflow,
            now,
        )?;
        self.ingest(
            batch
                .iter()
                .map(|(at, s)| ReceivedAdaptiveDepth::from_sourced_snapshot(s, *at))
                .collect(),
            failed,
            overflow,
            now,
        )?;
        Ok(())
    }

    pub fn flush_process(&self) -> Result<()> {
        self.process.flush()
    }
    pub fn finish_process(&mut self) -> Result<()> {
        let process_result = self.process.shutdown();
        let entry_wall_result = self
            .entry_wall
            .shutdown(chrono::Utc::now().timestamp_millis());
        process_result?;
        entry_wall_result
    }

    pub fn observe_committed_trades(
        &mut self,
        trades: &[AggTradeSnapshot],
        transport: Option<&AggTradeTransportV1>,
        now: i64,
    ) -> Result<()> {
        let mut transport_failure = None;
        let previous_gap_count = self.last_agg_trade_gap_count;
        let gap_count =
            transport.and_then(|state| state.ingestion.as_ref().map(|row| row.gap_count));
        match transport {
            None => transport_failure = Some("AGG_TRADE_TRANSPORT_EVIDENCE_MISSING"),
            Some(state) if !state.connected => {
                transport_failure = Some("AGG_TRADE_TRANSPORT_DISCONNECTED")
            }
            Some(state)
                if state
                    .ingestion
                    .as_ref()
                    .is_none_or(|ingestion| !ingestion.healthy) =>
            {
                transport_failure = Some("AGG_TRADE_INGESTION_UNHEALTHY")
            }
            _ => {}
        }
        self.last_agg_trade_gap_count = gap_count;
        if let Some(reason) = transport_failure {
            if !self.entry_input_degraded {
                self.entry_wall.observe_gap(reason, now)?;
            }
            self.entry_input_degraded = true;
            return Ok(());
        }

        let continuity_gap = match (previous_gap_count, gap_count) {
            (Some(previous), Some(current)) if current > previous => {
                Some("AGG_TRADE_GAP_COUNT_ADVANCED")
            }
            (Some(previous), Some(current)) if current < previous => {
                Some("AGG_TRADE_INGESTION_RESTARTED")
            }
            _ => None,
        };
        if let Some(reason) = continuity_gap
            && !self.entry_input_degraded
        {
            self.entry_wall.observe_gap(reason, now)?;
        }
        self.entry_wall.observe_trades(trades, now)?;
        self.entry_input_degraded = false;
        Ok(())
    }

    /// Feed the full, already-fetched source facts into the independent
    /// canonical accumulator. This performs no extra request and does not
    /// alter the legacy entry-wall consumer above.
    pub fn observe_canonical_facts(
        &mut self,
        facts: &PathStructureLiquidityFacts,
        now: i64,
    ) -> Result<()> {
        self.canonical.observe(facts, now)
    }

    pub fn observe_canonical_gap(&mut self, reason: &str, now: i64) -> Result<()> {
        self.canonical.observe_gap(reason, now)
    }

    pub fn observe_committed_trade_gap(&mut self, reason: &str, now: i64) -> Result<()> {
        if !self.entry_input_degraded {
            self.entry_wall.observe_gap(reason, now)?;
        }
        self.entry_input_degraded = true;
        Ok(())
    }

    pub fn entry_wall_progress(&self) -> &EntryWallLiveProgress {
        self.entry_wall.progress()
    }

    pub fn canonical_progress(&self) -> &CanonicalEvidenceProgress {
        &self.canonical_progress
    }

    fn canonical_fallback_source(start: i64, as_of_ms: i64) -> SourceEvidenceInputV1 {
        SourceEvidenceInputV1 {
            source_identity: format!("continuous-depth-unavailable:{start}"),
            lineage_identity: format!("continuous-depth-unavailable:{start}"),
            quality_epoch: 0,
            clock: EvidenceClockV1 {
                exchange_event_at_ms: None,
                received_at_ms: as_of_ms,
                durable_at_ms: as_of_ms,
                available_at_ms: as_of_ms,
            },
        }
    }

    fn canonical_depth_source(&self, start: i64, as_of_ms: i64) -> Result<SourceEvidenceInputV1> {
        let mut phases = Vec::with_capacity(3);
        for offset in OFFSETS {
            let row = read_sealed(&self.file(start, &format!("phase_{offset}.json")))?;
            ensure!(
                row["window_start_ms"] == start && row["cutoff_ms"] == start + offset,
                "CANONICAL_DEPTH_PHASE_IDENTITY"
            );
            phases.push(serde_json::from_value::<ReceivedAdaptiveDepth>(
                row["observation"].clone(),
            )?);
        }
        ensure!(phases.len() == 3, "CANONICAL_DEPTH_PHASES");
        let first = &phases[0];
        let source_identity = first
            .receipt
            .source_run_id
            .clone()
            .filter(|value| !value.trim().is_empty())
            .context("CANONICAL_DEPTH_SOURCE")?;
        let first_depth = first.depth.as_ref().context("CANONICAL_DEPTH_MISSING")?;
        let quality_epoch = match self.clock {
            ClockPolicy::Legacy => first_depth.quality_epoch,
            ClockPolicy::LocalAvailability => {
                first_depth
                    .local_clock
                    .as_ref()
                    .context("CANONICAL_DEPTH_LOCAL_CLOCK")?
                    .quality_epoch
            }
        };
        let certificate = first_depth
            .snapshot_coverage
            .context("CANONICAL_DEPTH_CERTIFICATE")?;
        let lineage_identity = serde_json::to_string(&(
            &source_identity,
            &first.receipt.run_id,
            &first.receipt.config_hash,
            quality_epoch,
            certificate,
        ))?;
        let mut exchange_event_at_ms = 0;
        let mut received_at_ms = 0;
        for phase in &phases {
            let depth = phase.depth.as_ref().context("CANONICAL_DEPTH_MISSING")?;
            let epoch = match self.clock {
                ClockPolicy::Legacy => depth.quality_epoch,
                ClockPolicy::LocalAvailability => {
                    depth
                        .local_clock
                        .as_ref()
                        .context("CANONICAL_DEPTH_LOCAL_CLOCK")?
                        .quality_epoch
                }
            };
            ensure!(
                phase.receipt.source_run_id.as_deref() == Some(source_identity.as_str())
                    && phase.receipt.run_id == first.receipt.run_id
                    && phase.receipt.config_hash == first.receipt.config_hash
                    && depth.snapshot_coverage == Some(certificate)
                    && epoch == quality_epoch,
                "CANONICAL_DEPTH_LINEAGE"
            );
            exchange_event_at_ms = exchange_event_at_ms.max(depth.exchange_event_at_ms);
            received_at_ms = received_at_ms
                .max(depth.received_at_ms)
                .max(phase.receipt.received_at_ms);
        }
        let durable_at_ms = received_at_ms.max(start + OFFSETS[2]);
        ensure!(durable_at_ms <= as_of_ms, "CANONICAL_DEPTH_AFTER_DECISION");
        Ok(SourceEvidenceInputV1 {
            source_identity,
            lineage_identity,
            quality_epoch,
            clock: EvidenceClockV1 {
                exchange_event_at_ms: Some(exchange_event_at_ms),
                received_at_ms,
                durable_at_ms,
                available_at_ms: durable_at_ms,
            },
        })
    }

    fn publish_canonical(
        &mut self,
        prediction: &Prediction,
        depth: &Value,
        process: Result<&crate::wall_process_collection::ProcessFeatures, &anyhow::Error>,
    ) -> Result<()> {
        let start = prediction.window_start_ms;
        let as_of_ms = prediction.prediction_time_ms;
        let depth_source_result = self.canonical_depth_source(start, as_of_ms);
        let depth_source = depth_source_result
            .as_ref()
            .cloned()
            .unwrap_or_else(|_| Self::canonical_fallback_source(start, as_of_ms));
        let depth_features = depth["features"]
            .as_array()
            .map(|_| serde_json::from_value::<Vec<f64>>(depth["features"].clone()))
            .transpose()?;
        let depth_rejection = if depth_features.is_some() {
            None
        } else {
            Some(
                depth["rejection"]
                    .as_str()
                    .map(str::to_owned)
                    .or_else(|| depth_source_result.as_ref().err().map(ToString::to_string))
                    .unwrap_or_else(|| "CONTINUOUS_DEPTH_UNAVAILABLE".into()),
            )
        };
        if depth_features.is_some() {
            depth_source_result?;
        }

        let (wall_process, wall_rejection) = if depth_features.is_none() {
            (None, Some("WALL_REQUIRES_CONTINUOUS_DEPTH".to_owned()))
        } else {
            match process {
                Ok(value) => (Some(value.clone()), None),
                Err(error) => (None, Some(format!("WALL_PROCESS_UNAVAILABLE:{error}"))),
            }
        };
        let mut wall_source = depth_source.clone();
        wall_source.clock.exchange_event_at_ms = None;
        wall_source.clock.durable_at_ms = as_of_ms;
        wall_source.clock.available_at_ms = as_of_ms;
        wall_source.clock.received_at_ms = wall_source.clock.received_at_ms.min(as_of_ms);

        match self.canonical.publish(LiveCanonicalPublicationInputV1 {
            symbol: "BTCUSDT".into(),
            as_of_ms,
            depth: CanonicalDepthInputV1 {
                source: depth_source,
                feature_names: continuous_feature_names(),
                features: depth_features,
                rejection: depth_rejection,
            },
            wall: CanonicalWallInputV1 {
                source: wall_source,
                process: wall_process,
                rejection: wall_rejection,
            },
        }) {
            Ok(publication) => {
                match publication.disposition {
                    PublicationDispositionV1::Published => self.canonical_progress.published += 1,
                    PublicationDispositionV1::Existing => self.canonical_progress.existing += 1,
                }
                self.canonical_progress.last_rejection = None;
                Ok(())
            }
            Err(error) if error.to_string().contains(TRADE_HISTORY_WARMUP_REASON) => {
                self.canonical_progress.warmup_skipped += 1;
                self.canonical_progress.last_rejection = Some(TRADE_HISTORY_WARMUP_REASON.into());
                Ok(())
            }
            Err(error) => Err(error),
        }
    }

    pub fn register_entry_wall_candidate(
        &mut self,
        candidate: EntryWallLiveCandidate,
        now: i64,
    ) -> Result<()> {
        self.entry_wall.register(candidate, now)
    }

    fn advance(&mut self, until: i64, inclusive: bool) -> Result<()> {
        loop {
            let cutoff = self.start + OFFSETS[self.phase_index];
            if cutoff > until || (!inclusive && cutoff == until) {
                break;
            }
            let observation = self
                .latest
                .as_ref()
                .filter(|o| o.receipt.received_at_ms <= cutoff)
                .cloned();
            self.save(
                self.start,
                &format!("phase_{}.json", OFFSETS[self.phase_index]),
                json!({"schema_version":self.protocol(),"window_start_ms":self.start,"cutoff_ms":cutoff,
                    "observation":observation,"actionable":false}),
            )?;
            self.stats.phase_records += 1;
            if let Some(o) = observation {
                self.phases.push(o);
            }
            self.phase_index += 1;
            if self.phase_index == 3 {
                let features = (|| -> Result<Vec<f64>> {
                    ensure!(self.barrier_count == 0, "CONTINUOUS_OBSERVED_BARRIER");
                    ensure!(self.phases.len() == 3, "CONTINUOUS_MISSING_PHASE");
                    self.project(&self.phases, self.start)
                })();
                let row = json!({"schema_version":self.protocol(),"window_start_ms":self.start,
                    "features":features.as_ref().ok(),"rejection":features.as_ref().err().map(ToString::to_string),
                    "source_run_id":self.phases.first().and_then(|o|o.receipt.source_run_id.as_ref()),
                    "barriers":self.barriers,"barrier_count":self.barrier_count,
                    "barrier_reason_counts":self.barrier_reason_counts,
                    "barrier_diagnostic_counts":self.barrier_diagnostic_counts,
                    "latest_barrier":self.latest_barrier.as_ref().filter(|b|b["window_start_ms"]==self.start),
                    "clock_observation_count":self.clock_observation_count,
                    "latest_clock_observation":self.latest_clock_observation.as_ref().filter(|b|b["window_start_ms"]==self.start),
                    "barriers_truncated":self.barrier_count>self.barriers.len(),"actionable":false});
                self.save(self.start, "depth.json", row.clone())?;
                tracing::info!(event_code="continuous.collection.window", window_start_ms=self.start,
                    eligible=features.is_ok(), radius_bps=features.as_ref().ok().map(|x|x[0]),
                    barrier_reason_counts=?self.barrier_reason_counts,
                    barrier_diagnostic_counts=?self.barrier_diagnostic_counts,
                    latest_barrier=?row["latest_barrier"],
                    clock_observation_count=self.clock_observation_count,
                    latest_clock_observation=?row["latest_clock_observation"],
                    rejection=?features.as_ref().err().map(ToString::to_string), "continuous depth phase evidence committed");
                self.add_summary(self.start, row);
                self.start += WINDOW;
                self.phase_index = 0;
                self.phases.clear();
                self.barriers.clear();
                self.barrier_count = 0;
                self.barrier_reason_counts.clear();
                self.barrier_diagnostic_counts.clear();
                self.clock_observation_count = 0;
            }
        }
        Ok(())
    }

    fn add_summary(&mut self, _start: i64, row: Value) {
        if row["latest_clock_observation"].is_object() {
            self.latest_clock_observation = Some(row["latest_clock_observation"].clone());
        }
        if row["latest_barrier"].is_object() {
            self.latest_barrier = Some(row["latest_barrier"].clone());
        } else if let Some(b) = row["barriers"].as_array().and_then(|a| a.last()) {
            // Legacy rows remain intact; no fabricated missing clock evidence.
            self.latest_barrier = Some(b.clone());
        }
        self.stats.depth_windows += 1;
        if row["features"].is_array() {
            self.stats.depth_eligible += 1;
            self.stats.last_radius_bps = row["features"][0].as_f64();
        } else {
            self.stats.depth_rejected += 1;
        }
    }

    /// The frozen joint supplies canonical context, not an enhanced prediction.
    pub fn record_context(&mut self, p: &Prediction, base: &FrozenJoint) -> Result<()> {
        let start = p.window_start_ms;
        let dp = self.file(start, "depth.json");
        if !dp.exists() {
            return Ok(());
        } // Never invent past phase observations.
        ensure!(
            !p.actionable
                && p.target_settlement_ms == start + WINDOW
                && (start + 181000..=start + 182000).contains(&p.prediction_time_ms),
            "COLLECTION_PREDICTION_CLOCK"
        );
        let depth = read_sealed(&dp)?;
        let context = context_from_prediction(base, p);
        let source_matches = p
            .source_run_id
            .as_deref()
            .is_some_and(|id| Some(id) == depth["source_run_id"].as_str());
        let joint_eligible = context.is_ok() && depth["features"].is_array() && source_matches;
        let row = json!({"schema_version":self.protocol(),"window_start_ms":start,"prediction":p,
            "context":context.as_ref().ok(),"context_names":crate::observable_depth_training::context_names(),
            "context_rejection":context.as_ref().err().map(ToString::to_string),
            "joint_eligible":joint_eligible,"source_matches":source_matches,"actionable":false});
        let existed = self.file(start, "context.json").exists();
        self.save(start, "context.json", row.clone())?;
        if !existed {
            self.count_context(&row);
            self.process.flush()?;
            let process_path = self
                .root
                .join("process_v1")
                .join("windows")
                .join(start.to_string())
                .join("evidence.json");
            let process = crate::wall_process_collection::load_process_v2_evidence(&process_path);
            match process.as_ref() {
                Ok((process_evidence_sha256, process)) => self.register_entry_wall_candidate(
                    EntryWallLiveCandidate {
                        window_start_ms: start,
                        process_evidence_sha256: process_evidence_sha256.clone(),
                        process: process.clone(),
                        fixed_window_probability_comparator: Some(p.interactive_probability),
                    },
                    p.prediction_time_ms,
                )?,
                Err(error) => self.entry_wall.reject_window(
                    start,
                    &format!("ENTRY_WALL_PROCESS_UNAVAILABLE:{error}"),
                    p.prediction_time_ms,
                )?,
            }
            self.publish_canonical(
                p,
                &depth,
                process
                    .as_ref()
                    .map(|(_, process)| process)
                    .map_err(|error| error),
            )?;
        }
        Ok(())
    }

    pub fn record_settlement(&mut self, s: &Settlement) -> Result<()> {
        let start = s.target_settlement_ms - WINDOW;
        let cp = self.file(start, "context.json");
        if !cp.exists() {
            return Ok(());
        }
        let context = read_sealed(&cp)?;
        ensure!(
            !s.actionable
                && s.recorded_at_ms >= s.target_settlement_ms
                && context["prediction"]["event_id"] == s.event_id,
            "COLLECTION_SETTLEMENT_CLOCK_OR_IDENTITY"
        );
        let label_valid = s.unavailable_reason.is_none()
            && s.price.is_some_and(|p| p.is_finite() && p > 0.)
            && (s.flat != s.settled_up.is_some());
        let eligible = context["joint_eligible"] == true && label_valid;
        let dataset = if eligible {
            let depth = read_sealed(&self.file(start, "depth.json"))?;
            let mut dataset = json!({"window_start_ms":start,"target_ms":s.target_settlement_ms,
                "outcome":if s.flat {2}else{usize::from(!s.settled_up.unwrap())},
                "base":context["prediction"]["interactive_probability"],
                "context":context["context"],"depth":depth["features"],"depth_rejection":null});
            if self.clock == ClockPolicy::LocalAvailability {
                dataset["feature_protocol"] =
                    crate::adaptive_near_depth::LOCAL_CONTINUOUS_FEATURE_PROTOCOL.into();
            }
            Some(dataset)
        } else {
            None
        };
        let row = json!({"schema_version":self.protocol(),"window_start_ms":start,"settlement":s,
            "paired_eligible":eligible,"dataset":dataset,"source_tier":"live_received_phase_snapshots","actionable":false});
        let existed = self.file(start, "settlement.json").exists();
        self.save(start, "settlement.json", row.clone())?;
        if !existed {
            self.count_settlement(&row, &context);
            tracing::info!(
                event_code = "continuous.collection.settlement",
                window_start_ms = start,
                eligible,
                "continuous training pair committed"
            );
        }
        Ok(())
    }
    fn count_context(&mut self, row: &Value) {
        self.training_progress.context(row);
        self.stats.contexts += 1;
        self.stats.pending += 1;
        if row["joint_eligible"] == true {
            self.stats.joint_eligible += 1;
        }
    }
    fn count_settlement(&mut self, row: &Value, context: &Value) {
        self.training_progress.settlement(row, context);
        self.stats.pending = self.stats.pending.saturating_sub(1);
        if row["settlement"]["flat"] == true {
            self.stats.flat_settlements += 1;
        }
        if !row["settlement"]["unavailable_reason"].is_null() {
            self.stats.unavailable_settlements += 1;
        }
        if row["paired_eligible"] == true {
            self.stats.paired_settled += 1;
        } else {
            self.stats.settled_unusable += 1;
        }
    }
    pub fn panel(&self, now: i64, status: &str, glyph: &str) -> [String; 6] {
        let age = self
            .stats
            .last_receipt_ms
            .map(|t| format!("{:.1}s", (now - t).max(0) as f64 / 1000.))
            .unwrap_or("--".into());
        let radius = self
            .stats
            .last_radius_bps
            .map(|r| format!("{r:.4}bps"))
            .unwrap_or("--".into());
        let depth_state = self
            .depth_health(now)
            .map(|_| "就绪".to_string())
            .unwrap_or_else(|e| match e.to_string().as_str() {
                "CONTINUOUS_NO_COMMON_RADIUS" => "深度不可用：可确认半径为0".into(),
                "ADAPTIVE_EMPTY_COMMON_BAND" => "深度不可用：共同范围缺少双侧档位".into(),
                "ADAPTIVE_CLOCK_OR_STALE"
                    if self
                        .latest
                        .as_ref()
                        .and_then(|p| p.depth.as_ref())
                        .is_some_and(|d| d.exchange_event_at_ms > d.received_at_ms) =>
                {
                    "深度不可用：交易所/本机时钟先后异常".into()
                }
                reason => format!("深度不可用：{reason}"),
            });
        [
            format!("采集 {glyph} {status}｜盘口 {depth_state}｜快照接收 {age}"),
            format!(
                "深度 合格{}｜不合格{}｜阶段留档{}",
                self.stats.depth_eligible, self.stats.depth_rejected, self.stats.phase_records
            ),
            format!(
                "联合 已结算可用{}｜待结算{}｜不配对{}｜平价{}｜结算缺失{}",
                self.stats.paired_settled,
                self.stats.pending,
                self.stats.settled_unusable,
                self.stats.flat_settlements,
                self.stats.unavailable_settlements
            ),
            format!(
                "半径 最近合格 {radius}｜当前阶段 {}/3｜下一阶段 {}s",
                self.phase_index,
                (self.start + OFFSETS[self.phase_index] - now).max(0) / 1000
            ),
            self.process.progress().line(),
            self.entry_wall.progress().line(),
        ]
    }

    pub fn stats(&self) -> &CollectionStats {
        &self.stats
    }
    pub fn depth_health(&self, now: i64) -> Result<()> {
        self.latest
            .as_ref()
            .context("WAITING_DEPTH_RECEIPT")?
            .validate_available(now, self.clock)
    }

    pub fn report(&self, now: i64) -> Result<Value> {
        self.report_with_status(now, "COLLECTING")
    }

    pub fn report_with_status(&self, now: i64, status: &str) -> Result<Value> {
        let row = json!({"schema_version":self.protocol(),"updated_at_ms":now,"stats":self.stats,
            "progress_protocol":"training_sample_progress.v1",
            "training_progress":self.training_progress,"runtime_status":status,"collector_pid":std::process::id(),
            "process_progress":self.process.progress(),
            "entry_wall_progress":self.entry_wall.progress(),
            "canonical_evidence_progress":self.canonical_progress,
            "canonical_trade_count":self.canonical.history().trade_count(),
            "canonical_quality_epoch":self.canonical.history().quality_epoch(),
            "canonical_warmup_reason":self.canonical.history().warmup_reason(),
            "latest_barrier":self.latest_barrier,"current_barrier_reason_counts":self.barrier_reason_counts,
            "latest_clock_observation":self.latest_clock_observation,
            "current_clock_observation_count":self.clock_observation_count,
            "current_barrier_diagnostic_counts":self.barrier_diagnostic_counts,
            "depth_health_rejection":self.depth_health(now).err().map(|e|e.to_string()),
            "next_phase_cutoff_ms":self.start+OFFSETS[self.phase_index],"actionable":false,
            "retention":"no_automatic_deletion","raw_tape_retention_changed":false});
        ensure!(
            available_space_bytes(&self.root)? >= self.reserve,
            "CONTINUOUS_COLLECTION_LOW_DISK"
        );
        atomic_json::write_pretty_fully_durable(&self.root.join("report.json"), &row)?;
        Ok(row)
    }
}

fn read_sealed(path: &Path) -> Result<Value> {
    let row = atomic_json::read::<Value>(path)?;
    check_seal(&row).with_context(|| format!("{}", path.display()))?;
    Ok(row)
}

#[cfg(test)]
mod progress_tests {
    use super::*;

    #[test]
    fn training_progress_pair_pending_flat_and_missing_label_are_separate() {
        let mut counts = TrainingProgress::default();
        let context = json!({"context":vec![0.;crate::observable_depth_training::context_names().len()],
            "context_rejection":null,"joint_eligible":true});
        counts.context(&context);
        assert_eq!(counts.trade.pending, 1);
        assert_eq!(counts.continuous.pending, 1);
        let binary = json!({"settlement":{"flat":false,"settled_up":true,"price":100.,"unavailable_reason":null}});
        counts.settlement(&binary, &context);
        assert_eq!(counts.trade.settled, 1);
        assert_eq!(counts.continuous.settled, 1);
        assert_eq!(counts.continuous.pending, 0);
        counts.context(&context);
        counts.settlement(&json!({"settlement":{"flat":true,"settled_up":null,"price":100.,"unavailable_reason":null}}),&context);
        assert_eq!(counts.continuous.settled, 1);
        assert_eq!(counts.continuous.flat, 1);
        counts.context(&context);
        counts.settlement(&json!({"settlement":{"flat":false,"settled_up":true,"price":null,"unavailable_reason":null}}),&context);
        assert_eq!(counts.trade.settled, 1);
        assert_eq!(counts.trade.unavailable, 1);
        assert_eq!(counts.trade.pending, 0);
    }

    #[test]
    fn training_progress_report_explicitly_records_stop() {
        let (root, _) = recorded_window(false, true, "up");
        let c = ContinuousCollection::open(&root, 1800001, 0).unwrap();
        let report = c.report_with_status(1800002, "STOPPED").unwrap();
        assert_eq!(report["runtime_status"], "STOPPED");
        assert_eq!(report["collector_pid"], std::process::id());
        assert_eq!(report["training_progress"]["trade"]["settled"], 1);
    }

    fn recorded_window(depth_ok: bool, context_ok: bool, outcome: &str) -> (PathBuf, Value) {
        let root = std::env::temp_dir().join(format!(
            "training-bars-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let c = ContinuousCollection::open(&root, 599000, 0).unwrap();
        // A rejected depth row is deliberately retained, including for trade-only samples.
        c.save(
            600000,
            "depth.json",
            json!({"schema_version":PROTOCOL,"window_start_ms":600000,
            "features":null,"rejection":"FIXTURE_DEPTH_UNAVAILABLE"}),
        )
        .unwrap();
        let context = json!({"schema_version":PROTOCOL,"window_start_ms":600000,
            "context":if context_ok {Some(vec![0.;crate::observable_depth_training::context_names().len()])}else{None},
            "context_rejection":if context_ok {None}else{Some("TRADE_PHASE_MISSING")},
            "joint_eligible":depth_ok && context_ok,"prediction":{"event_id":"fixture"}});
        c.save(600000, "context.json", context).unwrap();
        let settlement = json!({"schema_version":PROTOCOL,"window_start_ms":600000,
            "paired_eligible":depth_ok && context_ok && outcome!="missing",
            "settlement":{"event_id":"fixture","price":if outcome=="missing" {None}else{Some(100.)},
                "flat":outcome=="flat","settled_up":if outcome=="up" {Some(true)}else{None},
                "unavailable_reason":if outcome=="missing" {Some("MISSING_PRICE")}else{None}}});
        c.save(600000, "settlement.json", settlement).unwrap();
        let saved = fs::read(c.file(600000, "context.json")).unwrap();
        drop(c);
        let restored = ContinuousCollection::open(&root, 1200001, 0).unwrap();
        let report = restored.report(1200001).unwrap();
        assert_eq!(
            fs::read(restored.file(600000, "context.json")).unwrap(),
            saved
        );
        (root, report)
    }

    #[test]
    fn training_progress_counts_trade_without_depth_and_excludes_invalid_labels() {
        let (_, report) = recorded_window(false, true, "up");
        assert_eq!(report["training_progress"]["trade"]["settled"], 1);
        assert_eq!(report["training_progress"]["continuous"]["settled"], 0);
        assert_eq!(report["training_progress"]["continuous"]["rejected"], 1);
        for (context_ok, outcome) in [(true, "flat"), (true, "missing"), (false, "up")] {
            let (_, r) = recorded_window(false, context_ok, outcome);
            assert_eq!(r["training_progress"]["trade"]["settled"], 0, "{outcome}");
        }
    }

    #[test]
    fn training_progress_replay_is_repeatable_and_does_not_rewrite_records() {
        let (root, first) = recorded_window(false, true, "up");
        let c = ContinuousCollection::open(&root, 1800001, 0).unwrap();
        assert_eq!(
            c.report(1800001).unwrap()["training_progress"],
            first["training_progress"]
        );
        assert_eq!(first["training_progress"]["trade"]["pending"], 0);
    }
}
