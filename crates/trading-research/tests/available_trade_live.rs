use serde_json::Value;
use std::{fs, path::Path};
use trading_research::{
    available_trade_live::{FrozenTrade, freeze},
    fixed_joint_oos::FrozenJoint,
    observable_depth_training::{DatasetRow, Prediction},
};

#[test]
#[ignore = "requires preserved local fold_06; no network or training"]
fn freeze_pins_latest_trade_and_reproduces_all_401_saved_predictions() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../artifacts/research");
    let source = root.join("available_trade_walkforward_20261006_v1/fold_06");
    let tmp = std::env::temp_dir().join(format!(
        "available-trade-live-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&tmp).unwrap();
    let path = tmp.join("model.json");
    let now = 1791240000000;
    freeze(&source, &path, now).unwrap();
    assert!(freeze(&source, &path, now).is_err());
    let model = FrozenTrade::load(&path).unwrap();
    assert_eq!(model.frozen_at_ms, now);
    assert_eq!(FrozenJoint::load(&path).unwrap().models.len(), 1);
    let read = |name: &str| fs::read(source.join(name)).unwrap();
    let data: Vec<DatasetRow> = serde_json::from_slice(&read("dataset.json")).unwrap();
    let predictions: Vec<Prediction> = serde_json::from_slice(&read("predictions.json")).unwrap();
    assert_eq!(predictions.len(), 401);
    for p in predictions {
        let r = data
            .iter()
            .find(|r| r.window_start_ms == p.window_start_ms)
            .unwrap();
        let actual = model
            .model
            .predict_with_expert(
                &model.base_identity,
                r.window_start_ms,
                r.base,
                &r.context,
                Some(&[]),
            )
            .unwrap();
        assert_eq!(actual.0.to_bits(), p.enhanced.to_bits());
        assert_eq!(actual.1.to_bits(), p.weight.to_bits());
        let expert = actual.2.unwrap();
        assert!((actual.0 - (r.base + actual.1 * (expert - r.base))).abs() < 1e-15);
    }
    let mut broken: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    broken["trade_json"] = serde_json::json!("{}");
    let bad = tmp.join("bad.json");
    fs::write(&bad, serde_json::to_vec(&broken).unwrap()).unwrap();
    assert!(FrozenTrade::load(&bad).is_err());
    assert!(freeze(&source, &tmp.join("past.json"), 1790380799999).is_err());
    fs::remove_dir_all(tmp).unwrap();
}
