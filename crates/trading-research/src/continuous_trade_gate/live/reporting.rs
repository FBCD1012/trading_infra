//! Authoritative session projection. Rendering never decides opportunity eligibility.
use crate::observable_depth_training::{summarize, Prediction as MetricRow};
use anyhow::{Context, Result};
use serde_json::{json, Value};
use std::collections::BTreeMap;

pub(super) fn collection(current: &Value, baseline: &Value, healthy: bool) -> Value {
    let counts = |now: &Value, before: &Value, counter: &str| {
        let new = now[counter].as_u64();
        let old = before[counter].as_u64();
        json!({"added":new.zip(old).and_then(|(n,b)|n.checked_sub(b)),"total":new,
            "pending":now["pending"],"counter_reset":new.zip(old).is_some_and(|(n,b)|n<b)})
    };
    json!({"status":if healthy {current["runtime_status"].as_str().unwrap_or("UNAVAILABLE")}else{"SOURCE_BLOCKED"},
        "updated_at_ms":current["updated_at_ms"],
        "trade":counts(&current["training_progress"]["trade"],&baseline["training_progress"]["trade"],"settled"),
        "continuous":counts(&current["training_progress"]["continuous"],&baseline["training_progress"]["continuous"],"settled"),
        "process":counts(&current["process_progress"],&baseline["process_progress"],"paired")})
}

pub(super) fn session(
    predictions: &BTreeMap<i64, Value>,
    settlements: &BTreeMap<i64, Value>,
    started: i64,
    now: i64,
    healthy: bool,
) -> Result<Value> {
    let current = predictions
        .iter()
        .filter(|(_, p)| p["process_started_ms"] == started)
        .collect::<Vec<_>>();
    let mut points = vec![];
    let mut selected_points = vec![];
    for (t, p) in &current {
        if let Some(s) = settlements.get(t).filter(|s| s["status"] == "VALID") {
            let row = MetricRow {
                window_start_ms: **t,
                target_ms: p["target_ms"].as_i64().context("STATE_TARGET")?,
                actual_up: s["actual_up"].as_bool().context("STATE_LABEL")?,
                eligible: p["depth_eligible"] == true,
                base: p["state"]["prior"].as_f64().context("STATE_PRIOR")?,
                enhanced: p["state"]["probability"]
                    .as_f64()
                    .context("STATE_PROBABILITY")?,
                weight: p["state"]["weight"].as_f64().context("STATE_WEIGHT")?,
            };
            if p["opportunity"]["selected"] == true {
                selected_points.push(row.clone());
            }
            points.push(row);
        }
    }
    let selected = current
        .iter()
        .filter(|(_, p)| p["opportunity"]["selected"] == true)
        .count();
    let active = current
        .last()
        .filter(|(t, p)| {
            healthy
                && !settlements.contains_key(t)
                && p["opportunity"]["selected"] == true
                && p["target_ms"].as_i64().is_some_and(|t| now < t)
        })
        .map(|(_, p)| {
            // Phase evidence stays in the sealed prediction, not every heartbeat.
            json!({"window_start_ms":p["window_start_ms"],"target_ms":p["target_ms"],
                "decision_at_ms":p["decision_at_ms"],"prediction_sha256":p["record_sha256"],
                "opportunity":p["opportunity"],"radius_bps":p["radius_bps"],
                "state":{"route":p["state"]["route"],"weight":p["state"]["weight"],
                    "original":p["state"]["original"],"expert":p["state"]["expert"],
                    "probability":p["state"]["probability"]}})
        });
    let last_settlement = current.iter().rev().find_map(|(t, p)| {
        if p["opportunity"]["selected"] != true {
            return None;
        }
        settlements.get(t).map(|s| {
            json!({"window_start_ms":t,"target_ms":p["target_ms"],
            "opportunity":p["opportunity"],"status":s["status"],"actual_up":s["actual_up"],
            "strike_price":s["strike_price"],"price":s["price"],
            "hit":s["actual_up"].as_bool().map(|up|up == (p["opportunity"]["direction"] == "UP"))})
        })
    });
    Ok(
        json!({"started_at_ms":started,"predictions":current.len(),"selected_predictions":selected,
        "filtered":current.len()-selected,"scored":points.len(),"selected_scored":selected_points.len(),
        "pending":current.iter().filter(|(t,_)|!settlements.contains_key(t)).count(),
        "selected_pending":current.iter().filter(|(t,p)|!settlements.contains_key(t)&&p["opportunity"]["selected"]==true).count(),
        "active_opportunity":active,"latest_settlement":last_settlement,
        "all":summarize(&points.iter().collect::<Vec<_>>())?["enhanced"],
        "selected":summarize(&selected_points.iter().collect::<Vec<_>>())?["enhanced"]}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn active_opportunity_keeps_the_probabilities_needed_by_the_decision_panel() {
        let started = 100;
        let mut predictions = BTreeMap::new();
        predictions.insert(
            600_000,
            json!({
                "process_started_ms": started,
                "window_start_ms": 600_000,
                "target_ms": 1_200_000,
                "decision_at_ms": 781_000,
                "record_sha256": "record",
                "radius_bps": 4.67,
                "opportunity": {"selected": true, "direction": "UP", "direction_probability": 0.617},
                "state": {"route": "CONTINUOUS_STATE_GATE", "original": 0.584,
                    "expert": 0.642, "probability": 0.617, "weight": 0.531}
            }),
        );
        let report = session(&predictions, &BTreeMap::new(), started, 800_000, true).unwrap();
        let state = &report["active_opportunity"]["state"];
        assert_eq!(state["original"], 0.584);
        assert_eq!(state["expert"], 0.642);
        assert_eq!(state["weight"], 0.531);
        assert_eq!(state["probability"], 0.617);
    }
}
