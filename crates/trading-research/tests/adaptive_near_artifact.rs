//! Local artifact verification; no network, collectors or fitting.
use serde_json::Value;
use std::{collections::BTreeMap, fs, path::Path};
use trading_research::{
    adaptive_near_research::prepare_rows,
    observable_depth_dataset::MatchingBase,
    observable_depth_training::{DatasetRow, ObservableModel, Prediction},
    raw_joint_model::sha,
    wall_candidate_replay::ReplayedRangeResult,
};

#[test]
#[ignore = "requires local immutable dynamic-radius reconstruction artifact"]
fn retained_adaptive_bundle_reproduces_features_and_preserves_original_cohort() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../artifacts/research");
    let source = root.join("observable_depth_enhancement_20261005_v1");
    let dir = root.join("adaptive_near_enhancement_20261006_v1");
    let read = |n: &str| fs::read(dir.join(n)).unwrap();
    let report: Value = serde_json::from_slice(&read("report.json")).unwrap();
    for (name, hash) in report["hashes"].as_object().unwrap() {
        assert_eq!(
            sha(&dir.join(format!("{name}.json"))).unwrap(),
            hash.as_str().unwrap()
        );
    }
    assert_eq!(report["release_ready"], false);
    assert_eq!(report["future_oos"], false);
    let base = MatchingBase::load(&dir).unwrap();
    assert_eq!(base.identity, MatchingBase::load(&source).unwrap().identity);
    let original: Vec<DatasetRow> =
        serde_json::from_slice(&fs::read(source.join("dataset.json")).unwrap()).unwrap();
    let rows: Vec<DatasetRow> = serde_json::from_slice(&read("dataset.json")).unwrap();
    let phases: Vec<ReplayedRangeResult> =
        serde_json::from_slice(&read("phase_ledger.json")).unwrap();
    let reproduced = prepare_rows(&original, &phases).unwrap();
    assert_eq!(rows.len(), original.len());
    for (actual, expected) in reproduced.iter().zip(&rows) {
        assert_eq!(actual.window_start_ms, expected.window_start_ms);
        assert_eq!(actual.target_ms, expected.target_ms);
        assert_eq!(actual.outcome, expected.outcome);
        assert_eq!(actual.base.to_bits(), expected.base.to_bits());
        assert_eq!(actual.context, expected.context);
        assert_eq!(actual.depth_rejection, expected.depth_rejection);
        match (&actual.depth, &expected.depth) {
            (Some(a), Some(b)) => {
                assert_eq!(a.len(), b.len());
                assert!(a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-12));
            }
            (None, None) => (),
            _ => panic!("reconstruction eligibility changed"),
        }
    }
    if report["training"]["status"] == "INSUFFICIENT_DATA" {
        assert!(!dir.join("model.json").exists());
        return;
    }
    assert_eq!(report["training"]["status"], "EXPLORATORY_MODEL_FROZEN");
    for name in ["model", "evaluation", "predictions", "comparison"] {
        assert_eq!(
            sha(&dir.join(format!("{name}.json"))).unwrap(),
            report["training"][format!("{name}_sha256")]
                .as_str()
                .unwrap()
        );
    }
    let model: ObservableModel = serde_json::from_slice(&read("model.json")).unwrap();
    assert!(model.is_adaptive());
    let predictions: Vec<Prediction> = serde_json::from_slice(&read("predictions.json")).unwrap();
    let rows = rows
        .into_iter()
        .map(|r| (r.window_start_ms, r))
        .collect::<BTreeMap<_, _>>();
    for p in predictions {
        let r = &rows[&p.window_start_ms];
        let (actual, weight) = model
            .predict(
                &base.identity,
                p.window_start_ms,
                r.base,
                &r.context,
                r.depth.as_deref(),
            )
            .unwrap();
        assert!((actual - p.enhanced).abs() < 1e-12 && (weight - p.weight).abs() < 1e-12);
        if r.depth.is_none() {
            assert_eq!(actual.to_bits(), r.base.to_bits());
        }
    }
}
