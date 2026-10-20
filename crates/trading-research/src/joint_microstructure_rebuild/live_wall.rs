//! Prospective paired sidecar: never fits, backfills or changes original OOS.
use super::{
    candidate_v3::{project_live, JointInput, LiveCandidatePhase, FEATURE_PROTOCOL},
    features::project_wall_online,
    frozen_v3::{expert_used, FrozenCandidate},
    hybrid::wall_measurements,
    runner::metrics,
};
use crate::{
    fixed_joint_oos::{durable_append, read_ledger, JointOos, Prediction, Settlement},
    shock_candidate_oos::build_current_qualified_wall_frame,
    shock_response::TradeEvent,
    ten_minute_path_risk_v2::project_non_crossing_quantiles,
};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    thread,
    time::Duration,
};
use trading_core::liquidity_candidates_v3::CANDIDATE_POLICY_V3;
use trading_core::liquidity_wall_v2::{LiquidityApiSnapshotV2, NearBookEvidenceV1};
use trading_infra::{
    liquidity_wall_v2_client::{LiquidityWallV2Client, SourcedWallSnapshot},
    path_structure_sources::PathStructureLiquidityFacts,
    storage::{
        atomic_json,
        managed_csv::{CsvHeaderPolicy, IdempotentCsvLedger},
    },
};

/// Historical fallback is not current evidence. Reject that expert input rather
/// than changing the frozen feature encoding; genuine null sides retain their
/// trained absence encoding and the caller falls back to the original joint.
fn current_wall_measurements(wall: &Value) -> Result<Vec<f64>> {
    ensure!(
        wall.get("schema_version")
            .is_none_or(|v| v == "dynamic_wall_frame.v1")
            && wall.get("policy_version").is_none(),
        "WALL_FEATURE_SCHEMA_NOT_FROZEN_COMPATIBLE"
    );
    for side in ["bid", "ask"] {
        if !wall[side].is_null() {
            ensure!(
                wall[side]["visible_wall_count"]
                    .as_u64()
                    .is_some_and(|n| n > 0),
                "WALL_SIDE_NOT_CURRENT:{side}"
            );
        }
    }
    wall_measurements(wall)
}

fn candidate_phase_audit(phase: Option<&Value>) -> Value {
    let Some(admission) = phase.and_then(|p| p["evidence"].get("candidate_admission")) else {
        return json!({"status":"UNAVAILABLE"});
    };
    if admission["schema_version"] != "liquidity_candidate_evidence.v3"
        || admission["policy_version"] != CANDIDATE_POLICY_V3
    {
        return json!({"status":"UNSUPPORTED_POLICY"});
    }
    let side = |name: &str| {
        let s = &admission[name];
        if !s.is_object() {
            return Value::Null;
        }
        json!({"single_levels":s["total_single_levels"],"adjacent_bands":s["total_adjacent_bands"],
            "truncated":s["single_levels_truncated"] == true || s["adjacent_bands_truncated"] == true})
    };
    json!({"status":if admission["bid"].is_null() || admission["ask"].is_null() {"PARTIAL"} else {"OBSERVATION_ONLY"},
        "bid":side("bid"),"ask":side("ask"),"rejections":admission["rejections"]})
}

/// Observation only: quantities present in the received buffer, not a claim of
/// exchange-wide completeness. The caller has already bounded receipt time.
fn observed_trade_flow(trades: &[TradeEvent], cutoff: i64) -> Value {
    let window = trades
        .iter()
        .filter(|t| t.time_ms > cutoff - 5000 && t.time_ms <= cutoff);
    let (mut buy, mut sell, mut count) = (0.0, 0.0, 0_u64);
    for t in window {
        if !t.quantity.is_finite() || t.quantity < 0.0 {
            return json!({"status":"INVALID_TRADE_EVIDENCE"});
        }
        if t.buyer_maker {
            sell += t.quantity;
        } else {
            buy += t.quantity;
        }
        count += 1;
    }
    if !buy.is_finite() || !sell.is_finite() {
        return json!({"status":"INVALID_TRADE_EVIDENCE"});
    }
    json!({"schema_version":"observed_trade_flow.v1","horizon_ms":5000,"cutoff_ms":cutoff,
        "coverage":"OBSERVED_BUFFER_ONLY","observed_trade_count":count,
        "aggressive_buy_quantity":buy,"aggressive_sell_quantity":sell})
}

pub(crate) fn seal(row: &mut Value) -> Result<()> {
    row.as_object_mut().context("ROW")?.remove("record_sha256");
    row["record_sha256"] = json!(format!("{:x}", Sha256::digest(serde_json::to_vec(row)?)));
    Ok(())
}
pub(crate) fn check_seal(row: &Value) -> Result<()> {
    let mut copy = row.clone();
    seal(&mut copy)?;
    ensure!(&copy == row, "PAIRED_RECORD_CHECKSUM");
    Ok(())
}

pub struct WallPoller {
    rx: mpsc::Receiver<(i64, SourcedWallSnapshot)>,
    failed: Arc<AtomicBool>,
    overflow: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
    receipt_boundary: Arc<Mutex<()>>,
}
impl WallPoller {
    pub fn start(url: &str) -> Result<Self> {
        let client = LiquidityWallV2Client::new(url, Duration::from_millis(300))?;
        let (tx, rx) = mpsc::sync_channel(8);
        let failed = Arc::new(AtomicBool::new(false));
        let f = failed.clone();
        let overflow = Arc::new(AtomicBool::new(false));
        let overflow_worker = overflow.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let s = stop.clone();
        let receipt_boundary = Arc::new(Mutex::new(()));
        let boundary = receipt_boundary.clone();
        let worker = thread::Builder::new().name("joint-wall-source".into()).spawn(move || {
            while !s.load(Ordering::Relaxed) {
                let result = client.fetch_snapshot_with_source();
                // Do not hold this while doing network I/O. Timestamp+enqueue
                // must be indivisible relative to a collection watermark.
                {
                    let _guard = boundary.lock().expect("receipt boundary");
                    match result {
                        Ok(snapshot) => {
                            if tx.try_send((chrono::Utc::now().timestamp_millis(), snapshot)).is_err() {
                                overflow_worker.store(true,Ordering::Release);
                            }
                        }
                        Err(e) => {
                            f.store(true,Ordering::Release);
                            tracing::debug!(error_chain=%e,"Wall sidecar unavailable; original remains eligible");
                        }
                    }
                }
                thread::sleep(Duration::from_millis(200));
            }
        })?;
        Ok(Self {
            rx,
            failed,
            overflow,
            stop,
            worker: Some(worker),
            receipt_boundary,
        })
    }
    pub fn drain(&self, recorder: &mut LiveWall, now: i64) {
        let (batch, failed, overflow) = self.take_batch();
        recorder.ingest_batch(batch, failed, overflow, now);
    }
    pub fn take_batch(&self) -> (Vec<(i64, LiquidityApiSnapshotV2)>, bool, bool) {
        let (rows, failed, overflow) = self.take_sourced_batch();
        (
            rows.into_iter().map(|(at, r)| (at, r.snapshot)).collect(),
            failed,
            overflow,
        )
    }
    pub fn take_sourced_batch(&self) -> (Vec<(i64, SourcedWallSnapshot)>, bool, bool) {
        let _guard = self.receipt_boundary.lock().expect("receipt boundary");
        (
            self.rx.try_iter().collect(),
            self.failed.swap(false, Ordering::AcqRel),
            self.overflow.swap(false, Ordering::AcqRel),
        )
    }
    /// Everything timestamped strictly before this watermark is in this batch
    /// (or covered by its explicit failure flags). Freeze cuts < watermark only.
    pub fn take_watermarked_batch(&self) -> (Vec<(i64, SourcedWallSnapshot)>, bool, bool, i64) {
        let _guard = self.receipt_boundary.lock().expect("receipt boundary");
        (
            self.rx.try_iter().collect(),
            self.failed.swap(false, Ordering::AcqRel),
            self.overflow.swap(false, Ordering::AcqRel),
            chrono::Utc::now().timestamp_millis(),
        )
    }
}
impl Drop for WallPoller {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
    }
}

struct NearBookObservation {
    received_at_ms: i64,
    generated_at_ms: i64,
    source_run_id: String,
    source_config_hash: String,
    book: NearBookEvidenceV1,
}

pub struct LiveWall {
    candidate: FrozenCandidate,
    output: PathBuf,
    ledger: IdempotentCsvLedger,
    pub predictions: Vec<Value>,
    history: VecDeque<LiquidityApiSnapshotV2>,
    near_book_history: VecDeque<NearBookObservation>,
    near_book_phases: BTreeMap<(i64, i64), Value>,
    phases: BTreeMap<(i64, i64), Value>,
    trade_phases: BTreeMap<(i64, i64), Value>,
    phase_rejections: BTreeMap<(i64, i64), String>,
    invalid_windows: BTreeMap<i64, String>,
    source_identity: Option<(String, String)>,
    last_history_rejection: Option<String>,
    pub rejected_late: usize,
}
impl LiveWall {
    pub(crate) fn ingest_batch(
        &mut self,
        batch: Vec<(i64, LiquidityApiSnapshotV2)>,
        failed: bool,
        overflow: bool,
        now: i64,
    ) {
        // Even a failed polling batch may contain evidence of a source restart
        // or depth gap. Inspect it before resetting the rolling cache.
        for (received, snapshot) in batch {
            self.observe_wall(snapshot, received, now);
        }
        if overflow {
            self.invalidate_window(now, "WALL_POLL_QUEUE_OVERFLOW");
        } else if failed {
            self.source_unavailable("WALL_POLL_FAILED");
        }
    }
    pub(crate) fn source_unavailable(&mut self, reason: &str) {
        // Rolling evidence must restart, but a later outage cannot erase
        // facts already observed and frozen at an earlier cutoff.
        self.history.clear();
        self.near_book_history.clear();
        self.last_history_rejection = Some(reason.into());
    }
    fn invalidate_window(&mut self, now: i64, reason: &str) {
        let start = now.div_euclid(600000) * 600000;
        self.invalid_windows
            .entry(start)
            .or_insert_with(|| reason.into());
        self.source_unavailable(reason);
    }
    pub fn model_id(&self) -> &str {
        self.candidate.identity()
    }
    pub fn model_label(&self) -> &str {
        self.candidate.label()
    }
    pub fn open(bundle: &Path, output: &Path, original: &JointOos) -> Result<Self> {
        let candidate = FrozenCandidate::load(bundle)?;
        candidate.validate_base_cutoff(original.artifact.cutoff())?;
        ensure!(
            candidate.original_sha() == original.model_sha256,
            "ORIGINAL_MODEL_IDENTITY"
        );
        std::fs::create_dir_all(output)?;
        let identity = json!({"schema_version":"joint_active_wall_oos.v1","model_sha256":candidate.identity(),"original_sha256":original.model_sha256,"actionable":false,
            "capture_policy":"preserve_frozen_wall_phases.v1","wall_evidence_policy":candidate.evidence_policy()});
        let identity_path = output.join("identity.json");
        if identity_path.exists() {
            ensure!(
                atomic_json::read::<Value>(&identity_path)? == identity,
                "PAIRED_IDENTITY_CHANGED_USE_NEW_DIRECTORY"
            );
        } else {
            atomic_json::write_pretty_durable_new(&identity_path, &identity)?;
        }
        let predictions: Vec<Value> = read_ledger(&output.join("predictions.csv"))?;
        let mut ids = BTreeSet::new();
        for row in &predictions {
            check_seal(row)?;
            let id = row["event_id"].as_str().context("PAIRED_ID")?;
            let p = original
                .predictions
                .iter()
                .find(|p| p.event_id == id)
                .context("PAIRED_ORPHAN")?;
            ensure!(
                ids.insert(id)
                    && row["model_sha256"] == candidate.identity()
                    && row["window_start_ms"] == p.window_start_ms
                    && row["target_ms"] == p.target_settlement_ms
                    && p.window_start_ms > candidate.frozen_at_ms()
                    && row["original"][0].as_f64() == Some(p.interactive_probability)
                    && row["prediction_time_ms"].as_i64().is_some_and(|t| t
                        >= p.prediction_time_ms
                        && t <= p.window_start_ms + 182000),
                "PAIRED_RECOVERY_IDENTITY"
            );
            for key in ["original", "final"] {
                let a: super::model::Probability = serde_json::from_value(row[key].clone())?;
                metrics(&[0], &[a])?;
            }
        }
        let ledger = IdempotentCsvLedger::open(
            output.join("predictions.csv"),
            "event_id,record_json",
            CsvHeaderPolicy::WriteIfMissing,
            "event_id",
        )?;
        Ok(Self {
            candidate,
            output: output.into(),
            ledger,
            predictions,
            history: VecDeque::new(),
            near_book_history: VecDeque::new(),
            near_book_phases: BTreeMap::new(),
            phases: BTreeMap::new(),
            trade_phases: BTreeMap::new(),
            phase_rejections: BTreeMap::new(),
            invalid_windows: BTreeMap::new(),
            source_identity: None,
            last_history_rejection: None,
            rejected_late: 0,
        })
    }
    pub(crate) fn observe_wall(
        &mut self,
        snapshot: LiquidityApiSnapshotV2,
        received: i64,
        now: i64,
    ) {
        let t = snapshot.generated_at.timestamp_millis();
        if received > now || t > received {
            self.source_unavailable("WALL_RECEIPT_TIME_INVALID");
            return;
        }
        let identity = (snapshot.run_id.clone(), snapshot.config_hash.clone());
        if self
            .source_identity
            .as_ref()
            .is_some_and(|old| old != &identity)
        {
            self.invalidate_window(now, "WALL_SOURCE_IDENTITY_CHANGED");
        }
        self.source_identity = Some(identity);
        if !snapshot.depth_sequence_continuous {
            self.invalidate_window(now, "WALL_DEPTH_SEQUENCE_GAP");
            return;
        }
        if now - received > 2000 {
            self.source_unavailable("WALL_RECEIPT_STALE");
            return;
        }
        if !crate::shock_candidate_oos::current_qualified_wall_snapshot_is_training_grade(
            &snapshot, t,
        ) {
            // Pending wall attribution forbids expert input, but does not erase
            // independently timestamped book quantities. Preserve them for audit.
            self.history.clear();
            self.last_history_rejection = Some("WALL_SNAPSHOT_NOT_TRAINING_GRADE".into());
            self.observe_near_book(&snapshot, received, now);
            return;
        }
        self.observe_near_book(&snapshot, received, now);
        if self
            .history
            .back()
            .is_none_or(|s| s.generated_at < snapshot.generated_at)
        {
            self.history.push_back(snapshot);
        }
        while self
            .history
            .front()
            .is_some_and(|s| s.generated_at.timestamp_millis() < now - 60000)
            || self.history.len() > 320
        {
            self.history.pop_front();
        }
    }
    fn observe_near_book(&mut self, snapshot: &LiquidityApiSnapshotV2, received: i64, now: i64) {
        let t = snapshot.generated_at.timestamp_millis();
        let Some(book) = snapshot.near_book.as_ref().filter(|book| {
            snapshot.schema_version == "liquidity_api_snapshot.v2"
                && snapshot.symbol == "BTCUSDT"
                && snapshot.warmed_up
                && snapshot.depth_sequence_continuous
                && [snapshot.depth_age_ms, snapshot.book_ticker_age_ms]
                    .into_iter()
                    .all(|age| age.is_some_and(|age| (0..=2000).contains(&age)))
                && book.schema_version == "near_book_evidence.v1"
                && book.reference_mid_price.is_finite()
                && book.reference_mid_price > 0.0
                && book.observed_at_ms <= t
                && t.saturating_sub(book.observed_at_ms) <= 2000
        }) else {
            self.near_book_history.clear();
            return;
        };
        if self
            .near_book_history
            .back()
            .is_none_or(|last| last.book.observed_at_ms < book.observed_at_ms)
        {
            self.near_book_history.push_back(NearBookObservation {
                received_at_ms: received,
                generated_at_ms: t,
                source_run_id: snapshot.run_id.clone(),
                source_config_hash: snapshot.config_hash.clone(),
                book: book.clone(),
            });
        }
        while self.near_book_history.len() > 320
            || self
                .near_book_history
                .front()
                .is_some_and(|sample| sample.book.observed_at_ms < now - 60000)
        {
            self.near_book_history.pop_front();
        }
    }
    pub fn capture(&mut self, facts: &PathStructureLiquidityFacts, now: i64) -> Result<()> {
        let start = now.div_euclid(600000) * 600000;
        self.phases.retain(|(s, _), _| *s == start);
        self.trade_phases.retain(|(s, _), _| *s == start);
        self.near_book_phases.retain(|(s, _), _| *s == start);
        self.phase_rejections.retain(|(s, _), _| *s == start);
        self.invalid_windows.retain(|s, _| *s == start);
        if start <= self.candidate.frozen_at_ms() {
            return Ok(());
        }
        for phase in [120000, 180000] {
            let cutoff = start + phase;
            if !(cutoff + 1000..=cutoff + 2000).contains(&now) {
                continue;
            }
            let v3 = self.candidate.is_v3();
            self.near_book_phases.entry((start, phase)).or_insert_with(|| {
                let eligible = self.near_book_history.iter().rev().find(|sample| {
                    sample.received_at_ms <= if v3 {cutoff} else {now} && sample.book.observed_at_ms <= cutoff && cutoff - sample.book.observed_at_ms <= 2000
                });
                match eligible {
                    Some(sample) => json!({"cutoff_ms":cutoff,"received_at_ms":sample.received_at_ms,"generated_at_ms":sample.generated_at_ms,
                        "source_run_id":sample.source_run_id,"source_config_hash":sample.source_config_hash,
                        "status":if v3 {"V3_PRE_CUTOFF_INPUT"} else {"OBSERVATION_ONLY_NOT_FROZEN_EXPERT_INPUT"},"evidence":sample.book}),
                    None => json!({"cutoff_ms":cutoff,"status":"NO_CAUSAL_NEAR_BOOK_EVIDENCE","evidence":null}),
                }
            });
            let trades = facts
                .recent_agg_trades
                .iter()
                .filter(|t| {
                    t.ts.timestamp_millis() <= cutoff
                        && t.local_received_at.timestamp_millis() <= now
                })
                .filter_map(|t| {
                    t.aggregate_trade_id.map(|id| TradeEvent {
                        aggregate_id: id,
                        time_ms: t.ts.timestamp_millis(),
                        price: t.price,
                        quantity: t.quantity,
                        buyer_maker: !t.aggressive_buy,
                    })
                })
                .collect::<Vec<_>>();
            // Freeze observed flow even if wall evidence is absent or the wall
            // window was invalidated. It is display evidence, not expert input.
            self.trade_phases
                .entry((start, phase))
                .or_insert_with(|| observed_trade_flow(&trades, cutoff));
            if v3 {
                continue;
            } // Static V3 candidates do not depend on legacy wall lifecycle qualification.
            if self.invalid_windows.contains_key(&start)
                || self.phases.contains_key(&(start, phase))
            {
                continue;
            }
            let price = facts
                .recent_agg_trades
                .iter()
                .filter(|t| {
                    t.ts.timestamp_millis() <= cutoff
                        && t.local_received_at.timestamp_millis() <= now
                })
                .max_by_key(|t| t.ts)
                .filter(|t| cutoff - t.ts.timestamp_millis() <= 3000)
                .map(|t| t.price);
            let Some(price) = price else {
                self.phase_rejections.insert(
                    (start, phase),
                    "WALL_REFERENCE_TRADE_MISSING_OR_STALE".into(),
                );
                continue;
            };
            let history = self.history.iter().cloned().collect::<Vec<_>>();
            if let Some(frame) =
                build_current_qualified_wall_frame(&history, &trades, cutoff, price)
            {
                if !frame.quality_reasons.is_empty() {
                    self.phase_rejections
                        .insert((start, phase), frame.quality_reasons.join(","));
                    continue;
                }
                self.phase_rejections.remove(&(start, phase));
                self.phases.insert((start,phase),json!({"schema_version":"shock_candidate_future_oos.v3","window_start_ms":start,
                    "phase_ms":phase,"cutoff_ms":cutoff,"observed_at_ms":now,"entry_price":price,"dynamic_wall":frame}));
            } else {
                self.phase_rejections.insert(
                    (start, phase),
                    format!(
                        "WALL_CAUSAL_FRAME_UNAVAILABLE:{}",
                        self.last_history_rejection
                            .as_deref()
                            .unwrap_or("NO_ELIGIBLE_SNAPSHOT")
                    ),
                );
            }
        }
        Ok(())
    }
    fn v3_features(&self, p: &Prediction, original: &JointOos) -> Result<(Vec<String>, Vec<f64>)> {
        if let Some(reason) = self.invalid_windows.get(&p.window_start_ms) {
            anyhow::bail!("{reason}");
        }
        let phases = [120000, 180000].map(|phase| -> Result<LiveCandidatePhase> {
            Ok(serde_json::from_value(
                self.near_book_phases
                    .get(&(p.window_start_ms, phase))
                    .context("MISSING_V3_WALL_PHASE")?
                    .clone(),
            )?)
        });
        let [a, b] = phases;
        let (a, b) = (a?, b?);
        let features = &p.phases.first().context("PATH_PHASE120")?.features;
        let mut path120 = vec![];
        for side in ["up", "down"] {
            let head = original
                .artifact
                .path
                .heads
                .iter()
                .find(|h| h.phase == 120 && h.side == side)
                .context("PATH_HEAD")?;
            let q = if head.models.is_empty() {
                head.constants
            } else {
                [
                    head.models[0].predict(features)?,
                    head.models[1].predict(features)?,
                    head.models[2].predict(features)?,
                ]
            };
            path120.extend(project_non_crossing_quantiles(q.map(|v| v.max(0.))));
        }
        let input = JointInput {
            window_start_ms: p.window_start_ms,
            target_ms: p.target_settlement_ms,
            original_probability: p.interactive_probability,
            p2: p.p2,
            p3: p.p3,
            path_phase120: path120
                .try_into()
                .map_err(|_| anyhow::anyhow!("PATH120_SHAPE"))?,
            path: p
                .path_features
                .clone()
                .try_into()
                .map_err(|_| anyhow::anyhow!("PATH180_SHAPE"))?,
        };
        let vector =
            project_live(&input, Some([&a, &b]))?.context("NO_V3_CANDIDATE_AT_PHASE180")?;
        Ok((vector.names, vector.values))
    }
    pub fn record(
        &mut self,
        p: &Prediction,
        original: &JointOos,
        clock: fn() -> i64,
    ) -> Result<()> {
        if self.ledger.contains(&p.event_id) {
            return Ok(());
        }
        if p.window_start_ms <= self.candidate.frozen_at_ms() {
            return Ok(());
        }
        let frame = self
            .phases
            .get(&(p.window_start_ms, 180000))
            .cloned()
            .unwrap_or(Value::Null);
        let input = if self.candidate.is_v3() {
            self.v3_features(p, original)
        } else {
            (|| -> Result<(Vec<String>, Vec<f64>)> {
                if let Some(reason) = self.invalid_windows.get(&p.window_start_ms) {
                    anyhow::bail!("{reason}");
                }
                let mut phases = vec![];
                for (i, phase) in [120000, 180000].into_iter().enumerate() {
                    let o = self
                        .phases
                        .get(&(p.window_start_ms, phase))
                        .context("MISSING_WALL_PHASE")?;
                    let s = &p.phases[i];
                    let expected = p.strike_price * (1. + s.features[0] / 10000.);
                    ensure!(
                        trading_core::event_contract::same_contract_price(
                            expected,
                            o["entry_price"].as_f64().context("PRICE")?
                        ),
                        "WALL_PRICE_JOIN"
                    );
                    let path = if i == 1 {
                        p.path_features.clone()
                    } else {
                        let mut values = vec![];
                        for side in ["up", "down"] {
                            let head = original
                                .artifact
                                .path
                                .heads
                                .iter()
                                .find(|h| h.phase == 120 && h.side == side)
                                .context("PATH_HEAD")?;
                            let q = if head.models.is_empty() {
                                head.constants
                            } else {
                                [
                                    head.models[0].predict(&s.features)?,
                                    head.models[1].predict(&s.features)?,
                                    head.models[2].predict(&s.features)?,
                                ]
                            };
                            values.extend(project_non_crossing_quantiles(q.map(|v| v.max(0.))));
                        }
                        values
                    };
                    phases.push(json!({"phase":phase/1000,"direction":if i==0{vec![p.p2]}else{vec![p.p2,p.p3]},"path":path,"wall":current_wall_measurements(&o["dynamic_wall"])?}));
                }
                project_wall_online(&json!(phases))
            })()
        };
        let decision = clock();
        if decision > p.window_start_ms + 182000 {
            self.rejected_late += 1;
            tracing::warn!(
                event_code = "joint.wall.rejected",
                window_id = p.window_start_ms,
                "candidate missed deadline; no backfill"
            );
            return Ok(());
        }
        let available = decision;
        let mut row = self.candidate.predict(
            p.window_start_ms,
            decision,
            p.interactive_probability,
            &p.model_sha256,
            &frame,
            input
                .as_ref()
                .ok()
                .map(|(n, v)| (n.as_slice(), v.as_slice(), available)),
        )?;
        row["event_id"] = json!(p.event_id);
        row["session_id"] = json!(p.session_id);
        row["run_id"] = json!(p.run_id);
        row["source_event_id"] = json!(p.source_event_id);
        row["wall_evidence_policy"] = json!(self.candidate.evidence_policy());
        row["wall_phases"] = json!([
            self.phases.get(&(p.window_start_ms, 120000)),
            self.phases.get(&(p.window_start_ms, 180000))
        ]);
        row["trade_phases"] = json!([
            self.trade_phases.get(&(p.window_start_ms, 120000)),
            self.trade_phases.get(&(p.window_start_ms, 180000))
        ]);
        row["near_book_phases"] = json!([
            self.near_book_phases.get(&(p.window_start_ms, 120000)),
            self.near_book_phases.get(&(p.window_start_ms, 180000))
        ]);
        row["candidate_input_audit"] = json!({
            "schema_version":"candidate_input_audit.v1","policy_version":CANDIDATE_POLICY_V3,
            "used_by_frozen_expert":false,"expert_input_policy":"legacy_wall_lifecycle_compatibility",
            "counting":"single levels and bands overlap; neither is an independent sample count",
            "phases":([120000,180000].map(|phase| candidate_phase_audit(self.near_book_phases.get(&(p.window_start_ms,phase)))))
        });
        if self.candidate.is_v3() {
            let used = expert_used(&row);
            row["candidate_input_audit"]["used_by_frozen_expert"] = json!(used);
            row["candidate_input_audit"]["expert_input_policy"] =
                json!(self.candidate.evidence_policy());
            for phase in 0..2 {
                if used {
                    row["candidate_input_audit"]["phases"][phase]["status"] = json!("USED_BY_V3");
                }
            }
            row["v3_feature_vector"] = input.as_ref().ok().map(|(names,values)|json!({"protocol":FEATURE_PROTOCOL,"names":names,"values":values})).unwrap_or(Value::Null);
            row["evidence_provenance"] =
                json!("live_consumer_http_receipts_not_historical_reconstruction");
        }
        row["input_rejection"] = json!(input.err().map(|e| e.to_string()));
        row["wall_input_audit"] = json!({
            "schema_version":"wall_input_audit.v1",
            "expert_used":expert_used(&row),
            "route":row["route"],"input_rejection":row["input_rejection"],
            "near_book_used_by_expert":false,
            "near_book_policy":"observation only; requires a separately trained/versioned expert",
            "phases":([120000,180000].map(|phase| {
                let wall = self.phases.get(&(p.window_start_ms,phase));
                json!({"phase_ms":phase,"captured":wall.is_some(),
                    "bid_qualified_count":wall.map(|v| &v["dynamic_wall"]["bid"]["visible_wall_count"]),
                    "ask_qualified_count":wall.map(|v| &v["dynamic_wall"]["ask"]["visible_wall_count"])})
            }))
        });
        if self.candidate.is_v3() {
            row["wall_input_audit"]["near_book_used_by_expert"] = json!(expert_used(&row));
            row["wall_input_audit"]["near_book_policy"] = json!(self.candidate.evidence_policy());
        }
        row["wall_capture_diagnostics"] = json!({
            "policy": "preserve_frozen_wall_phases.v1",
            "window_invalidation": self.invalid_windows.get(&p.window_start_ms),
            "phases": ([120000,180000].map(|phase| json!({
                "phase_ms":phase,
                "captured":self.phases.contains_key(&(p.window_start_ms,phase)),
                "reason":if self.phases.contains_key(&(p.window_start_ms,phase)) {None} else {
                    Some(self.phase_rejections.get(&(p.window_start_ms,phase)).map(String::as_str).unwrap_or("WALL_CAPTURE_DEADLINE_MISSED_OR_NO_INPUT"))
                }
            })))
        });
        if self.candidate.is_v3() {
            let phases = [120000, 180000].map(|phase| {
                let sample = self.near_book_phases.get(&(p.window_start_ms, phase));
                let captured = sample.is_some_and(|p| p["evidence"].is_object());
                json!({"phase_ms":phase,"captured":captured,
                    "received_at_ms":sample.map(|p| &p["received_at_ms"]),
                    "reason":if captured {Value::Null} else {json!("NO_PRE_CUTOFF_V3_EVIDENCE")}})
            });
            row["wall_capture_diagnostics"]["policy"] = json!(self.candidate.evidence_policy());
            row["wall_capture_diagnostics"]["phases"] = json!(phases);
            row["wall_input_audit"]["phases"] = json!(phases);
        }
        if !row["input_rejection"].is_null() {
            tracing::warn!(event_code="joint.wall.input_rejected", window_id=p.window_start_ms,
                reason=%row["input_rejection"], diagnostics=%row["wall_capture_diagnostics"],
                "wall enhancement unavailable; frozen evidence retained");
        }
        row["decision"] = super::live_wall_display::decision_metadata(&row);
        let completed = clock();
        if completed > p.window_start_ms + 182000 {
            self.rejected_late += 1;
            return Ok(());
        }
        row["prediction_time_ms"] = json!(completed);
        seal(&mut row)?;
        if durable_append(
            &mut self.ledger,
            &self.output.join("predictions.csv"),
            &p.event_id,
            &row,
        )? {
            tracing::info!(event_code="joint.wall.prediction_frozen",model_sha256=%self.model_id(),
                event_id=%p.event_id,window_id=p.window_start_ms,route=%row["route"],
                feature_protocol=%row["feature_protocol"],"paired research prediction persisted");
            self.predictions.push(row);
        }
        Ok(())
    }
    pub fn report(&self, original: &JointOos) -> Result<Value> {
        let mut r = score(&self.predictions, &original.settlements)?;
        r["model_sha256"] = json!(self.candidate.identity());
        r["model_label"] = json!(self.candidate.label());
        r["original_without_candidate"] = json!(original
            .predictions
            .iter()
            .filter(|p| p.window_start_ms > self.candidate.frozen_at_ms()
                && !self.predictions.iter().any(|r| r["event_id"] == p.event_id))
            .count());
        r["rejected_late_this_run"] = json!(self.rejected_late);
        let mut routes = BTreeMap::<String, usize>::new();
        let mut rejections = BTreeMap::<String, usize>::new();
        for row in &self.predictions {
            *routes
                .entry(row["route"].as_str().unwrap_or("UNKNOWN").into())
                .or_default() += 1;
            if let Some(reason) = row["input_rejection"].as_str() {
                *rejections.entry(reason.into()).or_default() += 1;
            }
        }
        r["wall_routes"] = json!(routes);
        r["wall_input_rejections"] = json!(rejections);
        r["near_book_paired_observations"] = json!(self
            .predictions
            .iter()
            .filter(|row| {
                row["near_book_phases"].as_array().is_some_and(|phases| {
                    phases.len() == 2 && phases.iter().all(|p| p["evidence"].is_object())
                })
            })
            .count());
        r["schema_version"] = json!("joint_active_wall_oos.v1");
        r["future_oos"] = json!(true);
        r["actionable"] = json!(false);
        atomic_json::write_pretty(&self.output.join("report.json"), &r)?;
        Ok(r)
    }
}
pub(crate) fn score(rows: &[Value], settlements: &[Settlement]) -> Result<Value> {
    let mut y = vec![];
    let mut original = vec![];
    let mut final_p = vec![];
    let mut wy = vec![];
    let mut wo = vec![];
    let mut wf = vec![];
    let (mut pending, mut flat, mut unavailable, mut repaired, mut harmed) = (0, 0, 0, 0, 0);
    for row in rows {
        let Some(s) = settlements.iter().find(|s| row["event_id"] == s.event_id) else {
            pending += 1;
            continue;
        };
        if s.flat {
            flat += 1;
            continue;
        }
        let Some(up) = s.settled_up else {
            unavailable += 1;
            continue;
        };
        let label = usize::from(!up);
        let a: super::model::Probability = serde_json::from_value(row["original"].clone())?;
        let b: super::model::Probability = serde_json::from_value(row["final"].clone())?;
        let correct = |p: super::model::Probability| usize::from(p[1] > p[0]) == label;
        repaired += usize::from(!correct(a) && correct(b));
        harmed += usize::from(correct(a) && !correct(b));
        y.push(label);
        original.push(a);
        final_p.push(b);
        if expert_used(row) {
            wy.push(label);
            wo.push(a);
            wf.push(b);
        }
    }
    let metric = |labels: &[usize], p: &[super::model::Probability]| {
        if labels.is_empty() {
            Ok(Value::Null)
        } else {
            metrics(labels, p)
        }
    };
    Ok(
        json!({"predictions":rows.len(),"scored":y.len(),"pending":pending,"flat":flat,"unavailable":unavailable,
        "original":metric(&y,&original)?,"final":metric(&y,&final_p)?,"wall_scored":wy.len(),"wall_original":metric(&wy,&wo)?,"wall_final":metric(&wy,&wf)?,
        "repaired":repaired,"harmed":harmed,"flat_policy":"excluded from paired nonflat scores; counted separately"}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn observed_trade_flow_is_causal_and_uses_aggressor_not_passive_side() {
        let trade = |id, time_ms, quantity, buyer_maker| TradeEvent {
            aggregate_id: id,
            time_ms,
            price: 100.,
            quantity,
            buyer_maker,
        };
        let flow = observed_trade_flow(
            &[
                trade(1, 5000, 100., false), // excluded left endpoint
                trade(2, 5001, 1.04, false),
                trade(3, 10000, 0.087, true),
                trade(4, 10001, 200., false), // future
            ],
            10000,
        );
        assert_eq!(flow["observed_trade_count"], 2);
        assert_eq!(flow["aggressive_buy_quantity"], 1.04);
        assert_eq!(flow["aggressive_sell_quantity"], 0.087);
        assert_eq!(observed_trade_flow(&[], 10000)["observed_trade_count"], 0);
        assert!(
            observed_trade_flow(&[trade(1, 9999, f64::NAN, false)], 10000)
                ["aggressive_buy_quantity"]
                .is_null()
        );
    }
    #[test]
    fn v3_candidate_payload_cannot_be_projected_as_legacy_wall_input() {
        let candidate = json!({"schema_version":"liquidity_candidate_evidence.v3",
            "policy_version":"absolute_or_local_with_adjacent_bands.v3","bid":null,"ask":null});
        assert!(
            current_wall_measurements(&candidate).is_err(),
            "unknown schemas must not become trained null-side features"
        );
    }

    #[test]
    fn historical_only_side_cannot_supply_current_expert_features() {
        let side = json!({"visible_wall_count":0,"current_distance_bps":0.01,"peak_notional_usdt":1000.,
            "cancellation_ratio":0.5,"execution_ratio":0.,"refill_ratio":0.,"quantity_change_ratio":0.,
            "approach_bps":0.,"relative_distance_change_bps":0.,"confirmed_wall_count":0,"absorbing_wall_count":0,
            "refill_latency_upper_bound_ms":null});
        let mut active = side.clone();
        active["visible_wall_count"] = json!(1);
        for name in ["bid", "ask"] {
            let other = if name == "bid" { "ask" } else { "bid" };
            let mut wall = json!({name:side.clone(),other:active.clone()});
            assert_eq!(
                current_wall_measurements(&wall).unwrap_err().to_string(),
                format!("WALL_SIDE_NOT_CURRENT:{name}")
            );
            wall[name]
                .as_object_mut()
                .unwrap()
                .remove("visible_wall_count");
            assert!(current_wall_measurements(&wall).is_err());
        }
        for wall in [
            json!({"bid":null,"ask":active.clone()}),
            json!({"bid":active.clone(),"ask":active}),
        ] {
            let projected = current_wall_measurements(&wall).unwrap();
            let expected = super::super::hybrid::wall_measurements(&wall).unwrap();
            assert!(
                projected
                    .iter()
                    .zip(expected)
                    .all(|(a, b)| a.to_bits() == b.to_bits()),
                "admitted inputs must preserve the frozen encoding exactly"
            );
        }
    }
    #[test]
    fn wall_poll_worker_stops_on_drop_even_when_source_unavailable() {
        let start = std::time::Instant::now();
        let worker = WallPoller::start("invalid-url-no-network").unwrap();
        std::thread::sleep(Duration::from_millis(20));
        drop(worker);
        assert!(start.elapsed() < Duration::from_secs(3));
    }
    #[test]
    fn watermarked_drain_cannot_overtake_an_in_progress_publication() {
        let (_tx, rx) = mpsc::sync_channel(8);
        let boundary = Arc::new(Mutex::new(()));
        let failed = Arc::new(AtomicBool::new(false));
        let poller = WallPoller {
            rx,
            failed: failed.clone(),
            overflow: Arc::new(AtomicBool::new(false)),
            stop: Arc::new(AtomicBool::new(false)),
            worker: None,
            receipt_boundary: boundary.clone(),
        };
        let (ready_tx, ready_rx) = mpsc::channel();
        let worker = thread::spawn(move || {
            let _guard = boundary.lock().unwrap();
            ready_tx.send(()).unwrap();
            thread::sleep(Duration::from_millis(50));
            failed.store(true, Ordering::Release);
        });
        ready_rx.recv_timeout(Duration::from_secs(1)).unwrap();
        let (_, failed, _, watermark) = poller.take_watermarked_batch();
        assert!(
            failed,
            "atomic drain must include publication already inside receipt boundary"
        );
        assert!(watermark > 0);
        worker.join().unwrap();
    }
    #[test]
    fn record_seal_detects_changed_probability() {
        let mut row = serde_json::json!({"event_id":"a","final":[0.7,0.3,0.]});
        seal(&mut row).unwrap();
        assert!(check_seal(&row).is_ok());
        row["final"][0] = serde_json::json!(0.6);
        assert!(check_seal(&row).is_err());
    }
    #[test]
    fn empty_report_has_no_invented_metrics() {
        let report = score(&[], &[]).unwrap();
        assert_eq!(report["scored"], 0);
        assert!(report["final"].is_null());
    }
}
