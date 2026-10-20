//! Read-only admission of sealed current-protocol collector evidence.
use super::digest;
use crate::{
    adaptive_near_depth::{
        project_received_continuous_local_clock, ReceivedAdaptiveDepth,
        LOCAL_CONTINUOUS_FEATURE_PROTOCOL,
    },
    available_joint_data::context_from_prediction,
    fixed_joint_oos::{FrozenJoint, Prediction, Settlement},
    joint_microstructure_rebuild::live_wall::check_seal,
    observable_depth_training::{context_names, DatasetRow},
    raw_joint_model::{fusion_predict, Window},
    raw_path_model::PhaseRow,
};
use anyhow::{ensure, Context, Result};
use serde::Serialize;
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

pub(crate) fn validate_record(row: &Value, start: i64) -> Result<()> {
    check_seal(row)?;
    ensure!(
        row["schema_version"] == crate::continuous_depth_collection::LOCAL_CLOCK_PROTOCOL
            && row["window_start_ms"] == start
            && start > 0
            && start % 600000 == 0
            && row["actionable"] == false,
        "STATE_SOURCE_RECORD_CONTRACT"
    );
    Ok(())
}

#[derive(Default, Serialize)]
pub struct Evidence {
    pub rows: Vec<DatasetRow>,
    pub sources: BTreeMap<PathBuf, String>,
    pub exclusions: BTreeMap<String, usize>,
    pub depth_fallbacks: BTreeMap<String, usize>,
    pub windows: usize,
    pub max_context_error: f64,
    pub max_base_error: f64,
    pub max_depth_error: f64,
}
impl Evidence {
    fn read(&mut self, path: &Path, start: i64) -> Result<Value> {
        let bytes = fs::read(path)?;
        let row = serde_json::from_slice(&bytes)?;
        validate_record(&row, start).with_context(|| path.display().to_string())?;
        self.sources.insert(path.into(), digest(&bytes));
        Ok(row)
    }
    pub fn unchanged(&self) -> Result<()> {
        for (path, hash) in &self.sources {
            ensure!(
                digest(&fs::read(path)?) == *hash,
                "STATE_SOURCE_CHANGED:{}",
                path.display()
            );
        }
        Ok(())
    }
    fn exclude(&mut self, reason: &str) {
        *self.exclusions.entry(reason.into()).or_default() += 1;
    }
}
pub(crate) fn difference(a: &[f64], b: &[f64]) -> Result<f64> {
    ensure!(
        a.len() == b.len() && a.iter().chain(b).all(|x| x.is_finite()),
        "STATE_FEATURE_SHAPE"
    );
    let d = a
        .iter()
        .zip(b)
        .map(|(x, y)| (x - y).abs())
        .fold(0., f64::max);
    ensure!(d <= 1e-12, "STATE_REPLAY_MISMATCH:{d}");
    Ok(d)
}
pub(crate) fn prediction(
    p: &Prediction,
    start: i64,
    base: &FrozenJoint,
    producer_sha: &str,
) -> Result<()> {
    ensure!(
        p.schema_version == crate::fixed_joint_oos::PROTOCOL
            && !p.actionable
            && !p.calibrated
            && p.model_sha256 == producer_sha
            && p.window_start_ms == start
            && start > base.cutoff()
            && p.event_id == format!("fixed-joint-oos:BTCUSDT:{start}")
            && p.target_settlement_ms == start + 600000
            && (start + 181000..=start + 182000).contains(&p.prediction_time_ms)
            && (start + 1000..=start + 2000).contains(&p.m0_available_at_ms)
            && p.phases.len() == 2
            && p.strike_price.is_finite()
            && p.strike_price > 0.
            && p.source_run_id.as_ref().is_some_and(|s| !s.is_empty()),
        "STATE_PREDICTION_IDENTITY_CLOCK"
    );
    Ok(())
}
pub(crate) fn replay_base(p: &Prediction, base: &FrozenJoint) -> Result<f64> {
    let phase = |i: usize| PhaseRow {
        event_id: p.event_id.clone(),
        window_start_ms: p.window_start_ms,
        target_settlement_ms: p.target_settlement_ms,
        elapsed_seconds: p.phases[i].phase,
        features: p.phases[i].features.clone(),
        collector_protocol: "sealed_local_phase".into(),
        collector_build_sha: p.build_sha.clone(),
        up_bps: 0.,
        down_bps: 0.,
        actionable: false,
    };
    let w = Window {
        event_id: p.event_id.clone(),
        m2: phase(0),
        m3: phase(1),
        actual_up: false,
    };
    let e = base
        .path
        .evidence(&base.m2, &base.m3, &w, p.m0_volatility_bps)?;
    let prob = fusion_predict(base.interactive(), std::slice::from_ref(&e), true)?[0];
    let mut old = vec![p.p2, p.p3, p.interactive_probability];
    old.extend(&p.path_features);
    let mut new = vec![e.p2, e.p3, prob];
    new.extend(e.path);
    difference(&old, &new)
}
pub(crate) fn label(s: &Settlement, p: &Prediction) -> Result<usize> {
    let target = p.target_settlement_ms;
    ensure!(
        !s.actionable
            && s.event_id == p.event_id
            && s.target_settlement_ms == target
            && (target + 1000..=target + 2000).contains(&s.recorded_at_ms),
        "STATE_SETTLEMENT_IDENTITY_CLOCK"
    );
    let price = s.price.context("STATE_SETTLEMENT_PRICE")?;
    let event = s.source_as_of_ms.context("STATE_SETTLEMENT_EVENT")?;
    let received = s.received_at_ms.context("STATE_SETTLEMENT_RECEIPT")?;
    ensure!(
        s.unavailable_reason.is_none()
            && !s.flat
            && price.is_finite()
            && price > 0.
            && price != p.strike_price
            && s.settled_up == Some(price > p.strike_price)
            && (target - 2000..=target).contains(&event)
            && received > 0
            && received <= s.recorded_at_ms,
        "STATE_SETTLEMENT_LABEL_OR_SOURCE"
    );
    Ok(usize::from(price < p.strike_price))
}

/// Read only immutable per-window records. Never opens the writer/recovery API.
pub fn load(
    root: &Path,
    base: &FrozenJoint,
    producer_sha: &str,
    begin: i64,
    end: i64,
) -> Result<Evidence> {
    let mut result = Evidence::default();
    let mut dirs = vec![];
    for e in fs::read_dir(root.join("windows"))? {
        let e = e?;
        ensure!(e.file_type()?.is_dir(), "STATE_WINDOW_ENTRY");
        let start = e
            .file_name()
            .to_str()
            .context("STATE_WINDOW_NAME")?
            .parse::<i64>()?;
        ensure!(start > 0 && start % 600000 == 0, "STATE_WINDOW_CLOCK");
        if (begin..end).contains(&start) {
            dirs.push((start, e.path()));
        }
    }
    dirs.sort();
    for (start, dir) in dirs {
        result.windows += 1;
        let cp = dir.join("context.json");
        if !cp.exists() {
            result.exclude("NO_FROZEN_JOINT_CONTEXT");
            continue;
        }
        let c = result.read(&cp, start)?;
        if !c["context_rejection"].is_null() {
            result.exclude(&format!(
                "CONTEXT_REJECTED:{}",
                c["context_rejection"].as_str().context("STATE_REJECTION")?
            ));
            continue;
        }
        let sp = dir.join("settlement.json");
        if !sp.exists() {
            result.exclude("NO_SETTLEMENT");
            continue;
        }
        let s = result.read(&sp, start)?;
        let settlement: Settlement = serde_json::from_value(s["settlement"].clone())?;
        if settlement.unavailable_reason.is_some() {
            result.exclude("SETTLEMENT_UNAVAILABLE");
            continue;
        }
        if settlement.flat {
            result.exclude("FLAT");
            continue;
        }
        let p: Prediction = serde_json::from_value(c["prediction"].clone())?;
        prediction(&p, start, base, producer_sha)?;
        let outcome = label(&settlement, &p)?;
        let context: Vec<f64> = serde_json::from_value(c["context"].clone())?;
        ensure!(
            c["context_names"] == json!(context_names()),
            "STATE_CONTEXT_NAMES"
        );
        result.max_context_error = result
            .max_context_error
            .max(difference(&context, &context_from_prediction(base, &p)?)?);
        result.max_base_error = result.max_base_error.max(replay_base(&p, base)?);
        let d = result.read(&dir.join("depth.json"), start)?;
        let matches = p.source_run_id.as_deref() == d["source_run_id"].as_str();
        ensure!(
            c["source_matches"] == matches
                && c["joint_eligible"] == (matches && d["features"].is_array()),
            "STATE_DEPTH_ADMISSION"
        );
        let (depth, rejection) = if c["joint_eligible"] == true {
            ensure!(
                d["barrier_count"] == 0 && d["rejection"].is_null(),
                "STATE_DEPTH_BARRIER"
            );
            let mut phases = vec![];
            for offset in [0, 120000, 180000] {
                let ph = result.read(&dir.join(format!("phase_{offset}.json")), start)?;
                ensure!(ph["cutoff_ms"] == start + offset, "STATE_PHASE_CUTOFF");
                let obs: ReceivedAdaptiveDepth = serde_json::from_value(ph["observation"].clone())?;
                ensure!(
                    obs.receipt.source_run_id == p.source_run_id,
                    "STATE_PHASE_SOURCE"
                );
                phases.push(obs);
            }
            let reconstructed = project_received_continuous_local_clock(&phases, start, "BTCUSDT")?;
            let saved: Vec<f64> = serde_json::from_value(d["features"].clone())?;
            result.max_depth_error = result
                .max_depth_error
                .max(difference(&saved, &reconstructed)?);
            ensure!(
                s["paired_eligible"] == true
                    && s["dataset"]["feature_protocol"] == LOCAL_CONTINUOUS_FEATURE_PROTOCOL,
                "STATE_PAIRED_PROTOCOL"
            );
            (Some(saved), None)
        } else {
            ensure!(
                s["paired_eligible"] == false && s["dataset"].is_null(),
                "STATE_UNPAIRED_DATASET"
            );
            let reason = if !matches {
                "DEPTH_SOURCE_MISMATCH"
            } else {
                d["rejection"].as_str().context("STATE_DEPTH_REJECTION")?
            };
            *result.depth_fallbacks.entry(reason.into()).or_default() += 1;
            (None, Some(reason.into()))
        };
        let row = DatasetRow {
            window_start_ms: start,
            target_ms: start + 600000,
            outcome,
            base: p.interactive_probability,
            context,
            depth,
            depth_rejection: rejection,
        };
        if row.depth.is_some() {
            let saved: DatasetRow = serde_json::from_value(s["dataset"].clone())?;
            ensure!(
                serde_json::to_value(&saved)? == serde_json::to_value(&row)?,
                "STATE_PAIRED_ROW_MISMATCH"
            );
        }
        result.rows.push(row);
    }
    result.unchanged()?;
    Ok(result)
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::joint_microstructure_rebuild::live_wall::seal;
    use serde_json::json;
    #[test]
    fn checks_seals_schema_and_window_identity() {
        let mut v = json!({"schema_version":"continuous_depth_collection.v2","window_start_ms":1200000,"actionable":false});
        seal(&mut v).unwrap();
        assert!(validate_record(&v, 1200000).is_ok());
        assert!(validate_record(&v, 1800000).is_err());
        v["window_start_ms"] = json!(1800000);
        assert!(validate_record(&v, 1800000).is_err());
        v["schema_version"] = json!("continuous_depth_collection.v1");
        seal(&mut v).unwrap();
        assert!(validate_record(&v, 1800000).is_err());
    }

    #[test]
    #[ignore = "read-only real sealed fixture via STATE_GATE_FIXTURE and STATE_GATE_PRODUCER; mutations affect only isolated copies"]
    fn real_evidence_replay_rejects_changed_identity_future_features_and_labels() {
        let original = PathBuf::from(std::env::var("STATE_GATE_FIXTURE").unwrap());
        let producer = PathBuf::from(std::env::var("STATE_GATE_PRODUCER").unwrap());
        let base = FrozenJoint::load(&producer).unwrap();
        let hash = digest(&fs::read(&producer).unwrap());
        let start = original
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .parse::<i64>()
            .unwrap();
        let temp = std::env::temp_dir().join(format!(
            "state-gate-evidence-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let window = temp.join("windows").join(start.to_string());
        fs::create_dir_all(&window).unwrap();
        for name in [
            "context.json",
            "depth.json",
            "settlement.json",
            "phase_0.json",
            "phase_120000.json",
            "phase_180000.json",
        ] {
            fs::copy(original.join(name), window.join(name)).unwrap();
        }
        let good = load(&temp, &base, &hash, start, start + 600000).unwrap();
        assert_eq!(good.rows.len(), 1);
        assert!(good.rows[0].depth.is_some());
        for (file, case) in [
            ("context.json", 0),
            ("context.json", 1),
            ("settlement.json", 2),
            ("phase_180000.json", 3),
            ("settlement.json", 4),
            ("settlement.json", 5),
        ] {
            let bytes = fs::read(original.join(file)).unwrap();
            let mut v: Value = serde_json::from_slice(&bytes).unwrap();
            match case {
                0 => v["prediction"]["model_sha256"] = json!("wrong-producer"),
                1 => v["prediction"]["phases"][1]["input_received_at_ms"] = json!(start + 183000),
                2 => v["settlement"]["source_as_of_ms"] = json!(start + 600001),
                3 => v["observation"]["receipt"]["source_run_id"] = json!("different-source"),
                4 => v["settlement"]["recorded_at_ms"] = json!(start + 602001),
                _ => v["dataset"]["outcome"] = json!(1 - v["dataset"]["outcome"].as_u64().unwrap()),
            }
            seal(&mut v).unwrap();
            fs::write(window.join(file), serde_json::to_vec(&v).unwrap()).unwrap();
            assert!(
                load(&temp, &base, &hash, start, start + 600000).is_err(),
                "case {case}"
            );
            fs::write(window.join(file), bytes).unwrap();
        }
        good.unchanged().unwrap();
    }
}
