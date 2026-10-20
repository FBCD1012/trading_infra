use super::super::collection;
use super::{FrozenState, PROTOCOL, prospective, source_ready};
use crate::{
    descriptive_market_state::{DescriptiveMarketStateV1, derive as derive_market_state},
    fixed_joint_oos::{Prediction, Settlement},
    joint_microstructure_rebuild::live_wall::{check_seal, seal},
    observable_depth_training::{Prediction as MetricRow, summarize},
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};
use trading_core::microstructure_evidence::{ComponentAvailabilityV1, MicrostructureEvidenceV1};
use trading_infra::{
    process_lock::AdvisoryFileLock,
    storage::{
        atomic_file::{Durability, WritePolicy, write_bytes},
        atomic_json,
    },
};

fn unavailable_reason<T>(
    component: &trading_core::microstructure_evidence::EvidenceComponentV1<T>,
) -> Option<&str> {
    match &component.availability {
        ComponentAvailabilityV1::Available => None,
        ComponentAvailabilityV1::Unavailable { reason } => Some(reason),
    }
}

fn evidence_blocker(as_of_ms: i64, reason: &str) -> Value {
    json!({"status":"BLOCKED","as_of_ms":as_of_ms,"reason":reason,
        "probability_changed":false,"actionable":false})
}

/// Read-only join of an exact sidecar record. Missing output is a display
/// blocker, while malformed or conflicting persisted evidence fails closed.
pub fn load_persisted_evidence_state(root: &Path, as_of_ms: i64) -> Result<Value> {
    ensure!(as_of_ms > 0, "STATE_EVIDENCE_AS_OF_CLOCK");
    let record = root.join("records").join(as_of_ms.to_string());
    if !record.is_dir() {
        return Ok(evidence_blocker(
            as_of_ms,
            "CANONICAL_EVIDENCE_NOT_PERSISTED",
        ));
    }
    let evidence_bytes = fs::read(record.join("evidence.json"))?;
    let state_bytes = fs::read(record.join("state.json"))?;
    let manifest: Value = serde_json::from_slice(&fs::read(record.join("manifest.json"))?)?;
    let evidence: MicrostructureEvidenceV1 = serde_json::from_slice(&evidence_bytes)?;
    let state: DescriptiveMarketStateV1 = serde_json::from_slice(&state_bytes)?;
    evidence.validate()?;
    ensure!(
        evidence.symbol == "BTCUSDT"
            && evidence.as_of_ms == as_of_ms
            && state == derive_market_state(&evidence)?
            && state.evidence_identity_sha256 == evidence.identity_sha256
            && manifest["as_of_ms"] == as_of_ms
            && manifest["evidence_identity_sha256"] == evidence.identity_sha256
            && manifest["files_sha256"]["evidence.json"]
                == format!("{:x}", Sha256::digest(&evidence_bytes))
            && manifest["files_sha256"]["state.json"]
                == format!("{:x}", Sha256::digest(&state_bytes)),
        "STATE_EVIDENCE_RECORD_INVALID"
    );
    Ok(json!({
        "status":"READY",
        "as_of_ms":as_of_ms,
        "evidence_identity_sha256":evidence.identity_sha256,
        "state":state,
        "rejections":{
            "depth":unavailable_reason(&evidence.depth),
            "wall":unavailable_reason(&evidence.wall),
            "regime":unavailable_reason(&evidence.regime)
        },
        "probability_changed":false,
        "actionable":false
    }))
}

fn save(path: &Path, mut value: Value) -> Result<Value> {
    seal(&mut value)?;
    write_bytes(
        path,
        &atomic_json::pretty_bytes(&value)?,
        WritePolicy::RejectExisting,
        Durability::FileAndParentSync,
    )?;
    Ok(value)
}
fn read(path: &Path) -> Result<Value> {
    let v = atomic_json::read(path)?;
    check_seal(&v)?;
    Ok(v)
}
fn records(dir: &Path) -> Result<BTreeMap<i64, Value>> {
    let mut result = BTreeMap::new();
    if dir.exists() {
        for entry in fs::read_dir(dir)? {
            let p = entry?.path();
            if p.extension().is_none_or(|x| x != "json") {
                continue;
            }
            let start = p
                .file_stem()
                .and_then(|x| x.to_str())
                .context("STATE_OOS_RECORD_NAME")?
                .parse::<i64>()?;
            ensure!(start > 0 && start % 600000 == 0, "STATE_OOS_RECORD_CLOCK");
            result.insert(start, read(&p)?);
        }
    }
    Ok(result)
}

pub struct LiveOos {
    _lock: AdvisoryFileLock,
    frozen: FrozenState,
    source: PathBuf,
    output: PathBuf,
    evidence_root: Option<PathBuf>,
    binary: String,
    pub started: i64,
    pub next: i64,
    last_clock: i64,
    pub source_error: Option<String>,
    source_report: Value,
    source_baseline: Value,
    pub unhealthy_since: Option<i64>,
    predictions: BTreeMap<i64, Value>,
    settlements: BTreeMap<i64, Value>,
    skips: BTreeMap<i64, Value>,
    incomplete: usize,
}
impl LiveOos {
    pub fn open(
        model: &Path,
        source: &Path,
        output: &Path,
        binary: &str,
        clock: impl Fn() -> i64,
    ) -> Result<Self> {
        Self::open_with_evidence(model, source, output, None, binary, clock)
    }

    pub fn open_with_evidence(
        model: &Path,
        source: &Path,
        output: &Path,
        evidence_root: Option<&Path>,
        binary: &str,
        clock: impl Fn() -> i64,
    ) -> Result<Self> {
        let started = clock();
        let frozen = FrozenState::load(model)?;
        ensure!(
            started > frozen.model.selected_through_ms,
            "STATE_OOS_FUTURE_MODEL"
        );
        let source = fs::canonicalize(source)?;
        let source_report: Value = atomic_json::read(&source.join("report.json"))?;
        let checked = clock();
        ensure!(checked >= started, "STATE_OOS_LOCAL_CLOCK_REGRESSED");
        source_ready(&source_report, checked)?;
        let source_identity: Value = atomic_json::read(&source.join("identity.json"))?;
        ensure!(
            source_identity["schema_version"] == "continuous_depth_collection.v2"
                && source_identity["feature_protocol"] == frozen.model.feature_protocol
                && source_identity["symbol"] == "BTCUSDT"
                && source_identity["actionable"] == false
                && source_identity["phase_offsets_ms"] == json!([0, 120000, 180000])
                && source_identity["settlement_offset_ms"] == 600000,
            "STATE_OOS_SOURCE_IDENTITY"
        );
        fs::create_dir_all(output)?;
        let output = fs::canonicalize(output)?;
        ensure!(
            !output.starts_with(&source) && !source.starts_with(&output),
            "STATE_OOS_SEPARATE_DIRECTORY_REQUIRED"
        );
        let lock = AdvisoryFileLock::acquire(
            &output.join("runtime.lock"),
            "state gate OOS already running",
        )?;
        let identity = json!({"schema_version":PROTOCOL,"model_sha256":super::input::MODEL_SHA,
            "producer_sha256":super::input::PRODUCER_SHA,"source":source,"source_identity":source_identity,
            "binary_sha256":binary,"target":"T0+600s;not_entry_plus_600s","actionable":false,
            "decision_policy":super::decision::policy()});
        let manifest = output.join("identity.json");
        let first_started = if manifest.exists() {
            let old = read(&manifest)?;
            ensure!(
                old["identity"] == identity,
                "STATE_OOS_IDENTITY_CHANGED_USE_NEW_DIRECTORY"
            );
            let first = old["frozen_at_ms"]
                .as_i64()
                .context("STATE_OOS_FREEZE_CLOCK")?;
            ensure!(
                first <= started && first > frozen.model.selected_through_ms,
                "STATE_OOS_RESTART_CLOCK"
            );
            first
        } else {
            save(
                &manifest,
                json!({"identity":identity,"frozen_at_ms":started}),
            )?;
            started
        };
        for (name, bytes) in &frozen.files {
            let path = output.join("frozen").join(name);
            if path.exists() {
                ensure!(fs::read(&path)? == *bytes, "STATE_OOS_FROZEN_COPY_CHANGED");
            } else {
                write_bytes(
                    &path,
                    bytes,
                    WritePolicy::RejectExisting,
                    Durability::FileAndParentSync,
                )?;
            }
        }
        let mut predictions = BTreeMap::new();
        let mut incomplete = 0;
        let all = records(&output.join("predictions"))?;
        let receipts = records(&output.join("commits"))?;
        for (start, r) in &all {
            ensure!(
                r["window_start_ms"] == *start && r["binary_sha256"] == binary,
                "STATE_OOS_RECORD_IDENTITY"
            );
            let e: BTreeMap<String, Value> = serde_json::from_value(r["evidence"].clone())?;
            let process = r["process_started_ms"]
                .as_i64()
                .context("STATE_OOS_PROCESS_CLOCK")?;
            ensure!(
                process >= first_started && *start > first_started,
                "STATE_OOS_BACKFILL"
            );
            let mut expected = frozen.infer(
                &e,
                process,
                *start,
                r["decision_at_ms"]
                    .as_i64()
                    .context("STATE_OOS_DECISION_CLOCK")?,
            )?;
            expected["binary_sha256"] = json!(binary);
            seal(&mut expected)?;
            ensure!(&expected == r, "STATE_OOS_REPLAY_MISMATCH");
            if let Some(c) = receipts.get(start) {
                ensure!(
                    c["prediction_sha256"] == r["record_sha256"] && c["window_start_ms"] == *start,
                    "STATE_OOS_COMMIT_IDENTITY"
                );
                let time = c["durable_at_ms"]
                    .as_i64()
                    .context("STATE_OOS_DURABLE_CLOCK")?;
                ensure!(
                    time >= r["decision_at_ms"].as_i64().unwrap(),
                    "STATE_OOS_DURABLE_BEFORE_DECISION"
                );
                ensure!(
                    c["admitted"] == (time <= start + 182000),
                    "STATE_OOS_COMMIT_ADMISSION"
                );
                if c["admitted"] == true {
                    predictions.insert(*start, r.clone());
                } else {
                    incomplete += 1;
                }
            } else {
                incomplete += 1;
            }
        }
        ensure!(
            receipts.keys().all(|s| all.contains_key(s)),
            "STATE_OOS_ORPHAN_COMMIT"
        );
        let settlements = records(&output.join("settlements"))?;
        for (start, row) in &settlements {
            let p = predictions
                .get(start)
                .context("STATE_OOS_ORPHAN_SETTLEMENT")?;
            let expected = settlement_row(
                p,
                &row["source_record"],
                row["observed_at_ms"]
                    .as_i64()
                    .context("STATE_OOS_SETTLEMENT_CLOCK")?,
            )?;
            let mut expected = expected;
            seal(&mut expected)?;
            ensure!(&expected == row, "STATE_OOS_SETTLEMENT_REPLAY");
        }
        let skips = records(&output.join("skips"))?;
        Ok(Self {
            _lock: lock,
            frozen,
            source,
            output,
            evidence_root: evidence_root.map(Path::to_path_buf),
            binary: binary.into(),
            started,
            next: (started / 600000 + 1) * 600000,
            last_clock: started,
            source_error: None,
            source_baseline: source_report.clone(),
            source_report,
            unhealthy_since: None,
            predictions,
            settlements,
            skips,
            incomplete,
        })
    }
    fn path(&self, kind: &str, start: i64) -> PathBuf {
        self.output.join(kind).join(format!("{start}.json"))
    }
    fn skip(&mut self, start: i64, now: i64, reason: &str) -> Result<Value> {
        ensure!(now > start + 182000, "STATE_OOS_SKIP_BEFORE_DEADLINE");
        let next = (((now - 182001) / 600000 + 1) * 600000).max(start + 600000);
        let row = save(
            &self.path("skips", start),
            json!({"window_start_ms":start,"end_exclusive_ms":next,
            "window_count":(next-start)/600000,"observed_at_ms":now,"reason":reason,"actionable":false}),
        )?;
        self.skips.insert(start, row.clone());
        self.next = next;
        Ok(json!({"kind":"skipped","row":row}))
    }
    pub fn poll(&mut self, clock: impl Fn() -> i64) -> Result<Vec<Value>> {
        let now = clock();
        ensure!(now >= self.last_clock, "STATE_OOS_LOCAL_CLOCK_REGRESSED");
        self.last_clock = now;
        let health = atomic_json::read::<Value>(&self.source.join("report.json"));
        // Read-time clock avoids mistaking a concurrent report publication for future data.
        let checked = clock();
        ensure!(checked >= now, "STATE_OOS_LOCAL_CLOCK_REGRESSED");
        self.source_error = health
            .as_ref()
            .map_err(|e| anyhow::anyhow!("{e:#}"))
            .and_then(|r| source_ready(r, checked))
            .err()
            .map(|e| e.to_string());
        if let Ok(r) = health {
            self.source_report = r;
        }
        if self.source_error.is_some() {
            self.unhealthy_since.get_or_insert(now);
        } else {
            self.unhealthy_since = None;
        }
        let mut events = vec![];
        for (start, p) in &self.predictions {
            if self.settlements.contains_key(start) || now < start + 601000 {
                continue;
            }
            let path = self
                .source
                .join("windows")
                .join(start.to_string())
                .join("settlement.json");
            if path.exists() {
                let source = read(&path)?;
                let row = settlement_row(p, &source, clock())?;
                let row = save(&self.path("settlements", *start), row)?;
                tracing::info!(event_code="joint.state_oos.settled",window_start_ms=*start,status=%row["status"],"state gate future settlement");
                self.settlements.insert(*start, row.clone());
                events.push(json!({"kind":"settlement","row":row,
                    "opportunity":p["opportunity"],"process_started_ms":p["process_started_ms"]}));
            }
        }
        let start = self.next;
        let decision_clock = clock();
        ensure!(decision_clock >= checked, "STATE_OOS_LOCAL_CLOCK_REGRESSED");
        self.last_clock = decision_clock;
        if decision_clock > start + 182000 {
            let reason = self
                .source_error
                .clone()
                .unwrap_or_else(|| "NO_CAUSAL_INPUT_BEFORE_DEADLINE".into());
            events.push(self.skip(start, decision_clock, &reason)?);
        } else if decision_clock >= start + 181000 && self.source_error.is_none() {
            let dir = self.source.join("windows").join(start.to_string());
            if dir.join("context.json").exists() {
                let mut evidence = BTreeMap::new();
                for name in [
                    "context.json",
                    "depth.json",
                    "phase_0.json",
                    "phase_120000.json",
                    "phase_180000.json",
                ] {
                    let path = dir.join(name);
                    if path.exists() {
                        evidence.insert(name.into(), read(&path)?);
                    }
                }
                let input_clock = clock();
                ensure!(
                    input_clock >= decision_clock,
                    "STATE_OOS_LOCAL_CLOCK_REGRESSED"
                );
                if input_clock > start + 182000 {
                    events.push(self.skip(start, input_clock, "EVIDENCE_READ_PAST_DEADLINE")?);
                    return Ok(events);
                }
                let mut row = self
                    .frozen
                    .infer(&evidence, self.started, start, input_clock)?;
                let completed = clock();
                ensure!(completed >= input_clock, "STATE_OOS_LOCAL_CLOCK_REGRESSED");
                if completed > start + 182000 {
                    events.push(self.skip(start, completed, "INFERENCE_PAST_DEADLINE")?);
                    return Ok(events);
                }
                prospective(
                    self.started,
                    start,
                    row["evidence"]["context.json"]["prediction"]["prediction_time_ms"]
                        .as_i64()
                        .unwrap(),
                    completed,
                )?;
                row["decision_at_ms"] = json!(completed);
                row["binary_sha256"] = json!(self.binary);
                let row = save(&self.path("predictions", start), row)?;
                let durable = clock();
                ensure!(durable >= completed, "STATE_OOS_DURABLE_CLOCK_REGRESSED");
                save(
                    &self.path("commits", start),
                    json!({"window_start_ms":start,"prediction_sha256":row["record_sha256"],
                    "durable_at_ms":durable,"admitted":durable<=start+182000}),
                )?;
                self.next = start + 600000;
                if durable <= start + 182000 {
                    tracing::info!(event_code="joint.state_oos.prediction_frozen",window_start_ms=start,
                        model_id=super::input::MODEL_SHA,probability=%row["state"]["probability"],weight=%row["state"]["weight"],
                        radius_bps=%row["radius_bps"],route=%row["state"]["route"],"prospective state gate frozen");
                    tracing::info!(event_code="joint.state_oos.opportunity_filtered",window_start_ms=start,
                        selected=%row["opportunity"]["selected"],direction=%row["opportunity"]["direction"],
                        policy="state_direction_filter.v1","research opportunity decision; no trade");
                    self.predictions.insert(start, row.clone());
                    events.push(json!({"kind":"prediction","row":row}));
                } else {
                    self.incomplete += 1;
                    events.push(json!({"kind":"late_commit","window_start_ms":start}));
                }
            }
        }
        Ok(events)
    }
    pub fn report(&self, now: i64, status: &str) -> Result<Value> {
        let mut rows = vec![];
        for (t, s) in &self.settlements {
            if s["status"] == "VALID" {
                rows.push((&self.predictions[t], s));
            }
        }
        let comparisons = |eligible: bool| -> Result<Value> {
            let mut out = serde_json::Map::new();
            for name in ["original", "prior", "probability"] {
                let points = rows
                    .iter()
                    .filter(|(p, _)| !eligible || p["depth_eligible"] == true)
                    .map(|(p, s)| MetricRow {
                        window_start_ms: p["window_start_ms"].as_i64().unwrap(),
                        target_ms: p["target_ms"].as_i64().unwrap(),
                        actual_up: s["actual_up"].as_bool().unwrap(),
                        eligible: p["depth_eligible"] == true,
                        base: p["state"]["prior"].as_f64().unwrap(),
                        enhanced: p["state"][name].as_f64().unwrap(),
                        weight: p["state"]["weight"].as_f64().unwrap(),
                    })
                    .collect::<Vec<_>>();
                out.insert(name.into(), summarize(&points.iter().collect::<Vec<_>>())?);
            }
            Ok(Value::Object(out))
        };
        let session = super::reporting::session(
            &self.predictions,
            &self.settlements,
            self.started,
            now,
            status == "RUNNING" && self.source_error.is_none(),
        )?;
        let canonical_evidence = match session["active_opportunity"]["window_start_ms"].as_i64() {
            Some(start) => {
                let prediction = self
                    .predictions
                    .get(&start)
                    .context("STATE_ACTIVE_PREDICTION")?;
                let as_of_ms =
                    prediction["evidence"]["context.json"]["prediction"]["prediction_time_ms"]
                        .as_i64()
                        .context("STATE_EVIDENCE_PREDICTION_CLOCK")?;
                match &self.evidence_root {
                    Some(root) => load_persisted_evidence_state(root, as_of_ms)?,
                    None => evidence_blocker(as_of_ms, "CANONICAL_EVIDENCE_SIDECAR_NOT_CONFIGURED"),
                }
            }
            None => json!({"status":"NOT_APPLICABLE","reason":"NO_ACTIVE_OPPORTUNITY",
                "probability_changed":false,"actionable":false}),
        };
        let value = json!({"schema_version":PROTOCOL,"model_sha256":super::input::MODEL_SHA,"binary_sha256":self.binary,
            "future_oos":true,"actionable":false,"updated_at_ms":now,"pid":std::process::id(),"status":status,
            "decision_policy":super::decision::policy(),
            "session":session,
            "canonical_evidence":canonical_evidence,
            "collection":super::reporting::collection(&self.source_report,&self.source_baseline,status=="RUNNING"&&self.source_error.is_none()),
            "process_started_ms":self.started,"next_window_start_ms":self.next,"next_decision_ms":self.next+181000,
            "source_error":self.source_error,"source_report_at_ms":self.source_report["updated_at_ms"],
            "source_receipt_at_ms":self.source_report["stats"]["last_receipt_ms"],
            "predictions":self.predictions.len(),"scored":rows.len(),"pending":self.predictions.len()-self.settlements.len(),
            "depth_predictions":self.predictions.values().filter(|p|p["depth_eligible"]==true).count(),
            "depth_scored":rows.iter().filter(|(p,_)|p["depth_eligible"]==true).count(),
            "flat":self.settlements.values().filter(|s|s["status"]=="FLAT").count(),
            "unavailable":self.settlements.values().filter(|s|s["status"]=="UNAVAILABLE").count(),
            "overdue":self.predictions.iter().filter(|(t,_)|!self.settlements.contains_key(t)&&now>**t+630000).count(),
            "skipped":self.skips.values().map(|s|s["window_count"].as_u64().unwrap_or(1)).sum::<u64>(),"incomplete_or_late_freezes":self.incomplete,
            "latest_prediction":self.predictions.last_key_value().map(|(t,p)|json!({"window_start_ms":p["window_start_ms"],"target_ms":p["target_ms"],"settled":self.settlements.contains_key(t),
                "state":p["state"],"opportunity":p["opportunity"],"radius_bps":p["radius_bps"],"depth_rejection":p["depth_rejection"]})),
            "latest_settlement":self.settlements.last_key_value().map(|(t,s)|json!({"window_start_ms":s["window_start_ms"],"target_ms":t+600000,"state":self.predictions[t]["state"],
                "status":s["status"],"actual_up":s["actual_up"],"strike_price":s["strike_price"],"price":s["price"]})),
            "all":comparisons(false)?,"eligible_depth":comparisons(true)?});
        atomic_json::write_pretty_fully_durable(&self.output.join("report.json"), &value)?;
        Ok(value)
    }
}

fn settlement_row(pred: &Value, source: &Value, now: i64) -> Result<Value> {
    let start = pred["window_start_ms"]
        .as_i64()
        .context("STATE_OOS_START")?;
    collection::validate_record(source, start)?;
    let p: Prediction =
        serde_json::from_value(pred["evidence"]["context.json"]["prediction"].clone())?;
    let s: Settlement = serde_json::from_value(source["settlement"].clone())?;
    ensure!(
        !s.actionable
            && s.event_id == p.event_id
            && s.target_settlement_ms == start + 600000
            && s.recorded_at_ms >= s.target_settlement_ms
            && s.recorded_at_ms <= now
            && pred["decision_at_ms"]
                .as_i64()
                .context("STATE_OOS_FREEZE")?
                < s.target_settlement_ms,
        "STATE_OOS_SETTLEMENT_IDENTITY_CLOCK"
    );
    let (status, actual) = if s.unavailable_reason.is_some() {
        ensure!(
            s.settled_up.is_none() && !s.flat,
            "STATE_OOS_UNAVAILABLE_LABEL"
        );
        ("UNAVAILABLE", None)
    } else if s.flat {
        ensure!(
            s.settled_up.is_none()
                && s.price == Some(p.strike_price)
                && (s.target_settlement_ms + 1000..=s.target_settlement_ms + 2000)
                    .contains(&s.recorded_at_ms)
                && s.source_as_of_ms
                    .is_some_and(
                        |t| (s.target_settlement_ms - 2000..=s.target_settlement_ms).contains(&t)
                    )
                && s.received_at_ms
                    .is_some_and(|t| t > 0 && t <= s.recorded_at_ms),
            "STATE_OOS_FLAT_LABEL"
        );
        ("FLAT", None)
    } else {
        ("VALID", Some(collection::label(&s, &p)? == 0))
    };
    Ok(
        json!({"schema_version":PROTOCOL,"actionable":false,"window_start_ms":start,"observed_at_ms":now,
        "prediction_sha256":pred["record_sha256"],"status":status,"actual_up":actual,
        "strike_price":p.strike_price,"price":s.price,"source_record":source}),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::{fs, path::PathBuf};
    #[test]
    #[ignore = "real evidence via STATE_OOS_MODEL/STATE_OOS_FIXTURE; writes only temporary directory"]
    fn persistence_restart_lock_and_settlement_pairing() {
        let fixture = PathBuf::from(std::env::var("STATE_OOS_FIXTURE").unwrap());
        let model = PathBuf::from(std::env::var("STATE_OOS_MODEL").unwrap());
        let t = fixture
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .parse::<i64>()
            .unwrap();
        let tmp = std::env::temp_dir().join(format!(
            "state-oos-test-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap()
        ));
        let source = tmp.join("source");
        let window = source.join("windows").join(t.to_string());
        let output = tmp.join("oos");
        fs::create_dir_all(&window).unwrap();
        fs::copy(
            fixture
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .join("identity.json"),
            source.join("identity.json"),
        )
        .unwrap();
        for n in [
            "context.json",
            "depth.json",
            "phase_0.json",
            "phase_120000.json",
            "phase_180000.json",
        ] {
            fs::copy(fixture.join(n), window.join(n)).unwrap();
        }
        let health = |now| {
            fs::write(
                source.join("report.json"),
                json!({"schema_version":"continuous_depth_collection.v2","actionable":false,
            "runtime_status":"COLLECTING","updated_at_ms":now,"stats":{"last_receipt_ms":now}})
                .to_string(),
            )
            .unwrap();
        };
        health(t - 1);
        let mut live = LiveOos::open(&model, &source, &output, "test-binary", || t - 1).unwrap();
        assert!(LiveOos::open(&model, &source, &output, "test-binary", || t - 1).is_err());
        health(t + 181900);
        let rows = live.poll(|| t + 181900).unwrap();
        assert_eq!(rows.len(), 1);
        let r = live.report(t + 181900, "RUNNING").unwrap();
        assert_eq!(r["predictions"], 1);
        assert_eq!(r["pending"], 1);
        assert_eq!(r["scored"], 0);
        assert_eq!(r["decision_policy"]["minimum_direction_probability"], 0.56);
        let up = r["latest_prediction"]["state"]["probability"]
            .as_f64()
            .unwrap();
        assert_eq!(
            r["latest_prediction"]["opportunity"]["selected"],
            up >= 0.56 || up <= 0.44
        );
        assert_eq!(r["session"]["predictions"], 1);
        // No settlement file existed when the prediction was frozen.
        fs::copy(
            fixture.join("settlement.json"),
            window.join("settlement.json"),
        )
        .unwrap();
        assert!(live.poll(|| t + 181901).unwrap().is_empty());
        drop(live);
        health(t + 602000);
        let mut resumed =
            LiveOos::open(&model, &source, &output, "test-binary", || t + 602000).unwrap();
        resumed.poll(|| t + 602000).unwrap();
        let r = resumed.report(t + 602000, "RUNNING").unwrap();
        assert_eq!(r["predictions"], 1);
        assert_eq!(r["pending"], 0);
        assert_eq!(r["scored"], 1);
        // Old pending rows still settle durably but never reappear as this session's opportunities.
        assert_eq!(r["session"]["predictions"], 0);
        assert!(r["session"]["active_opportunity"].is_null());
        assert!(r["session"]["latest_settlement"].is_null());
        assert!(resumed.poll(|| t + 602001).unwrap().is_empty());
        drop(resumed);
        // A persisted prediction without its commit must never become an OOS forecast.
        fs::remove_file(output.join("commits").join(format!("{t}.json"))).unwrap();
        fs::remove_file(output.join("settlements").join(format!("{t}.json"))).unwrap();
        let missing =
            LiveOos::open(&model, &source, &output, "test-binary", || t + 602000).unwrap();
        let r = missing.report(t + 602000, "RUNNING").unwrap();
        assert_eq!(r["predictions"], 0);
        assert_eq!(r["incomplete_or_late_freezes"], 1);
        drop(missing);
        assert!(LiveOos::open(&model, &source, &output, "changed-binary", || t + 602000).is_err());
        // Restart in an existing window must not backfill it, even with sealed inputs.
        let stamp = std::cell::Cell::new(t + 601999);
        let mut late = LiveOos::open(&model, &source, &tmp.join("late"), "test-binary", || {
            let v = stamp.get();
            stamp.set(v + 1);
            v
        })
        .unwrap();
        late.poll(|| t + 602000).unwrap();
        assert_eq!(
            late.report(t + 602000, "RUNNING").unwrap()["predictions"],
            0
        );
        drop(late);
        health(t - 1);
        let mut deadline = LiveOos::open(
            &model,
            &source,
            &tmp.join("deadline"),
            "test-binary",
            || t - 1,
        )
        .unwrap();
        health(t + 181999);
        let calls = std::cell::Cell::new(0);
        let result = deadline.poll(|| {
            let n = calls.get();
            calls.set(n + 1);
            if n == 0 { t + 181999 } else { t + 182001 }
        });
        assert!(
            result.is_ok(),
            "a missed deadline must skip one window, not stop the OOS service: {result:?}"
        );
        let r = deadline.report(t + 182001, "RUNNING").unwrap();
        assert_eq!(r["predictions"], 0);
        assert_eq!(r["skipped"], 1);
        health(t - 1);
        let late_output = tmp.join("late-commit");
        let mut late_commit =
            LiveOos::open(&model, &source, &late_output, "test-binary", || t - 1).unwrap();
        health(t + 181900);
        let calls = std::cell::Cell::new(0);
        late_commit
            .poll(|| {
                let n = calls.get();
                calls.set(n + 1);
                if n < 5 { t + 181900 } else { t + 182001 }
            })
            .unwrap();
        let r = late_commit.report(t + 182001, "RUNNING").unwrap();
        assert_eq!(r["predictions"], 0);
        assert_eq!(r["incomplete_or_late_freezes"], 1);
        drop(late_commit);
        health(t + 602000);
        let recovered =
            LiveOos::open(&model, &source, &late_output, "test-binary", || t + 602000).unwrap();
        let r = recovered.report(t + 602000, "RUNNING").unwrap();
        assert_eq!(r["predictions"], 0);
        assert_eq!(r["incomplete_or_late_freezes"], 1);
    }
}
