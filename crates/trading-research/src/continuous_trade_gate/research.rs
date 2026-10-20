//! Fixed, small chronological experiment; never launches collectors or promotes.
use super::{collection, digest, fit, Decision, Prior, PRIOR_SHA, PROTOCOL};
use crate::{
    available_joint_research::save,
    fixed_joint_oos::FrozenJoint,
    observable_depth_dataset::MatchingBase,
    observable_depth_training::{summarize, Prediction},
};
use anyhow::{ensure, Context, Result};
use chrono::{DateTime, FixedOffset, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{collections::BTreeMap, fs, path::Path};
use trading_infra::storage::atomic_file::{write_bytes, Durability, WritePolicy};

pub struct RunInputs<'a> {
    pub prior_dir: &'a Path,
    pub producer: &'a Path,
    pub collection: &'a Path,
    pub output: &'a Path,
}
#[derive(Serialize, Deserialize)]
pub struct RowPrediction {
    pub window_start_ms: i64,
    pub target_ms: i64,
    pub actual_up: bool,
    pub depth_eligible: bool,
    pub depth_rejection: Option<String>,
    pub radius_bps: Option<f64>,
    pub state: Decision,
    pub context_only: Decision,
}
fn time(s: &str) -> Result<i64> {
    Ok(DateTime::parse_from_rfc3339(s)?.timestamp_millis())
}
fn day(ms: i64) -> String {
    DateTime::<Utc>::from_timestamp_millis(ms)
        .expect("validated clock")
        .with_timezone(&FixedOffset::east_opt(28800).unwrap())
        .format("%Y-%m-%d")
        .to_string()
}
fn compare(rows: &[&RowPrediction]) -> Result<Value> {
    let mut result = serde_json::Map::new();
    for name in [
        "original_joint",
        "frozen_prior",
        "context_gate",
        "radius_gate",
    ] {
        let p = rows
            .iter()
            .map(|r| Prediction {
                window_start_ms: r.window_start_ms,
                target_ms: r.target_ms,
                actual_up: r.actual_up,
                eligible: r.depth_eligible,
                base: r.state.prior,
                enhanced: match name {
                    "original_joint" => r.state.original,
                    "frozen_prior" => r.state.prior,
                    "context_gate" => r.context_only.probability,
                    _ => r.state.probability,
                },
                weight: r.state.weight,
            })
            .collect::<Vec<_>>();
        result.insert(name.into(), summarize(&p.iter().collect::<Vec<_>>())?);
    }
    Ok(Value::Object(result))
}

pub fn run(a: &RunInputs<'_>) -> Result<()> {
    // These choices were fixed in the reviewed plan, not selected after scoring.
    let begin = time("2026-10-07T16:00:00Z")?;
    let test = time("2026-10-09T16:00:00Z")?;
    let end = time("2026-10-11T19:30:00Z")?;
    ensure!(!a.output.exists(), "IMMUTABLE_OUTPUT_EXISTS");
    let prior_bytes = fs::read(a.prior_dir.join("model.json"))?;
    ensure!(
        digest(&prior_bytes) == PRIOR_SHA,
        "STATE_WRONG_USER_SELECTED_PRIOR"
    );
    let prior_text = std::str::from_utf8(&prior_bytes)?;
    let prior = Prior::load(prior_text)?;
    let base = MatchingBase::load(a.prior_dir)?;
    ensure!(base.identity == prior.identity, "STATE_PRIOR_BASE_MISMATCH");
    let producer_bytes = fs::read(a.producer)?;
    let producer_sha = digest(&producer_bytes);
    ensure!(
        producer_sha == "5ca31bea55b13ab6dd366abde02e911f7ba0e97bdcf42b16999affe6807812c9",
        "STATE_PRODUCER_ID"
    );
    let producer: Value = serde_json::from_slice(&producer_bytes)?;
    for name in ["bases", "joint"] {
        ensure!(
            digest(
                producer[format!("{name}_json")]
                    .as_str()
                    .context("STATE_PRODUCER_DEPENDENCY")?
                    .as_bytes()
            ) == base.sources[format!("{name}_sha256")],
            "STATE_PRODUCER_BASE_MISMATCH"
        );
    }
    let frozen = FrozenJoint::load(a.producer)?;
    ensure!(
        begin > prior.cutoff && begin > frozen.cutoff(),
        "STATE_FUTURE_BASE"
    );
    fs::create_dir(a.output)?;
    let protocol = json!({"schema_version":PROTOCOL,"purpose":"small_state_gate_connectivity_experiment",
        "prior_sha256":PRIOR_SHA,"base_identity":prior.identity,"producer_sha256":producer_sha,
        "begin_ms":begin,"test_start_ms":test,"window_end_exclusive_ms":end,"purge_ms":2000,
        "gate_depth":1,"minimum_leaf":20,"lambda":0.01,"minimum_fit_and_eligible_test":40,
        "frozen":"original_joint_and_trade_expert_and_old_gate","fit":"state_gate_only_plus_context_gate_ablation",
        "feature_protocol":crate::adaptive_near_depth::LOCAL_CONTINUOUS_FEATURE_PROTOCOL,
        "depth_gate_indices":crate::adaptive_near_depth::gate_depth_indices(),
        "target":"T0+600s;features_through_T0+180s;not_entry_plus_600s",
        "evaluation":"exploratory_chronological_validation_not_pristine_future_oos",
        "calibration":false,"hyperparameter_search":false,"actionable":false,"promoted":false,
        "created_at_ms":Utc::now().timestamp_millis()});
    save(a.output, "protocol", &protocol)?;
    base.save_exact(a.prior_dir, a.output)?;
    for (name, bytes) in [
        ("prior_model.json", &prior_bytes),
        ("producer_model.json", &producer_bytes),
    ] {
        write_bytes(
            &a.output.join(name),
            bytes,
            WritePolicy::RejectExisting,
            Durability::FileAndParentSync,
        )?;
    }
    let evidence = collection::load(a.collection, &frozen, &producer_sha, begin, end)?;
    save(a.output, "evidence", &evidence)?;
    save(a.output, "dataset", &evidence.rows)?;
    let model = fit(prior_text, &evidence.rows, test, true)?;
    let context_model = fit(prior_text, &evidence.rows, test, false)?;
    let mut predictions = vec![];
    for r in evidence.rows.iter().filter(|r| r.window_start_ms >= test) {
        let state = model.predict(
            &prior.identity,
            r.window_start_ms,
            r.base,
            Some(&r.context),
            r.depth.as_deref(),
        )?;
        let context_only = context_model.predict(
            &prior.identity,
            r.window_start_ms,
            r.base,
            Some(&r.context),
            r.depth.as_deref(),
        )?;
        predictions.push(RowPrediction {
            window_start_ms: r.window_start_ms,
            target_ms: r.target_ms,
            actual_up: r.outcome == 0,
            depth_eligible: r.depth.is_some(),
            depth_rejection: r.depth_rejection.clone(),
            radius_bps: r.depth.as_ref().map(|d| d[0]),
            state,
            context_only,
        });
    }
    save(a.output, "model", &model)?;
    save(a.output, "context_gate_model", &context_model)?;
    save(a.output, "predictions", &predictions)?;
    let mut by_day = BTreeMap::new();
    for p in &predictions {
        by_day
            .entry(day(p.window_start_ms))
            .or_insert_with(Vec::new)
            .push(p);
    }
    let mut daily = BTreeMap::new();
    for (date, rows) in by_day {
        let eligible = rows
            .iter()
            .copied()
            .filter(|r| r.depth_eligible)
            .collect::<Vec<_>>();
        daily.insert(
            date,
            json!({"all_trade":compare(&rows)?,"eligible_depth":compare(&eligible)?}),
        );
    }
    let train = evidence
        .rows
        .iter()
        .filter(|r| r.target_ms + 2000 < test)
        .collect::<Vec<_>>();
    let train_depth = train.iter().filter(|r| r.depth.is_some()).count();
    let test_depth = predictions
        .iter()
        .filter(|r| r.depth_eligible)
        .collect::<Vec<_>>();
    let all = predictions.iter().collect::<Vec<_>>();
    let mut counts_by_day = BTreeMap::new();
    for r in &evidence.rows {
        let c = counts_by_day
            .entry(day(r.window_start_ms))
            .or_insert([0usize; 3]);
        c[0] += 1;
        if r.depth.is_some() {
            c[1] += 1;
        }
        if r.outcome == 0 {
            c[2] += 1;
        }
    }
    evidence.unchanged()?;
    ensure!(
        fs::read(a.prior_dir.join("model.json"))? == prior_bytes
            && fs::read(a.producer)? == producer_bytes,
        "STATE_MODEL_SOURCE_CHANGED"
    );
    let mut hashes = BTreeMap::new();
    for name in [
        "protocol",
        "bases",
        "joint",
        "prior_model",
        "producer_model",
        "evidence",
        "dataset",
        "model",
        "context_gate_model",
        "predictions",
    ] {
        hashes.insert(
            name,
            digest(&fs::read(a.output.join(format!("{name}.json")))?),
        );
    }
    let source_files = [
        "crates/trading-research/src/continuous_trade_gate.rs",
        "crates/trading-research/src/continuous_trade_gate/collection.rs",
        "crates/trading-research/src/continuous_trade_gate/research.rs",
        "crates/trading-research/src/dynamic_wall_gate.rs",
    ];
    let source_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .context("STATE_SOURCE_ROOT")?;
    let mut code = BTreeMap::new();
    for f in source_files {
        code.insert(f, digest(&fs::read(source_root.join(f))?));
    }
    let report = json!({"schema_version":PROTOCOL,"actionable":false,"promoted":false,
        "evaluation":"exploratory_chronological_validation","hashes":hashes,"code_sha256":code,
        "executable_sha256":digest(&fs::read(std::env::current_exe()?)?),
        "counts":{"scanned_windows":evidence.windows,"trade_rows":evidence.rows.len(),
            "train_trade":train.len(),"train_depth":train_depth,"test_trade":predictions.len(),"test_depth":test_depth.len(),
            "purged":evidence.rows.len()-train.len()-predictions.len(),"test_days":daily.len()},
        "date_counts_trade_depth_up":counts_by_day,"excluded":evidence.exclusions,"depth_fallbacks":evidence.depth_fallbacks,
        "replay_max_error":{"context":evidence.max_context_error,"base":evidence.max_base_error,"depth":evidence.max_depth_error},
        "all_trade":compare(&all)?,"eligible_depth":compare(&test_depth)?,"by_day":daily,
        "state_gate":model.gate,"context_gate":context_model.gate,"state_features":model.feature_names,
        "limitations":["small temporally clustered sample; no profitability proof","operationally inspected data, not untouched Future OOS",
            "old historical Brier 0.1822 is a different cohort, not an apples-to-apples target",
            "same-wall process/lifecycle not used","gate may ignore depth; no forced split or test-based retuning",
            "producer feature vectors replayed; raw tick-level trade generation not reaudited in this experiment" ]});
    save(a.output, "report", &report)?;
    tracing::info!(event_code="research.continuous_state_gate.completed",train_depth,test_depth=test_depth.len(),
        output=%a.output.display(),"Frozen-expert small state gate trained; no live promotion");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn output_collision_rejected_before_reading_or_mutating_sources() {
        let dir = std::env::temp_dir().join(format!(
            "state-gate-collision-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("sentinel"), b"preserved").unwrap();
        let missing = dir.join("does-not-exist");
        let err = run(&RunInputs {
            prior_dir: &missing,
            producer: &missing,
            collection: &missing,
            output: &dir,
        })
        .unwrap_err();
        assert_eq!(err.to_string(), "IMMUTABLE_OUTPUT_EXISTS");
        assert_eq!(fs::read(dir.join("sentinel")).unwrap(), b"preserved");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    }
}
