use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use trading_research::ten_minute_path_risk_v2::{
    PathRiskV2Phase, load_path_risk_v2_historical_dataset,
};

#[test]
fn v2_loader_accepts_identical_json_and_gzip_datasets() {
    let directory = temporary_directory("valid");
    let dataset = valid_dataset();
    let (dataset_path, manifest_path) = persist_fixture(&directory, &dataset);
    let gzip_path = directory.join("path_v2_dataset_v1.json.gz");
    let compressed = Command::new("gzip")
        .arg("-c")
        .arg(&dataset_path)
        .output()
        .expect("run gzip");
    assert!(compressed.status.success());
    fs::write(&gzip_path, compressed.stdout).expect("write gzip fixture");

    let plain = load_path_risk_v2_historical_dataset(&dataset_path, &manifest_path)
        .expect("load plain dataset");
    let gzip = load_path_risk_v2_historical_dataset(&gzip_path, &manifest_path)
        .expect("load gzip dataset");

    assert_eq!(plain, gzip);
    assert_eq!(plain.rows.len(), 2);
    assert_eq!(plain.independent_windows, 1);
    assert!(
        plain
            .rows
            .iter()
            .any(|row| row.phase == PathRiskV2Phase::M2)
    );
    assert!(
        plain
            .rows
            .iter()
            .any(|row| row.phase == PathRiskV2Phase::M3)
    );
    assert!(plain.rows.iter().all(|row| {
        row.variation_by_horizon_secs[&180]
            .as_ref()
            .is_some_and(|variation| variation.realized_variance > 0.0)
            && row.microstructure_features.is_none()
            && row.future_path_variation.realized_variance > 0.0
    }));
    assert!(plain.rows.iter().all(|row| row.actual_up));
    assert!(plain.rows.iter().all(|row| row.strike_price == 100.0));

    fs::remove_dir_all(directory).expect("remove fixture");
}

#[test]
fn v2_loader_rejects_hash_protocol_microstructure_and_window_corruption() {
    for (name, mutate, expected) in [
        (
            "protocol",
            mutate_protocol as fn(&mut Value),
            "unsupported Path Risk V2 dataset schema",
        ),
        (
            "microstructure",
            mutate_microstructure as fn(&mut Value),
            "historical V2 rows cannot contain microstructure features",
        ),
        (
            "boundary",
            mutate_boundary as fn(&mut Value),
            "window boundary mismatch",
        ),
        (
            "phase",
            mutate_phase as fn(&mut Value),
            "phase contract mismatch",
        ),
    ] {
        let directory = temporary_directory(name);
        let mut dataset = valid_dataset();
        mutate(&mut dataset);
        let (dataset_path, manifest_path) = persist_fixture(&directory, &dataset);
        let error = load_path_risk_v2_historical_dataset(&dataset_path, &manifest_path)
            .expect_err("corruption must fail");
        assert!(error.to_string().contains(expected), "{name}: {error:#}");
        fs::remove_dir_all(directory).expect("remove fixture");
    }

    let directory = temporary_directory("hash");
    let dataset = valid_dataset();
    let (dataset_path, manifest_path) = persist_fixture(&directory, &dataset);
    fs::write(&dataset_path, b"{}\n").expect("corrupt dataset after manifest freeze");
    let error = load_path_risk_v2_historical_dataset(&dataset_path, &manifest_path)
        .expect_err("hash corruption must fail");
    assert!(error.to_string().contains("dataset SHA-256 mismatch"));
    fs::remove_dir_all(directory).expect("remove fixture");
}

fn valid_dataset() -> Value {
    let phase = |name: &str, observation_time_ms: i64| {
        json!({
            "phase": name,
            "observation_time_ms": observation_time_ms,
            "current_price": 101.0,
            "price_change_bps": {"10": 1.0, "30": 2.0, "60": 3.0, "180": 4.0},
            "max_up_bps": 8.0,
            "max_down_bps": 6.0,
            "max_up_offset_ms": 30_000,
            "max_down_offset_ms": 60_000,
            "future_path_variation_v2": variation(),
            "historical_features_v2": {
                "variation_by_horizon_secs": {
                    "10": variation(), "30": variation(), "60": variation(), "180": variation()
                },
                "volatility_of_volatility": 0.001,
                "trade_arrival_intensity_180s": 1.5,
                "aggressive_trade_imbalance_180s": 0.2,
                "high_low_range_180s_bps": 9.0,
                "microstructure_features": null
            }
        })
    };
    json!({
        "schema_version": "ten_minute_path_risk_v2_dataset.v1",
        "source_quality": "reconstructed",
        "actionable": false,
        "events": [{
            "event_cluster_id": "event-1200000",
            "window_start_ms": 1_200_000,
            "target_settlement_ms": 1_800_000,
            "source_quality": "reconstructed",
            "actionable": false,
            "m0_remaining_volatility_bps": 12.0,
            "actual_up": true,
            "strike_price": 100.0,
            "phases": {
                "m2": phase("m2", 1_319_900),
                "m3": phase("m3", 1_379_900)
            }
        }]
    })
}

fn variation() -> Value {
    json!({
        "realized_variance": 0.0004,
        "positive_semivariance": 0.00025,
        "negative_semivariance": 0.00015,
        "bipower_variation": 0.0003,
        "jump_variation": 0.0001,
        "jump_ratio": 0.25,
        "realized_quarticity": 0.0000001,
        "trade_count": 20,
        "aggressive_trade_imbalance": 0.2,
        "high_low_range_bps": 8.0
    })
}

fn persist_fixture(directory: &Path, dataset: &Value) -> (PathBuf, PathBuf) {
    fs::create_dir_all(directory).expect("create fixture directory");
    let dataset_text = serde_json::to_string_pretty(dataset).expect("serialize dataset") + "\n";
    let digest = format!("{:x}", Sha256::digest(dataset_text.as_bytes()));
    let dataset_path = directory.join("path_v2_dataset_v1.json");
    let manifest_path = directory.join("source_manifest_v2.json");
    fs::write(&dataset_path, dataset_text).expect("write dataset");
    fs::write(
        &manifest_path,
        serde_json::to_vec_pretty(&json!({
            "protocol_version": "ten_minute_path_risk_v2_dataset.v1",
            "source_quality": "reconstructed",
            "actionable": false,
            "accepted_events": 1,
            "accepted_phase_rows": 2,
            "artifact_sha256": {"path_v2_dataset_v1.json": digest}
        }))
        .expect("serialize manifest"),
    )
    .expect("write manifest");
    (dataset_path, manifest_path)
}

fn temporary_directory(name: &str) -> PathBuf {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    std::env::temp_dir().join(format!(
        "path-risk-v2-{name}-{}-{nonce}",
        std::process::id()
    ))
}

fn mutate_protocol(dataset: &mut Value) {
    dataset["schema_version"] = json!("wrong.v1");
}

fn mutate_microstructure(dataset: &mut Value) {
    dataset["events"][0]["phases"]["m2"]["historical_features_v2"]["microstructure_features"] =
        json!({"obi_l5": 0.8});
}

fn mutate_boundary(dataset: &mut Value) {
    dataset["events"][0]["target_settlement_ms"] = json!(1_799_999);
}

fn mutate_phase(dataset: &mut Value) {
    dataset["events"][0]["phases"]["m2"]["phase"] = json!("m3");
}
