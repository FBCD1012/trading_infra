use serde_json::json;
use trading_research::collection_progress::CollectionProgress;

fn report() -> serde_json::Value {
    let counts = |n| json!({"settled":n,"pending":2,"rejected":3,"flat":1,"unavailable":1});
    json!({"schema_version":"continuous_depth_collection.v2","progress_protocol":"training_sample_progress.v1",
        "updated_at_ms":100000,"runtime_status":"COLLECTING","actionable":false,
        "training_progress":{"trade":counts(1100),"continuous":counts(8)},
        "entry_wall_progress":{"schema_version":"entry_wall_live.v1","settled":44,
            "pending":1,"rejected":10,"wall_eligible":54,"duplicate_trades":12,
            "latest":{"window_start_ms":600000,"entry_price":84923.0,"target_price":84923.3,
                "actual_up":true,"flat":false,"return_bps":0.0353},"latest_rejection":null}})
}

#[test]
fn independent_bars_preserve_counts_beyond_milestone() {
    let p = CollectionProgress::from_report(&report(), 100001);
    let rows = p.lines();
    assert!(rows[0].contains("动态成交") && rows[0].contains("1100/1000 100.0%"));
    assert!(rows[1].contains("连续半径") && rows[1].contains("8/1000 0.8%"));
    assert_eq!(rows.len(), 4);
    assert!(rows[3].contains("入场后10m 已结算44"));
    assert!(rows[3].contains("84923.00→84923.30 上涨"));
    assert!(!rows.join("\n").contains("1108"));
}

#[test]
fn stopped_stale_unknown_and_old_protocol_never_look_like_live_progress() {
    let r = report();
    assert!(CollectionProgress::from_report(&r, 131000).lines()[0].contains("报告过期"));
    let mut r = report();
    r["runtime_status"] = "STOPPED".into();
    assert!(CollectionProgress::from_report(&r, 100001).lines()[0].contains("已停止"));
    let mut r = report();
    r["training_progress"] = serde_json::Value::Null;
    let line = CollectionProgress::from_report(&r, 100001).lines()[0].clone();
    assert!(line.contains("计数待升级"));
    assert!(!line.contains("0/1000"));
    let mut r = report();
    r["schema_version"] = "continuous_depth_collection.v1".into();
    assert!(CollectionProgress::from_report(&r, 100001).lines()[0].contains("协议不匹配"));
    assert!(CollectionProgress::from_report(&report(), 99999).lines()[0].contains("时钟异常"));
}

#[test]
fn report_heartbeat_alone_does_not_change_display_snapshot() {
    let r = report();
    let a = CollectionProgress::from_report(&r, 100001);
    let mut r = r;
    r["updated_at_ms"] = 101000.into();
    assert_eq!(a, CollectionProgress::from_report(&r, 101001));
}

#[test]
fn process_sample_loading_is_distinct_from_training_and_legacy_absence() {
    let mut r = report();
    r["process_progress"] = json!({"schema_version":"wall_process_progress.v1",
        "load_state":"READY","loaded":12,"paired":7,"pending":3,"rejected":2,
        "pair_rejected":2,"legacy_without_process":40,"latest_reason":"ATTRIBUTION_PENDING"});
    let rows = CollectionProgress::from_report(&r, 100001).lines();
    assert!(rows.join("\n").contains("过程样本"));
    assert!(rows.join("\n").contains("已加载12"));
    assert!(rows.join("\n").contains("可训练7"));
    assert!(rows.join("\n").contains("待配对3"));
    assert!(rows.join("\n").contains("旧样本缺过程40"));
    let old = CollectionProgress::from_report(&report(), 100001)
        .lines()
        .join("\n");
    assert!(old.contains("过程样本") && old.contains("待升级/未加载"));
    assert!(!old.contains("可训练0"));
}

#[test]
fn missing_and_corrupt_reports_do_not_become_zero_samples() {
    let p = std::env::temp_dir().join(format!("no-progress-report-{}", std::process::id()));
    assert!(CollectionProgress::read(&p).lines()[0].contains("未启动"));
    let mut r = report();
    r["training_progress"]["continuous"]["settled"] = 1200.into();
    assert!(CollectionProgress::from_report(&r, 100001).lines()[0].contains("计数异常"));
}

#[test]
fn depth_failure_does_not_claim_both_branches_are_healthy() {
    let mut r = report();
    r["depth_health_rejection"] = "ADAPTIVE_CLOCK_OR_STALE".into();
    let rows = CollectionProgress::from_report(&r, 100001).lines();
    assert!(rows[0].contains("采集中"));
    assert!(rows[1].contains("盘口受限"));
}

#[test]
fn reading_uses_current_time_not_a_stale_network_loop_timestamp() {
    let path = std::env::temp_dir().join(format!(
        "collection-clock-{}-{}.json",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap()
    ));
    let mut r = report();
    r["updated_at_ms"] = chrono::Utc::now().timestamp_millis().into();
    std::fs::write(&path, serde_json::to_vec(&r).unwrap()).unwrap();
    assert_eq!(CollectionProgress::read(&path).state, "采集中");
    std::fs::remove_file(path).unwrap();
}

#[test]
fn registry_sums_closed_generations_but_projects_current_liveness_and_pending() {
    let root = std::env::temp_dir().join(format!(
        "collection-registry-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let old_path = root.join("old.json");
    let current_path = root.join("current.json");
    let registry_path = root.join("registry.json");
    let now = chrono::Utc::now().timestamp_millis();
    let mut old = report();
    old["runtime_status"] = "STOPPED".into();
    old["updated_at_ms"] = (now - 60_000).into();
    old["training_progress"]["trade"]["settled"] = 100.into();
    old["training_progress"]["trade"]["pending"] = 9.into();
    old["training_progress"]["continuous"]["settled"] = 80.into();
    old["training_progress"]["continuous"]["pending"] = 8.into();
    let mut current = report();
    current["updated_at_ms"] = now.into();
    current["training_progress"]["trade"]["settled"] = 7.into();
    current["training_progress"]["trade"]["pending"] = 2.into();
    current["training_progress"]["continuous"]["settled"] = 5.into();
    current["training_progress"]["continuous"]["pending"] = 1.into();
    std::fs::write(&old_path, serde_json::to_vec(&old).unwrap()).unwrap();
    std::fs::write(&current_path, serde_json::to_vec(&current).unwrap()).unwrap();
    std::fs::write(
        &registry_path,
        serde_json::to_vec(&json!({
            "schema_version":"continuous_collection_registry.v1",
            "actionable":false,
            "current_report":current_path,
            "reports":[old_path,current_path]
        }))
        .unwrap(),
    )
    .unwrap();

    let progress = CollectionProgress::read(&registry_path);
    let counts = progress.counts.as_ref().unwrap();
    assert_eq!(counts.trade.settled, 107);
    assert_eq!(counts.trade.pending, 2, "archived pending is not live work");
    assert_eq!(counts.continuous.settled, 85);
    assert_eq!(counts.continuous.pending, 1);
    assert_eq!(progress.state, "采集中");
    assert_eq!(progress.generation_count, 2);
    assert!(progress.lines()[0].contains("累计代际2"));

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn multichain_terminal_has_two_extra_fixed_rows_and_restores_wrap() {
    use trading_research::shock_candidate_oos::{
        ProgressSnapshot, progress_line, terminal_progress_frame,
    };
    let p = ProgressSnapshot {
        collection: Some(CollectionProgress::from_report(&report(), 100001)),
        status: "COLLECTING".into(),
        observations: 0,
        settlements: 0,
        pending_settlements: 0,
        unavailable_settlements: 0,
        wall_settlements: 0,
        wall_pending_settlements: 0,
        wall_quarantined: 0,
        trade_only_observations: 0,
        triggers: 0,
        market_spinner_index: 0,
        market_stalled_ms: None,
        supervisor: None,
        failed_retest: None,
    };
    let rows = progress_line(&p);
    assert!(rows.contains("成交基线") && rows.contains("Wall联合"));
    assert_eq!(rows.lines().count(), 9);
    let frame = terminal_progress_frame(&p, true);
    assert!(
        frame.contains("\x1b[?7l"),
        "new rows must not wrap and scroll on narrow TTY"
    );
    assert!(frame.ends_with("\x1b[?7h"));
    assert_eq!(frame.matches("\x1b[1A").count(), 8);
}
