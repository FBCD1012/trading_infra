//! Prospective paired sidecar: never fits, backfills or changes original OOS.
use super::{
    features::project_wall_online, frozen_wall::FrozenWall, hybrid::wall_measurements,
    runner::metrics,
};
use crate::{
    fixed_joint_oos::{JointOos, Prediction, Settlement, durable_append, read_ledger},
    shock_candidate_oos::build_dynamic_wall_frame,
    shock_response::TradeEvent,
    ten_minute_path_risk_v2::project_non_crossing_quantiles,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};
use trading_core::liquidity_wall_v2::LiquidityApiSnapshotV2;
use trading_infra::{
    liquidity_wall_v2_client::LiquidityWallV2Client,
    path_structure_sources::PathStructureLiquidityFacts,
    storage::{
        atomic_json,
        managed_csv::{CsvHeaderPolicy, IdempotentCsvLedger},
    },
};

fn seal(row: &mut Value) -> Result<()> {
    row.as_object_mut().context("ROW")?.remove("record_sha256");
    row["record_sha256"] = json!(format!("{:x}", Sha256::digest(serde_json::to_vec(row)?)));
    Ok(())
}
fn check_seal(row: &Value) -> Result<()> {
    let mut copy = row.clone();
    seal(&mut copy)?;
    ensure!(&copy == row, "PAIRED_RECORD_CHECKSUM");
    Ok(())
}

pub struct WallPoller {
    rx: mpsc::Receiver<(i64, LiquidityApiSnapshotV2)>,
    failed: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}
impl WallPoller {
    pub fn start(url: &str) -> Result<Self> {
        let client = LiquidityWallV2Client::new(url, Duration::from_millis(300))?;
        let (tx, rx) = mpsc::sync_channel(8);
        let failed = Arc::new(AtomicBool::new(false));
        let f = failed.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let s = stop.clone();
        let worker=thread::Builder::new().name("joint-wall-source".into()).spawn(move|| {
            while !s.load(Ordering::Relaxed) {
                match client.fetch_snapshot() {
                    Ok(snapshot)=> {if tx.try_send((chrono::Utc::now().timestamp_millis(),snapshot)).is_err(){f.store(true,Ordering::Release);}},
                    Err(e)=> { f.store(true,Ordering::Release);tracing::debug!(error_chain=%e,"Wall sidecar unavailable; original remains eligible"); }
                }
                thread::sleep(Duration::from_millis(200));
            }
        })?;
        Ok(Self {
            rx,
            failed,
            stop,
            worker: Some(worker),
        })
    }
    pub fn drain(&self, recorder: &mut LiveWall, now: i64) {
        let batch = self.rx.try_iter().collect::<Vec<_>>();
        if self.failed.swap(false, Ordering::AcqRel) {
            recorder.history.clear();
            recorder.phases.clear();
            return;
        }
        for (received, snapshot) in batch {
            recorder.observe_wall(snapshot, received, now);
        }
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

pub struct LiveWall {
    candidate: FrozenWall,
    output: PathBuf,
    ledger: IdempotentCsvLedger,
    pub predictions: Vec<Value>,
    history: VecDeque<LiquidityApiSnapshotV2>,
    phases: BTreeMap<(i64, i64), Value>,
    pub rejected_late: usize,
}
impl LiveWall {
    pub fn model_id(&self) -> &str {
        &self.candidate.identity
    }
    pub fn open(bundle: &Path, output: &Path, original: &JointOos) -> Result<Self> {
        let candidate = FrozenWall::load(bundle)?;
        ensure!(
            candidate.original_sha() == original.model_sha256,
            "ORIGINAL_MODEL_IDENTITY"
        );
        std::fs::create_dir_all(output)?;
        let identity = json!({"schema_version":"joint_active_wall_oos.v1","model_sha256":candidate.identity,"original_sha256":original.model_sha256,"actionable":false});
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
                    && row["model_sha256"] == candidate.identity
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
            phases: BTreeMap::new(),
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
        if received > now
            || t > received
            || now - received > 2000
            || !crate::shock_candidate_oos::wall_snapshot_is_training_grade(&snapshot, t)
        {
            self.history.clear();
            self.phases.clear();
            return;
        }
        if self
            .history
            .back()
            .is_some_and(|s| s.run_id != snapshot.run_id || s.config_hash != snapshot.config_hash)
        {
            self.history.clear();
            self.phases.clear();
        }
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
    pub fn capture(&mut self, facts: &PathStructureLiquidityFacts, now: i64) -> Result<()> {
        let start = now.div_euclid(600000) * 600000;
        self.phases.retain(|(s, _), _| *s == start);
        if start <= self.candidate.frozen_at_ms() {
            return Ok(());
        }
        for phase in [120000, 180000] {
            let cutoff = start + phase;
            if !(cutoff + 1000..=cutoff + 2000).contains(&now)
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
            let Some(price) = price else { continue };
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
            let history = self.history.iter().cloned().collect::<Vec<_>>();
            if let Some(frame) = build_dynamic_wall_frame(&history, &trades, cutoff, price) {
                if !frame.quality_reasons.is_empty() {
                    continue;
                }
                self.phases.insert((start,phase),json!({"schema_version":"shock_candidate_future_oos.v3","window_start_ms":start,
                    "phase_ms":phase,"cutoff_ms":cutoff,"observed_at_ms":now,"entry_price":price,"dynamic_wall":frame}));
            }
        }
        Ok(())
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
        let input = (|| -> Result<(Vec<String>, Vec<f64>)> {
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
                phases.push(json!({"phase":phase/1000,"direction":if i==0{vec![p.p2]}else{vec![p.p2,p.p3]},"path":path,"wall":wall_measurements(&o["dynamic_wall"])?}));
            }
            project_wall_online(&json!(phases))
        })();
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
        row["wall_phases"] = json!([
            self.phases.get(&(p.window_start_ms, 120000)),
            self.phases.get(&(p.window_start_ms, 180000))
        ]);
        row["input_rejection"] = json!(input.err().map(|e| e.to_string()));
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
            self.predictions.push(row);
        }
        Ok(())
    }
    pub fn report(&self, original: &JointOos) -> Result<Value> {
        let mut r = score(&self.predictions, &original.settlements)?;
        r["model_sha256"] = json!(self.candidate.identity);
        r["original_without_candidate"] = json!(
            original
                .predictions
                .iter()
                .filter(|p| p.window_start_ms > self.candidate.frozen_at_ms()
                    && !self.predictions.iter().any(|r| r["event_id"] == p.event_id))
                .count()
        );
        r["rejected_late_this_run"] = json!(self.rejected_late);
        r["schema_version"] = json!("joint_active_wall_oos.v1");
        r["future_oos"] = json!(true);
        r["actionable"] = json!(false);
        atomic_json::write_pretty(&self.output.join("report.json"), &r)?;
        Ok(r)
    }
}
fn score(rows: &[Value], settlements: &[Settlement]) -> Result<Value> {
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
        if row["route"] == "ACTIVE_WALL_EXPERT" {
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
    fn wall_poll_worker_stops_on_drop_even_when_source_unavailable() {
        let start = std::time::Instant::now();
        let worker = WallPoller::start("invalid-url-no-network").unwrap();
        std::thread::sleep(Duration::from_millis(20));
        drop(worker);
        assert!(start.elapsed() < Duration::from_secs(3));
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
