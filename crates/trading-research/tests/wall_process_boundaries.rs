use trading_research::{
    dynamic_wall_lifecycle::LifecyclePoint,
    wall_process_collection::{ProcessFrame, project_process},
};
fn frames() -> Vec<ProcessFrame> {
    (0..=90)
        .map(|i| {
            let t = 600000 + i * 2000;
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
                    wall_id: "wall".into(),
                    observed_at_ms: t - 1,
                    available_at_ms: Some(t),
                    sequence: i as u64 + 1,
                    bid: true,
                    inner_price: 99.,
                    outer_price: 99.,
                    mid_price: 100.,
                    quantity: 10.,
                    peak_quantity: 10.,
                    executed: 0.,
                    cancelled: 0.,
                    refilled: 0.,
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
fn partial_zero_and_full_zero_have_different_training_coverage() {
    let full = frames();
    let mut partial = full.clone();
    for f in partial.iter_mut().skip(2) {
        f.walls[0].attribution_complete = false;
    }
    let a = project_process(&full, 600000, 780000).unwrap();
    let b = project_process(&partial, 600000, 780000).unwrap();
    assert_ne!(
        a.values, b.values,
        "missing time must be represented in model input"
    );
    let i = a
        .names
        .iter()
        .position(|n| n == "bid_observed_wall_seconds")
        .unwrap();
    assert_eq!(a.values[i], 180.);
    assert_eq!(b.values[i], 2.);
}
#[test]
fn terminal_counter_is_not_lost_and_pending_is_not_used() {
    let mut rows = frames();
    rows.last_mut().unwrap().walls[0].executed = 2.;
    rows.last_mut().unwrap().walls[0].visible = false;
    assert_eq!(
        project_process(&rows, 600000, 780000).unwrap().episodes[0].executed,
        2.
    );
    rows.last_mut().unwrap().walls[0].attribution_complete = false;
    assert_eq!(
        project_process(&rows, 600000, 780000).unwrap().episodes[0].executed,
        0.
    );
}

fn dir() -> std::path::PathBuf {
    static ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    std::env::temp_dir().join(format!(
        "process-boundary-{}-{}-{}",
        std::process::id(),
        ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        chrono::Utc::now().timestamp_nanos_opt().unwrap()
    ))
}
fn sealed(path: &std::path::Path, mut row: serde_json::Value) {
    use sha2::{Digest, Sha256};
    row["record_sha256"] = serde_json::json!(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&row).unwrap())
    ));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, serde_json::to_vec(&row).unwrap()).unwrap();
}
fn parent(root: &std::path::Path, source: &str) {
    use serde_json::json;
    let p = root.join("windows/600000");
    sealed(
        &p.join("context.json"),
        json!({"schema_version":"continuous_depth_collection.v2","window_start_ms":600000,"actionable":false,
        "joint_eligible":true,"source_matches":true,"context_rejection":null,"context":vec![0.;99],
        "prediction":{"event_id":"event","source_run_id":source,"interactive_probability":0.6}}),
    );
    sealed(
        &p.join("depth.json"),
        json!({"schema_version":"continuous_depth_collection.v2","window_start_ms":600000,"actionable":false,"source_run_id":source,"features":vec![0.;19]}),
    );
    sealed(
        &p.join("settlement.json"),
        json!({"schema_version":"continuous_depth_collection.v2","window_start_ms":600000,"actionable":false,
        "paired_eligible":true,"settlement":{"event_id":"event","target_settlement_ms":1200000,"recorded_at_ms":1200120,
            "flat":false,"settled_up":true,"price":101.,"unavailable_reason":null}}),
    );
}
#[test]
fn queued_old_watermark_defers_a_later_valid_label_instead_of_rejecting() {
    let root = dir();
    parent(&root, "source");
    let mut store = trading_research::wall_process_collection::ProcessStore::open(
        &root.join("process"),
        599999,
        0,
    )
    .unwrap();
    store.ingest(frames(), false, 780001).unwrap();
    store.pair_available(&root, 1200100).unwrap();
    assert_eq!(store.progress().pair_rejected, 0);
    assert_eq!(store.progress().pending, 1);
    assert!(!root.join("process/windows/600000/pair.json").exists());
    store.pair_available(&root, 1200121).unwrap();
    assert_eq!(store.progress().paired, 1);
    drop(store);
    parent(&root, "changed");
    assert!(
        trading_research::wall_process_collection::ProcessStore::open(
            &root.join("process"),
            1200122,
            0
        )
        .is_err()
    );
}
#[test]
fn inactive_history_is_not_repeated_until_memory_limit() {
    let root = dir();
    let mut store =
        trading_research::wall_process_collection::ProcessStore::open(&root, 599999, 0).unwrap();
    let mut rows = frames();
    for f in &mut rows {
        for i in 0..800 {
            let mut w = f.walls[0].clone();
            w.wall_id = format!("retired-{i}");
            w.visible = false;
            f.walls.push(w);
        }
    }
    store.ingest(rows, false, 780001).unwrap();
    assert_eq!(store.progress().loaded, 1);
    let row: serde_json::Value =
        serde_json::from_slice(&std::fs::read(root.join("windows/600000/evidence.json")).unwrap())
            .unwrap();
    assert_eq!(row["omitted_inactive_observations"], 72800);
}

fn sourced(t: i64) -> trading_infra::liquidity_wall_v2_client::SourcedWallSnapshot {
    use chrono::{TimeZone, Utc};
    use serde_json::json;
    use trading_core::{adaptive_depth::AdaptiveDepthV1, range_depth::SnapshotDepthCoverageV1};
    let stamp = Utc.timestamp_millis_opt(t - 1).single().unwrap();
    let mut wall = json!({"wall_id":"bid-wall","observed_at":stamp,"side":"Below",
        "inner_price":99.96,"outer_price":99.96,"current_quantity":10.,"peak_quantity":10.,
        "state":"standing","interpretation":"unclassified","evidence":[],"attribution_pending":false,
        "sources_fresh":true,"depth_sequence_continuous":true,"config_hash":"config",
        "first_depth_update_id":1,"last_depth_update_id":t,"side_notional_rank":1,
        "appeared_count":1,"disappeared_count":0,"reappeared_count":0,"moved_count":0,"consecutive_updates":1,
        "book_presence":{"observed_at_ms":t-1,"depth_update_id":t,"visible":true,"qualified_as_wall":false}});
    for field in [
        "min_quantity",
        "max_quantity",
        "current_notional_usdt",
        "min_notional_usdt",
        "max_notional_usdt",
        "peak_notional_usdt",
        "side_notional_share",
        "segment_notional_share",
        "local_median_multiple",
        "side_notional_percentile",
        "notional_before_wall",
        "notional_after_wall",
        "initial_distance_bps",
        "current_distance_bps",
        "minimum_distance_bps",
        "added_quantity",
        "estimated_cancelled_quantity",
        "matched_trade_quantity",
        "refilled_quantity",
    ] {
        wall[field] = json!(0.);
    }
    wall["matched_trade_quantity"] = json!((t - 600000) as f64 / 1000.);
    let mut depth = serde_json::to_value(AdaptiveDepthV1::from_book(
        t as u64,
        t - 2,
        t - 3,
        Some(SnapshotDepthCoverageV1 {
            snapshot_update_id: 1,
            bid_floor_price: 99.91,
            ask_ceiling_price: 100.09,
        }),
        [(99.999, 1.), (99.96, 2.), (99.92, 4.)],
        [(100.001, 3.), (100.04, 5.), (100.08, 7.)],
    ))
    .unwrap();
    depth["local_clock"] = json!({"schema_version":"depth_local_availability_clock.v1","quality_epoch":1,"ahead_count":0,"last_ahead":null});
    let snapshot=serde_json::from_value(json!({"schema_version":"liquidity_api_snapshot.v2","generated_at":stamp,
        "symbol":"BTCUSDT","run_id":"engine","config_hash":"config","warmed_up":true,
        "trustworthy_bid_coverage_bps":9.,"trustworthy_ask_coverage_bps":9.,"depth_sequence_continuous":true,
        "depth_age_ms":3,"book_ticker_age_ms":3,"agg_trade_age_ms":3,"pending_attributions":0,
        "persistence_paused_low_disk":false,"bid_segments":[],"ask_segments":[],"vacuum_regions":[],
        "walls":[wall],"adaptive_depth":depth})).unwrap();
    trading_infra::liquidity_wall_v2_client::SourcedWallSnapshot {
        snapshot,
        source_run_id: Some("source".into()),
    }
}
#[test]
fn source_adapter_preserves_counters_and_rejects_unknown_attribution() {
    use trading_core::liquidity_wall_v2::WallLifecycleStateV2;
    let mut sample = sourced(602000);
    let p = ProcessFrame::from_snapshot(&sample, 602000);
    assert!(p.rejection.is_none(), "{:?}", p.rejection);
    assert_eq!(p.walls[0].executed, 2.);
    assert!(p.walls[0].bid && p.walls[0].visible && p.walls[0].attribution_complete);
    sample.snapshot.walls[0].state = WallLifecycleStateV2::Unresolved;
    assert!(!ProcessFrame::from_snapshot(&sample, 602000).walls[0].attribution_complete);
    sample.source_run_id = None;
    assert!(
        ProcessFrame::from_snapshot(&sample, 602000)
            .rejection
            .is_some()
    );
}

fn quiet_sample() -> trading_infra::liquidity_wall_v2_client::SourcedWallSnapshot {
    use serde_json::json;
    let mut sample = sourced(602000);
    let mut row = serde_json::to_value(&sample.snapshot).unwrap();
    row["agg_trade_age_ms"] = json!(2589);
    row["trade_input"] = json!({
        "schema_version":"wall_trade_input.v1", "applied_trade_id":42,
        "transport":{
            "schema_version":"agg_trade_transport.v1", "observed_at_ms":601990,
            "connected":true, "connected_at_ms":590000, "outage_started_ms":null,
            "ingestion":{
                "schema_version":"agg_trade_ingestion.v1", "observed_at_ms":601900,
                "received_sequence":100,"durable_sequence":100,"consumed_sequence":100,
                "runtime_queue_frames":0,"applied_trade_id":42,
                "gap_count":0,"parse_rejections":0,"healthy":true
            }
        }
    });
    sample.snapshot = serde_json::from_value(row).unwrap();
    sample
}

#[test]
fn quiet_trade_with_fresh_drained_same_analysis_evidence_is_not_a_source_failure() {
    use serde_json::json;
    let sample = quiet_sample();
    let frame = ProcessFrame::from_snapshot(&sample, 602000);
    assert_eq!(frame.rejection, None);
    let evidence = serde_json::to_value(frame.source_evidence).unwrap();
    assert_eq!(evidence["agg_trade_age_ms"], 2589);
    assert_eq!(evidence["trade_input_mode"], "LOCALLY_CAUGHT_UP_QUIET");
    assert!(
        !evidence["reasons"]
            .as_array()
            .unwrap()
            .contains(&json!("AGG_TRADE_STALE"))
    );
}

#[test]
fn quiet_trade_requires_fresh_causal_connected_drained_matching_evidence() {
    use serde_json::json;
    for (pointer, value) in [
        ("/trade_input", json!(null)),
        ("/trade_input/schema_version", json!("unknown")),
        ("/trade_input/applied_trade_id", json!(43)),
        ("/trade_input/applied_trade_id", json!(null)),
        ("/trade_input/transport/observed_at_ms", json!(602001)),
        ("/trade_input/transport/observed_at_ms", json!(599999)),
        ("/trade_input/transport/connected", json!(false)),
        ("/trade_input/transport/connected_at_ms", json!(601950)),
        ("/trade_input/transport/outage_started_ms", json!(601995)),
        ("/trade_input/transport/ingestion", json!(null)),
        (
            "/trade_input/transport/ingestion/observed_at_ms",
            json!(599999),
        ),
        (
            "/trade_input/transport/ingestion/observed_at_ms",
            json!(602001),
        ),
        (
            "/trade_input/transport/ingestion/received_sequence",
            json!(101),
        ),
        (
            "/trade_input/transport/ingestion/consumed_sequence",
            json!(99),
        ),
        (
            "/trade_input/transport/ingestion/runtime_queue_frames",
            json!(1),
        ),
        ("/trade_input/transport/ingestion/healthy", json!(false)),
        ("/agg_trade_age_ms", json!(-1)),
        ("/agg_trade_age_ms", json!(null)),
        ("/depth_age_ms", json!(2001)),
        ("/book_ticker_age_ms", json!(2001)),
        ("/warmed_up", json!(false)),
        ("/depth_sequence_continuous", json!(false)),
    ] {
        let mut sample = quiet_sample();
        let mut row = serde_json::to_value(&sample.snapshot).unwrap();
        *row.pointer_mut(pointer).unwrap() = value.clone();
        sample.snapshot = serde_json::from_value(row).unwrap();
        assert!(
            ProcessFrame::from_snapshot(&sample, 602000)
                .rejection
                .is_some(),
            "{pointer}={value}"
        );
    }
    // Availability proof does not manufacture complete cancellation attribution.
    let mut sample = quiet_sample();
    sample.snapshot.walls[0].attribution_pending = true;
    let frame = ProcessFrame::from_snapshot(&sample, 602000);
    assert!(frame.rejection.is_none());
    assert!(!frame.walls[0].attribution_complete);
    // Cached snapshots never refresh the evidence's original observation time.
    assert!(
        ProcessFrame::from_snapshot(&quiet_sample(), 604001)
            .rejection
            .is_some()
    );
}

#[test]
fn source_readiness_evidence_distinguishes_every_gate_without_changing_admission() {
    for (field, reason) in [
        ("depth_age_ms", "DEPTH"),
        ("agg_trade_age_ms", "AGG_TRADE"),
        ("book_ticker_age_ms", "BOOK_TICKER"),
    ] {
        for (age, suffix) in [
            (serde_json::Value::Null, "MISSING"),
            (serde_json::json!(-1), "NEGATIVE_AGE"),
            (serde_json::json!(2001), "STALE"),
        ] {
            let mut sample = sourced(602000);
            let mut raw = serde_json::to_value(&sample.snapshot).unwrap();
            raw[field] = age.clone();
            sample.snapshot = serde_json::from_value(raw).unwrap();
            let frame = ProcessFrame::from_snapshot(&sample, 602000);
            assert_eq!(frame.rejection.as_deref(), Some("PROCESS_SOURCE_NOT_READY"));
            let row = serde_json::to_value(frame).unwrap();
            assert_eq!(row["source_evidence"][field], age);
            assert!(
                row["source_evidence"]["reasons"]
                    .as_array()
                    .expect("specific source evidence missing")
                    .contains(&serde_json::json!(format!("{reason}_{suffix}")))
            );
        }
    }
    let mut sample = sourced(602000);
    sample.snapshot.warmed_up = false;
    sample.snapshot.depth_sequence_continuous = false;
    sample.snapshot.adaptive_depth = None;
    let frame = ProcessFrame::from_snapshot(&sample, 602000);
    let row = serde_json::to_value(&frame).unwrap();
    assert_eq!(frame.rejection.as_deref(), Some("PROCESS_SOURCE_NOT_READY"));
    assert_eq!(row["source_evidence"]["warmed_up"], false);
    assert_eq!(row["source_evidence"]["depth_sequence_continuous"], false);
    assert!(
        row["source_evidence"]["adaptive_rejection"].is_string(),
        "do not mask simultaneous depth validation failure"
    );
    assert!(
        row["source_evidence"]["reasons"]
            .as_array()
            .unwrap()
            .contains(&serde_json::json!("WALL_NOT_WARMED_UP"))
    );
    for age in [0, 2000] {
        let mut sample = sourced(602000);
        sample.snapshot.agg_trade_age_ms = Some(age);
        assert!(
            ProcessFrame::from_snapshot(&sample, 602000)
                .rejection
                .is_none()
        );
    }
}

#[test]
fn rejected_window_report_exposes_sampled_source_reason_and_raw_ages_after_reopen() {
    let root = dir();
    let mut store =
        trading_research::wall_process_collection::ProcessStore::open(&root, 599999, 0).unwrap();
    let mut sample = sourced(600000);
    sample.snapshot.agg_trade_age_ms = Some(2300);
    store
        .ingest(
            vec![ProcessFrame::from_snapshot(&sample, 600000)],
            false,
            780001,
        )
        .unwrap();
    let saved = std::fs::read(root.join("windows/600000/evidence.json")).unwrap();
    let row: serde_json::Value = serde_json::from_slice(&saved).unwrap();
    assert_eq!(
        row["source_diagnostics"]["sampled_reason_counts"]["AGG_TRADE_STALE"],
        1
    );
    assert_eq!(
        row["source_diagnostics"]["first_rejected_frame"]["source_evidence"]["agg_trade_age_ms"],
        2300
    );
    assert!(store.progress().line().contains("AGG_TRADE_STALE"));
    let line = store.progress().line();
    assert!(
        line.find("AGG_TRADE_STALE").unwrap() < line.find("已加载").unwrap(),
        "primary diagnostic must be visible before the long counters in a no-wrap terminal: {line}"
    );
    drop(store);
    let reopened =
        trading_research::wall_process_collection::ProcessStore::open(&root, 780002, 0).unwrap();
    assert!(reopened.progress().line().contains("AGG_TRADE_STALE"));
    assert_eq!(
        std::fs::read(root.join("windows/600000/evidence.json")).unwrap(),
        saved
    );
    drop(reopened);
    std::fs::remove_dir_all(root).unwrap();
}
#[test]
fn same_poll_batch_collects_depth_and_process_without_mutating_prior_records() {
    use trading_research::continuous_depth_collection::ContinuousCollection;
    let root = dir();
    let mut collector = ContinuousCollection::open_local_clock(&root, 599999, 0).unwrap();
    collector.flush_process().unwrap();
    for i in 0..=90 {
        let t = 600000 + i * 2000;
        collector
            .ingest_sourced(vec![(t, sourced(t))], false, false, t + 1)
            .unwrap();
        collector.flush_process().unwrap();
    }
    assert_eq!(collector.stats().depth_eligible, 1);
    assert_eq!(
        collector.report(780001).unwrap()["process_progress"]["loaded"],
        1
    );
    let path = root.join("windows/600000/depth.json");
    let before = std::fs::read(&path).unwrap();
    collector.finish_process().unwrap();
    drop(collector);
    let reopened = ContinuousCollection::open_local_clock(&root, 780002, 0).unwrap();
    reopened.flush_process().unwrap();
    assert_eq!(
        reopened.report(780002).unwrap()["process_progress"]["loaded"],
        1
    );
    assert_eq!(std::fs::read(path).unwrap(), before);
}
