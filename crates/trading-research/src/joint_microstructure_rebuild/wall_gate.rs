//! Conditional research routing; the original frozen joint remains the fallback.
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs, io::Read, path::Path};

/// Paired historical routing audit. No fitting or test-dependent expert selection.
/// Existing calibrated expert probabilities are preserved when the gate opens.
pub fn evaluate(input: &Path, observations: &Path, experts: &Path, output: &Path) -> Result<()> {
    use crate::raw_joint_model::sha;
    use trading_infra::storage::atomic_json;
    ensure!(!output.exists(), "IMMUTABLE_OUTPUT_EXISTS");
    let source: Value = serde_json::from_slice(&fs::read(input.join("report.json"))?)?;
    let prior: Value = serde_json::from_slice(&fs::read(experts.join("report.json"))?)?;
    ensure!(
        source["dataset_sha256"] == sha(&input.join("dataset.json"))?
            && source["dataset_sha256"] == prior["dataset_sha256"]
            && prior["predictions_sha256"] == sha(&experts.join("predictions.json"))?,
        "INPUT_IDENTITY"
    );
    let byte_count = source["observation_bytes"]
        .as_u64()
        .context("SOURCE_BYTES")?;
    let mut bytes = Vec::new();
    fs::File::open(observations)?
        .take(byte_count)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 == byte_count
            && source["observation_sha256"] == format!("{:x}", Sha256::digest(&bytes)),
        "OBSERVATION_PREFIX_IDENTITY"
    );
    let mut snapshots = BTreeMap::new();
    for line in std::str::from_utf8(&bytes)?
        .lines()
        .filter(|s| !s.is_empty())
    {
        let o: Value = serde_json::from_str(line)?;
        if o["phase_ms"].as_i64() != Some(180_000) {
            continue;
        }
        let key = (
            o["window_start_ms"].as_i64().context("SOURCE_WINDOW")?,
            o["observed_at_ms"].as_i64().context("SOURCE_ASOF")?,
        );
        if let Some(old) = snapshots.insert(key, o.clone()) {
            ensure!(old == o, "CONFLICTING_OBSERVATION");
        }
    }
    let dataset: Vec<Value> = serde_json::from_slice(&fs::read(input.join("dataset.json"))?)?;
    let mut by_window = BTreeMap::new();
    for row in &dataset {
        ensure!(
            by_window
                .insert(row["window_start_ms"].as_i64().context("WINDOW")?, row)
                .is_none(),
            "DUPLICATE_WINDOW"
        );
    }
    let mut predictions: Vec<Value> =
        serde_json::from_slice(&fs::read(experts.join("predictions.json"))?)?;
    let mut active = 0;
    let mut unchanged = [0usize; 2];
    for prediction in &mut predictions {
        let start = prediction["window_start_ms"]
            .as_i64()
            .context("TEST_WINDOW")?;
        let row = by_window.get(&start).context("TEST_JOIN")?;
        ensure!(
            row["outcome"] == prediction["outcome"] && row["target_ms"] == prediction["target_ms"],
            "LABEL_JOIN"
        );
        let base = row["frozen_joint_probability"]
            .as_f64()
            .context("FROZEN_PROBABILITY")?;
        ensure!(
            prediction["frozen_joint"][0]
                .as_f64()
                .context("BASE")?
                .to_bits()
                == base.to_bits(),
            "FROZEN_DRIFT"
        );
        let phase = row["phases"]
            .as_array()
            .context("PHASES")?
            .iter()
            .find(|p| p["phase"] == 180)
            .context("PHASE180")?;
        let observed_at = phase["available_at_ms"].as_i64().context("ASOF")?;
        let snapshot = snapshots
            .get(&(start, observed_at))
            .context("EXACT_SNAPSHOT_JOIN")?;
        let allowed = eligible(snapshot, start);
        active += usize::from(allowed);
        prediction["wall_gate_open"] = json!(allowed);
        for (i, (expert, name)) in [
            ("rebuilt_wall", "gated_wall"),
            ("rebuilt_trade_wall", "gated_trade_wall"),
        ]
        .into_iter()
        .enumerate()
        {
            // Keep the complete 3-class probability on the expert branch. Do
            // not silently convert its FLAT mass into DOWN for metric scoring.
            let p: super::model::Probability = serde_json::from_value(prediction[expert].clone())?;
            ensure!(
                p.iter().all(|v| v.is_finite() && (0.0..=1.0).contains(v))
                    && (p.iter().sum::<f64>() - 1.).abs() < 1e-8,
                "EXPERT_PROBABILITY"
            );
            let up = route(base, allowed, 1.0, || Ok(p[0]))?;
            let result = if allowed { p } else { [up, 1. - up, 0.] };
            ensure!(result[0].to_bits() == up.to_bits(), "ROUTE_DRIFT");
            if !allowed {
                ensure!(result[0].to_bits() == base.to_bits(), "FALLBACK_DRIFT");
            }
            unchanged[i] += usize::from(result[0].to_bits() == base.to_bits());
            prediction[name] = json!(result);
        }
    }
    let results = ["frozen_joint", "gated_wall", "gated_trade_wall"]
        .iter()
        .map(|name| super::cross_date::summarize(&predictions, name))
        .collect::<Result<Vec<_>>>()?;
    fs::create_dir_all(output)?;
    atomic_json::write_pretty(&output.join("predictions.json"), &predictions)?;
    atomic_json::write_pretty(
        &output.join("report.json"),
        &json!({
            "schema_version":"joint_active_wall_router_audit.v1","dataset_sha256":source["dataset_sha256"],
            "source_report_sha256":sha(&input.join("report.json"))?,"expert_report_sha256":sha(&experts.join("report.json"))?,
            "observation_prefix_sha256":source["observation_sha256"],"observation_bytes":byte_count,
            "predictions_sha256":sha(&output.join("predictions.json"))?,"test_rows":predictions.len(),
            "active_wall_rows":active,"fallback_rows":predictions.len()-active,"bit_exact_unchanged_rows":unchanged,
            "results":results,"future_oos":false,"actionable":false,
            "contract":"original frozen joint unless phase180 current active quality-valid wall; then existing expert unchanged",
            "limitations":["Historical inspected development dates, not new OOS", "Existing experts trained on all paired rows, not active-wall-only retraining", "Paired full-evidence cohort does not measure real-world unavailable-wall coverage", "No test-dependent threshold, blending weight or expert selection"],
            "source_limitations":source["limitations"]
        }),
    )?;
    Ok(())
}

pub fn eligible(observation: &Value, start: i64) -> bool {
    let Some(cutoff) = start.checked_add(180_000) else {
        return false;
    };
    let Some(deadline) = cutoff.checked_add(2_000) else {
        return false;
    };
    let wall = &observation["dynamic_wall"];
    observation["schema_version"] == "shock_candidate_future_oos.v3"
        && observation["window_start_ms"].as_i64() == Some(start)
        && observation["phase_ms"].as_i64() == Some(180_000)
        && observation["cutoff_ms"].as_i64() == Some(cutoff)
        && observation["observed_at_ms"].as_i64().is_some_and(|t| (cutoff..=deadline).contains(&t))
        && wall["schema_version"] == "dynamic_wall_frame.v1"
        && wall["cutoff_ms"].as_i64() == Some(cutoff)
        && wall["latest_snapshot_ms"].as_i64().is_some_and(|t| t <= cutoff && cutoff.saturating_sub(t) <= 2_000)
        && wall["quality_reasons"].as_array().is_some_and(Vec::is_empty)
        // v1 selects an active wall before its historical fallback. A non-null
        // side alone is insufficient: historical-only sides have count zero.
        && ["bid", "ask"].iter().any(|side| {
            wall[side]["visible_wall_count"].as_u64().is_some_and(|n| n > 0)
                && wall[side]["wall_id"].as_str().is_some_and(|id| !id.is_empty())
        })
}

pub fn route(
    base: f64,
    allowed: bool,
    weight: f64,
    expert: impl FnOnce() -> Result<f64>,
) -> Result<f64> {
    ensure!(
        base.is_finite() && (0.0..=1.0).contains(&base),
        "INVALID_FROZEN_PROBABILITY"
    );
    ensure!(
        weight.is_finite() && (0.0..=1.0).contains(&weight),
        "INVALID_INTERVENTION_WEIGHT"
    );
    if !allowed || weight == 0.0 {
        return Ok(base);
    }
    let Ok(p) = expert() else { return Ok(base) };
    if !p.is_finite() || !(0.0..=1.0).contains(&p) {
        return Ok(base);
    }
    if weight == 1.0 {
        return Ok(p);
    }
    Ok((1.0 - weight) * base + weight * p)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn observation() -> Value {
        json!({"schema_version":"shock_candidate_future_oos.v3","window_start_ms":0,"phase_ms":180000,"cutoff_ms":180000,"observed_at_ms":180100,"dynamic_wall":{"schema_version":"dynamic_wall_frame.v1","cutoff_ms":180000,"latest_snapshot_ms":179900,"quality_reasons":[],"bid":{"wall_id":"b","visible_wall_count":1},"ask":null}})
    }
    #[test]
    fn only_current_quality_active_wall_opens_gate() {
        let o = observation();
        assert!(eligible(&o, 0));
        let mut h = o.clone();
        h["dynamic_wall"]["bid"]["visible_wall_count"] = json!(0);
        assert!(!eligible(&h, 0));
        let mut stale = o.clone();
        stale["dynamic_wall"]["latest_snapshot_ms"] = json!(177999);
        assert!(!eligible(&stale, 0));
        let mut bad = o.clone();
        bad["dynamic_wall"]["quality_reasons"] = json!(["GAP"]);
        assert!(!eligible(&bad, 0));
        assert!(!eligible(&Value::Null, 0));
        assert!(!eligible(&o, 600000));
    }
    #[test]
    fn fallback_is_bit_exact_and_never_evaluates_expert() {
        let p = 0.6789123456789012;
        assert_eq!(
            route(p, false, 1., || panic!("must not evaluate"))
                .unwrap()
                .to_bits(),
            p.to_bits()
        );
        assert_eq!(
            route(p, true, 0., || panic!("zero intervention"))
                .unwrap()
                .to_bits(),
            p.to_bits()
        );
        assert_eq!(route(p, true, 1., || Ok(0.2)).unwrap(), 0.2);
        assert_eq!(
            route(p, true, 1., || anyhow::bail!("unavailable"))
                .unwrap()
                .to_bits(),
            p.to_bits()
        );
        assert!(route(f64::NAN, false, 0., || Ok(0.2)).is_err());
    }

    #[test]
    fn gate_rejects_future_missing_and_wrong_identity() {
        for (field, value) in [
            ("latest_snapshot_ms", json!(180001)),
            ("quality_reasons", Value::Null),
            ("schema_version", json!("unknown")),
        ] {
            let mut o = observation();
            o["dynamic_wall"][field] = value;
            assert!(!eligible(&o, 0));
        }
        let mut late = observation();
        late["observed_at_ms"] = json!(182001);
        assert!(!eligible(&late, 0));
        let mut missing_id = observation();
        missing_id["dynamic_wall"]["bid"]["wall_id"] = Value::Null;
        assert!(!eligible(&missing_id, 0));
        assert!(!eligible(&observation(), i64::MAX));
    }

    #[test]
    fn invalid_expert_falls_back_and_active_wall_can_leave_probability_unchanged() {
        let p = 0.6789123456789012_f64;
        for bad in [f64::NAN, f64::INFINITY, -0.1, 1.1] {
            assert_eq!(
                route(p, true, 1., || Ok(bad)).unwrap().to_bits(),
                p.to_bits()
            );
        }
        assert_eq!(route(p, true, 1., || Ok(p)).unwrap().to_bits(), p.to_bits());
        assert!(route(p, true, 1.1, || Ok(p)).is_err());
        assert!((route(0.6, true, 0.5, || Ok(0.4)).unwrap() - 0.5).abs() < 1e-15);
    }
}
