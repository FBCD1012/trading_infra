use trading_system::liquidity::{
    domain::types::{MultiWindowFlowState, PriceVolumeRelation},
    microstructure::{
        DepthBehaviorSnapshotV1, DepthBehaviorWindowAccumulator, DepthBehaviorWindowRow,
        DepthDeltaTapeRetention, DepthDeltaTapeRow, DepthLevel, PriceBucketSide, ShadowOrderMode,
        ShadowOrderSide, ShadowQueueOrder, append_depth_delta_tape_csv,
        append_depth_delta_tape_csv_with_retention, classify_depth_delta_levels,
        classify_multi_window_flow,
    },
};

#[test]
fn depth_behavior_snapshot_preserves_cancellation_and_rapid_execution_facts() {
    let behavior = DepthBehaviorSnapshotV1::from_window(&DepthBehaviorWindowRow {
        window_start_ms: 1_700_000_000_000,
        window_secs: 5,
        row_count: 4,
        bid_pulling_count: 1,
        ask_pulling_count: 0,
        bid_refill_count: 0,
        ask_refill_count: 1,
        execute_count: 1,
        cancel_qty_est: 4.0,
        add_qty: 1.5,
        execute_qty_est: 2.0,
        max_churn_score: 0.4,
        max_vacuum_score: 0.4,
        bid_add_then_cancel_qty: 4.0,
        ask_add_then_cancel_qty: 0.0,
        bid_cancel_then_refill_qty: 0.0,
        ask_cancel_then_refill_qty: 0.0,
        bid_add_then_cancel_share: 0.4,
        ask_add_then_cancel_share: 0.0,
        bid_cancel_then_refill_share: 0.0,
        ask_cancel_then_refill_share: 0.0,
    });

    assert_eq!(behavior.cancel_qty_est, 4.0);
    assert_eq!(behavior.execute_qty_est, 2.0);
    assert!(behavior.rapid_execution);
    assert!(behavior.suspected_spoof_liquidity);
    assert_eq!(behavior.observed_at_ms, 1_700_000_005_000);
}
use trading_system::storage::{
    StorageRetention, enforce_managed_storage_budget, rotate_compressed_if_needed,
};

#[test]
fn shared_storage_rotation_compresses_archives_and_preserves_contents() {
    let suffix = chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default();
    let path = std::env::temp_dir().join(format!(
        "shared_storage_rotate_{}_{}.csv",
        std::process::id(),
        suffix
    ));
    let archive = std::path::PathBuf::from(format!("{}.1.gz", path.display()));
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(&archive);
    std::fs::write(&path, "important research rows\n").expect("seed active file");

    let rotated = rotate_compressed_if_needed(
        &path,
        StorageRetention {
            max_file_bytes: 8,
            max_archives: 2,
        },
    )
    .expect("rotate compressed file");

    assert_eq!(rotated.as_deref(), Some(archive.as_path()));
    let output = std::process::Command::new("gzip")
        .args(["-dc", archive.to_str().expect("archive path")])
        .output()
        .expect("read gzip archive");
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "important research rows\n"
    );

    let _ = std::fs::remove_file(path);
    let _ = std::fs::remove_file(archive);
}

#[test]
fn managed_storage_budget_deletes_archives_but_never_active_files() {
    let suffix = chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default();
    let root = std::env::temp_dir().join(format!(
        "managed_storage_budget_{}_{}",
        std::process::id(),
        suffix
    ));
    std::fs::create_dir_all(&root).expect("create budget root");
    let active = root.join("active.csv");
    let first = root.join("active.csv.1.gz");
    let second = root.join("active.csv.2.gz");
    std::fs::write(&active, vec![1_u8; 10]).expect("write active");
    std::fs::write(&first, vec![2_u8; 20]).expect("write first archive");
    std::fs::write(&second, vec![3_u8; 20]).expect("write second archive");

    let remaining = enforce_managed_storage_budget(&root, 15, &[active.clone()])
        .expect("enforce storage budget");

    assert!(active.exists());
    assert!(!first.exists());
    assert!(!second.exists());
    assert_eq!(remaining, 10);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn classifies_sell_absorption_when_cvd_down_price_does_not_follow() {
    let profile = classify_multi_window_flow(vec![
        flow_window(10, 1.00, 8.0, 28.0, Some(-0.8)),
        flow_window(30, 0.85, 16.0, 58.0, Some(-1.1)),
        flow_window(60, 0.70, 30.0, 120.0, Some(-1.0)),
        flow_window(180, 0.45, 92.0, 210.0, Some(0.4)),
        flow_window(300, 0.30, 140.0, 260.0, Some(0.7)),
        flow_window(600, 0.20, 260.0, 410.0, Some(1.2)),
    ]);

    assert_eq!(profile.state, MultiWindowFlowState::AbsorptionConfirmed);
    assert!(profile.flow_decay_score < 0.0);
    assert_eq!(profile.windows.len(), 6);
    assert_eq!(
        profile.windows[2].price_volume_relation,
        PriceVolumeRelation::Divergent
    );
}

#[test]
fn classifies_continuation_when_flow_and_price_confirm_across_windows() {
    let profile = classify_multi_window_flow(vec![
        flow_window(10, 1.00, 45.0, 12.0, Some(3.0)),
        flow_window(30, 0.85, 90.0, 24.0, Some(5.2)),
        flow_window(60, 0.70, 150.0, 50.0, Some(7.5)),
        flow_window(180, 0.45, 320.0, 110.0, Some(14.0)),
        flow_window(300, 0.30, 460.0, 170.0, Some(21.0)),
        flow_window(600, 0.20, 700.0, 310.0, Some(34.0)),
    ]);

    assert_eq!(profile.state, MultiWindowFlowState::ValidContinuation);
    assert!(profile.flow_decay_score > 0.45);
    assert!(profile.windows[0].impact_efficiency.expect("impact") > 0.0);
}

#[test]
fn does_not_call_continuation_valid_without_six_hundred_second_confirmation() {
    let profile = classify_multi_window_flow(vec![
        flow_window(10, 1.00, 45.0, 12.0, Some(3.0)),
        flow_window(30, 0.85, 90.0, 24.0, Some(5.2)),
        flow_window(60, 0.70, 150.0, 50.0, Some(7.5)),
        flow_window(180, 0.45, 320.0, 110.0, Some(14.0)),
        flow_window(300, 0.30, 460.0, 170.0, Some(21.0)),
    ]);

    assert_eq!(profile.state, MultiWindowFlowState::ContinuationFlow);
}

#[test]
fn classifies_exhausted_when_long_window_impact_efficiency_decays() {
    let profile = classify_multi_window_flow(vec![
        flow_window(10, 1.00, 45.0, 12.0, Some(3.0)),
        flow_window(30, 0.85, 90.0, 24.0, Some(5.2)),
        flow_window(60, 0.70, 150.0, 50.0, Some(7.5)),
        flow_window(180, 0.45, 320.0, 110.0, Some(14.0)),
        flow_window(300, 0.30, 460.0, 170.0, Some(21.0)),
        flow_window(600, 0.20, 4_000.0, 900.0, Some(34.0)),
    ]);

    assert_eq!(profile.state, MultiWindowFlowState::ExhaustedContinuation);
}

#[test]
fn classifies_exhausted_continuation_when_flow_runs_ahead_of_price_progress() {
    let profile = classify_multi_window_flow(vec![
        flow_window(10, 1.00, 120.0, 20.0, Some(8.0)),
        flow_window(30, 0.85, 260.0, 60.0, Some(10.5)),
        flow_window(60, 0.70, 420.0, 120.0, Some(12.0)),
        flow_window(180, 0.45, 980.0, 260.0, Some(13.0)),
        flow_window(300, 0.30, 1_420.0, 420.0, Some(13.8)),
        flow_window(600, 0.20, 2_100.0, 720.0, Some(14.5)),
    ]);

    assert_eq!(profile.state, MultiWindowFlowState::ExhaustedContinuation);
    assert!(profile.flow_decay_score > 0.0);
}

#[test]
fn keeps_unconfirmed_absorption_when_context_has_not_reclaimed_price() {
    let profile = classify_multi_window_flow(vec![
        flow_window(10, 1.00, 8.0, 28.0, Some(-0.8)),
        flow_window(30, 0.85, 16.0, 58.0, Some(-1.1)),
        flow_window(60, 0.70, 30.0, 120.0, Some(-1.0)),
        flow_window(180, 0.45, 92.0, 210.0, Some(-0.2)),
        flow_window(300, 0.30, 140.0, 260.0, Some(0.0)),
    ]);

    assert_eq!(profile.state, MultiWindowFlowState::AbsorbedFlow);
}

#[test]
fn depth_delta_splits_execution_from_estimated_cancel() {
    let deltas = classify_depth_delta_levels(
        PriceBucketSide::Bid,
        &[DepthLevel {
            price: 100.0,
            quantity: 10.0,
        }],
        &[DepthLevel {
            price: 100.0,
            quantity: 6.0,
        }],
        &[DepthLevel {
            price: 100.0,
            quantity: 1.5,
        }],
        1.0,
    );

    assert_eq!(deltas.len(), 1);
    assert_eq!(deltas[0].execute_qty_est, 1.5);
    assert_eq!(deltas[0].cancel_qty_est, 2.5);
    assert_eq!(deltas[0].add_qty, 0.0);
    assert!((deltas[0].cancel_rate - 0.25).abs() < 1e-9);
}

#[test]
fn shadow_queue_records_fill_time_and_adverse_markout() {
    let mut order = ShadowQueueOrder::new(
        ShadowOrderMode::QueueJoin,
        ShadowOrderSide::Buy,
        100.0,
        2.0,
        3.0,
        1_000,
    );

    order.apply_trade(100.0, 2.0, false, 1_200);
    assert!(order.fill_time_ms.is_none());

    order.apply_trade(100.0, 4.0, false, 1_450);
    assert_eq!(order.fill_time_ms, Some(450));
    assert_eq!(order.fill_rate(), 1.0);

    let markout = order.markout_bps(99.8).expect("filled markout");
    assert!(markout < 0.0);
    assert!(order.is_toxic_fill(99.8));
}

#[test]
fn depth_delta_tape_writer_records_behavior_labels() {
    let suffix = chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default();
    let path = std::env::temp_dir().join(format!(
        "depth_delta_tape_{}_{}.csv",
        std::process::id(),
        suffix
    ));
    let deltas = classify_depth_delta_levels(
        PriceBucketSide::Bid,
        &[DepthLevel {
            price: 100.0,
            quantity: 10.0,
        }],
        &[DepthLevel {
            price: 100.0,
            quantity: 6.0,
        }],
        &[DepthLevel {
            price: 100.0,
            quantity: 1.5,
        }],
        1.0,
    );
    let rows = DepthDeltaTapeRow::from_deltas(1_700_000_000_000, &deltas);

    append_depth_delta_tape_csv(&path, &rows).expect("write depth delta tape");

    let contents = std::fs::read_to_string(&path).expect("depth delta csv");
    assert!(contents.contains("schema_version,observation_id,symbol,ts_ms"));
    assert!(contents.contains(",ts_ms,exchange_event_time_ms,"));
    assert!(contents.contains("BidPulling"));
    assert!(contents.contains(",2.500000,1.500000,"));
    let _ = std::fs::remove_file(path);
}

#[test]
fn depth_delta_tape_writer_rotates_when_file_reaches_size_limit() {
    let suffix = chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default();
    let path = std::env::temp_dir().join(format!(
        "depth_delta_tape_rotate_{}_{}.csv",
        std::process::id(),
        suffix
    ));
    let archive = std::path::PathBuf::from(format!("{}.1.gz", path.display()));
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(&archive);
    std::fs::write(&path, "old raw tape that is already too large\n").expect("seed large file");
    let rows = vec![DepthDeltaTapeRow {
        schema_version: "depth.v3".to_string(),
        observation_id: "test:1".to_string(),
        symbol: "BTCUSDT".to_string(),
        ts_ms: 1_700_000_000_000,
        exchange_event_time_ms: None,
        transaction_time_ms: None,
        received_time_ms: 1_700_000_000_000,
        first_update_id: 0,
        final_update_id: 0,
        previous_final_update_id: None,
        side: PriceBucketSide::Ask,
        price: 101.0,
        old_qty: 1.0,
        new_qty: 2.0,
        add_qty: 1.0,
        cancel_qty_est: 0.0,
        execute_qty_est: 0.0,
        cancel_rate: 0.0,
        add_rate: 1.0,
        churn_score: 1.0,
        vacuum_score: 0.0,
        behavior: "Refill".to_string(),
    }];

    append_depth_delta_tape_csv_with_retention(
        &path,
        &rows,
        DepthDeltaTapeRetention {
            max_bytes: 8,
            max_archives: 2,
        },
    )
    .expect("append rotated depth delta tape");

    let current = std::fs::read_to_string(&path).expect("current tape");
    let archived = std::process::Command::new("gzip")
        .args(["-dc", archive.to_str().expect("archive path")])
        .output()
        .expect("read archived tape");
    assert!(current.contains("schema_version,observation_id,symbol,ts_ms"));
    assert!(current.contains("Refill"));
    assert!(String::from_utf8_lossy(&archived.stdout).contains("already too large"));
    let _ = std::fs::remove_file(path);
    let _ = std::fs::remove_file(archive);
}

#[tokio::test]
async fn storage_maintenance_compresses_after_enqueue_without_blocking_append() {
    let suffix = format!(
        "{}_{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    );
    let root = std::env::temp_dir().join(format!("storage-maintenance-{suffix}"));
    let path = root.join("depth.csv");
    let slo_dir = root.join("slo");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(&path, "old\n").unwrap();

    let (maintenance, worker) = trading_system::storage::StorageMaintenance::start(4);
    maintenance.enqueue(
        path.clone(),
        trading_system::storage::StorageRetention {
            max_file_bytes: 1,
            max_archives: 2,
        },
        root.clone(),
        10_000,
        vec![path.clone()],
        slo_dir,
    );

    maintenance
        .shutdown()
        .await
        .expect("shutdown storage maintenance");
    worker.await.expect("storage maintenance worker");
    assert!(root.join("depth.csv.1.gz").exists());
    assert!(!root.join("depth.csv.1").exists());
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn storage_maintenance_skips_budget_scan_when_rotation_is_not_due() {
    let suffix = format!(
        "{}_{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    );
    let root = std::env::temp_dir().join(format!("storage-maintenance-skip-{suffix}"));
    let path = root.join("depth.csv");
    let invalid_budget_root = root.join("budget-root-is-a-file");
    let slo_dir = root.join("slo");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(&path, "small\n").unwrap();
    std::fs::write(&invalid_budget_root, "not a directory\n").unwrap();

    let (maintenance, worker) = trading_system::storage::StorageMaintenance::start(4);
    maintenance.enqueue(
        path.clone(),
        trading_system::storage::StorageRetention {
            max_file_bytes: 1_024,
            max_archives: 2,
        },
        invalid_budget_root,
        10_000,
        vec![path.clone()],
        slo_dir.clone(),
    );
    drop(maintenance);
    worker.await.expect("storage maintenance worker");

    assert_eq!(std::fs::read_to_string(&path).unwrap(), "small\n");
    assert!(!root.join("depth.csv.1.gz").exists());
    assert!(!slo_dir.join("storage_maintenance.jsonl").exists());
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn depth_behavior_window_accumulator_emits_compact_behavior_rows() {
    let mut accumulator = DepthBehaviorWindowAccumulator::new(vec![1]);
    let rows = vec![
        DepthDeltaTapeRow {
            schema_version: "depth.v3".to_string(),
            observation_id: "test:1".to_string(),
            symbol: "BTCUSDT".to_string(),
            ts_ms: 1_700_000_000_000,
            exchange_event_time_ms: None,
            transaction_time_ms: None,
            received_time_ms: 1_700_000_000_000,
            first_update_id: 0,
            final_update_id: 0,
            previous_final_update_id: None,
            side: PriceBucketSide::Bid,
            price: 100.0,
            old_qty: 10.0,
            new_qty: 6.0,
            add_qty: 0.0,
            cancel_qty_est: 4.0,
            execute_qty_est: 0.0,
            cancel_rate: 0.4,
            add_rate: 0.0,
            churn_score: 0.4,
            vacuum_score: 0.4,
            behavior: "BidPulling".to_string(),
        },
        DepthDeltaTapeRow {
            schema_version: "depth.v3".to_string(),
            observation_id: "test:1".to_string(),
            symbol: "BTCUSDT".to_string(),
            ts_ms: 1_700_000_000_000,
            exchange_event_time_ms: None,
            transaction_time_ms: None,
            received_time_ms: 1_700_000_000_000,
            first_update_id: 0,
            final_update_id: 0,
            previous_final_update_id: None,
            side: PriceBucketSide::Ask,
            price: 101.0,
            old_qty: 1.0,
            new_qty: 2.5,
            add_qty: 1.5,
            cancel_qty_est: 0.0,
            execute_qty_est: 0.0,
            cancel_rate: 0.0,
            add_rate: 1.5,
            churn_score: 1.5,
            vacuum_score: 0.0,
            behavior: "Refill".to_string(),
        },
    ];

    assert!(accumulator.observe(1_700_000_000_000, &rows).is_empty());
    let emitted = accumulator.observe(1_700_000_001_000, &[]);

    assert_eq!(emitted.len(), 1);
    assert_eq!(emitted[0].window_secs, 1);
    assert_eq!(emitted[0].bid_pulling_count, 1);
    assert_eq!(emitted[0].ask_refill_count, 1);
    assert_eq!(emitted[0].cancel_qty_est, 4.0);
    assert_eq!(emitted[0].add_qty, 1.5);
}

fn lifecycle_row(
    ts_ms: i64,
    side: PriceBucketSide,
    price: f64,
    add_qty: f64,
    cancel_qty_est: f64,
    execute_qty_est: f64,
) -> DepthDeltaTapeRow {
    DepthDeltaTapeRow {
        schema_version: "depth.v3".to_string(),
        observation_id: format!("lifecycle:{ts_ms}:{price}"),
        symbol: "BTCUSDT".to_string(),
        ts_ms,
        exchange_event_time_ms: Some(ts_ms),
        transaction_time_ms: Some(ts_ms),
        received_time_ms: ts_ms,
        first_update_id: 1,
        final_update_id: 1,
        previous_final_update_id: None,
        side,
        price,
        old_qty: cancel_qty_est + execute_qty_est,
        new_qty: add_qty,
        add_qty,
        cancel_qty_est,
        execute_qty_est,
        cancel_rate: cancel_qty_est,
        add_rate: add_qty,
        churn_score: 0.0,
        vacuum_score: 0.0,
        behavior: if add_qty > 0.0 {
            "Refill".to_string()
        } else if execute_qty_est > 0.0 {
            "Execute".to_string()
        } else {
            match side {
                PriceBucketSide::Bid => "BidPulling".to_string(),
                PriceBucketSide::Ask => "AskPulling".to_string(),
            }
        },
    }
}

#[test]
fn depth_lifecycle_tracks_add_then_cancel_only_at_same_side_and_price() {
    let base = 1_700_000_000_000;
    let mut accumulator = DepthBehaviorWindowAccumulator::new(vec![5]);

    accumulator.observe(
        base,
        &[lifecycle_row(
            base,
            PriceBucketSide::Bid,
            100.0,
            10.0,
            0.0,
            0.0,
        )],
    );
    accumulator.observe(
        base + 1_000,
        &[
            lifecycle_row(
                base + 1_000,
                PriceBucketSide::Bid,
                100.0,
                0.0,
                6.0,
                0.0,
            ),
            lifecycle_row(
                base + 1_000,
                PriceBucketSide::Ask,
                100.0,
                0.0,
                4.0,
                0.0,
            ),
        ],
    );
    let emitted = accumulator.observe(base + 5_000, &[]);

    assert_eq!(emitted[0].bid_add_then_cancel_qty, 6.0);
    assert_eq!(emitted[0].ask_add_then_cancel_qty, 0.0);
    assert!((emitted[0].bid_add_then_cancel_share - 0.375).abs() < 1e-12);
}

#[test]
fn depth_lifecycle_tracks_cancel_then_refill_without_crossing_sides() {
    let base = 1_700_000_000_000;
    let mut accumulator = DepthBehaviorWindowAccumulator::new(vec![5]);

    accumulator.observe(
        base,
        &[lifecycle_row(
            base,
            PriceBucketSide::Ask,
            101.0,
            0.0,
            4.0,
            0.0,
        )],
    );
    accumulator.observe(
        base + 1_000,
        &[
            lifecycle_row(
                base + 1_000,
                PriceBucketSide::Ask,
                101.0,
                3.0,
                0.0,
                0.0,
            ),
            lifecycle_row(
                base + 1_000,
                PriceBucketSide::Bid,
                101.0,
                3.0,
                0.0,
                0.0,
            ),
        ],
    );
    let emitted = accumulator.observe(base + 5_000, &[]);

    assert_eq!(emitted[0].ask_cancel_then_refill_qty, 3.0);
    assert_eq!(emitted[0].bid_cancel_then_refill_qty, 0.0);
    assert!((emitted[0].ask_cancel_then_refill_share - 3.0 / 7.0).abs() < 1e-12);
}

#[test]
fn depth_lifecycle_tiny_level_is_quantity_weighted_not_boolean_saturated() {
    let base = 1_700_000_000_000;
    let mut accumulator = DepthBehaviorWindowAccumulator::new(vec![5]);

    accumulator.observe(
        base,
        &[
            lifecycle_row(base, PriceBucketSide::Ask, 101.0, 1.0, 0.0, 0.0),
            lifecycle_row(base, PriceBucketSide::Ask, 102.0, 0.0, 0.0, 100.0),
        ],
    );
    accumulator.observe(
        base + 1_000,
        &[lifecycle_row(
            base + 1_000,
            PriceBucketSide::Ask,
            101.0,
            0.0,
            1.0,
            0.0,
        )],
    );
    let emitted = accumulator.observe(base + 5_000, &[]);

    assert_eq!(emitted[0].ask_add_then_cancel_qty, 1.0);
    assert!(emitted[0].ask_add_then_cancel_share < 0.01);
}

fn flow_window(
    window_secs: u64,
    weight: f64,
    buy_qty: f64,
    sell_qty: f64,
    price_change_bps: Option<f64>,
) -> trading_system::liquidity::domain::types::FlowWindowSummary {
    trading_system::liquidity::domain::types::FlowWindowSummary::new(
        window_secs,
        weight,
        buy_qty,
        sell_qty,
        price_change_bps,
    )
}
