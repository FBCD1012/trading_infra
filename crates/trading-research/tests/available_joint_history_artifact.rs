//! Local evidence test: inference, immutable dependencies and independent metrics.
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};
use trading_research::{
    available_joint_history::FoldPrediction,
    observable_depth_training::{DatasetRow, ObservableModel, Prediction},
    raw_joint_model::sha,
};

#[test]
#[ignore = "requires the immutable local seven-fold experiment"]
fn history_artifact_preserves_test_cohort_and_reproduces_all_predictions() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../artifacts/research");
    let dir = root.join("available_trade_walkforward_20261006_v1");
    let read = |path: &Path| -> Value { serde_json::from_slice(&fs::read(path).unwrap()).unwrap() };
    let report = read(&dir.join("report.json"));
    assert_eq!(report["source_windows"], 9273);
    assert_eq!(report["test_windows"], 4674);
    assert_eq!(report["test_utc_days"], 47);
    assert_eq!(report["future_oos"], false);
    assert_eq!(report["promotion"], false);
    for (file, hash) in report["files_sha256"].as_object().unwrap() {
        assert_eq!(sha(&dir.join(file)).unwrap(), hash.as_str().unwrap());
    }
    let sources = read(&dir.join("sources.json"));
    for s in sources.as_array().unwrap() {
        let source_path = Path::new(s["path"].as_str().unwrap());
        let source_path = if source_path.is_absolute() {
            source_path.to_path_buf()
        } else {
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../..")
                .join(source_path)
        };
        assert_eq!(sha(&source_path).unwrap(), s["sha256"].as_str().unwrap());
    }
    let all: Vec<FoldPrediction> =
        serde_json::from_value(read(&dir.join("predictions.json"))).unwrap();
    let mut ids = BTreeSet::new();
    let mut reproduced = BTreeMap::new();
    for fold in 0..7 {
        let dst = dir.join(format!("fold_{fold:02}"));
        let original = root.join(format!(
            "three_month_current_joint_20261002_v1/fold_{fold:02}"
        ));
        for name in ["bases.json", "joint.json"] {
            assert_eq!(
                sha(&dst.join(name)).unwrap(),
                sha(&original.join(name)).unwrap()
            );
        }
        let model_value = read(&dst.join("model.json"));
        assert_eq!(model_value["expert"]["width"], 63);
        assert_eq!(model_value["depth_names"], serde_json::json!([]));
        let model: ObservableModel = serde_json::from_value(model_value.clone()).unwrap();
        let data: Vec<DatasetRow> =
            serde_json::from_value(read(&dst.join("dataset.json"))).unwrap();
        let by_id = data
            .iter()
            .map(|r| (r.window_start_ms, r))
            .collect::<BTreeMap<_, _>>();
        assert_eq!(by_id.len(), data.len());
        assert!(data.iter().all(|r| r.depth.is_none()));
        let predictions: Vec<Prediction> =
            serde_json::from_value(read(&dst.join("predictions.json"))).unwrap();
        let old: Vec<Value> = fs::read_to_string(original.join("correction_inputs.jsonl"))
            .unwrap()
            .lines()
            .map(|s| serde_json::from_str(s).unwrap())
            .filter(|v: &Value| v["partition"] == "test")
            .collect();
        assert_eq!(
            predictions
                .iter()
                .map(|p| p.window_start_ms)
                .collect::<Vec<_>>(),
            old.iter()
                .map(|p| p["window_start_ms"].as_i64().unwrap())
                .collect::<Vec<_>>()
        );
        for p in predictions {
            let r = by_id[&p.window_start_ms];
            assert!(ids.insert(p.window_start_ms));
            assert_eq!(p.actual_up, r.outcome == 0);
            assert_eq!(p.base.to_bits(), r.base.to_bits());
            let (probability, weight) = model
                .predict(
                    model_value["base_identity"].as_str().unwrap(),
                    r.window_start_ms,
                    r.base,
                    &r.context,
                    Some(&[]),
                )
                .unwrap();
            assert!((probability - p.enhanced).abs() < 1e-12);
            assert_eq!(weight.to_bits(), p.weight.to_bits());
            reproduced.insert(p.window_start_ms, (fold, p));
        }
    }
    assert_eq!(ids.len(), 4674);
    assert_eq!(all.len(), reproduced.len());
    assert_eq!(
        all.iter()
            .map(|p| p.prediction.window_start_ms)
            .collect::<BTreeSet<_>>(),
        ids
    );
    for p in &all {
        let (f, r) = &reproduced[&p.prediction.window_start_ms];
        assert_eq!(*f, p.fold);
        assert_eq!(
            serde_json::to_value(r).unwrap(),
            serde_json::to_value(&p.prediction).unwrap()
        );
    }
    for field in ["base", "enhanced"] {
        let mut positives = vec![];
        let mut negatives = vec![];
        let mut loss = 0.;
        let mut brier = 0.;
        for p in &all {
            let r = &p.prediction;
            let probability = if field == "base" { r.base } else { r.enhanced };
            let bounded = probability.clamp(1e-9, 1. - 1e-9);
            loss -= if r.actual_up {
                bounded.ln()
            } else {
                (1. - bounded).ln()
            };
            brier += (probability - f64::from(r.actual_up)).powi(2);
            if r.actual_up {
                positives.push(probability);
            } else {
                negatives.push(probability);
            }
        }
        let auc = positives
            .iter()
            .flat_map(|p| {
                negatives.iter().map(move |n| {
                    if p > n {
                        1.
                    } else if p == n {
                        0.5
                    } else {
                        0.
                    }
                })
            })
            .sum::<f64>()
            / (positives.len() * negatives.len()) as f64;
        for (metric, actual) in [
            ("log_loss", loss / all.len() as f64),
            ("brier", brier / all.len() as f64),
            ("auc", auc),
        ] {
            assert!(
                (report["aggregate"][field][metric].as_f64().unwrap() - actual).abs() < 1e-12,
                "{field}:{metric}"
            );
        }
    }
}
