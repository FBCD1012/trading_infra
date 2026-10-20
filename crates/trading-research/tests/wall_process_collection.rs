use serde_json::json;
use trading_research::{
    dynamic_wall_lifecycle::LifecyclePoint,
    wall_process_collection::{
        ProcessFrame, ProcessStore, load_process_v2_evidence, project_process, project_process_v2,
    },
};

const START: i64 = 600000;
fn frames() -> Vec<ProcessFrame> {
    (0..=90)
        .map(|i| {
            let t = START + i * 2000;
            ProcessFrame {
                received_at_ms: t,
                generated_at_ms: t - 1,
                source_run_id: "source".into(),
                run_id: "engine".into(),
                config_hash: "config".into(),
                quality_epoch: Some(1),
                rejection: None,
                source_evidence: None,
                walls: vec![LifecyclePoint {
                    run_id: "engine".into(),
                    config_hash: "config".into(),
                    wall_id: "bid-wall".into(),
                    observed_at_ms: t - 1,
                    available_at_ms: Some(t),
                    sequence: i as u64 + 1,
                    bid: true,
                    inner_price: 99.,
                    outer_price: 99.,
                    mid_price: 100. + i as f64 / 10000.,
                    quantity: 10.,
                    peak_quantity: 10.,
                    executed: i as f64 * 2.,
                    cancelled: i as f64,
                    refilled: i as f64,
                    distance_bps: 100.,
                    healthy: true,
                    attribution_complete: true,
                    visible: true,
                }],
            }
        })
        .collect()
}

#[test]
fn process_uses_entire_same_wall_history_not_last_two_polls() {
    let p = project_process(&frames(), START, START + 180000).unwrap();
    assert_eq!(p.episodes.len(), 1);
    assert_eq!(p.episodes[0].executed, 180.);
    assert_eq!(p.episodes[0].refilled, 90.);
    assert_eq!(p.episodes[0].sampled_refill_intervals, 90);
    assert_eq!(p.side_available, [true, false]);
    assert!(p.episodes[0].signed_price_response_bps < 0.);
    assert!(p.values.iter().all(|v| v.is_finite()));
}

#[test]
fn real_zero_is_not_missing_or_unresolved() {
    let mut rows = frames();
    for row in &mut rows {
        let w = &mut row.walls[0];
        w.executed = 0.;
        w.refilled = 0.;
        w.cancelled = 0.;
    }
    let p = project_process(&rows, START, START + 180000).unwrap();
    assert!(p.side_available[0]);
    assert_eq!(p.episodes[0].executed, 0.);
    for row in &mut rows {
        row.walls[0].attribution_complete = false;
    }
    assert!(
        project_process(&rows, START, START + 180000)
            .unwrap_err()
            .to_string()
            .contains("NO_VALID_EPISODE")
    );
    for row in &mut rows {
        row.walls.clear();
    }
    assert!(
        project_process(&rows, START, START + 180000)
            .unwrap_err()
            .to_string()
            .contains("NO_VISIBLE_WALL")
    );
}

#[test]
fn future_observations_never_contribute_and_breaks_do_not_bridge() {
    let baseline = project_process(&frames(), START, START + 180000).unwrap();
    let mut rows = frames();
    let mut future = rows.last().unwrap().clone();
    future.received_at_ms += 1000;
    future.walls[0].executed += 10000.;
    rows.push(future);
    assert_eq!(
        project_process(&rows, START, START + 180000)
            .unwrap()
            .values,
        baseline.values
    );
    let mut rows = frames();
    rows[45].walls[0].attribution_complete = false;
    let result = project_process(&rows, START, START + 180000).unwrap();
    assert_eq!(result.episodes.len(), 2);
    assert_eq!(
        result.episodes.iter().map(|e| e.executed).sum::<f64>(),
        176.
    );
    assert!(result.exclusions.contains_key("ATTRIBUTION_PENDING"));
}

#[test]
fn v2_isolated_rejected_frame_is_a_bounded_non_bridging_barrier() {
    let mut rows = frames();
    rows[45].rejection = Some("PROCESS_SOURCE_NOT_READY".into());
    let result = project_process_v2(&rows, START, START + 180000).unwrap();
    assert_eq!(
        result.projection_protocol.as_deref(),
        Some("wall_process_projection.v2")
    );
    assert_eq!(result.barrier_count, 1);
    assert_eq!(result.barrier_duration_ms, 2000);
    assert_eq!(result.barrier_reasons["PROCESS_SOURCE_NOT_READY"], 1);
    assert_eq!(result.episodes.len(), 2);
    // The cumulative counter jump across the rejected frame is never attributed.
    assert_eq!(
        result
            .episodes
            .iter()
            .map(|episode| episode.executed)
            .sum::<f64>(),
        176.
    );
}

#[test]
fn v2_prolonged_barrier_source_change_and_real_gap_still_fail_closed() {
    let mut prolonged = frames();
    prolonged[45].rejection = Some("PROCESS_SOURCE_NOT_READY".into());
    prolonged[46].rejection = Some("PROCESS_SOURCE_NOT_READY".into());
    assert!(
        project_process_v2(&prolonged, START, START + 180000)
            .unwrap_err()
            .to_string()
            .contains("PROCESS_INPUT_BARRIER_TOO_LONG")
    );

    let mut changed = frames();
    changed[45].rejection = Some("PROCESS_SOURCE_NOT_READY".into());
    changed[45].quality_epoch = Some(2);
    assert!(
        project_process_v2(&changed, START, START + 180000)
            .unwrap_err()
            .to_string()
            .contains("PROCESS_SOURCE_OR_EPOCH_CHANGED")
    );

    let mut missing = frames();
    missing.remove(45);
    assert!(
        project_process_v2(&missing, START, START + 180000)
            .unwrap_err()
            .to_string()
            .contains("PROCESS_RECEIPT_GAP_OR_ORDER")
    );
}

#[test]
fn v2_uses_one_cumulative_two_second_barrier_budget_per_window() {
    let mut rows = frames();
    rows[20].rejection = Some("PROCESS_SOURCE_NOT_READY".into());
    rows[60].rejection = Some("PROCESS_SOURCE_NOT_READY".into());
    assert!(
        project_process_v2(&rows, START, START + 180000)
            .unwrap_err()
            .to_string()
            .contains("PROCESS_INPUT_BARRIER_BUDGET")
    );
}

#[test]
fn sealed_process_evidence_loads_with_immutable_hash_and_v2_projection() {
    let p = dir();
    let mut store = ProcessStore::open(&p, START - 1, 0).unwrap();
    store.ingest(frames(), false, START + 180_001).unwrap();
    let path = p.join(format!("windows/{START}/evidence.json"));
    let (hash, features) = load_process_v2_evidence(&path).unwrap();
    assert_eq!(hash.len(), 64);
    assert_eq!(
        features.projection_protocol.as_deref(),
        Some("wall_process_projection.v2")
    );
    assert_eq!(features.episodes.len(), 1);
}

#[test]
fn source_gap_epoch_and_counter_reset_cannot_be_silent() {
    for case in ["source", "epoch", "missing", "clock", "invalid"] {
        let mut rows = frames();
        match case {
            "source" => rows[45].source_run_id = "other".into(),
            "epoch" => rows[45].quality_epoch = Some(2),
            "missing" => {
                rows.remove(45);
            }
            "clock" => rows[45].generated_at_ms = rows[45].received_at_ms + 1,
            _ => rows[45].rejection = Some("DEPTH_GAP".into()),
        }
        assert!(
            project_process(&rows, START, START + 180000).is_err(),
            "{case}"
        );
    }
    let mut rows = frames();
    rows[45].walls[0].executed = 0.;
    let result = project_process(&rows, START, START + 180000).unwrap();
    assert!(result.exclusions.contains_key("COUNTER_RESET"));
}

fn dir() -> std::path::PathBuf {
    static ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    std::env::temp_dir().join(format!(
        "wall-process-{}-{}-{}",
        std::process::id(),
        ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        chrono::Utc::now().timestamp_nanos_opt().unwrap()
    ))
}

#[test]
fn store_reopens_verified_evidence_without_rewriting_or_double_counting() {
    let root = dir();
    let mut store = ProcessStore::open(&root, START - 1, 0).unwrap();
    store.ingest(frames(), false, START + 180001).unwrap();
    let path = root.join("windows/600000/evidence.json");
    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(store.progress().loaded, 1);
    assert_eq!(store.progress().pending, 1);
    drop(store);
    let store = ProcessStore::open(&root, START + 181000, 0).unwrap();
    assert_eq!(store.progress().loaded, 1);
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    drop(store);
    let mut row: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    row["window_start_ms"] = json!(1200000);
    std::fs::write(&path, serde_json::to_vec(&row).unwrap()).unwrap();
    assert!(ProcessStore::open(&root, START + 181000, 0).is_err());
}

#[test]
fn interrupted_window_and_poll_failure_are_explicit_exclusions() {
    let root = dir();
    let mut store = ProcessStore::open(&root, START - 1, 0).unwrap();
    store.ingest(frames(), true, START + 180001).unwrap();
    assert_eq!(store.progress().loaded, 0);
    assert_eq!(store.progress().rejected, 1);
    assert_eq!(
        store.progress().latest_reason.as_deref(),
        Some("PROCESS_POLL_FAILED_OR_OVERFLOW")
    );
}

fn sealed(path: &std::path::Path, mut row: serde_json::Value) {
    use sha2::{Digest, Sha256};
    row["record_sha256"] = json!(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&row).unwrap())
    ));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, serde_json::to_vec(&row).unwrap()).unwrap();
}
fn parent_sample(root: &std::path::Path, source: &str, flat: bool) {
    let dir = root.join("windows/600000");
    sealed(
        &dir.join("context.json"),
        json!({"schema_version":"continuous_depth_collection.v2","window_start_ms":START,"actionable":false,
        "joint_eligible":true,"source_matches":true,"context_rejection":null,"context":vec![0.;99],
        "prediction":{"event_id":"event","source_run_id":source,"interactive_probability":0.6}}),
    );
    sealed(
        &dir.join("depth.json"),
        json!({"schema_version":"continuous_depth_collection.v2","window_start_ms":START,"actionable":false,
        "source_run_id":source,"features":vec![0.;19]}),
    );
    sealed(
        &dir.join("settlement.json"),
        json!({"schema_version":"continuous_depth_collection.v2","window_start_ms":START,"actionable":false,
        "paired_eligible":true,"settlement":{"event_id":"event","target_settlement_ms":1200000,"recorded_at_ms":1200001,
            "flat":flat,"settled_up":if flat {None}else{Some(true)},"price":101.,"unavailable_reason":null}}),
    );
}

#[test]
fn process_pairs_same_source_only_and_keeps_original_sample_bytes() {
    for (source, flat, expected) in [
        ("source", false, 1),
        ("other", false, 0),
        ("source", true, 0),
    ] {
        let parent = dir();
        parent_sample(&parent, source, flat);
        let context_path = parent.join("windows/600000/context.json");
        let before = std::fs::read(&context_path).unwrap();
        let mut store = ProcessStore::open(&parent.join("process"), START - 1, 0).unwrap();
        store.ingest(frames(), false, START + 180001).unwrap();
        store.pair_available(&parent, 1200002).unwrap();
        store.pair_available(&parent, 1200003).unwrap();
        assert_eq!(store.progress().paired, expected);
        assert_eq!(store.progress().pair_rejected, 1 - expected);
        assert_eq!(store.progress().pending, 0);
        assert_eq!(std::fs::read(&context_path).unwrap(), before);
        drop(store);
        let store = ProcessStore::open(&parent.join("process"), 1200004, 0).unwrap();
        assert_eq!(store.progress().paired, expected);
    }
}

#[test]
fn old_windows_do_not_become_new_process_evidence() {
    let parent = dir();
    parent_sample(&parent, "source", false);
    let mut store = ProcessStore::open(&parent.join("process"), 1200001, 0).unwrap();
    store.mark_legacy(START);
    store.pair_available(&parent, 1200002).unwrap();
    assert_eq!(store.progress().loaded, 0);
    assert_eq!(store.progress().legacy_without_process, 1);
    assert!(!parent.join("process/windows/600000").exists());
}

#[test]
fn collector_report_exposes_process_sample_status_without_backfilling_old_data() {
    let parent = dir();
    let c = trading_research::continuous_depth_collection::ContinuousCollection::open_local_clock(
        &parent,
        START - 1,
        0,
    )
    .unwrap();
    let r = c.report(START).unwrap();
    assert_eq!(
        r["process_progress"]["schema_version"],
        "wall_process_progress.v1"
    );
    assert_eq!(r["process_progress"]["load_state"], "READY");
    assert!(
        c.panel(START, "COLLECTING", "*")
            .join("\n")
            .contains("过程样本")
    );
}
