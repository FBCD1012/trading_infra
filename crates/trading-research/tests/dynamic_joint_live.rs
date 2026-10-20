//! Replay only the stored predecision feature inputs; no fitting/network.
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader},
    path::Path,
};
use trading_research::{
    dynamic_joint_live::{
        bundle::{FrozenDynamic, freeze},
        features::{correction_inputs, path120},
    },
    historical_dynamic_enhancement::{PreparedRow, Scored},
    raw_joint_model::Window,
    raw_path_model::PhaseRow,
};

#[test]
#[ignore = "requires preserved Binance archive; no network or fitting"]
fn live_trade_projection_matches_actual_archive_training_vectors() {
    use trading_core::liquidity_service::AggTradeSnapshot;
    use trading_research::dynamic_joint_live::features::trade_flow;
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../artifacts");
    let expected: Value = serde_json::from_str(
        &BufReader::new(fs::File::open(root.join("research/three_month_raw_trade_v1_20261002/2026-09-30_2026-09-30/trade_inputs.jsonl")).unwrap())
            .lines().next().unwrap().unwrap(),
    ).unwrap();
    let t0 = expected["window_start_ms"].as_i64().unwrap();
    let mut trades = Vec::new();
    let count = trading_infra::historical_data::visit_agg_trades(
        &root.join(
            "market_history/binance_vision_btcusdt/aggTrades/BTCUSDT-aggTrades-2026-09-30.zip",
        ),
        |t| {
            if [120000, 180000]
                .iter()
                .any(|off| t.event_time_ms > t0 + off - 30000 && t.event_time_ms <= t0 + off)
            {
                let ts = chrono::DateTime::from_timestamp_millis(t.event_time_ms).unwrap();
                trades.push(AggTradeSnapshot {
                    aggregate_trade_id: Some(t.aggregate_id),
                    first_trade_id: Some(t.first_trade_id),
                    last_trade_id: Some(t.last_trade_id),
                    ts,
                    local_received_at: ts,
                    price: t.price,
                    quantity: t.quantity,
                    aggressive_buy: t.aggressive_buy,
                    exchange_event_time: None,
                    transaction_time: None,
                    committed_frame: None,
                });
            }
            Ok(())
        },
    )
    .unwrap();
    assert!(count > trades.len() as u64);
    for (off, phase) in [(120000, "phase120"), (180000, "phase180")] {
        let actual = trade_flow(trades.iter(), t0 + off).unwrap();
        let saved: Vec<f64> = serde_json::from_value(expected[phase].clone()).unwrap();
        assert_eq!(actual, saved, "all 27 actual aggTrade features at {phase}");
    }
}

#[test]
#[ignore = "requires preserved historical inputs"]
fn all_401_saved_test_inputs_rebuild_without_outcome_access() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../artifacts/research");
    let out = std::env::temp_dir().join(format!(
        "dynamic-golden-{}-{}.json",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap()
    ));
    freeze(
        &root.join("three_month_current_joint_20261002_v1/fold_06"),
        &root.join("historical_dynamic_enhancement_20261005_v2/fold_06/trade_range_depth.json"),
        &out,
        1791190000000,
    )
    .unwrap();
    let model = FrozenDynamic::load(&out).unwrap();
    let dir = root.join("historical_dynamic_enhancement_20261005_v2/fold_06");
    let rows: Vec<PreparedRow> =
        serde_json::from_slice(&fs::read(dir.join("prepared.json")).unwrap()).unwrap();
    let expected: Vec<Scored> =
        serde_json::from_slice(&fs::read(dir.join("predictions.json")).unwrap()).unwrap();
    let targets = expected
        .iter()
        .map(|s| s.event_id.as_str())
        .collect::<std::collections::BTreeSet<_>>();
    let raw = root.join("three_month_raw_trade_v1_20261002");
    let manifest: Value =
        serde_json::from_slice(&fs::read(raw.join("manifest.json")).unwrap()).unwrap();
    let mut windows = BTreeMap::new();
    let mut trades = BTreeMap::new();
    for batch in manifest["batches"].as_array().unwrap() {
        for (filename, dest) in [
            ("windows.jsonl", &mut windows),
            ("trade_inputs.jsonl", &mut trades),
        ] {
            for line in BufReader::new(
                fs::File::open(
                    raw.join(batch["directory"].as_str().unwrap())
                        .join(filename),
                )
                .unwrap(),
            )
            .lines()
            {
                let mut row: Value = serde_json::from_str(&line.unwrap()).unwrap();
                let id = row["event_id"].as_str().unwrap().to_string();
                if targets.contains(id.as_str()) {
                    // Delete every label before building inputs.
                    for key in [
                        "actual_up",
                        "terminal_price",
                        "m2_up_bps",
                        "m2_down_bps",
                        "m3_up_bps",
                        "m3_down_bps",
                    ] {
                        row.as_object_mut().unwrap().remove(key);
                    }
                    dest.insert(id, row);
                }
            }
        }
    }
    let mut count = 0;
    for r in rows.iter().filter(|r| r.evidence.partition == "test") {
        let v = &windows[&r.evidence.event_id];
        let tr = &trades[&r.evidence.event_id];
        let phase = |second, key: &str| PhaseRow {
            event_id: r.evidence.event_id.clone(),
            window_start_ms: r.evidence.window_start_ms,
            target_settlement_ms: r.evidence.target_settlement_ms,
            elapsed_seconds: second,
            collector_protocol: "golden".into(),
            collector_build_sha: "golden".into(),
            features: serde_json::from_value(v[key].clone()).unwrap(),
            up_bps: 0.,
            down_bps: 0.,
            actionable: false,
        };
        let w = Window {
            event_id: r.evidence.event_id.clone(),
            m2: phase(120, "m2_features"),
            m3: phase(180, "m3_features"),
            actual_up: false,
        };
        let e = model
            .base
            .path
            .evidence(
                &model.base.m2,
                &model.base.m3,
                &w,
                v["m0_volatility_bps"].as_f64().unwrap(),
            )
            .unwrap();
        let p = model
            .base
            .interactive()
            .predict(
                &trading_core::raw_joint_probability::fusion_features(e.p2, e.p3, &e.path, true)
                    .unwrap(),
            )
            .unwrap();
        let x = correction_inputs(
            p,
            &e.path,
            &path120(&model.base.path, &w.m2.features).unwrap(),
            &serde_json::from_value::<Vec<f64>>(tr["phase120"].clone()).unwrap(),
            &serde_json::from_value::<Vec<f64>>(tr["phase180"].clone()).unwrap(),
        )
        .unwrap();
        assert_eq!(
            x, r.evidence.inputs,
            "103 features for {}",
            r.evidence.event_id
        );
        let actual = model
            .model
            .predict_dynamic(&x, r.depth.as_ref(), None)
            .unwrap();
        let score = &expected
            .iter()
            .find(|e| e.event_id == r.evidence.event_id)
            .unwrap()
            .variants["trade_range_depth"];
        assert_eq!(actual.probability.to_bits(), score.dynamic.to_bits());
        assert_eq!(actual.weight.to_bits(), score.weight.to_bits());
        count += 1;
    }
    assert_eq!(count, 401);
    fs::remove_file(out).unwrap();
}
