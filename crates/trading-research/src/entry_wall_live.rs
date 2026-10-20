//! Prospective, fail-closed pairing of a real committed entry trade with the
//! first committed trade at entry event time plus ten minutes. This collector
//! reports research evidence only; it does not train or serve a model.

use crate::{
    entry_wall_pair::{build_entry_wall_pair, CommittedTradeEvidence, EntryWallPairV1},
    rolling_entry::contracts::{TradeReference, DECISION_OFFSET_MS, REFERENCE_TOLERANCE_MS},
    wall_process_collection::{ProcessFeatures, PROJECTION_PROTOCOL_V2},
};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, VecDeque},
    fs,
    path::{Path, PathBuf},
};
use trading_core::{
    liquidity_service::AggTradeSnapshot,
    market_ingress::{MarketFeedKind, MarketFrameSourceV1},
};
use trading_infra::{
    process_lock::AdvisoryFileLock,
    storage::{
        atomic_file::{self, Durability, WritePolicy},
        atomic_json,
    },
};

pub const PROTOCOL: &str = "entry_wall_live.v1";
const WINDOW_MS: i64 = 600_000;
const RECENT_WINDOW_MS: i64 = 5_000;
const MAX_RECENT_TRADES: usize = 32_768;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EntryWallLiveCandidate {
    pub window_start_ms: i64,
    pub process_evidence_sha256: String,
    pub process: ProcessFeatures,
    pub fixed_window_probability_comparator: Option<f64>,
}

impl EntryWallLiveCandidate {
    fn validate(&self) -> Result<()> {
        ensure!(
            self.window_start_ms > 0 && self.window_start_ms % WINDOW_MS == 0,
            "ENTRY_WALL_LIVE_WINDOW_IDENTITY"
        );
        ensure!(
            self.process.projection_protocol.as_deref() == Some(PROJECTION_PROTOCOL_V2),
            "ENTRY_WALL_PROCESS_PROTOCOL"
        );
        ensure!(
            self.process_evidence_sha256.len() == 64
                && self
                    .process_evidence_sha256
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit()),
            "ENTRY_WALL_PROCESS_HASH"
        );
        if let Some(probability) = self.fixed_window_probability_comparator {
            ensure!(
                probability.is_finite() && (0.0..=1.0).contains(&probability),
                "ENTRY_WALL_FIXED_COMPARATOR"
            );
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EntryWallLatestSettlementV1 {
    pub window_start_ms: i64,
    pub entry_price: f64,
    pub target_price: f64,
    pub actual_up: Option<bool>,
    pub flat: bool,
    pub return_bps: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct EntryWallLiveProgress {
    pub schema_version: String,
    pub settled: usize,
    pub pending: usize,
    pub rejected: usize,
    pub wall_eligible: usize,
    pub duplicate_trades: usize,
    pub latest: Option<EntryWallLatestSettlementV1>,
    pub latest_rejection: Option<String>,
}

impl EntryWallLiveProgress {
    pub fn line(&self) -> String {
        let latest = self.latest.as_ref().map_or_else(
            || "最新 --".to_string(),
            |row| {
                let direction = if row.flat {
                    "平价"
                } else if row.actual_up == Some(true) {
                    "上涨"
                } else {
                    "下跌"
                };
                format!(
                    "最新 {:.2}→{:.2} {direction}",
                    row.entry_price, row.target_price
                )
            },
        );
        format!(
            "入场后10m 已结算{}｜待结算{}｜拒绝{}｜同墙合格{}｜{latest}",
            self.settled, self.pending, self.rejected, self.wall_eligible
        )
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EntryWallLiveRecordV1 {
    pub schema_version: String,
    pub window_start_ms: i64,
    pub status: String,
    pub pair: Option<EntryWallPairV1>,
    pub rejection: Option<String>,
    pub recorded_at_ms: i64,
    pub wall_eligible: bool,
    pub actionable: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct ActiveMarkerV1 {
    schema_version: String,
    window_start_ms: i64,
    registered_at_ms: i64,
    actionable: bool,
}

struct ActiveWindow {
    candidate: EntryWallLiveCandidate,
    rows: Vec<CommittedTradeEvidence>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CanonicalTrade {
    event_time_ms: i64,
    price_bits: u64,
    quantity_bits: u64,
    buyer_is_maker: bool,
    connection_generation: u64,
    ingress_sequence: u64,
}

impl From<&CommittedTradeEvidence> for CanonicalTrade {
    fn from(value: &CommittedTradeEvidence) -> Self {
        Self {
            event_time_ms: value.reference.event_time_ms,
            price_bits: value.reference.price.to_bits(),
            quantity_bits: value.reference.quantity.to_bits(),
            buyer_is_maker: value.reference.buyer_is_maker,
            connection_generation: value.connection_generation,
            ingress_sequence: value.ingress_sequence,
        }
    }
}

pub struct EntryWallLiveCollector {
    root: PathBuf,
    _lock: AdvisoryFileLock,
    active: BTreeMap<i64, ActiveWindow>,
    recent: VecDeque<CommittedTradeEvidence>,
    recent_identities: BTreeMap<i64, CanonicalTrade>,
    last_trade: Option<CommittedTradeEvidence>,
    progress: EntryWallLiveProgress,
}

impl EntryWallLiveCollector {
    pub fn open(root: &Path, now_ms: i64) -> Result<Self> {
        ensure!(now_ms > 0, "ENTRY_WALL_LIVE_CLOCK");
        fs::create_dir_all(root.join("windows"))?;
        fs::create_dir_all(root.join("active"))?;
        let lock = AdvisoryFileLock::acquire(
            &root.join("writer.lock"),
            "entry wall live collector already running",
        )?;
        let identity = serde_json::json!({
            "schema_version": PROTOCOL,
            "symbol": "BTCUSDT",
            "decision_offset_ms": DECISION_OFFSET_MS,
            "hold_ms": WINDOW_MS,
            "reference_tolerance_ms": REFERENCE_TOLERANCE_MS,
            "source": "committed_raw_tape_agg_trade",
            "wall_protocol": PROJECTION_PROTOCOL_V2,
            "actionable": false
        });
        let identity_path = root.join("identity.json");
        if identity_path.exists() {
            ensure!(
                atomic_json::read::<serde_json::Value>(&identity_path)? == identity,
                "ENTRY_WALL_LIVE_IDENTITY_CHANGED"
            );
        } else {
            atomic_file::write_bytes(
                &identity_path,
                &serde_json::to_vec(&identity)?,
                WritePolicy::RejectExisting,
                Durability::FileAndParentSync,
            )?;
        }

        let mut this = Self {
            root: root.to_owned(),
            _lock: lock,
            active: BTreeMap::new(),
            recent: VecDeque::new(),
            recent_identities: BTreeMap::new(),
            last_trade: None,
            progress: EntryWallLiveProgress {
                schema_version: PROTOCOL.into(),
                ..Default::default()
            },
        };
        this.restore_completed()?;
        this.reject_interrupted_markers(now_ms)?;
        this.publish_report(now_ms)?;
        Ok(this)
    }

    pub fn progress(&self) -> &EntryWallLiveProgress {
        &self.progress
    }

    pub fn register(&mut self, candidate: EntryWallLiveCandidate, now_ms: i64) -> Result<()> {
        candidate.validate()?;
        let start = candidate.window_start_ms;
        if self.window_path(start).exists() {
            return Ok(());
        }
        if let Some(existing) = self.active.get(&start) {
            ensure!(
                serde_json::to_value(&existing.candidate)? == serde_json::to_value(&candidate)?,
                "ENTRY_WALL_LIVE_DUPLICATE_CONFLICT"
            );
            return Ok(());
        }
        if !candidate
            .process
            .side_available
            .iter()
            .any(|available| *available)
        {
            self.finalize_rejection(start, "ENTRY_WALL_SAME_WALL_MISSING", now_ms, false)?;
            self.publish_report(now_ms)?;
            return Ok(());
        }
        let decision = start + DECISION_OFFSET_MS;
        let pre_entry = self
            .recent
            .iter()
            .rposition(|trade| trade.reference.event_time_ms < decision);
        let Some(pre_entry) = pre_entry else {
            self.finalize_rejection(
                start,
                "ENTRY_WALL_PRE_ENTRY_CONTINUITY_MISSING",
                now_ms,
                true,
            )?;
            return Ok(());
        };
        if decision - self.recent[pre_entry].reference.event_time_ms > REFERENCE_TOLERANCE_MS {
            self.finalize_rejection(start, "ENTRY_WALL_PRE_ENTRY_STALE", now_ms, true)?;
            return Ok(());
        }
        let rows = self.recent.iter().skip(pre_entry).cloned().collect();
        let marker = ActiveMarkerV1 {
            schema_version: PROTOCOL.into(),
            window_start_ms: start,
            registered_at_ms: now_ms,
            actionable: false,
        };
        atomic_file::write_bytes(
            &self.active_path(start),
            &serde_json::to_vec(&marker)?,
            WritePolicy::RejectExisting,
            Durability::FileAndParentSync,
        )?;
        self.active.insert(start, ActiveWindow { candidate, rows });
        self.progress.pending += 1;
        self.progress.wall_eligible += 1;
        self.evaluate_active(now_ms)?;
        self.publish_report(now_ms)
    }

    pub fn observe_trades(&mut self, rows: &[AggTradeSnapshot], now_ms: i64) -> Result<()> {
        ensure!(now_ms > 0, "ENTRY_WALL_LIVE_CLOCK");
        let state_before = self.progress_state();
        for row in rows {
            let trade = match committed_trade(row) {
                Ok(trade) => trade,
                Err(error) => {
                    self.reject_all_active(&error.to_string(), now_ms)?;
                    self.reset_continuity();
                    continue;
                }
            };
            let id = trade.reference.aggregate_trade_id;
            let canonical = CanonicalTrade::from(&trade);
            if let Some(previous) = self.recent_identities.get(&id) {
                if *previous != canonical {
                    self.reject_all_active("ENTRY_WALL_DUPLICATE_CONFLICT", now_ms)?;
                    self.reset_continuity();
                } else {
                    self.progress.duplicate_trades =
                        self.progress.duplicate_trades.saturating_add(1);
                }
                continue;
            }

            let discontinuity = self.last_trade.as_ref().and_then(|previous| {
                if previous.reference.aggregate_trade_id.checked_add(1) != Some(id) {
                    Some("ENTRY_WALL_TRADE_GAP")
                } else if previous.connection_generation != trade.connection_generation {
                    Some("ENTRY_WALL_GENERATION_CHANGED")
                } else if previous.ingress_sequence.checked_add(1) != Some(trade.ingress_sequence) {
                    Some("ENTRY_WALL_INGRESS_GAP")
                } else {
                    None
                }
            });
            if let Some(reason) = discontinuity {
                self.reject_all_active(reason, now_ms)?;
                self.reset_continuity();
            }

            for window in self.active.values_mut() {
                if window
                    .rows
                    .last()
                    .is_none_or(|last| last.reference.aggregate_trade_id < id)
                {
                    window.rows.push(trade.clone());
                }
            }
            self.recent_identities.insert(id, canonical);
            self.recent.push_back(trade.clone());
            self.last_trade = Some(trade);
            self.trim_recent();
            self.evaluate_active(now_ms)?;
        }
        if self.progress_state() != state_before {
            self.publish_report(now_ms)?;
        }
        Ok(())
    }

    pub fn observe_gap(&mut self, reason: &str, now_ms: i64) -> Result<()> {
        self.reject_all_active(&format!("ENTRY_WALL_EXTERNAL_GAP:{reason}"), now_ms)?;
        self.reset_continuity();
        self.publish_report(now_ms)
    }

    pub fn reject_window(&mut self, start: i64, reason: &str, now_ms: i64) -> Result<()> {
        ensure!(
            start > 0 && start % WINDOW_MS == 0,
            "ENTRY_WALL_LIVE_WINDOW_IDENTITY"
        );
        self.finalize_rejection(start, reason, now_ms, false)?;
        self.publish_report(now_ms)
    }

    pub fn shutdown(&mut self, now_ms: i64) -> Result<()> {
        self.reject_all_active("ENTRY_WALL_COLLECTOR_SHUTDOWN_DURING_HOLD", now_ms)?;
        self.publish_report(now_ms)
    }

    fn evaluate_active(&mut self, now_ms: i64) -> Result<()> {
        enum Resolution {
            Pair(EntryWallPairV1),
            Reject(String),
        }
        let mut resolutions = Vec::new();
        for (start, window) in &self.active {
            let decision = *start + DECISION_OFFSET_MS;
            let entry = window
                .rows
                .iter()
                .find(|trade| trade.reference.event_time_ms >= decision);
            let Some(entry) = entry else {
                continue;
            };
            if entry.reference.event_time_ms - decision > REFERENCE_TOLERANCE_MS {
                resolutions.push((
                    *start,
                    Resolution::Reject("ROLLING_REFERENCE_LATE:ENTRY".into()),
                ));
                continue;
            }
            let target_ms = entry.reference.event_time_ms + WINDOW_MS;
            let target = window
                .rows
                .iter()
                .find(|trade| trade.reference.event_time_ms >= target_ms);
            let Some(target) = target else {
                continue;
            };
            if target.reference.event_time_ms - target_ms > REFERENCE_TOLERANCE_MS {
                resolutions.push((
                    *start,
                    Resolution::Reject("ROLLING_REFERENCE_LATE:TARGET".into()),
                ));
                continue;
            }
            let candidate = &window.candidate;
            let resolution = match build_entry_wall_pair(
                *start,
                &candidate.process_evidence_sha256,
                candidate.process.clone(),
                candidate.fixed_window_probability_comparator,
                &window.rows,
            ) {
                Ok(pair) => Resolution::Pair(pair),
                Err(error) => Resolution::Reject(error.to_string()),
            };
            resolutions.push((*start, resolution));
        }
        for (start, resolution) in resolutions {
            match resolution {
                Resolution::Pair(pair) => self.finalize_pair(start, pair, now_ms)?,
                Resolution::Reject(reason) => {
                    self.finalize_rejection(start, &reason, now_ms, true)?
                }
            }
        }
        Ok(())
    }

    fn finalize_pair(&mut self, start: i64, pair: EntryWallPairV1, now_ms: i64) -> Result<()> {
        let latest = EntryWallLatestSettlementV1 {
            window_start_ms: start,
            entry_price: pair.entry.reference.price,
            target_price: pair.target.reference.price,
            actual_up: pair.actual_up,
            flat: pair.flat,
            return_bps: pair.return_bps,
        };
        self.write_record(&EntryWallLiveRecordV1 {
            schema_version: PROTOCOL.into(),
            window_start_ms: start,
            status: "SETTLED".into(),
            pair: Some(pair),
            rejection: None,
            recorded_at_ms: now_ms,
            wall_eligible: true,
            actionable: false,
        })?;
        self.active.remove(&start);
        remove_if_exists(&self.active_path(start))?;
        self.progress.pending = self.progress.pending.saturating_sub(1);
        self.progress.settled += 1;
        self.progress.latest = Some(latest);
        Ok(())
    }

    fn finalize_rejection(
        &mut self,
        start: i64,
        reason: &str,
        now_ms: i64,
        wall_eligible: bool,
    ) -> Result<()> {
        if self.window_path(start).exists() {
            return Ok(());
        }
        self.write_record(&EntryWallLiveRecordV1 {
            schema_version: PROTOCOL.into(),
            window_start_ms: start,
            status: "REJECTED".into(),
            pair: None,
            rejection: Some(reason.into()),
            recorded_at_ms: now_ms,
            wall_eligible,
            actionable: false,
        })?;
        let was_active = self.active.remove(&start).is_some();
        remove_if_exists(&self.active_path(start))?;
        if was_active {
            self.progress.pending = self.progress.pending.saturating_sub(1);
        }
        if wall_eligible && !was_active {
            self.progress.wall_eligible += 1;
        }
        self.progress.rejected += 1;
        self.progress.latest_rejection = Some(reason.into());
        Ok(())
    }

    fn reject_all_active(&mut self, reason: &str, now_ms: i64) -> Result<()> {
        let starts = self.active.keys().copied().collect::<Vec<_>>();
        for start in starts {
            self.finalize_rejection(start, reason, now_ms, true)?;
        }
        Ok(())
    }

    fn reset_continuity(&mut self) {
        self.recent.clear();
        self.recent_identities.clear();
        self.last_trade = None;
    }

    fn progress_state(&self) -> (usize, usize, usize, usize) {
        (
            self.progress.settled,
            self.progress.pending,
            self.progress.rejected,
            self.progress.wall_eligible,
        )
    }

    fn trim_recent(&mut self) {
        let cutoff = self.last_trade.as_ref().map_or(i64::MIN, |trade| {
            trade.reference.event_time_ms - RECENT_WINDOW_MS
        });
        while self.recent.len() > MAX_RECENT_TRADES
            || self
                .recent
                .front()
                .is_some_and(|trade| trade.reference.event_time_ms < cutoff)
        {
            self.recent.pop_front();
        }
        while self.recent_identities.len() > MAX_RECENT_TRADES * 2 {
            self.recent_identities.pop_first();
        }
    }

    fn restore_completed(&mut self) -> Result<()> {
        let mut paths =
            fs::read_dir(self.root.join("windows"))?.collect::<std::io::Result<Vec<_>>>()?;
        paths.sort_by_key(|entry| entry.file_name());
        for entry in paths {
            ensure!(
                entry.file_type()?.is_file(),
                "ENTRY_WALL_LIVE_UNEXPECTED_WINDOW_ENTRY"
            );
            let record: EntryWallLiveRecordV1 = atomic_json::read(&entry.path())?;
            ensure!(
                record.schema_version == PROTOCOL
                    && record.window_start_ms > 0
                    && record.window_start_ms % WINDOW_MS == 0
                    && !record.actionable
                    && ((record.status == "SETTLED"
                        && record.pair.is_some()
                        && record.rejection.is_none())
                        || (record.status == "REJECTED"
                            && record.pair.is_none()
                            && record.rejection.is_some())),
                "ENTRY_WALL_LIVE_RECORD_INVALID"
            );
            if record.wall_eligible {
                self.progress.wall_eligible += 1;
            }
            if let Some(pair) = record.pair {
                self.progress.settled += 1;
                self.progress.latest = Some(EntryWallLatestSettlementV1 {
                    window_start_ms: record.window_start_ms,
                    entry_price: pair.entry.reference.price,
                    target_price: pair.target.reference.price,
                    actual_up: pair.actual_up,
                    flat: pair.flat,
                    return_bps: pair.return_bps,
                });
            } else {
                self.progress.rejected += 1;
                self.progress.latest_rejection = record.rejection;
            }
        }
        Ok(())
    }

    fn reject_interrupted_markers(&mut self, now_ms: i64) -> Result<()> {
        let paths = fs::read_dir(self.root.join("active"))?.collect::<std::io::Result<Vec<_>>>()?;
        for entry in paths {
            ensure!(
                entry.file_type()?.is_file(),
                "ENTRY_WALL_LIVE_UNEXPECTED_ACTIVE_ENTRY"
            );
            let marker: ActiveMarkerV1 = atomic_json::read(&entry.path())?;
            ensure!(
                marker.schema_version == PROTOCOL
                    && marker.window_start_ms > 0
                    && !marker.actionable,
                "ENTRY_WALL_LIVE_ACTIVE_INVALID"
            );
            if self.window_path(marker.window_start_ms).exists() {
                remove_if_exists(&entry.path())?;
                continue;
            }
            self.finalize_rejection(
                marker.window_start_ms,
                "ENTRY_WALL_COLLECTOR_RESTART_DURING_HOLD",
                now_ms,
                true,
            )?;
        }
        Ok(())
    }

    fn write_record(&self, record: &EntryWallLiveRecordV1) -> Result<()> {
        atomic_file::write_bytes(
            &self.window_path(record.window_start_ms),
            &serde_json::to_vec(record)?,
            WritePolicy::RejectExisting,
            Durability::FileAndParentSync,
        )
    }

    fn publish_report(&self, now_ms: i64) -> Result<()> {
        let row = serde_json::json!({
            "schema_version": PROTOCOL,
            "updated_at_ms": now_ms,
            "progress": self.progress,
            "line": self.progress.line(),
            "actionable": false
        });
        atomic_json::write_pretty_fully_durable(&self.root.join("report.json"), &row)
    }

    fn window_path(&self, start: i64) -> PathBuf {
        self.root.join("windows").join(format!("{start}.json"))
    }

    fn active_path(&self, start: i64) -> PathBuf {
        self.root.join("active").join(format!("{start}.json"))
    }
}

fn committed_trade(row: &AggTradeSnapshot) -> Result<CommittedTradeEvidence> {
    let committed = row
        .committed_frame
        .as_ref()
        .context("ENTRY_WALL_COMMITTED_PROVENANCE_MISSING")?;
    committed.validate()?;
    ensure!(
        committed.identity.feed == MarketFeedKind::AggTrade
            && committed.identity.symbol == "BTCUSDT",
        "ENTRY_WALL_COMMITTED_IDENTITY"
    );
    ensure!(
        row.local_received_at == committed.identity.received_at,
        "ENTRY_WALL_RECEIVE_CLOCK_MISMATCH"
    );
    let aggregate_trade_id = row
        .aggregate_trade_id
        .context("ENTRY_WALL_AGG_ID")?
        .try_into()
        .context("ENTRY_WALL_AGG_ID_RANGE")?;
    let event_time_ms = row.transaction_time.unwrap_or(row.ts).timestamp_millis();
    ensure!(
        event_time_ms > 0
            && row.price.is_finite()
            && row.price > 0.0
            && row.quantity.is_finite()
            && row.quantity > 0.0,
        "ENTRY_WALL_TRADE_VALUES"
    );
    let source = match committed.source {
        MarketFrameSourceV1::WebSocket => "WEBSOCKET",
        MarketFrameSourceV1::RestRecovery => "REST_RECOVERY",
        MarketFrameSourceV1::RestStateRecovery => {
            anyhow::bail!("ENTRY_WALL_FRAME_SOURCE")
        }
    };
    Ok(CommittedTradeEvidence {
        reference: TradeReference {
            aggregate_trade_id,
            event_time_ms,
            received_at_ms: committed.identity.received_at.timestamp_millis(),
            price: row.price,
            quantity: row.quantity,
            buyer_is_maker: !row.aggressive_buy,
        },
        connection_generation: committed.identity.connection_generation,
        ingress_sequence: committed.identity.ingress_sequence,
        durable_sequence: committed.identity.ingress_sequence,
        durable_at_ms: committed.durable_at.timestamp_millis(),
        payload_sha256: committed.payload_sha256.clone(),
        source: source.into(),
    })
}

fn remove_if_exists(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).with_context(|| format!("failed to remove {}", path.display())),
    }
}
