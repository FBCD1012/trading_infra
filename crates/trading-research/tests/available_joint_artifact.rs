//! Check the persisted experiment using inference and independent metric arithmetic.
use serde_json::Value;
use std::{collections::BTreeMap, fs, path::Path};
use trading_research::{
    available_joint::AvailableModel,
    available_joint_data::{AvailableRow, EvidenceTier},
    raw_joint_model::sha,
};

fn number(v: &Value, key: &str) -> f64 {
    v[key].as_f64().unwrap()
}

#[test]
#[ignore = "requires the local immutable available-trade experiment"]
fn available_artifact_reproduces_inference_hashes_and_paired_metrics() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../artifacts/research/available_trade_continuous_20261006_v1");
    let read = |name: &str| fs::read(dir.join(format!("{name}.json"))).unwrap();
    let report: Value = serde_json::from_slice(&read("report")).unwrap();
    let protocol: Value = serde_json::from_slice(&read("protocol")).unwrap();
    let model: AvailableModel = serde_json::from_slice(&read("model")).unwrap();
    let model_value: Value = serde_json::from_slice(&read("model")).unwrap();
    let data: Vec<AvailableRow> = serde_json::from_slice(&read("dataset")).unwrap();
    let predictions: Vec<Value> = serde_json::from_slice(&read("predictions")).unwrap();
    let archives: Vec<Value> = serde_json::from_slice(&read("aggregate_archive_only")).unwrap();
    assert_eq!(report["future_oos"], false);
    assert_eq!(report["release_ready"], false);
    assert_eq!(model_value["trade"]["expert"]["width"], 63);
    assert_eq!(model_value["trade"]["depth_names"], serde_json::json!([]));
    assert_eq!(model_value["continuous"], Value::Null);
    assert!(archives.iter().all(|a| a["feature_admission"] == false));
    for (name, hash) in report["hashes"].as_object().unwrap() {
        assert_eq!(
            sha(&dir.join(format!("{name}.json"))).unwrap(),
            hash.as_str().unwrap()
        );
    }
    let by_start = data
        .iter()
        .map(|r| (r.row.window_start_ms, r))
        .collect::<BTreeMap<_, _>>();
    assert_eq!(by_start.len(), data.len());
    assert_eq!(
        data.len(),
        report["inventory"]["unified_rows"].as_u64().unwrap() as usize
    );
    assert!(
        data.iter()
            .all(|r| r.source != EvidenceTier::PublicEventTime || r.row.depth.is_none())
    );
    let gate = protocol["gate_start_ms"].as_i64().unwrap();
    let test = protocol["test_start_ms"].as_i64().unwrap();
    let counts = [
        data.iter()
            .filter(|r| r.row.outcome < 2 && r.row.target_ms + 2000 < gate)
            .count(),
        data.iter()
            .filter(|r| {
                r.row.outcome < 2 && r.row.window_start_ms >= gate && r.row.target_ms + 2000 < test
            })
            .count(),
        data.iter()
            .filter(|r| r.row.outcome < 2 && r.row.window_start_ms >= test)
            .count(),
    ];
    assert_eq!(
        serde_json::json!(counts),
        report["trade"]["evaluation"]["stage_eligible_counts"]
    );
    assert_eq!(counts[2], predictions.len());
    let identity = protocol["base_identity"].as_str().unwrap();
    let mut corrected = 0;
    let mut harmed = 0;
    for p in &predictions {
        let r = &by_start[&p["window_start_ms"].as_i64().unwrap()].row;
        assert_eq!(p["actual_up"], r.outcome == 0);
        assert_eq!(p["target_ms"], r.target_ms);
        assert_eq!(number(p, "base").to_bits(), r.base.to_bits());
        let got = model
            .predict(
                identity,
                r.window_start_ms,
                r.base,
                Some(&r.context),
                r.depth.as_deref(),
            )
            .unwrap();
        assert!((got.probability - number(p, "enhanced")).abs() < 1e-12);
        assert_eq!(got.weight, number(p, "weight"));
        assert_eq!(got.route, p["route"].as_str().unwrap());
        let y = r.outcome == 0;
        let base_ok = (r.base >= 0.5) == y;
        let enhanced_ok = (got.probability >= 0.5) == y;
        corrected += usize::from(!base_ok && enhanced_ok);
        harmed += usize::from(base_ok && !enhanced_ok);
    }
    assert_eq!(
        serde_json::json!(corrected),
        report["all_holdout"]["corrected"]
    );
    assert_eq!(serde_json::json!(harmed), report["all_holdout"]["harmed"]);
    for field in ["base", "enhanced"] {
        let mut loss = 0.;
        let mut brier = 0.;
        let mut positive = vec![];
        let mut negative = vec![];
        for p in &predictions {
            let y = p["actual_up"].as_bool().unwrap();
            let probability = number(p, field);
            let bounded = probability.clamp(1e-9, 1. - 1e-9);
            loss -= if y { bounded.ln() } else { (1. - bounded).ln() };
            brier += (probability - f64::from(y)).powi(2);
            if y {
                positive.push(probability);
            } else {
                negative.push(probability);
            }
        }
        let mut wins = 0.;
        for p in &positive {
            for n in &negative {
                wins += if p > n {
                    1.
                } else if p == n {
                    0.5
                } else {
                    0.
                };
            }
        }
        let expected = &report["all_holdout"][field];
        assert!((loss / predictions.len() as f64 - number(expected, "log_loss")).abs() < 1e-12);
        assert!((brier / predictions.len() as f64 - number(expected, "brier")).abs() < 1e-12);
        assert!(
            (wins / (positive.len() * negative.len()) as f64 - number(expected, "auc")).abs()
                < 1e-12
        );
    }
}
