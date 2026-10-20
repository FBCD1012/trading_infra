use super::super::{collection, digest, StateGateModel, PRIOR_SHA};
use crate::{
    adaptive_near_depth::{project_received_continuous_local_clock, ReceivedAdaptiveDepth},
    available_joint_data::context_from_prediction,
    fixed_joint_oos::{FrozenJoint, Prediction},
    observable_depth_training::context_names,
};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::{collections::BTreeMap, fs, path::Path};
pub const MODEL_SHA: &str = "e2caa3d5b2751642b386daa6bc5d68b2d1043bf892feb4a69733a1959b35f6cf";
pub const PRODUCER_SHA: &str = "5ca31bea55b13ab6dd366abde02e911f7ba0e97bdcf42b16999affe6807812c9";
pub struct FrozenState {
    pub model: StateGateModel,
    pub base: FrozenJoint,
    pub files: BTreeMap<String, Vec<u8>>,
}
impl FrozenState {
    pub fn load(dir: &Path) -> Result<Self> {
        let mut files = BTreeMap::new();
        for (n, expected) in [
            ("model.json", MODEL_SHA),
            ("producer_model.json", PRODUCER_SHA),
            ("prior_model.json", PRIOR_SHA),
            (
                "bases.json",
                "34caee2b226cd5381b8c8d12ea0eec992c6aeea8ee24920106bd5b9251cc5dcf",
            ),
            (
                "joint.json",
                "a5ec63db487fac6bc811fb12becb0bb2874cb9f1cd3ee8c6ec4230045d37015d",
            ),
        ] {
            let b = fs::read(dir.join(n))?;
            ensure!(digest(&b) == expected, "STATE_OOS_FROZEN_HASH:{n}");
            files.insert(n.into(), b);
        }
        let model: StateGateModel = serde_json::from_slice(&files["model.json"])?;
        ensure!(
            model.use_depth && model.prior_json.as_bytes() == files["prior_model.json"],
            "STATE_OOS_PRIOR_IDENTITY"
        );
        let producer: Value = serde_json::from_slice(&files["producer_model.json"])?;
        for n in ["bases", "joint"] {
            ensure!(
                producer[format!("{n}_json")]
                    .as_str()
                    .context("STATE_OOS_BASE")?
                    .as_bytes()
                    == files[&format!("{n}.json")],
                "STATE_OOS_BASE_IDENTITY"
            );
        }
        let base = crate::dynamic_joint_live::bundle::matching_base(
            std::str::from_utf8(&files["bases.json"])?,
            std::str::from_utf8(&files["joint.json"])?,
        )?;
        model.predict(
            &model.base_identity,
            (model.selected_through_ms / 600000 + 1) * 600000,
            0.5,
            None,
            None,
        )?;
        Ok(Self { model, base, files })
    }
    /// Evidence deliberately has no settlement input. Recompute both feature protocols.
    pub fn infer(
        &self,
        evidence: &BTreeMap<String, Value>,
        started: i64,
        start: i64,
        now: i64,
    ) -> Result<Value> {
        ensure!(
            evidence.keys().all(|k| matches!(
                k.as_str(),
                "context.json"
                    | "depth.json"
                    | "phase_0.json"
                    | "phase_120000.json"
                    | "phase_180000.json"
            )),
            "STATE_OOS_UNEXPECTED_EVIDENCE"
        );
        for v in evidence.values() {
            collection::validate_record(v, start)?;
        }
        let c = evidence
            .get("context.json")
            .context("STATE_OOS_NO_CONTEXT")?;
        let p: Prediction = serde_json::from_value(c["prediction"].clone())?;
        super::prospective(started, start, p.prediction_time_ms, now)?;
        collection::prediction(&p, start, &self.base, PRODUCER_SHA)?;
        // Base path clocks remain mandatory even if optional trade enhancement is missing.
        for (ph, offset) in p.phases.iter().zip([120000, 180000]) {
            ensure!(
                ph.phase * 1000 == offset
                    && ph.feature_as_of_ms == start + offset
                    && (start + offset + 1000..=start + offset + 2000)
                        .contains(&ph.available_at_ms)
                    && ph.available_at_ms <= p.prediction_time_ms
                    && ph.maximum_received_at_ms <= ph.input_received_at_ms
                    && ph.source_generated_at_ms <= ph.input_received_at_ms
                    && ph.input_received_at_ms <= ph.available_at_ms,
                "STATE_OOS_BASE_PHASE_CLOCK"
            );
        }
        collection::replay_base(&p, &self.base)?;
        ensure!(
            c["context_names"] == json!(context_names()),
            "STATE_OOS_CONTEXT_NAMES"
        );
        let computed = context_from_prediction(&self.base, &p);
        let context = if c["context"].is_array() {
            ensure!(
                c["context_rejection"].is_null(),
                "STATE_OOS_CONTEXT_REJECTION"
            );
            let x: Vec<f64> = serde_json::from_value(c["context"].clone())?;
            collection::difference(&x, &computed?)?;
            Some(x)
        } else {
            ensure!(
                c["context"].is_null()
                    && computed.is_err()
                    && c["context_rejection"].as_str()
                        == computed.as_ref().err().map(|e| e.to_string()).as_deref(),
                "STATE_OOS_CONTEXT_MISSING"
            );
            None
        };
        let d = evidence
            .get("depth.json")
            .context("STATE_OOS_NO_DEPTH_RECORD")?;
        let matches = p.source_run_id.as_deref() == d["source_run_id"].as_str();
        ensure!(
            c["source_matches"] == matches
                && c["joint_eligible"]
                    == (context.is_some() && matches && d["features"].is_array()),
            "STATE_OOS_DEPTH_ADMISSION"
        );
        let (depth, reason) = if c["joint_eligible"] == true {
            ensure!(
                d["barrier_count"] == 0 && d["rejection"].is_null(),
                "STATE_OOS_DEPTH_BARRIER"
            );
            let mut phases = vec![];
            for offset in [0, 120000, 180000] {
                let ph = evidence
                    .get(&format!("phase_{offset}.json"))
                    .context("STATE_OOS_MISSING_PHASE")?;
                ensure!(ph["cutoff_ms"] == start + offset, "STATE_OOS_PHASE_CUTOFF");
                let obs: ReceivedAdaptiveDepth = serde_json::from_value(ph["observation"].clone())?;
                ensure!(
                    obs.receipt.source_run_id == p.source_run_id,
                    "STATE_OOS_PHASE_SOURCE"
                );
                phases.push(obs);
            }
            let x = project_received_continuous_local_clock(&phases, start, "BTCUSDT")?;
            collection::difference(
                &x,
                &serde_json::from_value::<Vec<f64>>(d["features"].clone())?,
            )?;
            (Some(x), None)
        } else {
            let reason = if context.is_none() {
                "TRADE_CONTEXT_UNAVAILABLE"
            } else if !matches {
                "DEPTH_SOURCE_MISMATCH"
            } else {
                d["rejection"]
                    .as_str()
                    .context("STATE_OOS_DEPTH_REJECTION")?
            };
            (None, Some(reason.to_string()))
        };
        let state = self.model.predict(
            &self.model.base_identity,
            start,
            p.interactive_probability,
            context.as_deref(),
            depth.as_deref(),
        )?;
        let opportunity = super::decision::opportunity(state.probability)?;
        Ok(
            json!({"schema_version":super::PROTOCOL,"actionable":false,"future_oos":true,
            "event_id":p.event_id,"window_start_ms":start,"target_ms":start+600000,
            "process_started_ms":started,"decision_at_ms":now,"model_sha256":MODEL_SHA,
            "producer_sha256":PRODUCER_SHA,"state":state,"opportunity":opportunity,"radius_bps":depth.as_ref().map(|x|x[0]),
            "depth_rejection":reason,"depth_eligible":depth.is_some(),"evidence":evidence}),
        )
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::joint_microstructure_rebuild::live_wall::seal;
    use serde_json::json;
    use std::{fs, path::PathBuf};
    #[test]
    #[ignore = "requires STATE_OOS_MODEL and recent qualified STATE_OOS_FIXTURE; read-only"]
    fn real_live_inputs_have_no_label_dependency_and_reject_tampering() {
        let dir = PathBuf::from(std::env::var("STATE_OOS_FIXTURE").unwrap());
        let start = dir
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .parse::<i64>()
            .unwrap();
        let model =
            FrozenState::load(Path::new(&std::env::var("STATE_OOS_MODEL").unwrap())).unwrap();
        let mut e = BTreeMap::new();
        for n in [
            "context.json",
            "depth.json",
            "phase_0.json",
            "phase_120000.json",
            "phase_180000.json",
        ] {
            e.insert(
                n.into(),
                serde_json::from_slice(&fs::read(dir.join(n)).unwrap()).unwrap(),
            );
        }
        let now = start + 181900;
        let row = model.infer(&e, start - 1, start, now).unwrap();
        assert_eq!(row["state"]["route"], "CONTINUOUS_STATE_GATE");
        assert!(row["radius_bps"].as_f64().unwrap() > 0.);
        assert!(row.get("actual_up").is_none());
        assert!(model.infer(&e, start + 1, start, now).is_err());
        assert!(model.infer(&e, start - 1, start, start + 182001).is_err());
        for (file, case) in [
            ("context.json", 0),
            ("phase_180000.json", 1),
            ("depth.json", 2),
        ] {
            let mut bad = e.clone();
            match case {
                0 => bad.get_mut(file).unwrap()["prediction"]["model_sha256"] = json!("wrong"),
                1 => {
                    bad.get_mut(file).unwrap()["observation"]["receipt"]["source_run_id"] =
                        json!("wrong")
                }
                _ => bad.get_mut(file).unwrap()["features"][0] = json!(999.),
            }
            seal(bad.get_mut(file).unwrap()).unwrap();
            assert!(
                model.infer(&bad, start - 1, start, now).is_err(),
                "case {case}"
            );
        }
        e.get_mut("depth.json").unwrap()["features"] = Value::Null;
        e.get_mut("depth.json").unwrap()["rejection"] = json!("TEST_PARTIAL_DEPTH");
        seal(e.get_mut("depth.json").unwrap()).unwrap();
        e.get_mut("context.json").unwrap()["joint_eligible"] = json!(false);
        seal(e.get_mut("context.json").unwrap()).unwrap();
        let fallback = model.infer(&e, start - 1, start, now).unwrap();
        assert_eq!(fallback["state"]["route"], "PRIOR_NO_QUALIFIED_DEPTH");
        assert_eq!(fallback["state"]["prior"], fallback["state"]["probability"]);
    }
}
