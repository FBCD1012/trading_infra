//! Frozen research candidate. Live recording/settlement is deliberately separate.
use super::{
    features::{FEATURE_PROTOCOL_V2, Variant, project_v2},
    model::{Model, Probability},
    wall_gate,
};
use crate::{fixed_joint_oos::FrozenJoint, raw_joint_model::sha};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs, path::Path};

fn digest(v: &Value) -> Result<String> {
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(v)?)))
}
fn admit(start: i64, decision: i64, frozen: i64) -> Result<()> {
    start.checked_add(600000).context("CLOCK_OVERFLOW")?;
    let phase = start.checked_add(180000).context("CLOCK_OVERFLOW")?;
    let deadline = phase.checked_add(2000).context("CLOCK_OVERFLOW")?;
    ensure!(start > frozen, "NOT_FUTURE_OOS_WINDOW");
    ensure!(
        (phase..=deadline).contains(&decision),
        "PREDICTION_DEADLINE"
    );
    Ok(())
}

pub struct FrozenWall {
    payload: Value,
    model: Model,
    names: Vec<String>,
    prior: Probability,
    weight: f64,
    pub identity: String,
}
impl FrozenWall {
    pub fn frozen_at_ms(&self) -> i64 {
        self.payload["frozen_at_ms"].as_i64().unwrap()
    }
    pub fn original_sha(&self) -> &str {
        self.payload["original_file_sha256"].as_str().unwrap()
    }
    pub fn load(path: &Path) -> Result<Self> {
        let envelope: Value = serde_json::from_slice(&fs::read(path)?)?;
        Self::from_envelope(envelope)
    }
    fn from_envelope(envelope: Value) -> Result<Self> {
        let p = &envelope["payload"];
        let identity = digest(p)?;
        ensure!(envelope["sha256"] == identity, "PACKAGE_CHECKSUM");
        ensure!(
            p["schema_version"] == "joint_active_wall_frozen.v1"
                && p["actionable"] == false
                && p["target"] == "T0+600000"
                && p["phase_ms"] == 180000,
            "PACKAGE_PROTOCOL"
        );
        let original: FrozenJoint = serde_json::from_value(p["original"].clone())?;
        original.validate()?;
        let expert = &p["expert"];
        ensure!(
            expert["schema_version"] == "joint_microstructure_boost.v2"
                && expert["feature_protocol"] == FEATURE_PROTOCOL_V2
                && expert["variant"] == "wall"
                && expert["actionable"] == false
                && expert["frozen_joint_sha256"] == p["original_file_sha256"],
            "EXPERT_IDENTITY"
        );
        let mut previous = original.cutoff();
        for key in [
            "trained_through_ms",
            "selected_through_ms",
            "calibrated_through_ms",
        ] {
            let clock = expert[key].as_i64().context("EXPERT_CLOCK")?;
            ensure!(clock >= previous, "EXPERT_CLOCK_ORDER");
            previous = clock;
        }
        ensure!(
            p["frozen_at_ms"].as_i64().context("FREEZE_CLOCK")? > previous,
            "FUTURE_EXPERT"
        );
        let names: Vec<String> = serde_json::from_value(expert["feature_names"].clone())?;
        ensure!(
            names.len() == 77
                && names
                    .iter()
                    .collect::<std::collections::BTreeSet<_>>()
                    .len()
                    == 77,
            "FEATURE_ORDER"
        );
        let prior: Probability = serde_json::from_value(expert["prior"].clone())?;
        ensure!(valid_probability(prior), "EXPERT_PRIOR");
        let weight = expert["calibration_weight"]
            .as_f64()
            .context("CALIBRATION_WEIGHT")?;
        ensure!((0.0..=1.0).contains(&weight), "CALIBRATION_WEIGHT");
        let model: Model = serde_json::from_value(expert["model"].clone())?;
        // Validate every serialized node before any input-dependent traversal.
        validate_tree_model(&expert["model"], names.len())?;
        Ok(Self {
            model,
            names,
            prior,
            weight,
            payload: p.clone(),
            identity,
        })
    }
    fn expert_predict(&self, names: &[String], values: &[f64]) -> Result<Probability> {
        ensure!(names == self.names, "FEATURE_ORDER");
        let raw = self.model.predict(values)?;
        let result =
            std::array::from_fn(|k| self.weight * raw[k] + (1. - self.weight) * self.prior[k]);
        ensure!(valid_probability(result), "EXPERT_PROBABILITY");
        Ok(result)
    }
    /// Values must be frozen before `decision_ms`; labels are not accepted.
    /// Caller supplies the original model's probability and its artifact hash.
    #[allow(clippy::too_many_arguments)]
    pub fn predict(
        &self,
        start: i64,
        decision_ms: i64,
        base: f64,
        original_sha: &str,
        wall: &Value,
        features: Option<(&[String], &[f64], i64)>,
    ) -> Result<Value> {
        admit(
            start,
            decision_ms,
            self.payload["frozen_at_ms"].as_i64().unwrap(),
        )?;
        ensure!(
            self.payload["original_file_sha256"] == original_sha,
            "ORIGINAL_MODEL_IDENTITY"
        );
        ensure!(
            base.is_finite() && (0.0..=1.0).contains(&base),
            "ORIGINAL_PROBABILITY"
        );
        let original = [base, 1. - base, 0.];
        let mut result = original;
        let mut reason = "ORIGINAL_NO_ELIGIBLE_WALL";
        if wall_gate::eligible(wall, start)
            && wall["observed_at_ms"]
                .as_i64()
                .is_some_and(|t| t <= decision_ms)
        {
            reason = "ORIGINAL_EXPERT_INPUT_UNAVAILABLE";
            if let Some((names, values, available)) = features {
                if available >= start + 180000 && available <= decision_ms {
                    if let Ok(p) = self.expert_predict(names, values) {
                        result = p;
                        reason = "ACTIVE_WALL_EXPERT";
                    }
                }
            }
        }
        Ok(
            json!({"schema_version":"joint_active_wall_prediction.v1","model_sha256":self.identity,
            "window_start_ms":start,"target_ms":start+600000,"prediction_time_ms":decision_ms,
            "original":original,"final":result,"route":reason,"actionable":false}),
        )
    }
}
fn valid_probability(p: Probability) -> bool {
    p.iter().all(|v| v.is_finite() && (0.0..=1.0).contains(v))
        && (p.iter().sum::<f64>() - 1.).abs() < 1e-8
}
fn validate_tree_model(v: &Value, width: usize) -> Result<()> {
    ensure!(
        v["width"].as_u64() == Some(width as u64)
            && v["learning_rate"]
                .as_f64()
                .is_some_and(|r| r.is_finite() && r > 0. && r <= 1.),
        "TREE_MODEL_SHAPE"
    );
    ensure!(
        valid_probability(serde_json::from_value(v["prior"].clone())?),
        "TREE_PRIOR"
    );
    fn node(v: &Value, width: usize, depth: usize) -> Result<()> {
        ensure!(depth <= 3, "TREE_DEPTH");
        if let Some(leaf) = v.get("Leaf") {
            let p: Probability = serde_json::from_value(leaf.clone())?;
            ensure!(p.iter().all(|x| x.is_finite()), "TREE_LEAF");
        } else {
            let s = &v["Split"];
            ensure!(
                s["feature"].as_u64().is_some_and(|i| i < width as u64)
                    && s["threshold"].as_f64().is_some_and(f64::is_finite),
                "TREE_SPLIT"
            );
            node(&s["left"], width, depth + 1)?;
            node(&s["right"], width, depth + 1)?;
        }
        Ok(())
    }
    let trees = v["trees"].as_array().context("TREES")?;
    ensure!(trees.len() <= 200, "TREE_COUNT");
    for t in trees {
        node(t, width, 0)?;
    }
    Ok(())
}

pub fn freeze(input: &Path, experts: &Path, original: &Path, output: &Path) -> Result<()> {
    ensure!(!output.exists(), "IMMUTABLE_OUTPUT_EXISTS");
    let read = |p: &Path| -> Result<Value> { Ok(serde_json::from_slice(&fs::read(p)?)?) };
    let source = read(&input.join("report.json"))?;
    let report = read(&experts.join("report.json"))?;
    ensure!(
        source["dataset_sha256"] == sha(&input.join("dataset.json"))?
            && source["dataset_sha256"] == report["dataset_sha256"]
            && source["frozen_joint_sha256"] == sha(original)?,
        "SOURCE_IDENTITY"
    );
    let latest = report["folds"]
        .as_array()
        .context("FOLDS")?
        .iter()
        .max_by_key(|f| f["utc_day"].as_i64())
        .context("NO_FOLDS")?;
    let day = latest["utc_day"].as_i64().context("FOLD_DAY")?;
    let dir = experts.join(format!("day_{day}"));
    ensure!(
        latest["predictions_sha256"] == sha(&dir.join("predictions.json"))?
            && latest["report_sha256"] == sha(&dir.join("report.json"))?,
        "FOLD_IDENTITY"
    );
    let expert = read(&dir.join("rebuilt_wall.json"))?;
    let payload = json!({"schema_version":"joint_active_wall_frozen.v1","frozen_at_ms":chrono::Utc::now().timestamp_millis(),
        "target":"T0+600000","phase_ms":180000,"actionable":false,"original":read(original)?,"expert":expert,
        "original_file_sha256":sha(original)?,"expert_file_sha256":sha(&dir.join("rebuilt_wall.json"))?,
        "dataset_sha256":source["dataset_sha256"],"source_report_sha256":sha(&experts.join("report.json"))?,
        "selected_utc_day":day,"selection":"latest chronological fold; not best test score",
        "build_sha":crate::fixed_joint_oos::build_sha(),"status":"RESEARCH_ONLY_NOT_DEPLOYED"});
    let envelope = json!({"sha256":digest(&payload)?,"payload":payload});
    let candidate = FrozenWall::from_envelope(envelope.clone())?;
    let rows: Vec<Value> = serde_json::from_slice(&fs::read(input.join("dataset.json"))?)?;
    let tests: Vec<Value> = serde_json::from_slice(&fs::read(dir.join("predictions.json"))?)?;
    for test in &tests {
        let row = rows
            .iter()
            .find(|r| r["window_start_ms"] == test["window_start_ms"])
            .context("GOLDEN_JOIN")?;
        let original_model = FrozenJoint::load(original)?;
        let (names, values) = project_v2(row, Variant::Wall, original_model.cutoff())?;
        let predicted = candidate.expert_predict(&names, &values)?;
        let expected: Probability = serde_json::from_value(test["rebuilt_wall"].clone())?;
        ensure!(
            predicted
                .iter()
                .zip(expected)
                .all(|(a, b)| a.to_bits() == b.to_bits()),
            "GOLDEN_PREDICTION_DRIFT"
        );
    }
    ensure!(!tests.is_empty(), "NO_GOLDEN_ROWS");
    publish(
        output,
        &envelope,
        &json!({"model_sha256":candidate.identity,"golden_expert_rows":tests.len(),"bit_exact":true,"future_oos_started":false}),
        |stage| FrozenWall::load(&stage.join("model.json")).map(|_| ()),
    )
}

fn publish(
    output: &Path,
    model: &Value,
    verification: &Value,
    validate: impl FnOnce(&Path) -> Result<()>,
) -> Result<()> {
    use trading_infra::storage::atomic_json;
    ensure!(!output.exists(), "IMMUTABLE_OUTPUT_EXISTS");
    let name = output.file_name().context("OUTPUT_NAME")?.to_string_lossy();
    let stage = output.with_file_name(format!(
        ".{name}.staging-{}-{}",
        std::process::id(),
        chrono::Utc::now()
            .timestamp_nanos_opt()
            .context("STAGING_CLOCK")?
    ));
    fs::create_dir(&stage)?;
    // Failed staging is deliberately retained as evidence, never accepted by
    // the final artifact path. Both files must pass before directory publication.
    atomic_json::write_pretty(&stage.join("model.json"), model)?;
    atomic_json::write_pretty(&stage.join("verification.json"), verification)?;
    validate(&stage)?;
    fs::File::open(&stage)?.sync_all()?;
    ensure!(!output.exists(), "IMMUTABLE_OUTPUT_EXISTS");
    fs::rename(&stage, output)?;
    if let Some(parent) = output.parent() {
        fs::File::open(parent)?.sync_all()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn publication_is_complete_or_absent() {
        let root = std::env::temp_dir().join(format!(
            "wall-publish-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap()
        ));
        fs::create_dir(&root).unwrap();
        let output = root.join("candidate");
        assert!(
            publish(&output, &json!({}), &json!({}), |_| anyhow::bail!(
                "injected verification failure"
            ))
            .is_err()
        );
        assert!(!output.exists());
        publish(
            &output,
            &json!({"model":1}),
            &json!({"verified":true}),
            |p| {
                assert!(p.join("model.json").exists() && p.join("verification.json").exists());
                Ok(())
            },
        )
        .unwrap();
        assert!(output.join("verification.json").exists());
        assert!(publish(&output, &json!({}), &json!({}), |_| Ok(())).is_err());
        fs::remove_dir_all(&root).unwrap();
    }
    #[test]
    fn admission_requires_new_window_and_timely_decision() {
        assert!(admit(600000, 780100, 599999).is_ok());
        assert!(admit(600000, 780100, 600000).is_err());
        assert!(admit(600000, 782001, 599999).is_err());
        assert!(admit(600000, 779999, 599999).is_err());
        assert!(admit(i64::MAX, i64::MAX, 1).is_err());
    }
    #[test]
    fn package_hash_covers_nested_artifacts() {
        let mut v = serde_json::json!({"original":{"p":0.6},"expert":{"p":0.7}});
        let h = digest(&v).unwrap();
        v["expert"]["p"] = serde_json::json!(0.8);
        assert_ne!(h, digest(&v).unwrap());
    }
    #[test]
    fn tampered_envelope_and_invalid_tree_are_rejected() {
        assert!(FrozenWall::from_envelope(json!({"sha256":"bad","payload":{}})).is_err());
        let m = Model::fit(&[vec![1.]], &[0], 1, 0, 1).unwrap();
        let mut v = serde_json::to_value(m).unwrap();
        assert!(validate_tree_model(&v, 1).is_ok());
        v["trees"] = json!([{"Split":{"feature":1,"threshold":0.,"left":{"Leaf":[0.,0.,0.]},"right":{"Leaf":[0.,0.,0.]}}}]);
        assert!(validate_tree_model(&v, 1).is_err());
    }
    #[test]
    fn label_free_prediction_preserves_fallback_and_expert_vector() {
        let c = FrozenWall {
            payload: json!({"frozen_at_ms":599999,"original_file_sha256":"original"}),
            model: Model::fit(&[vec![1.]], &[0], 1, 0, 1).unwrap(),
            names: vec!["feature".into()],
            prior: [0.5, 0.25, 0.25],
            weight: 1.,
            identity: "candidate".into(),
        };
        let p = 0.6789123456789012_f64;
        let fallback = c
            .predict(600000, 780100, p, "original", &Value::Null, None)
            .unwrap();
        assert_eq!(
            fallback["final"][0].as_f64().unwrap().to_bits(),
            p.to_bits()
        );
        assert!(
            c.predict(600000, 780100, p, "wrong", &Value::Null, None)
                .is_err()
        );
        let wall = json!({"schema_version":"shock_candidate_future_oos.v3","window_start_ms":600000,"phase_ms":180000,
            "cutoff_ms":780000,"observed_at_ms":780100,"dynamic_wall":{"schema_version":"dynamic_wall_frame.v1",
            "cutoff_ms":780000,"latest_snapshot_ms":779900,"quality_reasons":[],"bid":{"wall_id":"b","visible_wall_count":1}}});
        let absent = c
            .predict(600000, 780100, p, "original", &wall, None)
            .unwrap();
        assert_eq!(absent["route"], "ORIGINAL_EXPERT_INPUT_UNAVAILABLE");
        let future = c
            .predict(
                600000,
                780100,
                p,
                "original",
                &wall,
                Some((&c.names, &[1.], 780101)),
            )
            .unwrap();
        assert_eq!(future["final"], fallback["final"]);
        let active = c
            .predict(
                600000,
                780100,
                p,
                "original",
                &wall,
                Some((&c.names, &[1.], 780100)),
            )
            .unwrap();
        assert_eq!(active["route"], "ACTIVE_WALL_EXPERT");
        assert_eq!(active["final"], json!([0.5, 0.25, 0.25]));
    }
}
