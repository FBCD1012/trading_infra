use anyhow::{ensure, Context, Result};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// Validate the recorded phase snapshot, not its unrelated reversal label.
pub fn validate_snapshot(v: &Value, model_cutoff: i64) -> Result<()> {
    ensure!(
        v["schema_version"] == "shock_candidate_future_oos.v3" && v["actionable"] == false,
        "OBSERVATION_SCHEMA"
    );
    let start = integer(v, "window_start_ms")?;
    let phase = integer(v, "phase_ms")?;
    ensure!(start > model_cutoff, "BASE_NOT_TIME_OUT_OF_SAMPLE");
    ensure!(matches!(phase, 120000 | 180000), "PHASE_MISMATCH");
    let cutoff = start.checked_add(phase).context("CLOCK_OVERFLOW")?;
    ensure!(integer(v, "cutoff_ms")? == cutoff, "PHASE_MISMATCH");
    ensure!(
        (cutoff..=cutoff.checked_add(2000).context("CLOCK_OVERFLOW")?)
            .contains(&integer(v, "observed_at_ms")?),
        "OBSERVATION_DEADLINE"
    );
    ensure!(
        v["event_id"].as_str() == Some(format!("shock-oos:BTCUSDT:{start}:{phase}").as_str()),
        "EVENT_IDENTITY_MISMATCH"
    );
    let wall = &v["dynamic_wall"];
    ensure!(
        wall["schema_version"] == "dynamic_wall_frame.v1" && integer(wall, "cutoff_ms")? == cutoff,
        "WALL_MISSING_OR_CLOCK"
    );
    ensure!(
        (cutoff - 2000..=cutoff).contains(&integer(wall, "latest_snapshot_ms")?)
            && wall["quality_reasons"]
                .as_array()
                .is_some_and(Vec::is_empty),
        "WALL_QUALITY"
    );
    ensure!(
        integer(&v["frozen_features"], "cutoff_ms")? == cutoff,
        "TRADE_FEATURE_CLOCK"
    );
    let windows = v["frozen_features"]["windows"]
        .as_array()
        .context("TRADE_WINDOWS_MISSING")?;
    for h in [5000, 15000, 30000] {
        ensure!(
            windows
                .iter()
                .filter(|w| w["horizon_ms"].as_i64() == Some(h))
                .count()
                == 1,
            "TRADE_WINDOW_DUPLICATE_OR_MISSING"
        );
    }
    Ok(())
}

fn integer(v: &Value, key: &str) -> Result<i64> {
    v[key]
        .as_i64()
        .with_context(|| format!("MISSING_INTEGER:{key}"))
}

pub fn validate_dataset_row(v: &Value, model_cutoff: i64) -> Result<()> {
    let start = integer(v, "window_start_ms")?;
    ensure!(start > model_cutoff, "BASE_NOT_TIME_OUT_OF_SAMPLE");
    ensure!(
        integer(v, "target_ms")? == start.checked_add(600000).context("CLOCK_OVERFLOW")?,
        "NOT_FIXED_T0_600_TARGET"
    );
    for name in ["strike", "terminal_price"] {
        ensure!(
            v[name].as_f64().is_some_and(|x| x.is_finite() && x > 0.),
            "INVALID_PRICE"
        );
    }
    ensure!(
        matches!(v["outcome"].as_u64(), Some(0..=2)),
        "INVALID_OUTCOME"
    );
    let phases = v["phases"].as_array().context("PHASES_MISSING")?;
    ensure!(phases.len() == 2, "PHASE_COUNT");
    for (i, p) in phases.iter().enumerate() {
        let phase = if i == 0 { 120 } else { 180 };
        ensure!(integer(p, "phase")? == phase, "PHASE_MISMATCH");
        let cutoff = start + phase * 1000;
        ensure!(
            (cutoff..=cutoff + 2000).contains(&integer(p, "available_at_ms")?),
            "OBSERVATION_DEADLINE"
        );
        for (key, width) in [
            ("direction", i + 1),
            ("path", if i == 0 { 6 } else { 9 }),
            ("trade", 27),
            ("wall", 30),
        ] {
            let a = p[key].as_array().context("FEATURES_MISSING")?;
            ensure!(
                a.len() == width && a.iter().all(|x| x.as_f64().is_some_and(f64::is_finite)),
                "FEATURE_DIMENSION_OR_VALUE:{key}"
            );
            if key == "direction" {
                ensure!(
                    a.iter().all(|x| (0.0..=1.).contains(&x.as_f64().unwrap())),
                    "PROBABILITY_RANGE"
                );
            }
        }
    }
    ensure!(
        phases[0]["direction"][0] == phases[1]["direction"][0],
        "M2_IDENTITY_MISMATCH"
    );
    Ok(())
}

pub fn profile_observations(rows: &[Value], model_cutoff: i64) -> Value {
    let mut unique = BTreeMap::new();
    let mut conflicts = BTreeSet::new();
    let mut duplicates = 0;
    let mut missing_id = 0;
    for row in rows {
        let Some(id) = row["event_id"].as_str() else {
            missing_id += 1;
            continue;
        };
        if let Some(old) = unique.insert(id, row) {
            if old == row {
                duplicates += 1;
            } else {
                conflicts.insert(id);
            }
        }
    }
    let mut reasons: BTreeMap<String, usize> = BTreeMap::new();
    let mut windows: BTreeMap<i64, BTreeSet<i64>> = BTreeMap::new();
    let mut dates = BTreeSet::new();
    let mut candidates = 0;
    let mut no_active_wall = 0;
    for (id, row) in &unique {
        if conflicts.contains(id) {
            continue;
        }
        if let Err(e) = validate_snapshot(row, model_cutoff) {
            *reasons.entry(e.to_string()).or_default() += 1;
            continue;
        }
        candidates += 1;
        let start = row["window_start_ms"].as_i64().unwrap();
        windows
            .entry(start)
            .or_default()
            .insert(row["phase_ms"].as_i64().unwrap());
        dates.insert(start.div_euclid(86400000));
        let w = &row["dynamic_wall"];
        if w["bid"].is_null() && w["ask"].is_null() {
            no_active_wall += 1;
        }
    }
    serde_json::json!({"rows":rows.len(),"unique_event_ids":unique.len(),"missing_event_id":missing_id,
      "candidate_rows":candidates,"candidate_windows":windows.len(),"covered_utc_days":dates.len(),
      "paired_windows":windows.values().filter(|p|p.contains(&120000)&&p.contains(&180000)).count(),
      "phase180_windows":windows.values().filter(|p|p.contains(&180000)).count(),
      "first_window_ms":windows.keys().next(),"last_window_ms":windows.keys().next_back(),
      "conflicting_ids":conflicts.len(),"exact_duplicate_rows":duplicates,"rejections":reasons,
      "fresh_snapshots_without_active_wall":no_active_wall,
      "training_ready":false,"remaining_checks":["recorded feature values","base input reconstruction","fixed target labels","quality selection and rejection joins","snapshot/input availability provenance"]})
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn snapshot() -> Value {
        json!({"schema_version":"shock_candidate_future_oos.v3","actionable":false,
          "event_id":"shock-oos:BTCUSDT:600000:180000", "window_start_ms":600000,
          "phase_ms":180000,"cutoff_ms":780000,"observed_at_ms":780100,
          "frozen_features":{"cutoff_ms":780000,"windows":[
            {"horizon_ms":5000}, {"horizon_ms":15000}, {"horizon_ms":30000}]},
          "dynamic_wall":{"schema_version":"dynamic_wall_frame.v1","cutoff_ms":780000,
            "latest_snapshot_ms":779900,"history_span_ms":30000,"quality_reasons":[],
            "bid":null,"ask":null}})
    }
    #[test]
    fn accepts_a_fresh_snapshot_without_an_active_wall() {
        assert!(validate_snapshot(&snapshot(), 599999).is_ok());
    }
    #[test]
    fn rejects_future_trained_base() {
        assert!(validate_snapshot(&snapshot(), 600000).is_err());
    }
    #[test]
    fn rejects_wrong_phase_and_clock() {
        let mut v = snapshot();
        v["phase_ms"] = json!(90000);
        assert!(validate_snapshot(&v, 1).is_err());
        let mut v = snapshot();
        v["cutoff_ms"] = json!(780001);
        assert!(validate_snapshot(&v, 1).is_err());
    }
    #[test]
    fn rejects_future_wall_even_if_received_before_decision() {
        let mut v = snapshot();
        v["dynamic_wall"]["latest_snapshot_ms"] = json!(780050);
        assert!(validate_snapshot(&v, 1).is_err());
    }
    #[test]
    fn rejects_missing_or_degraded_wall() {
        let mut v = snapshot();
        v["dynamic_wall"] = Value::Null;
        assert!(validate_snapshot(&v, 1).is_err());
        let mut v = snapshot();
        v["dynamic_wall"]["quality_reasons"] = json!(["DEPTH_STALE"]);
        assert!(validate_snapshot(&v, 1).is_err());
    }
    #[test]
    fn rejects_late_observation_and_trade_clock_mismatch() {
        let mut v = snapshot();
        v["observed_at_ms"] = json!(782001);
        assert!(validate_snapshot(&v, 1).is_err());
        let mut v = snapshot();
        v["frozen_features"]["cutoff_ms"] = json!(780100);
        assert!(validate_snapshot(&v, 1).is_err());
    }
    #[test]
    fn duplicate_events_do_not_inflate_windows_and_conflicts_are_excluded() {
        let a = snapshot();
        let mut b = a.clone();
        b["phase_ms"] = json!(120000);
        b["cutoff_ms"] = json!(720000);
        b["observed_at_ms"] = json!(720100);
        b["event_id"] = json!("shock-oos:BTCUSDT:600000:120000");
        b["frozen_features"]["cutoff_ms"] = json!(720000);
        b["dynamic_wall"]["cutoff_ms"] = json!(720000);
        b["dynamic_wall"]["latest_snapshot_ms"] = json!(719900);
        let p = profile_observations(&[a.clone(), a.clone(), b.clone()], 1);
        assert_eq!(p["paired_windows"], 1);
        assert_eq!(p["exact_duplicate_rows"], 1);
        let mut conflict = a.clone();
        conflict["dynamic_wall"]["latest_snapshot_ms"] = json!(779950);
        let p = profile_observations(&[a, conflict, b], 1);
        assert_eq!(p["paired_windows"], 0);
        assert_eq!(p["conflicting_ids"], 1);
    }
    #[test]
    fn fixed_target_contract_rejects_rolling_target_and_bad_dimensions() {
        let mut v = json!({"window_start_ms":600000,"target_ms":1200000,"strike":100.,"terminal_price":101.,"outcome":0,
          "phases":[{"phase":120,"available_at_ms":720100,"direction":[0.4],"path":vec![1.;6],"trade":vec![1.;27],"wall":vec![1.;30]},
           {"phase":180,"available_at_ms":780100,"direction":[0.4,0.6],"path":vec![1.;9],"trade":vec![1.;27],"wall":vec![1.;30]}]});
        assert!(validate_dataset_row(&v, 1).is_ok());
        v["target_ms"] = json!(1380000);
        assert!(validate_dataset_row(&v, 1).is_err());
        v["target_ms"] = json!(1200000);
        v["phases"][1]["wall"] = json!([]);
        assert!(validate_dataset_row(&v, 1).is_err());
    }
}
