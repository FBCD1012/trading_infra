//! Special-signal research contract, separate from production inference.
use crate::trade_wall_comparison::{features, Row};
use crate::trade_wall_stages::{weights, WeightedNode};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

fn n(v: &Value, key: &str) -> Result<f64> {
    v[key]
        .as_f64()
        .filter(|n| n.is_finite())
        .with_context(|| format!("special signal missing/nonfinite {key}"))
}
fn push(x: &mut Vec<f64>, names: &mut Vec<String>, name: impl Into<String>, value: f64) {
    names.push(name.into());
    x.push(value);
}

pub(crate) fn recovery_metrics(mut value: Value) -> Value {
    match &mut value {
        Value::Object(map) => {
            if let Some(rate) = map.remove("up_rate") {
                map.insert("recovery_rate".into(), rate);
            }
            for v in map.values_mut() {
                *v = recovery_metrics(v.take());
            }
        }
        Value::Array(items) => {
            for v in items {
                *v = recovery_metrics(v.take());
            }
        }
        _ => {}
    }
    value
}

pub(crate) fn trade_signals(v: &Value) -> Result<(Vec<f64>, Vec<String>)> {
    let f = &v["transition_facts"];
    let initial = &f["initial_attack"];
    let second = &f["second_attack"];
    ensure!(
        initial.is_object() && (second.is_null() || second.is_object()),
        "invalid attack structure"
    );
    let mut x = Vec::new();
    let mut names = Vec::new();
    let direction = match v["recovery_direction"].as_str() {
        Some("UP") => 1.0,
        Some("DOWN") => -1.0,
        _ => anyhow::bail!("invalid recovery direction"),
    };
    push(&mut x, &mut names, "recovery_direction", direction);
    push(&mut x, &mut names, "state_age_ms", n(v, "state_age_ms")?);
    for key in [
        "continuing_pressure_quote",
        "continuing_aligned_displacement_bps",
        "reclaim_bps",
        "extreme_penetration_bps",
        "outside_extreme_duration_ms",
        "outside_extreme_quote",
        "post_retest_reclaim_bps",
    ] {
        let value = n(f, key)?;
        push(&mut x, &mut names, key, value);
    }
    for (prefix, a) in [("initial", initial), ("second", second)] {
        push(
            &mut x,
            &mut names,
            format!("{prefix}_present"),
            f64::from(a.is_object()),
        );
        for key in [
            "trade_count",
            "aggressive_quote",
            "aligned_displacement_bps",
            "path_length_bps",
        ] {
            push(
                &mut x,
                &mut names,
                format!("{prefix}_{key}"),
                if a.is_null() { 0.0 } else { n(a, key)? },
            );
        }
    }
    let quote = n(initial, "aggressive_quote")?;
    ensure!(quote >= 0.0, "negative initial quote");
    push(
        &mut x,
        &mut names,
        "continuing_ratio_known",
        f64::from(quote > 0.0),
    );
    push(
        &mut x,
        &mut names,
        "continuing_to_initial_quote",
        if quote > 0.0 {
            n(f, "continuing_pressure_quote")? / quote
        } else {
            0.0
        },
    );
    let path = n(initial, "path_length_bps")?;
    ensure!(path >= 0.0, "negative initial path");
    push(
        &mut x,
        &mut names,
        "initial_efficiency_known",
        f64::from(path > 0.0),
    );
    push(
        &mut x,
        &mut names,
        "initial_path_efficiency",
        if path > 0.0 {
            n(initial, "aligned_displacement_bps")?.abs() / path
        } else {
            0.0
        },
    );
    for key in ["aggressive_quote", "aligned_displacement_bps"] {
        push(
            &mut x,
            &mut names,
            format!("second_minus_initial_{key}"),
            if second.is_null() {
                0.0
            } else {
                n(second, key)? - n(initial, key)?
            },
        );
    }
    ensure!(x.iter().all(|n| n.is_finite()), "nonfinite derived signal");
    Ok((x, names))
}

pub(crate) fn wall_signals(v: &Value, recovery_up: bool) -> Result<(Vec<f64>, Vec<String>)> {
    let mut x = Vec::new();
    let mut names = Vec::new();
    for (prefix, side) in [
        ("impacted", if recovery_up { "bid" } else { "ask" }),
        ("opposite", if recovery_up { "ask" } else { "bid" }),
    ] {
        let w = v.get(side).context("wall side absent from schema")?;
        ensure!(w.is_object() || w.is_null(), "invalid wall side");
        push(
            &mut x,
            &mut names,
            format!("{prefix}_present"),
            f64::from(w.is_object()),
        );
        for key in [
            "current_distance_bps",
            "peak_notional_usdt",
            "cancellation_ratio",
            "execution_ratio",
            "refill_ratio",
            "quantity_change_ratio",
            "approach_bps",
            "relative_distance_change_bps",
            "confirmed_wall_count",
            "absorbing_wall_count",
        ] {
            let value = if w.is_null() { 0.0 } else { n(w, key)? };
            push(&mut x, &mut names, format!("{prefix}_{key}"), value);
        }
        let near = w.is_object() && n(w, "current_distance_bps")? <= 1.0;
        push(
            &mut x,
            &mut names,
            format!("{prefix}_near"),
            f64::from(near),
        );
        let latency = w["refill_latency_upper_bound_ms"].as_f64();
        ensure!(
            latency.is_none_or(|n| n.is_finite() && n >= 0.0),
            "invalid refill latency"
        );
        push(
            &mut x,
            &mut names,
            format!("{prefix}_refill_latency_known"),
            f64::from(latency.is_some()),
        );
        push(
            &mut x,
            &mut names,
            format!("{prefix}_refill_latency_ms"),
            latency.unwrap_or(0.0),
        );
    }
    let impacted = &v[if recovery_up { "bid" } else { "ask" }];
    let opposite = &v[if recovery_up { "ask" } else { "bid" }];
    let both = impacted.is_object() && opposite.is_object();
    push(&mut x, &mut names, "both_walls_present", f64::from(both));
    let ratio = if both {
        let a = n(impacted, "peak_notional_usdt")?;
        let b = n(opposite, "peak_notional_usdt")?;
        ensure!(a >= 0.0 && b >= 0.0, "negative wall notional");
        a.ln_1p() - b.ln_1p()
    } else {
        0.0
    };
    push(
        &mut x,
        &mut names,
        "impacted_minus_opposite_log_notional",
        ratio,
    );
    Ok((x, names))
}

#[derive(Serialize, Deserialize)]
pub(crate) struct SignalTree {
    node: WeightedNode,
    feature_count: usize,
}
impl SignalTree {
    pub(crate) fn fit(rows: &[Row], model: usize, depth: usize, min_weight: f64) -> Result<Self> {
        ensure!(!rows.is_empty(), "empty special training rows");
        Ok(Self {
            feature_count: features(&rows[0], model).len(),
            node: WeightedNode::fit(
                &rows.iter().map(|r| features(r, model)).collect::<Vec<_>>(),
                &rows.iter().map(|r| r.up).collect::<Vec<_>>(),
                &weights(rows),
                depth,
                min_weight,
            )?,
        })
    }
    pub(crate) fn predict(&self, row: &Row, model: usize) -> Result<f64> {
        let x = features(row, model);
        ensure!(
            x.len() == self.feature_count && x.iter().all(|n| n.is_finite()),
            "invalid special feature width/value"
        );
        Ok(self.node.predict(&x))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn recovery_metrics_never_claim_an_up_rate() {
        let raw = json!({"test":{"up_rate":0.6},"stage":[{"up_rate":0.4,"auc":0.5}]});
        let out = recovery_metrics(raw);
        assert_eq!(out["test"]["recovery_rate"], json!(0.6));
        assert!(out["test"].get("up_rate").is_none());
        assert_eq!(out["stage"][0]["recovery_rate"], json!(0.4));
    }

    #[test]
    fn prediction_rejects_wrong_feature_width() {
        let rows: Vec<_> = (0..100)
            .map(|i| Row {
                id: i.to_string(),
                episode: i.to_string(),
                t: i,
                target: i + 600000,
                up: i > 49,
                trade: vec![i as f64],
                wall: vec![0.0],
            })
            .collect();
        let tree = SignalTree::fit(&rows, 0, 2, 25.0).unwrap();
        let mut wrong = rows[0].clone();
        wrong.trade.push(1.0);
        assert!(tree.predict(&wrong, 0).is_err());
    }

    #[test]
    fn repeated_event_cannot_create_a_supported_leaf() {
        let mut rows: Vec<_> = (0..100)
            .map(|i| Row {
                id: i.to_string(),
                episode: i.to_string(),
                t: i,
                target: i + 600000,
                up: false,
                trade: vec![0.0],
                wall: vec![0.0],
            })
            .collect();
        for i in 0..500 {
            rows.push(Row {
                id: format!("rare:{i}"),
                episode: "rare".into(),
                t: i,
                target: i + 600000,
                up: true,
                trade: vec![1.0],
                wall: vec![0.0],
            });
        }
        let tree = SignalTree::fit(&rows, 0, 2, 25.0).unwrap();
        assert_eq!(
            tree.predict(&rows[0], 0).unwrap(),
            tree.predict(rows.last().unwrap(), 0).unwrap()
        );
        let restored: SignalTree =
            serde_json::from_value(serde_json::to_value(&tree).unwrap()).unwrap();
        assert_eq!(
            tree.predict(&rows[0], 0).unwrap(),
            restored.predict(&rows[0], 0).unwrap()
        );
    }

    #[test]
    fn absent_wall_is_not_a_near_wall() {
        let (x, names) = wall_signals(&json!({"bid":null,"ask":null}), true).unwrap();
        let at = names.iter().position(|n| n == "impacted_near").unwrap();
        assert_eq!(x[at], 0.0);
        let at = names.iter().position(|n| n == "impacted_present").unwrap();
        assert_eq!(x[at], 0.0);
    }

    #[test]
    fn wall_contract_is_pure_and_malformed_side_is_rejected() {
        assert!(wall_signals(&json!({"ask":null}), true).is_err());
        let (_, names) = wall_signals(&json!({"bid":null,"ask":null}), true).unwrap();
        assert!(names
            .iter()
            .all(|n| !n.contains("pressure") && !n.contains("displacement")));
    }

    #[test]
    fn zero_initial_volume_is_unknown_ratio_not_infinity() {
        let v = json!({"transition_facts":{"initial_attack":{"aggressive_quote":0.0,
            "trade_count":2,"aligned_displacement_bps":1.0,"path_length_bps":2.0},
            "second_attack":null,"continuing_pressure_quote":20.0,
            "continuing_aligned_displacement_bps":0.0,"reclaim_bps":1.0,
            "extreme_penetration_bps":0.0,"outside_extreme_duration_ms":0.0,
            "outside_extreme_quote":0.0,"post_retest_reclaim_bps":0.0},
            "recovery_direction":"UP","state_age_ms":10});
        let (x, names) = trade_signals(&v).unwrap();
        assert!(x.iter().all(|n| n.is_finite()));
        assert_eq!(
            x[names
                .iter()
                .position(|n| n == "continuing_ratio_known")
                .unwrap()],
            0.0
        );
        let mut with_label = v.clone();
        with_label["terminal_direction"] = json!("DOWN");
        assert_eq!(
            trade_signals(&v).unwrap(),
            trade_signals(&with_label).unwrap()
        );
    }
}
