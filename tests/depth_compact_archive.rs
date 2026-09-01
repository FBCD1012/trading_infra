use trading_system::liquidity::{
    depth_compact_archive::{
        DepthCompactArchiveWriter, DepthCompactCoverageQualityV1, DepthCompactSecondV1,
        DepthSecondAccumulator, final_partition_paths, load_and_verify_partition,
        load_compact_depth_range,
    },
    microstructure::{DepthBehaviorWindowRow, DepthDeltaTapeRow, PriceBucketSide},
};

fn test_root(name: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "trading-system-depth-compact-{}-{}-{name}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ))
}

fn compact_row(bucket_start_ms: i64, bid_add_qty: f64) -> DepthCompactSecondV1 {
    DepthCompactSecondV1 {
        schema_version: "depth_compact_second.v1".into(),
        symbol: "BTCUSDT".into(),
        bucket_start_ms,
        bucket_end_ms: bucket_start_ms + 1_000,
        last_exchange_event_time_ms: Some(bucket_start_ms + 900),
        last_received_time_ms: bucket_start_ms + 950,
        input_row_count: 2,
        distinct_update_count: 1,
        bid_add_qty,
        ask_add_qty: 2.0,
        bid_cancel_qty: 3.0,
        ask_cancel_qty: 4.0,
        bid_execute_qty: 0.5,
        ask_execute_qty: 0.75,
        bid_pulling_count: 1,
        ask_pulling_count: 2,
        bid_refill_count: 3,
        ask_refill_count: 4,
        bid_add_then_cancel_qty: 0.1,
        ask_add_then_cancel_qty: 0.2,
        bid_cancel_then_refill_qty: 0.3,
        ask_cancel_then_refill_qty: 0.4,
        cancel_to_execute_ratio: Some(5.6),
        cancel_asymmetry: Some(-1.0 / 7.0),
        max_churn_score: 0.8,
        max_vacuum_score: 0.9,
        rapid_execution_count: 1,
        suspected_spoof_count: 0,
        late_source_row_count: 0,
        dropped_source_row_count: 0,
        data_quality_flags: Vec::new(),
    }
}

fn depth_row(
    ts_ms: i64,
    update_id: u64,
    side: PriceBucketSide,
    add_qty: f64,
    cancel_qty: f64,
    execute_qty: f64,
    behavior: &str,
) -> DepthDeltaTapeRow {
    DepthDeltaTapeRow {
        schema_version: "depth.v3".into(),
        observation_id: format!("depth:BTCUSDT:{update_id}"),
        symbol: "BTCUSDT".into(),
        ts_ms,
        exchange_event_time_ms: Some(ts_ms.saturating_sub(2)),
        transaction_time_ms: Some(ts_ms.saturating_sub(1)),
        received_time_ms: ts_ms,
        first_update_id: update_id,
        final_update_id: update_id,
        previous_final_update_id: update_id.checked_sub(1),
        side,
        price: 65_000.0,
        old_qty: cancel_qty + execute_qty,
        new_qty: add_qty,
        add_qty,
        cancel_qty_est: cancel_qty,
        execute_qty_est: execute_qty,
        cancel_rate: cancel_qty,
        add_rate: add_qty,
        churn_score: add_qty + cancel_qty,
        vacuum_score: cancel_qty + execute_qty,
        behavior: behavior.into(),
    }
}

fn behavior_row(window_start_ms: i64) -> DepthBehaviorWindowRow {
    DepthBehaviorWindowRow {
        window_start_ms,
        window_secs: 1,
        row_count: 3,
        bid_pulling_count: 1,
        ask_pulling_count: 2,
        bid_refill_count: 3,
        ask_refill_count: 4,
        execute_count: 1,
        cancel_qty_est: 8.0,
        add_qty: 5.0,
        execute_qty_est: 2.0,
        max_churn_score: 8.0,
        max_vacuum_score: 7.0,
        bid_add_then_cancel_qty: 1.5,
        ask_add_then_cancel_qty: 2.5,
        bid_cancel_then_refill_qty: 0.5,
        ask_cancel_then_refill_qty: 0.75,
        bid_add_then_cancel_share: 0.30,
        ask_add_then_cancel_share: 0.40,
        bid_cancel_then_refill_share: 0.10,
        ask_cancel_then_refill_share: 0.12,
    }
}

#[test]
fn aggregation_sums_one_second_and_emits_on_boundary() {
    let mut accumulator = DepthSecondAccumulator::new("BTCUSDT");
    assert!(
        accumulator
            .push(
                depth_row(10_100, 10, PriceBucketSide::Bid, 2.0, 0.0, 0.0, "Refill"),
                Some(behavior_row(10_000))
            )
            .expect("first row")
            .is_none()
    );
    assert!(
        accumulator
            .push(
                depth_row(
                    10_600,
                    10,
                    PriceBucketSide::Ask,
                    0.0,
                    3.0,
                    1.0,
                    "AskPullingWithExecution"
                ),
                None
            )
            .expect("second row")
            .is_none()
    );

    let emitted = accumulator
        .push(
            depth_row(
                11_010,
                11,
                PriceBucketSide::Bid,
                0.0,
                1.0,
                0.0,
                "BidPulling",
            ),
            None,
        )
        .expect("boundary row")
        .expect("previous second emitted");

    assert_eq!(emitted.bucket_start_ms, 10_000);
    assert_eq!(emitted.bucket_end_ms, 11_000);
    assert_eq!(emitted.input_row_count, 2);
    assert_eq!(emitted.distinct_update_count, 1);
    assert_eq!(emitted.bid_add_qty, 2.0);
    assert_eq!(emitted.ask_cancel_qty, 3.0);
    assert_eq!(emitted.ask_execute_qty, 1.0);
    assert_eq!(emitted.bid_pulling_count, 1);
    assert_eq!(emitted.ask_pulling_count, 2);
    assert_eq!(emitted.bid_refill_count, 3);
    assert_eq!(emitted.ask_refill_count, 4);
    assert_eq!(emitted.bid_add_then_cancel_qty, 1.5);
    assert_eq!(emitted.ask_cancel_then_refill_qty, 0.75);
    assert_eq!(emitted.cancel_to_execute_ratio, Some(3.0));
    assert_eq!(emitted.cancel_asymmetry, Some(-1.0));
    assert_eq!(emitted.rapid_execution_count, 1);
    assert_eq!(emitted.suspected_spoof_count, 1);
}

#[test]
fn aggregation_keeps_zero_execution_ratio_missing() {
    let mut accumulator = DepthSecondAccumulator::new("BTCUSDT");
    accumulator
        .push(
            depth_row(
                20_100,
                20,
                PriceBucketSide::Bid,
                0.0,
                2.0,
                0.0,
                "BidPulling",
            ),
            None,
        )
        .expect("row");
    let emitted = accumulator.flush().expect("tail");
    assert_eq!(emitted.cancel_to_execute_ratio, None);
}

#[test]
fn aggregation_uses_latest_source_clock_for_small_cross_second_skew() {
    let mut accumulator = DepthSecondAccumulator::new("BTCUSDT");
    let mut row = depth_row(42_998, 42, PriceBucketSide::Bid, 1.0, 0.0, 0.0, "Refill");
    row.exchange_event_time_ms = Some(43_025);
    row.transaction_time_ms = Some(43_024);

    accumulator
        .push(row, None)
        .expect("normal exchange/local clock skew must not be dropped");
    let emitted = accumulator.flush().expect("cross-second row");

    assert_eq!(emitted.bucket_start_ms, 43_000);
    assert_eq!(emitted.last_exchange_event_time_ms, Some(43_025));
    assert_eq!(emitted.last_received_time_ms, 42_998);
    assert_eq!(accumulator.stats().dropped_rows, 0);
}

#[test]
fn aggregation_accepts_normal_exchange_to_receive_transport_latency() {
    let mut accumulator = DepthSecondAccumulator::new("BTCUSDT");
    let mut row = depth_row(
        43_800,
        43,
        PriceBucketSide::Ask,
        0.0,
        1.0,
        0.0,
        "AskPulling",
    );
    row.exchange_event_time_ms = Some(43_000);
    row.transaction_time_ms = Some(43_001);

    accumulator
        .push(row, None)
        .expect("sub-second exchange-to-receive latency must remain valid");
    let emitted = accumulator.flush().expect("transport-latency row");

    assert_eq!(emitted.bucket_start_ms, 43_000);
    assert_eq!(emitted.last_received_time_ms, 43_800);
    assert_eq!(accumulator.stats().dropped_rows, 0);
}

#[test]
fn aggregation_rejects_future_timestamp_and_late_row() {
    let mut accumulator = DepthSecondAccumulator::new("BTCUSDT");
    accumulator
        .push(
            depth_row(30_100, 30, PriceBucketSide::Bid, 1.0, 0.0, 0.0, "Refill"),
            None,
        )
        .expect("first row");
    accumulator
        .push(
            depth_row(31_100, 31, PriceBucketSide::Bid, 1.0, 0.0, 0.0, "Refill"),
            None,
        )
        .expect("rollover");

    assert!(
        accumulator
            .push(
                depth_row(30_900, 32, PriceBucketSide::Ask, 1.0, 0.0, 0.0, "Refill"),
                None
            )
            .expect("late row is counted, not fatal")
            .is_none()
    );
    assert_eq!(accumulator.stats().late_rows, 1);

    let mut invalid = depth_row(31_200, 33, PriceBucketSide::Ask, 1.0, 0.0, 0.0, "Refill");
    invalid.exchange_event_time_ms = Some(32_201);
    let error = accumulator
        .push(invalid, None)
        .expect_err("future event timestamp must fail closed");
    assert!(error.to_string().contains("source clocks diverge"));
    assert_eq!(accumulator.stats().dropped_rows, 1);

    let tail = accumulator.flush().expect("current second");
    assert_eq!(tail.late_source_row_count, 1);
    assert_eq!(tail.dropped_source_row_count, 1);
}

#[test]
fn publisher_finalizes_hour_with_verified_gzip_and_manifest() {
    let root = test_root("publish");
    let hour_ms = 1_800_000_000_000_i64.div_euclid(3_600_000) * 3_600_000;
    let mut writer = DepthCompactArchiveWriter::open(&root, "BTCUSDT", 7).expect("open writer");
    assert!(
        writer
            .append(compact_row(hour_ms + 1_000, 1.0))
            .expect("append first")
            .is_none()
    );
    let rollover = writer
        .append(compact_row(hour_ms + 3_600_000, 2.0))
        .expect("roll hour")
        .expect("prior hour finalized");
    assert_eq!(rollover.row_count, 1);
    assert_eq!(rollover.hour_start_ms, hour_ms);

    let (gzip_path, manifest_path) = final_partition_paths(&root, hour_ms);
    assert!(gzip_path.is_file());
    assert!(manifest_path.is_file());
    assert!(
        !writer
            .active_staging_path()
            .expect("active staging")
            .ends_with(".csv.gz")
    );

    let (manifest, rows) =
        load_and_verify_partition(&gzip_path, &manifest_path).expect("verified partition");
    assert_eq!(manifest.uncompressed_sha256.len(), 64);
    assert_eq!(manifest.gzip_sha256.len(), 64);
    assert_eq!(rows, vec![compact_row(hour_ms + 1_000, 1.0)]);

    let final_manifest = writer
        .shutdown_at(hour_ms + 2 * 3_600_000)
        .expect("shutdown")
        .expect("active hour finalized");
    assert_eq!(final_manifest.hour_start_ms, hour_ms + 3_600_000);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn publisher_preserves_real_fractional_quantities_exactly_across_csv_round_trip() {
    let root = test_root("float-roundtrip");
    let hour_ms = 1_800_000_000_000_i64.div_euclid(3_600_000) * 3_600_000;
    let mut row = compact_row(hour_ms + 1_000, 1.0);
    row.bid_cancel_qty = 15.104999999999993;
    let mut writer = DepthCompactArchiveWriter::open(&root, "BTCUSDT", 7).expect("open writer");
    writer.append(row.clone()).expect("append real quantity");

    let manifest = writer
        .shutdown_at(hour_ms + 3_600_000)
        .expect("real fractional quantity must publish")
        .expect("manifest");
    let (gzip_path, manifest_path) = final_partition_paths(&root, hour_ms);
    let (_, rows) =
        load_and_verify_partition(&gzip_path, &manifest_path).expect("verified round trip");
    assert_eq!(manifest.row_count, 1);
    assert_eq!(rows, vec![row]);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn publisher_resumes_staging_and_rejects_immutable_conflict() {
    let root = test_root("resume");
    let hour_ms = 1_800_000_000_000_i64.div_euclid(3_600_000) * 3_600_000;
    {
        let mut writer = DepthCompactArchiveWriter::open(&root, "BTCUSDT", 7).expect("open writer");
        writer
            .append(compact_row(hour_ms + 1_000, 1.0))
            .expect("append staging");
    }

    let mut resumed = DepthCompactArchiveWriter::open(&root, "BTCUSDT", 7).expect("resume writer");
    resumed
        .append(compact_row(hour_ms + 2_000, 2.0))
        .expect("append after restart");
    let manifest = resumed
        .shutdown_at(hour_ms + 3_600_000)
        .expect("publish resumed")
        .expect("manifest");
    assert_eq!(manifest.row_count, 2);

    let mut identical =
        DepthCompactArchiveWriter::open(&root, "BTCUSDT", 7).expect("idempotent writer");
    identical
        .append(compact_row(hour_ms + 1_000, 1.0))
        .expect("same first");
    identical
        .append(compact_row(hour_ms + 2_000, 2.0))
        .expect("same second");
    identical
        .shutdown_at(hour_ms + 3_600_000)
        .expect("identical is idempotent");

    let mut conflict =
        DepthCompactArchiveWriter::open(&root, "BTCUSDT", 7).expect("conflict writer");
    conflict
        .append(compact_row(hour_ms + 1_000, 99.0))
        .expect("conflicting staging append");
    let error = conflict
        .shutdown_at(hour_ms + 3_600_000)
        .expect_err("different final content must be rejected");
    assert!(error.to_string().contains("immutable"));
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn publisher_rejects_corrupt_staging_and_non_chronological_rows() {
    let root = test_root("corrupt-staging");
    let hour_ms = 1_800_000_000_000_i64.div_euclid(3_600_000) * 3_600_000;
    let staging_path = {
        let mut writer = DepthCompactArchiveWriter::open(&root, "BTCUSDT", 7).expect("open writer");
        writer
            .append(compact_row(hour_ms + 2_000, 1.0))
            .expect("append first");
        let error = writer
            .append(compact_row(hour_ms + 1_000, 1.0))
            .expect_err("backwards row must fail");
        assert!(error.to_string().contains("chronological"));
        writer
            .active_staging_path()
            .expect("staging path")
            .to_path_buf()
    };

    std::fs::write(&staging_path, "wrong,header\n").expect("corrupt staging");
    let mut resumed =
        DepthCompactArchiveWriter::open(&root, "BTCUSDT", 7).expect("open resume writer");
    let error = resumed
        .append(compact_row(hour_ms + 3_000, 1.0))
        .expect_err("corrupt staging must fail closed");
    assert!(error.to_string().contains("header mismatch"));
    assert!(
        staging_path.exists(),
        "failed recovery must preserve staging"
    );
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn publisher_recovers_when_gzip_rename_preceded_manifest_rename() {
    let root = test_root("partial-publish");
    let hour_ms = 1_800_000_000_000_i64.div_euclid(3_600_000) * 3_600_000;
    let mut original = DepthCompactArchiveWriter::open(&root, "BTCUSDT", 7).expect("open original");
    original
        .append(compact_row(hour_ms + 1_000, 1.0))
        .expect("append original");
    original
        .shutdown_at(hour_ms + 3_600_000)
        .expect("publish original");
    let (gzip_path, manifest_path) = final_partition_paths(&root, hour_ms);
    std::fs::remove_file(&manifest_path).expect("simulate crash before manifest rename");
    assert!(gzip_path.exists());
    assert!(!manifest_path.exists());

    let mut recovered =
        DepthCompactArchiveWriter::open(&root, "BTCUSDT", 7).expect("open recovery");
    recovered
        .append(compact_row(hour_ms + 1_000, 1.0))
        .expect("append identical recovery");
    recovered
        .shutdown_at(hour_ms + 3_600_000)
        .expect("complete partial publish");
    load_and_verify_partition(&gzip_path, &manifest_path).expect("recovered partition verifies");
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn publisher_retention_removes_only_old_verified_partitions() {
    let root = test_root("retention");
    let current_hour = 1_800_000_000_000_i64.div_euclid(3_600_000) * 3_600_000;
    for days_ago in [8_i64, 7, 1] {
        let hour = current_hour - days_ago * 86_400_000;
        let mut writer = DepthCompactArchiveWriter::open(&root, "BTCUSDT", 7).expect("open writer");
        writer
            .append(compact_row(hour + 1_000, days_ago as f64))
            .expect("append");
        writer.shutdown_at(hour + 3_600_000).expect("finalize");
    }

    let unrelated = root.join("keep-me.txt");
    std::fs::write(&unrelated, "raw tape").expect("unrelated file");
    let mut writer =
        DepthCompactArchiveWriter::open(&root, "BTCUSDT", 7).expect("retention writer");
    let removed = writer
        .prune_finalized(current_hour)
        .expect("retention cleanup");
    assert_eq!(removed, 1);
    assert!(
        !final_partition_paths(&root, current_hour - 8 * 86_400_000)
            .0
            .exists()
    );
    assert!(
        final_partition_paths(&root, current_hour - 7 * 86_400_000)
            .0
            .exists()
    );
    assert!(
        final_partition_paths(&root, current_hour - 86_400_000)
            .0
            .exists()
    );
    assert!(unrelated.exists());
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn loader_combines_finalized_and_staging_rows_without_post_m0_leakage() {
    let root = test_root("loader-range");
    let first_hour = 1_800_000_000_000_i64.div_euclid(3_600_000) * 3_600_000;
    let second_hour = first_hour + 3_600_000;
    let mut writer = DepthCompactArchiveWriter::open(&root, "BTCUSDT", 7).expect("open writer");
    for second in [3_598_000_i64, 3_599_000] {
        writer
            .append(compact_row(first_hour + second, second as f64))
            .expect("append finalized hour");
    }
    for second in [0_i64, 1_000, 2_000] {
        writer
            .append(compact_row(second_hour + second, second as f64))
            .expect("append staging hour");
    }

    let m0_ms = second_hour + 2_000;
    let range = load_compact_depth_range(&root, "BTCUSDT", first_hour + 3_598_000, m0_ms)
        .expect("causal range");
    assert_eq!(range.rows.len(), 4);
    assert!(range.rows.iter().all(|row| row.bucket_end_ms <= m0_ms));
    assert!(
        !range
            .rows
            .iter()
            .any(|row| row.bucket_start_ms == second_hour + 2_000)
    );
    assert_eq!(range.coverage.requested_seconds, 4);
    assert_eq!(range.coverage.observed_seconds, 4);
    assert_eq!(range.coverage.missing_seconds, 0);
    assert_eq!(
        range.coverage.quality,
        DepthCompactCoverageQualityV1::Complete
    );
    assert_eq!(range.coverage.finalized_partitions, 1);
    assert_eq!(range.coverage.staging_partitions, 1);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn loader_deduplicates_identical_staging_and_rejects_corrupt_final_hash() {
    let root = test_root("loader-dedup");
    let hour = 1_800_000_000_000_i64.div_euclid(3_600_000) * 3_600_000;
    let row = compact_row(hour + 1_000, 1.0);
    let mut finalized = DepthCompactArchiveWriter::open(&root, "BTCUSDT", 7).expect("final writer");
    finalized.append(row.clone()).expect("final append");
    finalized.shutdown_at(hour + 3_600_000).expect("finalize");

    let mut duplicate =
        DepthCompactArchiveWriter::open(&root, "BTCUSDT", 7).expect("duplicate writer");
    duplicate.append(row.clone()).expect("duplicate staging");
    let range = load_compact_depth_range(&root, "BTCUSDT", hour + 1_000, hour + 2_000)
        .expect("deduplicated range");
    assert_eq!(range.rows, vec![row]);
    assert_eq!(range.coverage.duplicate_rows, 1);

    let (gzip, _) = final_partition_paths(&root, hour);
    use std::io::Write as _;
    std::fs::OpenOptions::new()
        .append(true)
        .open(&gzip)
        .expect("open gzip")
        .write_all(b"tamper")
        .expect("tamper gzip hash");
    let error = load_compact_depth_range(&root, "BTCUSDT", hour + 1_000, hour + 2_000)
        .expect_err("corrupt final partition must fail closed");
    assert!(error.to_string().contains("hash mismatch"));
    let _ = std::fs::remove_dir_all(root);
}
