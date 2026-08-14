use trading_system::{
    alpha::{
        TenMinuteCrossMarketFeaturesV1, TenMinuteOrderBookFeaturesV1, TenMinutePricingContextV1,
    },
    liquidity::depth_compact_archive::DepthCompactSecondV1,
    research::ten_minute_m0_dataset::{
        M0BehaviorWindowV1, M0CoreAdmissionConfigV1, M0CoreEvidenceV1, M0CorePayloadV1,
        M0CoreResultIdentityV1, M0CoreTaskV1, M0DatasetArtifactsInputV1, M0DatasetQualityConfigV1,
        M0DepthDeltaV1, M0FeatureObservationV1, M0FeatureQualityBlockerV1,
        M0MicrostructureSourceV1, M0ReconciliationV1, M0RejectionReasonV1, M0SqliteHighWaterV1,
        M0SqliteSnapshotReader, M0StateSampleV1, admit_m0_core_row,
        aggregate_causal_microstructure, aggregate_compact_causal_microstructure,
        audit_feature_eligibility, core_feature_observations, load_core_sqlite_snapshot,
        load_verified_m0_dataset, reconcile_m0_core_with_markouts, write_m0_dataset_artifacts,
    },
    research::ten_minute_m0_probability::training_rows_from_core_rows,
    settlement::SqliteSettlementStore,
    types::TenMinuteBaseFeaturesV1,
};

use rusqlite::{Connection, params};

const WINDOW_START_MS: i64 = 1_800_000_000_000;
const SAMPLE_TIME_MS: i64 = WINDOW_START_MS + 1_000;
const TARGET_MS: i64 = WINDOW_START_MS + 600_000;
const PROTOCOL: &str = "694568c23f3774be";

fn context() -> TenMinutePricingContextV1 {
    let mut base = TenMinuteBaseFeaturesV1::default();
    base.generated_at_ms = SAMPLE_TIME_MS;
    base.ready = true;
    base.blockers.clear();
    base.window_start_ms = WINDOW_START_MS;
    base.target_settlement_ms = TARGET_MS;
    base.strike_price = Some(65_000.0);
    base.current_price = Some(65_010.0);
    base.remaining_secs = 599;
    base.mfe_bps = Some(99.0);
    base.mae_bps = Some(-88.0);
    base.strike_cross_count = 7;
    base.z_to_strike = Some(0.1);
    base.remaining_volatility_bps = Some(8.0);

    let mut order_book = TenMinuteOrderBookFeaturesV1::default();
    order_book.generated_at_ms = SAMPLE_TIME_MS;
    order_book.ready = true;
    order_book.execution_grade = true;
    order_book.blockers.clear();

    let mut cross_market = TenMinuteCrossMarketFeaturesV1::default();
    cross_market.generated_at_ms = SAMPLE_TIME_MS;

    TenMinutePricingContextV1 {
        schema_version: "ten_minute_pricing_context.v1".to_string(),
        generated_at_ms: SAMPLE_TIME_MS,
        base,
        order_book,
        cross_market,
    }
}

fn config() -> M0CoreAdmissionConfigV1 {
    M0CoreAdmissionConfigV1 {
        expected_adapter_version: "ten_minute_pricing_adapter.v1".to_string(),
        expected_payload_version: "ten_minute_pricing_payload.v1".to_string(),
        expected_result_version: "ten_minute_pricing_result.v1".to_string(),
        expected_feature_version: "ten-minute-context-v4-anchor".to_string(),
        expected_protocol_hash: PROTOCOL.to_string(),
        expected_price_protocol: "first-post-boundary-agg-trade.v1".to_string(),
        sample_capture_max_delay_ms: 10_000,
        max_settlement_lag_ms: 5_000,
    }
}

fn task() -> M0CoreTaskV1 {
    M0CoreTaskV1 {
        settlement_id: "ten_minute_pricing:fixture-m0".to_string(),
        state: "acknowledged".to_string(),
        adapter_version: "ten_minute_pricing_adapter.v1".to_string(),
        payload_version: "ten_minute_pricing_payload.v1".to_string(),
        target_ts_ms: TARGET_MS,
        price_protocol: "first-post-boundary-agg-trade.v1".to_string(),
        payload: M0CorePayloadV1 {
            feature_version: "ten-minute-context-v4-anchor".to_string(),
            protocol_hash: PROTOCOL.to_string(),
            sample_id: "fixture-m0".to_string(),
            event_cluster_id: "fixture-event".to_string(),
            sample_time_ms: SAMPLE_TIME_MS,
            target_settlement_ms: TARGET_MS,
            entry_price: 65_010.0,
            strike_price: 65_000.0,
            raw_structural_up_probability: 0.55,
            context: context(),
        },
    }
}

fn evidence() -> M0CoreEvidenceV1 {
    M0CoreEvidenceV1 {
        source: "AggTradeLast".to_string(),
        target_ts_ms: TARGET_MS,
        actual_ts_ms: TARGET_MS + 200,
        price: 65_020.0,
        lag_ms: 200,
        timely: true,
    }
}

fn result() -> M0CoreResultIdentityV1 {
    M0CoreResultIdentityV1 {
        result_version: "ten_minute_pricing_result.v1".to_string(),
    }
}

const RECONCILIATION_HEADER: &str = "schema_version,feature_version,protocol_hash,settlement_id,sample_id,event_cluster_id,sample_time,target_markout_time,actual_markout_time,settlement_price_source,lag_ms,timely,strike_price,settlement_price,outcome,raw_structural_up_probability,context_json";

fn csv_escape(value: &str) -> String {
    if value.contains(',') || value.contains('"') || value.contains('\n') {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}

fn write_markout_fixture(
    path: &std::path::Path,
    row: &trading_system::research::ten_minute_m0_dataset::M0CoreRowV1,
    target_ms: i64,
) {
    let external_id = row
        .settlement_id
        .strip_prefix("ten_minute_pricing:")
        .unwrap();
    let context_json = serde_json::to_string(&row.feature_context).unwrap();
    let fields = [
        "ten_minute_pricing_markout.v4".to_string(),
        row.feature_version.clone(),
        row.protocol_hash.clone(),
        external_id.to_string(),
        row.sample_id.clone(),
        row.event_cluster_id.clone(),
        row.sample_time_ms.to_string(),
        target_ms.to_string(),
        row.evidence_ts_ms.to_string(),
        row.settlement_source.clone(),
        row.settlement_lag_ms.to_string(),
        "true".to_string(),
        format!("{:.8}", row.strike_price),
        format!("{:.8}", row.settlement_price),
        if row.flat {
            "FLAT".to_string()
        } else if row.actual_up == 1.0 {
            "WIN".to_string()
        } else {
            "LOSS".to_string()
        },
        format!("{:.8}", row.raw_structural_up_probability),
        context_json,
    ];
    let body = fields
        .iter()
        .map(|field| csv_escape(field))
        .collect::<Vec<_>>()
        .join(",");
    std::fs::write(path, format!("{RECONCILIATION_HEADER}\n{body}\n")).unwrap();
}

struct FixtureDir(std::path::PathBuf);

impl FixtureDir {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "ten-minute-m0-dataset-{name}-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn path(&self, name: &str) -> std::path::PathBuf {
        self.0.join(name)
    }
}

impl Drop for FixtureDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn create_settlement_database(fixture: &FixtureDir) -> std::path::PathBuf {
    let path = fixture.path("settlement.sqlite3");
    drop(SqliteSettlementStore::open(&path, 5_000).expect("settlement fixture schema"));
    path
}

fn insert_sqlite_task(
    connection: &Connection,
    id: &str,
    event: &str,
    sample_offset_ms: i64,
    state: &str,
    evidence_lag_ms: Option<i64>,
    timely: bool,
) -> i64 {
    let sample_time_ms = WINDOW_START_MS + sample_offset_ms;
    let mut payload_context = context();
    payload_context.generated_at_ms = sample_time_ms;
    payload_context.base.generated_at_ms = sample_time_ms;
    payload_context.order_book.generated_at_ms = sample_time_ms;
    payload_context.cross_market.generated_at_ms = sample_time_ms;
    let settlement_id = format!("ten_minute_pricing:{id}");
    let payload = serde_json::json!({
        "feature_version": "ten-minute-context-v4-anchor",
        "protocol_hash": PROTOCOL,
        "sample_id": id,
        "event_cluster_id": event,
        "sample_time_ms": sample_time_ms,
        "target_settlement_ms": TARGET_MS,
        "entry_price": 65_010.0,
        "strike_price": 65_000.0,
        "best_price": 65_020.0,
        "worst_price": 64_990.0,
        "context": payload_context,
        "estimate": {
            "raw_structural_up_probability": 0.55
        }
    });
    connection
        .execute(
            "INSERT INTO settlement_tasks (
                settlement_id, trace_id, lane, adapter_version, payload_version,
                payload_json, target_ts_ms, max_lag_ms, price_protocol,
                track_extrema, state, retry_count, created_at_ms, updated_at_ms
             ) VALUES (?1, ?2, 'ten_minute_pricing', 'ten_minute_pricing_adapter.v1',
                'ten_minute_pricing_payload.v1', ?3, ?4, 5000,
                'first-post-boundary-agg-trade.v1', 1, ?5, 0, ?6, ?6)",
            params![
                settlement_id,
                format!("trace:{id}"),
                payload.to_string(),
                TARGET_MS,
                state,
                sample_time_ms
            ],
        )
        .unwrap();
    let rowid = connection.last_insert_rowid();
    if let Some(lag_ms) = evidence_lag_ms {
        let evidence = serde_json::json!({
            "settlement_id": settlement_id,
            "aggregate_trade_id": rowid,
            "source": "AggTradeLast",
            "target_ts_ms": TARGET_MS,
            "actual_ts_ms": TARGET_MS + lag_ms,
            "price": 65_020.0,
            "lag_ms": lag_ms,
            "timely": timely,
            "high_price": 65_020.0,
            "high_ts_ms": TARGET_MS + lag_ms,
            "low_price": 64_990.0,
            "low_ts_ms": sample_time_ms
        });
        connection
            .execute(
                "INSERT INTO settlement_evidence (
                    settlement_id, aggregate_trade_id, source, target_ts_ms,
                    actual_ts_ms, price, lag_ms, timely, evidence_json
                 ) VALUES (?1, ?2, 'AggTradeLast', ?3, ?4, 65020.0, ?5, ?6, ?7)",
                params![
                    settlement_id,
                    rowid,
                    TARGET_MS,
                    TARGET_MS + lag_ms,
                    lag_ms,
                    timely,
                    evidence.to_string()
                ],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO settlement_results (
                    settlement_id, result_version, result_json, created_at_ms,
                    acknowledged_at_ms
                 ) VALUES (?1, 'ten_minute_pricing_result.v1', '{}', ?2, ?2)",
                params![settlement_id, TARGET_MS + lag_ms],
            )
            .unwrap();
    }
    rowid
}

#[test]
fn core_contract_admits_valid_row_and_scrubs_future_path_fields() {
    let row = admit_m0_core_row(task(), Some(evidence()), Some(result()), &config())
        .expect("valid M0 core row");

    assert_eq!(row.schema_version, "ten_minute_m0_core.v1");
    assert_eq!(row.sample_time_ms - row.window_start_ms, 1_000);
    assert_eq!(row.target_ms - row.window_start_ms, 600_000);
    assert_eq!(row.actual_up, 1.0);
    assert!(!row.flat);
    assert_eq!(row.settlement_source, "AggTradeLast");
    assert_eq!(row.feature_context.base.mfe_bps, None);
    assert_eq!(row.feature_context.base.mae_bps, None);
    assert_eq!(row.feature_context.base.strike_cross_count, 0);
}

#[test]
fn core_contract_rejection_reasons_have_stable_serialization() {
    let cases = [
        (M0RejectionReasonV1::LateSettlement, "\"late_settlement\""),
        (M0RejectionReasonV1::Unsettled, "\"unsettled\""),
        (M0RejectionReasonV1::NonM0, "\"non_m0\""),
        (M0RejectionReasonV1::CaptureDelay, "\"capture_delay\""),
        (M0RejectionReasonV1::DuplicateEvent, "\"duplicate_event\""),
        (
            M0RejectionReasonV1::ProtocolMismatch,
            "\"protocol_mismatch\"",
        ),
        (M0RejectionReasonV1::TargetMismatch, "\"target_mismatch\""),
        (M0RejectionReasonV1::ContextMismatch, "\"context_mismatch\""),
        (
            M0RejectionReasonV1::EvidenceMismatch,
            "\"evidence_mismatch\"",
        ),
        (M0RejectionReasonV1::ResultMismatch, "\"result_mismatch\""),
        (
            M0RejectionReasonV1::ContractConflict,
            "\"contract_conflict\"",
        ),
        (
            M0RejectionReasonV1::CsvReconciliationMismatch,
            "\"csv_reconciliation_mismatch\"",
        ),
        (M0RejectionReasonV1::FutureSource, "\"future_source\""),
    ];

    for (reason, expected) in cases {
        assert_eq!(serde_json::to_string(&reason).unwrap(), expected);
    }
}

#[test]
fn sqlite_snapshot_filters_invalid_rows_and_deduplicates_events() {
    let fixture = FixtureDir::new("sqlite-filter");
    let path = create_settlement_database(&fixture);
    let connection = Connection::open(&path).unwrap();
    insert_sqlite_task(
        &connection,
        "valid",
        "valid-event",
        1_000,
        "acknowledged",
        Some(200),
        true,
    );
    insert_sqlite_task(
        &connection,
        "late",
        "late-event",
        2_000,
        "acknowledged",
        Some(5_001),
        false,
    );
    insert_sqlite_task(
        &connection,
        "unsettled",
        "unsettled-event",
        3_000,
        "armed",
        None,
        false,
    );
    insert_sqlite_task(
        &connection,
        "m3",
        "m3-event",
        180_000,
        "acknowledged",
        Some(200),
        true,
    );
    insert_sqlite_task(
        &connection,
        "capture",
        "capture-event",
        10_001,
        "acknowledged",
        Some(200),
        true,
    );
    insert_sqlite_task(
        &connection,
        "duplicate-a",
        "duplicate-event",
        500,
        "acknowledged",
        Some(200),
        true,
    );
    let expected_high_water = insert_sqlite_task(
        &connection,
        "duplicate-b",
        "duplicate-event",
        1_500,
        "acknowledged",
        Some(200),
        true,
    );
    drop(connection);

    let snapshot = load_core_sqlite_snapshot(&path, TARGET_MS + 10_000, &config())
        .expect("stable SQLite M0 snapshot");

    assert_eq!(snapshot.accepted.len(), 2);
    assert_eq!(snapshot.high_water.task_rowid, expected_high_water);
    assert_eq!(
        snapshot.count_rejection(M0RejectionReasonV1::LateSettlement),
        1
    );
    assert_eq!(snapshot.count_rejection(M0RejectionReasonV1::Unsettled), 1);
    assert_eq!(snapshot.count_rejection(M0RejectionReasonV1::NonM0), 1);
    assert_eq!(
        snapshot.count_rejection(M0RejectionReasonV1::CaptureDelay),
        1
    );
    assert_eq!(
        snapshot.count_rejection(M0RejectionReasonV1::DuplicateEvent),
        1
    );
    assert_eq!(
        snapshot
            .accepted
            .iter()
            .find(|row| row.event_cluster_id == "duplicate-event")
            .unwrap()
            .sample_id,
        "duplicate-a"
    );
}

#[test]
fn sqlite_snapshot_excludes_rows_appended_after_reader_opens() {
    let fixture = FixtureDir::new("sqlite-stable");
    let path = create_settlement_database(&fixture);
    let connection = Connection::open(&path).unwrap();
    let first_rowid = insert_sqlite_task(
        &connection,
        "before-open",
        "before-open-event",
        1_000,
        "acknowledged",
        Some(200),
        true,
    );
    drop(connection);

    let mut reader = M0SqliteSnapshotReader::open(&path, TARGET_MS + 10_000, config())
        .expect("open frozen reader");
    let writer = Connection::open(&path).unwrap();
    insert_sqlite_task(
        &writer,
        "after-open",
        "after-open-event",
        2_000,
        "acknowledged",
        Some(200),
        true,
    );
    drop(writer);

    let snapshot = reader.load().expect("read frozen cohort");

    assert_eq!(snapshot.high_water.task_rowid, first_rowid);
    assert_eq!(snapshot.accepted.len(), 1);
    assert_eq!(snapshot.accepted[0].sample_id, "before-open");
}

#[test]
fn reconciliation_matches_identical_sqlite_and_csv_labels() {
    let fixture = FixtureDir::new("reconciliation-match");
    let path = fixture.path("markouts.csv");
    let row = admit_m0_core_row(task(), Some(evidence()), Some(result()), &config()).unwrap();
    write_markout_fixture(&path, &row, row.target_ms);

    let reconciliation =
        reconcile_m0_core_with_markouts(&[row], &path, TARGET_MS + 10_000, &config())
            .expect("matching reconciliation");

    assert_eq!(reconciliation.matched, 1);
    assert_eq!(reconciliation.pending, 0);
    assert!(reconciliation.conflicts.is_empty());
}

#[test]
fn reconciliation_reports_field_level_conflicts_inside_common_cutoff() {
    let fixture = FixtureDir::new("reconciliation-conflict");
    let path = fixture.path("markouts.csv");
    let row = admit_m0_core_row(task(), Some(evidence()), Some(result()), &config()).unwrap();
    write_markout_fixture(&path, &row, row.target_ms + 1);

    let reconciliation =
        reconcile_m0_core_with_markouts(&[row], &path, TARGET_MS + 10_000, &config())
            .expect("conflict audit");

    assert_eq!(reconciliation.matched, 0);
    assert_eq!(reconciliation.conflicts.len(), 1);
    assert!(
        reconciliation.conflicts[0]
            .fields
            .iter()
            .any(|field| field == "target_ms")
    );
}

#[test]
fn reconciliation_marks_newer_sqlite_row_pending_after_csv_cutoff() {
    let fixture = FixtureDir::new("reconciliation-pending");
    let path = fixture.path("markouts.csv");
    std::fs::write(&path, format!("{RECONCILIATION_HEADER}\n")).unwrap();
    let row = admit_m0_core_row(task(), Some(evidence()), Some(result()), &config()).unwrap();

    let reconciliation = reconcile_m0_core_with_markouts(&[row], &path, TARGET_MS - 1, &config())
        .expect("pending reconciliation");

    assert_eq!(reconciliation.matched, 0);
    assert_eq!(reconciliation.pending, 1);
    assert!(reconciliation.conflicts.is_empty());
}

#[test]
fn microstructure_windows_include_boundaries_and_exclude_post_m0_rows() {
    let core = admit_m0_core_row(task(), Some(evidence()), Some(result()), &config()).unwrap();
    let source = M0MicrostructureSourceV1 {
        depth_deltas: vec![
            M0DepthDeltaV1 {
                ts_ms: core.sample_time_ms - 120_000,
                side: "Bid".into(),
                add_qty: 0.0,
                cancel_qty: 2.0,
                execute_qty: 0.0,
                churn_score: 0.1,
                vacuum_score: 0.2,
                behavior: "BidPulling".into(),
            },
            M0DepthDeltaV1 {
                ts_ms: core.sample_time_ms - 60_000,
                side: "Ask".into(),
                add_qty: 3.0,
                cancel_qty: 0.0,
                execute_qty: 0.0,
                churn_score: 0.3,
                vacuum_score: 0.1,
                behavior: "AskRefill".into(),
            },
            M0DepthDeltaV1 {
                ts_ms: core.sample_time_ms - 5_000,
                side: "Bid".into(),
                add_qty: 0.0,
                cancel_qty: 0.0,
                execute_qty: 4.0,
                churn_score: 0.2,
                vacuum_score: 0.4,
                behavior: "RapidExecution".into(),
            },
            M0DepthDeltaV1 {
                ts_ms: core.sample_time_ms,
                side: "Ask".into(),
                add_qty: 0.0,
                cancel_qty: 5.0,
                execute_qty: 0.0,
                churn_score: 0.5,
                vacuum_score: 0.6,
                behavior: "AskPulling".into(),
            },
            M0DepthDeltaV1 {
                ts_ms: core.sample_time_ms + 1,
                side: "Bid".into(),
                add_qty: 100.0,
                cancel_qty: 100.0,
                execute_qty: 100.0,
                churn_score: 100.0,
                vacuum_score: 100.0,
                behavior: "BidPulling".into(),
            },
        ],
        behavior_windows: vec![
            M0BehaviorWindowV1 {
                observed_at_ms: core.sample_time_ms - 15_000,
                bid_pulling_count: 2,
                ask_pulling_count: 3,
                bid_refill_count: 4,
                ask_refill_count: 5,
                execute_count: 6,
                cancel_qty: 7.0,
                add_qty: 8.0,
                execute_qty: 9.0,
                max_churn_score: 0.7,
                max_vacuum_score: 0.8,
                bid_add_then_cancel_qty: 10.0,
                ask_add_then_cancel_qty: 11.0,
                bid_cancel_then_refill_qty: 12.0,
                ask_cancel_then_refill_qty: 13.0,
            },
            M0BehaviorWindowV1 {
                observed_at_ms: core.sample_time_ms + 1,
                bid_pulling_count: 100,
                ..M0BehaviorWindowV1::default()
            },
        ],
        state_samples: vec![
            M0StateSampleV1 {
                emitted_at_ms: core.sample_time_ms - 30_000,
                rapid_execution: Some(true),
                suspected_spoof_liquidity: Some(true),
            },
            M0StateSampleV1 {
                emitted_at_ms: core.sample_time_ms + 1,
                rapid_execution: Some(true),
                suspected_spoof_liquidity: Some(true),
            },
        ],
    };

    let row = aggregate_causal_microstructure(&core, &source).unwrap();
    let w120 = row.windows.get(&120).unwrap();
    assert_eq!(w120.depth_row_count, 4);
    assert_eq!(w120.bid_cancel_qty, 2.0);
    assert_eq!(w120.ask_cancel_qty, 5.0);
    assert_eq!(w120.ask_add_qty, 3.0);
    assert_eq!(w120.bid_execute_qty, 4.0);
    assert_eq!(w120.bid_pulling_count, 2);
    assert_eq!(w120.ask_pulling_count, 3);
    assert_eq!(w120.bid_refill_count, 4);
    assert_eq!(w120.ask_refill_count, 5);
    assert_eq!(w120.execute_count, 6);
    assert_eq!(w120.rapid_execution_count, 1);
    assert_eq!(w120.suspected_spoof_count, 1);
    assert_eq!(w120.max_churn_score, 0.7);
    assert_eq!(w120.max_vacuum_score, 0.8);
    assert_eq!(w120.bid_add_then_cancel_qty, 10.0);
    assert_eq!(w120.ask_cancel_then_refill_qty, 13.0);
    assert!(w120.cancel_execute_ratio.unwrap().is_finite());

    let w5 = row.windows.get(&5).unwrap();
    assert_eq!(w5.depth_row_count, 2);
    assert_eq!(w5.bid_execute_qty, 4.0);
    assert_eq!(w5.ask_cancel_qty, 5.0);
    assert_eq!(w5.bid_cancel_qty, 0.0);
    assert_eq!(row.future_rows_excluded, 3);
}

#[test]
fn compact_microstructure_is_causal_and_keeps_its_source_protocol() {
    let core = admit_m0_core_row(task(), Some(evidence()), Some(result()), &config()).unwrap();
    let compact_row = |bucket_start_ms: i64, bid_add_qty: f64| DepthCompactSecondV1 {
        schema_version: "depth_compact_second.v1".into(),
        symbol: "BTCUSDT".into(),
        bucket_start_ms,
        bucket_end_ms: bucket_start_ms + 1_000,
        last_exchange_event_time_ms: Some(bucket_start_ms + 900),
        last_received_time_ms: bucket_start_ms + 950,
        input_row_count: 2,
        distinct_update_count: 1,
        bid_add_qty,
        ask_add_qty: 0.0,
        bid_cancel_qty: 1.0,
        ask_cancel_qty: 0.0,
        bid_execute_qty: 0.5,
        ask_execute_qty: 0.0,
        bid_pulling_count: 1,
        ask_pulling_count: 0,
        bid_refill_count: 0,
        ask_refill_count: 0,
        bid_add_then_cancel_qty: 0.25,
        ask_add_then_cancel_qty: 0.0,
        bid_cancel_then_refill_qty: 0.0,
        ask_cancel_then_refill_qty: 0.0,
        cancel_to_execute_ratio: Some(2.0),
        cancel_asymmetry: Some(1.0),
        max_churn_score: 0.4,
        max_vacuum_score: 0.5,
        rapid_execution_count: 1,
        suspected_spoof_count: 0,
        late_source_row_count: 0,
        dropped_source_row_count: 0,
        data_quality_flags: Vec::new(),
    };
    let source = vec![
        compact_row(core.sample_time_ms - 1_000, 2.0),
        compact_row(core.sample_time_ms, 100.0),
    ];

    let row = aggregate_compact_causal_microstructure(&core, &source).unwrap();
    assert_eq!(row.source_protocol, "depth_compact_second.v1");
    assert_eq!(row.future_rows_excluded, 1);
    let w5 = row.windows.get(&5).unwrap();
    assert_eq!(w5.depth_row_count, 2);
    assert_eq!(w5.bid_add_qty, 2.0);
    assert_eq!(w5.bid_cancel_qty, 1.0);
    assert_eq!(w5.rapid_execution_count, 1);
    assert_eq!(w5.last_source_ts_ms, Some(core.sample_time_ms));
}

#[test]
fn feature_eligibility_blocks_empty_constant_session_sparse_and_date_features() {
    let mut observations = Vec::new();
    let mut index = 0_u32;
    for day in 0..3_i64 {
        for hour in [1_i64, 9, 17] {
            for repeat in 0..2_i64 {
                let mut values = std::collections::BTreeMap::new();
                values.insert("stable".to_string(), Some(f64::from(index)));
                values.insert("constant".to_string(), Some(1.0));
                values.insert("realized_volatility_60s_bps".to_string(), None);
                values.insert("mlofi_l5".to_string(), None);
                values.insert("cancel_execute_imbalance".to_string(), None);
                values.insert(
                    "session_sparse".to_string(),
                    (hour != 17).then_some(f64::from(index)),
                );
                values.insert(
                    "date_only".to_string(),
                    (day == 2).then_some(f64::from(index)),
                );
                observations.push(M0FeatureObservationV1 {
                    event_id: format!("event-{index}"),
                    timestamp_ms: 1_800_000_000_000
                        + day * 86_400_000
                        + hour * 3_600_000
                        + repeat * 60_000,
                    values,
                });
                index += 1;
            }
        }
    }

    let audit = audit_feature_eligibility(&observations, &M0DatasetQualityConfigV1::default())
        .expect("feature audit");

    assert!(audit.features["stable"].eligible);
    assert_eq!(
        audit.features["constant"].blockers,
        vec![M0FeatureQualityBlockerV1::Constant]
    );
    for feature in [
        "realized_volatility_60s_bps",
        "mlofi_l5",
        "cancel_execute_imbalance",
    ] {
        assert!(
            audit.features[feature]
                .blockers
                .contains(&M0FeatureQualityBlockerV1::CompletelyMissing)
        );
    }
    assert!(
        audit.features["session_sparse"]
            .blockers
            .contains(&M0FeatureQualityBlockerV1::SessionCoverage)
    );
    assert!(
        audit.features["date_only"]
            .blockers
            .contains(&M0FeatureQualityBlockerV1::OverallCoverage)
    );
}

#[test]
fn deterministic_artifacts_are_identical_and_never_overwrite_different_content() {
    let first = FixtureDir::new("artifacts-first");
    let second = FixtureDir::new("artifacts-second");
    let core = admit_m0_core_row(task(), Some(evidence()), Some(result()), &config()).unwrap();
    let micro =
        aggregate_causal_microstructure(&core, &M0MicrostructureSourceV1::default()).unwrap();
    let feature_audit = audit_feature_eligibility(
        &core_feature_observations(std::slice::from_ref(&core)).unwrap(),
        &M0DatasetQualityConfigV1::default(),
    )
    .unwrap();
    let input = M0DatasetArtifactsInputV1 {
        dataset_id: "fixture-dataset".to_string(),
        core_snapshot: trading_system::research::ten_minute_m0_dataset::M0CoreSqliteSnapshotV1 {
            cutoff_ms: TARGET_MS + 10_000,
            high_water: M0SqliteHighWaterV1 {
                task_rowid: 1,
                evidence_rowid: 1,
                result_rowid: 1,
            },
            accepted: vec![core],
            rejected: Vec::new(),
        },
        microstructure: vec![micro],
        feature_audit,
        reconciliation: M0ReconciliationV1 {
            matched: 1,
            ..Default::default()
        },
    };

    let first_build = write_m0_dataset_artifacts(&first.0, &input).unwrap();
    let second_build = write_m0_dataset_artifacts(&second.0, &input).unwrap();
    for name in [
        "core.csv",
        "microstructure.csv",
        "joined.csv",
        "rejected.csv",
        "audit.json",
        "manifest.json",
    ] {
        assert_eq!(
            std::fs::read(first_build.output_dir.join(name)).unwrap(),
            std::fs::read(second_build.output_dir.join(name)).unwrap(),
            "{name} must be deterministic"
        );
    }
    let verified = load_verified_m0_dataset(&first_build.output_dir).unwrap();
    assert_eq!(verified.core.len(), 1);
    assert_eq!(verified.core[0].event_cluster_id, "fixture-event");
    assert!(!verified.eligible_internal_features.contains(
        &trading_system::features::ten_minute_m0_probability::M0InternalFeature::FlowState
    ));
    assert!(!verified.eligible_internal_features.contains(
        &trading_system::features::ten_minute_m0_probability::M0InternalFeature::ZToStrike
    ));
    let training_rows = training_rows_from_core_rows(&verified.core, 2_000).unwrap();
    assert_eq!(training_rows.len(), 1);
    assert_eq!(training_rows[0].sample_minute, 0);
    assert_eq!(training_rows[0].actual_up, 1.0);

    std::fs::write(second_build.output_dir.join("core.csv"), b"tampered\n").unwrap();
    assert!(
        load_verified_m0_dataset(&second_build.output_dir)
            .unwrap_err()
            .to_string()
            .contains("hash mismatch")
    );

    let before = std::fs::read(first_build.output_dir.join("core.csv")).unwrap();
    let mut changed = input.clone();
    changed.core_snapshot.accepted[0].settlement_price += 1.0;
    let error = write_m0_dataset_artifacts(&first.0, &changed)
        .expect_err("different content must not overwrite immutable dataset");
    assert!(
        error
            .to_string()
            .contains("already exists with different content")
    );
    assert_eq!(
        std::fs::read(first_build.output_dir.join("core.csv")).unwrap(),
        before
    );
}
