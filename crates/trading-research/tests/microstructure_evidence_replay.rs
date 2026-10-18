use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};
use trading_research::{
    adaptive_near_depth::continuous_feature_names,
    dynamic_wall_lifecycle::LifecyclePoint,
    rolling_entry::{
        contracts::{Outcome, PathOutcome, RollingEntryIdentity, TradeReference},
        dataset::{
            FEATURE_PROTOCOL, RollingEntryRowV1, candle_feature_names, timeline_feature_names,
        },
    },
    wall_process_collection::{ProcessFrame, ProcessStore},
};

const START: i64 = 600_000;

fn temp_root(label: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    std::env::temp_dir().join(format!(
        "microstructure-evidence-replay-{label}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ))
}

fn trade(id: i64, event_time_ms: i64, price: f64) -> TradeReference {
    TradeReference {
        aggregate_trade_id: id,
        event_time_ms,
        received_at_ms: event_time_ms,
        price,
        quantity: 1.0,
        buyer_is_maker: false,
    }
}

fn rolling_row(start: i64, id: i64) -> RollingEntryRowV1 {
    let entry = trade(id, start + 181_000, 100.0);
    let identity = RollingEntryIdentity::new(start, entry.clone()).unwrap();
    let target = trade(id + 1, identity.target_ms, 101.0);
    let timeline_features = timeline_feature_names()
        .iter()
        .map(|name| {
            if name.ends_with("trade_count_log") {
                10.0_f64.ln_1p()
            } else if name.ends_with("quote_volume_log") {
                1_000.0_f64.ln_1p()
            } else if name.ends_with("signed_notional_ratio") {
                0.4
            } else if name.ends_with("displacement_bps") {
                1.0
            } else if name.ends_with("range_bps") || name.ends_with("path_length_bps") {
                2.0
            } else if name.ends_with("efficiency") {
                0.5
            } else {
                unreachable!("unknown timeline feature {name}")
            }
        })
        .collect();
    let candle_features = candle_feature_names()
        .iter()
        .map(|name| {
            if name.ends_with("realized_volatility_bps") {
                3.0
            } else if name.ends_with("path_efficiency") {
                0.6
            } else if name.ends_with("direction_change_ratio") {
                0.2
            } else if name.ends_with("quote_volume_log") {
                1_000.0_f64.ln_1p()
            } else if name.ends_with("signed_notional_ratio") {
                0.2
            } else if name.ends_with("upper_wick_fraction")
                || name.ends_with("lower_wick_fraction")
                || name.ends_with("close_location")
            {
                0.5
            } else if name.ends_with("range_bps") {
                2.0
            } else if name.ends_with("return_bps") {
                1.0
            } else {
                unreachable!("unknown candle feature {name}")
            }
        })
        .collect();
    RollingEntryRowV1 {
        protocol: "rolling_entry_10m.v1".into(),
        feature_protocol: FEATURE_PROTOCOL.into(),
        identity,
        target,
        fixed_window_probability: 0.5,
        fixed_context: vec![0.0],
        timeline_features,
        candle_features,
        depth: None,
        depth_rejection: Some("SEPARATE_CONTINUOUS_SOURCE".into()),
        pre_entry_displacement_bps: 0.0,
        pre_entry_range_bps: 2.0,
        distance_from_observed_high_bps: -1.0,
        distance_from_observed_low_bps: 1.0,
        path: PathOutcome {
            outcome: Outcome::Up,
            return_bps: 100.0,
            mfe_bps: 120.0,
            mae_bps: 10.0,
            time_to_mfe_ms: 300_000,
            time_to_mae_ms: 30_000,
            favorable_then_crossed_entry: false,
        },
        provenance: "immutable-test-row".into(),
    }
}

fn seal(mut row: Value) -> Value {
    row.as_object_mut().unwrap().remove("record_sha256");
    row["record_sha256"] = json!(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&row).unwrap())
    ));
    row
}

fn depth_features() -> Vec<f64> {
    let m2_bid = 1_000.0_f64.ln_1p();
    let m2_ask = 800.0_f64.ln_1p();
    let m3_bid = 1_200.0_f64.ln_1p();
    let m3_ask = 700.0_f64.ln_1p();
    continuous_feature_names()
        .iter()
        .map(|name| match name.as_str() {
            "continuous_common_certified_radius_bps" => 5.0,
            "t0_log_bid_common_radius" | "t0_log_ask_common_radius" => 900.0_f64.ln_1p(),
            "t0_imbalance_common_radius" => 0.0,
            "t0_log_bid_levels_common_radius" | "t0_log_ask_levels_common_radius" => {
                9.0_f64.ln_1p()
            }
            "m2_log_bid_common_radius" => m2_bid,
            "m2_log_ask_common_radius" => m2_ask,
            "m2_imbalance_common_radius" => 0.1,
            "m2_log_bid_levels_common_radius" | "m2_log_ask_levels_common_radius" => {
                10.0_f64.ln_1p()
            }
            "m3_log_bid_common_radius" => m3_bid,
            "m3_log_ask_common_radius" => m3_ask,
            "m3_imbalance_common_radius" => 0.2,
            "m3_log_bid_levels_common_radius" | "m3_log_ask_levels_common_radius" => {
                12.0_f64.ln_1p()
            }
            "m3_minus_m2_log_bid_common_radius" => m3_bid - m2_bid,
            "m3_minus_m2_log_ask_common_radius" => m3_ask - m2_ask,
            "m3_minus_m2_imbalance_common_radius" => 0.1,
            other => unreachable!("unknown depth feature {other}"),
        })
        .collect()
}

fn write_depth(root: &Path, start: i64, source: &str, epoch: u64) {
    let window = root.join("windows").join(start.to_string());
    fs::create_dir_all(&window).unwrap();
    let depth = seal(json!({
        "schema_version": "continuous_depth_collection.v2",
        "window_start_ms": start,
        "features": depth_features(),
        "rejection": null,
        "source_run_id": source,
        "barrier_count": 0,
        "actionable": false
    }));
    fs::write(
        window.join("depth.json"),
        serde_json::to_vec(&depth).unwrap(),
    )
    .unwrap();
    let phase = seal(json!({
        "schema_version": "continuous_depth_collection.v2",
        "window_start_ms": start,
        "cutoff_ms": start + 180_000,
        "observation": {
            "receipt": {
                "source_run_id": source,
                "run_id": "wall-engine",
                "config_hash": "config",
                "generated_at_ms": start + 179_900,
                "received_at_ms": start + 179_950,
                "depth_sequence_continuous": true
            },
            "depth": {
                "exchange_event_at_ms": start + 179_850,
                "received_at_ms": start + 179_900,
                "local_clock": {"quality_epoch": epoch}
            }
        },
        "actionable": false
    }));
    fs::write(
        window.join("phase_180000.json"),
        serde_json::to_vec(&phase).unwrap(),
    )
    .unwrap();
}

fn process_frames(start: i64, source: &str, epoch: u64) -> Vec<ProcessFrame> {
    (0..=90)
        .map(|index| {
            let at = start + index * 2_000;
            ProcessFrame {
                received_at_ms: at,
                generated_at_ms: at - 1,
                source_run_id: source.into(),
                run_id: "wall-engine".into(),
                config_hash: "config".into(),
                quality_epoch: Some(epoch),
                rejection: None,
                source_evidence: None,
                walls: vec![LifecyclePoint {
                    run_id: "wall-engine".into(),
                    config_hash: "config".into(),
                    wall_id: format!("bid-{start}"),
                    observed_at_ms: at - 1,
                    available_at_ms: Some(at),
                    sequence: index as u64 + 1,
                    bid: true,
                    inner_price: 99.0,
                    outer_price: 99.0,
                    mid_price: 100.0 + index as f64 / 10_000.0,
                    quantity: 10.0,
                    peak_quantity: 10.0,
                    executed: index as f64,
                    cancelled: index as f64 / 2.0,
                    refilled: index as f64 / 4.0,
                    distance_bps: 100.0,
                    healthy: true,
                    attribution_complete: true,
                    visible: true,
                }],
            }
        })
        .collect()
}

struct Fixture {
    root: PathBuf,
    rolling_rows: PathBuf,
    continuous_depth: PathBuf,
    wall_process: PathBuf,
    sentinel: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = temp_root("fixture");
        let continuous_depth = root.join("continuous_depth");
        let wall_process = root.join("wall_process");
        fs::create_dir_all(&continuous_depth).unwrap();
        let rows = vec![
            rolling_row(START, 1),
            rolling_row(START * 2, 3),
            rolling_row(START * 3, 5),
        ];
        let rolling_rows = root.join("rolling_rows.json");
        fs::create_dir_all(&root).unwrap();
        fs::write(&rolling_rows, serde_json::to_vec(&rows).unwrap()).unwrap();
        write_depth(&continuous_depth, START, "source-a", 7);
        write_depth(&continuous_depth, START * 2, "source-a", 7);
        let mut store = ProcessStore::open(&wall_process, START - 1, 0).unwrap();
        store
            .ingest(process_frames(START, "source-a", 7), false, START + 180_001)
            .unwrap();
        store
            .ingest(
                process_frames(START * 2, "source-b", 7),
                false,
                START * 2 + 180_001,
            )
            .unwrap();
        drop(store);
        let sentinel = root.join("model_probability.json");
        fs::write(&sentinel, b"{\"probability\":0.6123456789}\n").unwrap();
        Self {
            root,
            rolling_rows,
            continuous_depth,
            wall_process,
            sentinel,
        }
    }

    fn run(&self, output: &Path) -> std::process::Output {
        Command::new(env!("CARGO_BIN_EXE_microstructure_evidence_replay"))
            .args([
                "--rolling-rows",
                self.rolling_rows.to_str().unwrap(),
                "--continuous-depth",
                self.continuous_depth.to_str().unwrap(),
                "--wall-process",
                self.wall_process.to_str().unwrap(),
                "--output-dir",
                output.to_str().unwrap(),
            ])
            .output()
            .unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn read_lines(path: &Path) -> Vec<Value> {
    fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn payloads(root: &Path) -> BTreeMap<String, Vec<u8>> {
    [
        "manifest.json",
        "evidence.jsonl",
        "states.jsonl",
        "rejections.jsonl",
        "report.json",
    ]
    .into_iter()
    .map(|name| (name.into(), fs::read(root.join(name)).unwrap()))
    .collect()
}

#[test]
fn replay_is_byte_deterministic_and_count_conserving() {
    let fixture = Fixture::new();
    let first = fixture.root.join("output-a");
    let second = fixture.root.join("output-b");
    let result = fixture.run(&first);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let result = fixture.run(&second);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(payloads(&first), payloads(&second));

    let report: Value =
        serde_json::from_slice(&fs::read(first.join("report.json")).unwrap()).unwrap();
    assert_eq!(report["cohort"]["total"], 3);
    assert_eq!(report["cohort"]["accepted"], 2);
    assert_eq!(report["cohort"]["rejected"], 1);
    let prevalence: usize = report["state_prevalence"]
        .as_object()
        .unwrap()
        .values()
        .map(|value| value.as_u64().unwrap() as usize)
        .sum();
    assert_eq!(prevalence, 2);
    for component in ["trade", "response", "depth", "wall", "regime"] {
        assert_eq!(
            report["component_availability"][component]["available"]
                .as_u64()
                .unwrap()
                + report["component_availability"][component]["unavailable"]
                    .as_u64()
                    .unwrap(),
            2,
            "{component}"
        );
    }
}

#[test]
fn missing_components_are_typed_unavailable_and_cross_generation_is_rejected() {
    let fixture = Fixture::new();
    let output = fixture.root.join("output");
    let result = fixture.run(&output);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );

    let evidence = read_lines(&output.join("evidence.jsonl"));
    assert_eq!(evidence.len(), 2);
    let missing = evidence
        .iter()
        .find(|row| row["as_of_ms"] == START * 3 + 181_000)
        .unwrap();
    assert_eq!(
        missing["depth"]["availability"]["UNAVAILABLE"]["reason"],
        "DEPTH_EVIDENCE_MISSING"
    );
    assert_eq!(missing["depth"]["facts"], Value::Null);
    assert_eq!(
        missing["wall"]["availability"]["UNAVAILABLE"]["reason"],
        "WALL_EVIDENCE_MISSING"
    );
    assert_eq!(missing["wall"]["facts"], Value::Null);

    let rejections = read_lines(&output.join("rejections.jsonl"));
    assert_eq!(rejections.len(), 1);
    assert_eq!(rejections[0]["window_start_ms"], START * 2);
    assert_eq!(rejections[0]["reason"], "EVIDENCE_WALL_LINEAGE");
}

#[test]
fn replay_never_creates_or_modifies_probability_files() {
    let fixture = Fixture::new();
    let before = fs::read(&fixture.sentinel).unwrap();
    let output = fixture.root.join("output");
    let result = fixture.run(&output);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(fs::read(&fixture.sentinel).unwrap(), before);
    assert!(!output.join("probability.json").exists());
    assert!(!output.join("predictions.json").exists());
    let report: Value =
        serde_json::from_slice(&fs::read(output.join("report.json")).unwrap()).unwrap();
    assert_eq!(report["future_oos"], false);
    assert_eq!(report["actionable"], false);
    assert_eq!(report["probability_changed"], false);
}

#[test]
fn immutable_output_directory_cannot_be_reused() {
    let fixture = Fixture::new();
    let output = fixture.root.join("output");
    assert!(fixture.run(&output).status.success());
    let before = payloads(&output);
    let second = fixture.run(&output);
    assert!(!second.status.success());
    assert!(String::from_utf8_lossy(&second.stderr).contains("EVIDENCE_REPLAY_OUTPUT_EXISTS"));
    assert_eq!(payloads(&output), before);
}

#[test]
fn audit_accepts_verified_output_and_rejects_tampering() {
    let fixture = Fixture::new();
    let output = fixture.root.join("output");
    assert!(fixture.run(&output).status.success());
    let audit = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../scripts/audit_microstructure_evidence.mjs");
    let valid = Command::new("node")
        .arg(&audit)
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        valid.status.success(),
        "{}",
        String::from_utf8_lossy(&valid.stderr)
    );
    assert!(String::from_utf8_lossy(&valid.stdout).contains("PASS"));

    let evidence_path = output.join("evidence.jsonl");
    let mut tampered = fs::read(&evidence_path).unwrap();
    tampered.extend_from_slice(b"\n");
    fs::write(&evidence_path, tampered).unwrap();
    let invalid = Command::new("node")
        .arg(&audit)
        .arg(&output)
        .output()
        .unwrap();
    assert!(!invalid.status.success());
    assert!(String::from_utf8_lossy(&invalid.stderr).contains("HASH_MISMATCH"));
}
