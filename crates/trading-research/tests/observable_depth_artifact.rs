//! Local immutable artifact golden check; no network or collectors.
use serde_json::Value;
use std::{collections::BTreeMap, fs, path::Path};
use trading_research::{
    observable_depth::{ObservablePhase, project},
    observable_depth_dataset::MatchingBase,
    observable_depth_training::{DatasetRow, ObservableModel, Prediction},
    raw_joint_model::sha,
};

#[test]
#[ignore = "requires local immutable option-2 research artifact"]
fn retained_option2_bundle_reproduces_features_anchor_and_holdout_predictions() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../artifacts/research/observable_depth_enhancement_20261005_v1");
    let read = |n: &str| fs::read(dir.join(n)).unwrap();
    let report: Value = serde_json::from_slice(&read("report.json")).unwrap();
    for (name, hash) in report["hashes"].as_object().unwrap() {
        assert_eq!(
            sha(&dir.join(format!("{name}.json"))).unwrap(),
            hash.as_str().unwrap()
        );
    }
    for name in ["model", "evaluation", "predictions"] {
        assert_eq!(
            sha(&dir.join(format!("{name}.json"))).unwrap(),
            report["training"][format!("{name}_sha256")]
                .as_str()
                .unwrap()
        );
    }
    let base = MatchingBase::load(&dir).unwrap();
    assert_eq!(base.identity, report["base_identity"].as_str().unwrap());
    let model: ObservableModel = serde_json::from_slice(&read("model.json")).unwrap();
    let rows: Vec<DatasetRow> = serde_json::from_slice(&read("dataset.json")).unwrap();
    let rows = rows
        .into_iter()
        .map(|r| (r.window_start_ms, r))
        .collect::<BTreeMap<_, _>>();
    let ledger: Vec<Value> = serde_json::from_slice(&read("phase_ledger.json")).unwrap();
    let mut eligible = 0;
    for p in ledger {
        let start = p["window_start_ms"].as_i64().unwrap();
        let r = &rows[&start];
        let joint: trading_research::v3_joint_dataset::JointRow =
            serde_json::from_value(p["joint"].clone()).unwrap();
        let x = trading_core::raw_joint_probability::fusion_features(
            joint.input.p2,
            joint.input.p3,
            &joint.input.path,
            true,
        )
        .unwrap();
        assert!((base.inference().joint.predict(&x).unwrap() - r.base).abs() < 1e-12);
        if let Some(expected) = &r.depth {
            let phases: Vec<ObservablePhase> = serde_json::from_value(p["phases"].clone()).unwrap();
            let actual = project(start, [&phases[0], &phases[1], &phases[2]]).unwrap();
            assert!(
                actual
                    .iter()
                    .zip(expected)
                    .all(|(a, b)| (a - b).abs() < 1e-12)
            );
            eligible += 1;
        }
    }
    let predictions: Vec<Prediction> = serde_json::from_slice(&read("predictions.json")).unwrap();
    for p in &predictions {
        let r = &rows[&p.window_start_ms];
        let (actual, w) = model
            .predict(
                &base.identity,
                p.window_start_ms,
                r.base,
                &r.context,
                r.depth.as_deref(),
            )
            .unwrap();
        assert!((actual - p.enhanced).abs() < 1e-12 && (w - p.weight).abs() < 1e-12);
        if r.depth.is_none() {
            assert_eq!(actual.to_bits(), r.base.to_bits());
        }
    }
    assert_eq!(eligible, 456);
    assert_eq!(rows.len(), 501);
    assert_eq!(predictions.len(), 121);
}
