use serde_json::Value;
use trading_research::{
    dynamic_wall_lifecycle::LifecyclePoint,
    wall_process_collection::{
        ProcessFrame, ProcessStore, project_process, reproject_process_v2, visit_process_frames,
    },
};

const START: i64 = 600_000;
const CUT: i64 = START + 180_000;

fn temp_dir() -> std::path::PathBuf {
    static ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    std::env::temp_dir().join(format!(
        "process-chunks-{}-{}-{}",
        std::process::id(),
        ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        chrono::Utc::now().timestamp_nanos_opt().unwrap()
    ))
}

fn frames(count: usize, walls: usize) -> Vec<ProcessFrame> {
    (0..count)
        .map(|i| {
            let t = START + i as i64 * 180_000 / (count - 1) as i64;
            ProcessFrame {
                received_at_ms: t,
                generated_at_ms: t - 1,
                source_run_id: "source".into(),
                run_id: "engine".into(),
                config_hash: "config".into(),
                quality_epoch: Some(1),
                rejection: None,
                source_evidence: None,
                walls: (0..walls)
                    .map(|w| LifecyclePoint {
                        run_id: "engine".into(),
                        config_hash: "config".into(),
                        wall_id: format!("wall-{w:04}"),
                        observed_at_ms: t - 1,
                        available_at_ms: Some(t),
                        sequence: i as u64 + 1,
                        bid: w % 2 == 0,
                        inner_price: 99.,
                        outer_price: 99.,
                        mid_price: 100.,
                        quantity: 10.,
                        peak_quantity: 10.,
                        executed: i as f64,
                        cancelled: i as f64 / 2.,
                        refilled: i as f64 / 4.,
                        distance_bps: 100.,
                        healthy: true,
                        attribution_complete: true,
                        visible: true,
                    })
                    .collect(),
            }
        })
        .collect()
}

#[test]
fn a_complete_window_above_old_point_cap_is_preserved_and_replayable() {
    let dir = temp_dir();
    let rows = frames(901, 100);
    let mut store = ProcessStore::open(&dir, START - 1, 0).unwrap();
    for frame in rows.clone() {
        let now = frame.received_at_ms;
        store.ingest(vec![frame], false, now).unwrap();
    }
    store.ingest(vec![], false, CUT + 1).unwrap();
    assert_eq!(store.progress().loaded, 1, "{:?}", store.progress());
    assert_eq!(store.progress().rejected, 0);
    let path = dir.join("windows/600000/evidence.json");
    let bytes = std::fs::read(&path).unwrap();
    let row: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(row["storage_protocol"], "wall_process_chunks.v1");
    assert_eq!(row["frame_count"], 901);
    assert_eq!(row["point_count"], 90100);
    assert_eq!(row["frames"], serde_json::json!([]));
    for chunk in row["chunks"].as_array().unwrap() {
        assert!(chunk["frames"].as_u64().unwrap() <= 128);
        assert!(chunk["points"].as_u64().unwrap() <= 4096);
        assert!(chunk["payload_bytes"].as_u64().unwrap() <= 4 * 1024 * 1024);
    }
    let mut replayed = vec![];
    visit_process_frames(&path, |frame| {
        replayed.push(frame);
        Ok(())
    })
    .unwrap();
    assert_eq!(
        serde_json::to_value(replayed).unwrap(),
        serde_json::to_value(rows).unwrap()
    );
    assert_eq!(row["features"]["episodes"].as_array().unwrap().len(), 100);
    assert_eq!(row["features"]["episodes"][0]["observations"], 901);
    assert_eq!(row["features"]["episodes"][0]["executed"], 900.);
    drop(store);
    let reopened = ProcessStore::open(&dir, CUT + 2, 0).unwrap();
    assert_eq!(reopened.progress().loaded, 1);
    assert_eq!(std::fs::read(path).unwrap(), bytes);
}

#[test]
fn v2_reprojects_sealed_legacy_inline_evidence_above_the_old_total_point_cap() {
    let dir = temp_dir();
    let path = evidence(&dir);
    let rows = frames(901, 100);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    reseal(
        &path,
        serde_json::json!({
            "schema_version":"wall_process_collection.v1",
            "window_start_ms":START,
            "cutoff_ms":CUT,
            "frames":rows,
            "features":null,
            "rejection":"PROCESS_EVIDENCE_LIMIT",
            "actionable":false
        }),
    );
    let before = std::fs::read(&path).unwrap();
    let recovered = reproject_process_v2(&path).unwrap();
    assert_eq!(
        recovered.projection_protocol.as_deref(),
        Some("wall_process_projection.v2")
    );
    assert_eq!(recovered.episodes.len(), 100);
    assert_eq!(recovered.episodes[0].observations, 901);
    assert_eq!(
        std::fs::read(path).unwrap(),
        before,
        "source evidence changed"
    );
}

fn collect(rows: Vec<ProcessFrame>, failed: bool) -> std::path::PathBuf {
    let dir = temp_dir();
    let mut store = ProcessStore::open(&dir, START - 1, 0).unwrap();
    for row in rows {
        let now = row.received_at_ms;
        store.ingest(vec![row], false, now).unwrap();
    }
    store.ingest(vec![], failed, CUT + 1).unwrap();
    dir
}
fn evidence(dir: &std::path::Path) -> std::path::PathBuf {
    dir.join("windows/600000/evidence.json")
}
fn chunk(dir: &std::path::Path, index: usize) -> std::path::PathBuf {
    dir.join(format!("windows/600000/chunks/{index:06}.json"))
}
fn row(path: &std::path::Path) -> Value {
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}
fn reseal(path: &std::path::Path, mut value: Value) {
    use sha2::{Digest, Sha256};
    value.as_object_mut().unwrap().remove("record_sha256");
    value["record_sha256"] = serde_json::json!(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&value).unwrap())
    ));
    std::fs::write(path, serde_json::to_vec(&value).unwrap()).unwrap();
}

#[test]
fn inline_compatibility_and_chunked_features_match_legacy_exactly() {
    for walls in [1, 50] {
        let rows = frames(91, walls);
        let legacy = project_process(&rows, START, CUT).unwrap();
        let expected = serde_json::to_value(
            trading_research::wall_process_collection::project_process_v2(&rows, START, CUT)
                .unwrap(),
        )
        .unwrap();
        let dir = collect(rows, false);
        let r = row(&evidence(&dir));
        assert_eq!(r["features"], expected);
        assert_eq!(r["features"]["values"], serde_json::json!(legacy.values));
        assert_eq!(
            r["features"]["episodes"],
            serde_json::json!(legacy.episodes)
        );
        assert_eq!(r.get("storage_protocol").is_some(), walls == 50);
        assert_eq!(
            ProcessStore::open(&dir, CUT + 2, 0)
                .unwrap()
                .progress()
                .loaded,
            1
        );
    }
}

#[test]
fn missing_corrupt_reordered_extra_or_mismatched_chunks_fail_closed() {
    for case in 0..7 {
        let dir = collect(frames(91, 50), false);
        match case {
            0 => std::fs::remove_file(chunk(&dir, 0)).unwrap(),
            1 => std::fs::write(chunk(&dir, 0), b"corrupt").unwrap(),
            2 => {
                let mut r = row(&evidence(&dir));
                r["chunks"].as_array_mut().unwrap().swap(0, 1);
                reseal(&evidence(&dir), r);
            }
            3 => {
                std::fs::copy(chunk(&dir, 0), chunk(&dir, 2)).unwrap();
            }
            4 => {
                let mut r = row(&chunk(&dir, 0));
                r["window_start_ms"] = serde_json::json!(1200000);
                reseal(&chunk(&dir, 0), r);
            }
            5 => {
                let mut r = row(&evidence(&dir));
                r["point_count"] = serde_json::json!(1);
                reseal(&evidence(&dir), r);
            }
            6 => {
                let mut r = row(&evidence(&dir));
                r["rejection"] = serde_json::json!("tamper");
                std::fs::write(evidence(&dir), serde_json::to_vec(&r).unwrap()).unwrap();
            }
            _ => unreachable!(),
        }
        assert!(ProcessStore::open(&dir, CUT + 2, 0).is_err(), "case {case}");
    }
}

#[test]
fn shutdown_flushes_partial_evidence_but_restart_never_fabricates_coverage() {
    let dir = temp_dir();
    let rows = frames(91, 50);
    let mut store = ProcessStore::open(&dir, START - 1, 0).unwrap();
    store
        .ingest(rows[..20].to_vec(), false, rows[19].received_at_ms)
        .unwrap();
    store.flush_pending().unwrap();
    let before = std::fs::read(chunk(&dir, 0)).unwrap();
    assert!(!evidence(&dir).exists());
    drop(store);
    let reopened = ProcessStore::open(&dir, CUT + 1, 0).unwrap();
    assert_eq!(reopened.progress().loaded, 0);
    assert_eq!(reopened.progress().rejected, 1);
    let r = row(&evidence(&dir));
    assert_eq!(r["rejection"], "PROCESS_RESTART_DURING_WINDOW");
    assert_eq!(r["frame_count"], 20);
    assert_eq!(std::fs::read(chunk(&dir, 0)).unwrap(), before);
    drop(reopened);
    let bytes = std::fs::read(evidence(&dir)).unwrap();
    let _reopened = ProcessStore::open(&dir, CUT + 2, 0).unwrap();
    assert_eq!(std::fs::read(evidence(&dir)).unwrap(), bytes);
}

#[test]
fn interrupted_corrupt_chunk_cannot_be_hidden_by_a_rejection_manifest() {
    let dir = temp_dir();
    let rows = frames(91, 50);
    let mut store = ProcessStore::open(&dir, START - 1, 0).unwrap();
    store
        .ingest(rows[..20].to_vec(), false, rows[19].received_at_ms)
        .unwrap();
    store.flush_pending().unwrap();
    drop(store);
    std::fs::write(chunk(&dir, 0), b"corrupt").unwrap();
    assert!(ProcessStore::open(&dir, CUT + 1, 0).is_err());
    assert!(!evidence(&dir).exists());
}

#[test]
fn chunking_does_not_waive_gaps_source_changes_or_poll_failures() {
    for case in 0..3 {
        let mut rows = frames(91, 50);
        match case {
            0 => {
                rows.remove(81);
            }
            1 => rows[82].quality_epoch = Some(2),
            _ => {}
        }
        let dir = collect(rows, case == 2);
        let r = row(&evidence(&dir));
        assert!(r["features"].is_null());
        assert_eq!(
            r["rejection"],
            match case {
                0 => "PROCESS_RECEIPT_GAP_OR_ORDER",
                1 => "PROCESS_SOURCE_OR_EPOCH_CHANGED",
                _ => "PROCESS_POLL_FAILED_OR_OVERFLOW",
            }
        );
        assert_eq!(
            ProcessStore::open(&dir, CUT + 2, 0)
                .unwrap()
                .progress()
                .loaded,
            0
        );
        // Even an already rejected window must verify its chunk integrity.
        std::fs::write(chunk(&dir, 0), b"corrupt").unwrap();
        assert!(ProcessStore::open(&dir, CUT + 3, 0).is_err());
    }
}

#[test]
fn disk_failure_and_indivisible_frame_limit_never_publish_valid_evidence() {
    let dir = temp_dir();
    let mut store = ProcessStore::open(&dir, START - 1, u64::MAX).unwrap();
    assert!(
        store
            .ingest(vec![frames(91, 1).remove(0)], false, START)
            .is_err()
    );
    assert!(!evidence(&dir).exists());
    let dir = temp_dir();
    let mut store = ProcessStore::open(&dir, START - 1, 0).unwrap();
    let mut frame = frames(91, 1).remove(0);
    frame.source_run_id = "x".repeat(4 * 1024 * 1024);
    assert!(
        store
            .ingest(vec![frame], false, START)
            .unwrap_err()
            .to_string()
            .contains("PROCESS_SINGLE_FRAME_LIMIT")
    );
    assert!(!evidence(&dir).exists());
}

#[test]
fn legacy_inline_identity_count_keeps_its_original_acceptance_rules() {
    let mut rows = frames(91, 1);
    let many = frames(2, 18000);
    for i in 0..2 {
        let t = rows[i].received_at_ms;
        rows[i].walls = many[i].walls.clone();
        for w in &mut rows[i].walls {
            w.available_at_ms = Some(t);
            w.observed_at_ms = t - 1;
        }
    }
    for frame in rows.iter_mut().skip(2) {
        frame.walls.clear();
    }
    let features = project_process(&rows, START, CUT).unwrap();
    assert_eq!(features.episodes.len(), 18000);
    let dir = temp_dir();
    let path = evidence(&dir);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    reseal(
        &path,
        serde_json::json!({"schema_version":"wall_process_collection.v1","window_start_ms":START,
        "cutoff_ms":CUT,"frames":rows,"features":features,"rejection":null,"actionable":false}),
    );
    let before = std::fs::read(&path).unwrap();
    assert_eq!(
        ProcessStore::open(&dir, CUT + 1, 0)
            .unwrap()
            .progress()
            .loaded,
        1
    );
    assert_eq!(std::fs::read(path).unwrap(), before);
}

#[test]
fn late_chunk_damage_is_checked_before_settlement_pair_publication() {
    let parent = temp_dir();
    let dir = parent.join("process");
    let mut store = ProcessStore::open(&dir, START - 1, 0).unwrap();
    store.ingest(frames(91, 50), false, CUT + 1).unwrap();
    std::fs::create_dir_all(parent.join("windows/600000")).unwrap();
    let prefix = serde_json::json!({"schema_version":"continuous_depth_collection.v2","window_start_ms":START,"actionable":false});
    let mut c = prefix.clone();
    c["joint_eligible"] = true.into();
    c["source_matches"] = true.into();
    c["context_rejection"] = Value::Null;
    c["context"] = serde_json::json!(vec![0.; 99]);
    c["prediction"] = serde_json::json!({"event_id":"event","source_run_id":"source","interactive_probability":0.6});
    let mut d = prefix.clone();
    d["source_run_id"] = "source".into();
    d["features"] = serde_json::json!(vec![0.; 19]);
    let mut s = prefix;
    s["paired_eligible"] = true.into();
    s["settlement"] = serde_json::json!({"event_id":"event","target_settlement_ms":1200000,"recorded_at_ms":1200001,
        "flat":false,"settled_up":true,"price":101.,"unavailable_reason":null});
    for (name, r) in [
        ("context.json", c),
        ("depth.json", d),
        ("settlement.json", s),
    ] {
        reseal(&parent.join("windows/600000").join(name), r);
    }
    std::fs::remove_file(chunk(&dir, 0)).unwrap();
    assert!(store.pair_available(&parent, 1200002).is_err());
    assert!(!dir.join("windows/600000/pair.json").exists());
}

#[test]
fn rejected_legacy_payload_keeps_old_read_rules_but_cannot_hide_new_chunks() {
    let dir = temp_dir();
    let path = evidence(&dir);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    reseal(
        &path,
        serde_json::json!({"schema_version":"wall_process_collection.v1","window_start_ms":START,
        "cutoff_ms":CUT,"frames":[{"walls":[{"mid_price":null}]}],"features":null,
        "rejection":"PROCESS_INPUT_REJECTED:LEGACY_NONFINITE","actionable":false}),
    );
    let before = std::fs::read(&path).unwrap();
    let store = ProcessStore::open(&dir, CUT + 1, 0).unwrap();
    assert_eq!(store.progress().rejected, 1);
    assert_eq!(store.progress().loaded, 0);
    drop(store);
    assert_eq!(std::fs::read(&path).unwrap(), before);
    std::fs::create_dir_all(dir.join("windows/600000/chunks")).unwrap();
    std::fs::write(chunk(&dir, 0), b"bad chunk").unwrap();
    assert!(ProcessStore::open(&dir, CUT + 2, 0).is_err());
}

#[test]
fn abrupt_drop_recovers_only_published_prefix_and_preserves_temporary_files() {
    let dir = temp_dir();
    let rows = frames(901, 1);
    let mut store = ProcessStore::open(&dir, START - 1, 0).unwrap();
    store
        .ingest(rows[..130].to_vec(), false, rows[129].received_at_ms)
        .unwrap();
    let committed = std::fs::read(chunk(&dir, 0)).unwrap();
    let tmp = dir.join("windows/600000/chunks/.000001.json.tmp.123.0");
    std::fs::write(&tmp, b"incomplete unpublished bytes").unwrap();
    drop(store); // no orderly flush; simulates losing the uncommitted tail
    let reopened = ProcessStore::open(&dir, CUT + 1, 0).unwrap();
    assert_eq!(reopened.progress().rejected, 1);
    assert_eq!(reopened.progress().loaded, 0);
    let r = row(&evidence(&dir));
    assert_eq!(r["frame_count"], 128);
    assert_eq!(
        r["unpublished_temporary_files"],
        serde_json::json!([".000001.json.tmp.123.0"])
    );
    assert_eq!(
        std::fs::read(&tmp).unwrap(),
        b"incomplete unpublished bytes"
    );
    assert_eq!(std::fs::read(chunk(&dir, 0)).unwrap(), committed);
}
