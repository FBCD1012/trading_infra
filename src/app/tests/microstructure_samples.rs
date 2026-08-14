use super::helpers::*;

#[test]
fn app_test_storage_is_isolated_from_workspace_outputs() {
    let config = isolated_test_config("storage_boundary");
    let temp_dir = std::env::temp_dir();
    let output_paths = [
        config.alert.decision_log_path.as_str(),
        config.alert.alpha_context_markouts_csv_path.as_str(),
        config.alert.microstructure_state_samples_csv_path.as_str(),
        config.alert.microstructure_markouts_csv_path.as_str(),
        config.slo.artifacts_dir.as_str(),
        config.replay.strategy_dir.as_str(),
    ];

    for output_path in output_paths {
        let path = std::path::Path::new(output_path);
        assert!(
            path.starts_with(&temp_dir),
            "test output escaped temp storage: {}",
            path.display()
        );
        assert!(path.is_absolute(), "test output must be absolute");
    }
}

#[test]
fn microstructure_sample_collector_writes_periodic_rows_in_five_hour_cycles() {
    let now = Utc.timestamp_millis_opt(18_000_000).single().unwrap();
    let path = std::env::temp_dir().join(format!(
        "microstructure_samples_{}_{}.csv",
        std::process::id(),
        now.timestamp_millis()
    ));
    let _ = std::fs::remove_file(&path);
    let mut config = isolated_test_config("microstructure_samples");
    config.alert.microstructure_state_samples_csv_path = path.to_string_lossy().to_string();
    config.microstructure_samples.interval_secs = 5;
    config.microstructure_samples.cycle_hours = 5;
    let mut collector = microstructure_samples::MicrostructureSampleCollector::new(&config);
    let mut snapshot = high_confidence_liquidity_snapshot_with_entry_at(64_000.0);

    snapshot.generated_at = now;
    let first_refs = collector.observe_snapshot(&snapshot);
    snapshot.generated_at = now + chrono::Duration::seconds(4);
    collector.observe_snapshot(&snapshot);
    snapshot.generated_at = now + chrono::Duration::seconds(5);
    collector.observe_snapshot(&snapshot);

    let contents = std::fs::read_to_string(&path).expect("sample csv");
    let lines = contents.lines().collect::<Vec<_>>();
    assert_eq!(lines.len(), 3);
    assert!(lines[0].contains("cycle_id"));
    assert!(lines[0].contains("sample_type"));
    for column in ["research_action", "research_direction", "research_reason"] {
        assert!(
            lines[0].contains(column),
            "missing research column {column}"
        );
    }
    for column in [
        "schema_version",
        "run_id",
        "observation_id",
        "event_cluster_id",
        "feature_version",
        "exchange_event_time_ms",
        "received_time_ms",
        "depth_update_id",
        "missing_feeds",
    ] {
        assert!(contents.contains(column), "missing lineage column {column}");
    }
    assert!(contents.contains("microstructure.v3"));
    assert!(contents.contains(",periodic,"));
    assert!(contents.contains("19700101T050000.000Z"));
    assert_eq!(first_refs.len(), 1);
    assert_eq!(first_refs[0].source_kind, "microstructure");
    assert_eq!(first_refs[0].sample_ts_ms, now.timestamp_millis());
    assert!(!first_refs[0].sample_id.is_empty());
    assert!(!first_refs[0].flow_state.is_empty());
    assert!(!first_refs[0].cvd_trend.is_empty());
    assert!(!first_refs[0].depth_pressure.is_empty());
    assert!(!first_refs[0].vp_10m_position.is_empty());
    assert_eq!(
        first_refs[0].execution_grade,
        snapshot.snapshot.is_execution_grade
    );

    let _ = std::fs::remove_file(path);
}

#[test]
fn microstructure_collector_covers_m2_m3_boundaries_without_post_boundary_rows() {
    let path = std::env::temp_dir().join(format!(
        "microstructure_model_boundaries_{}_{}.csv",
        std::process::id(),
        Utc::now().timestamp_millis()
    ));
    let _ = std::fs::remove_file(&path);
    let mut config = isolated_test_config("microstructure_model_boundaries");
    config.alert.microstructure_state_samples_csv_path = path.to_string_lossy().to_string();
    config.microstructure_samples.interval_secs = 60;
    let mut collector = microstructure_samples::MicrostructureSampleCollector::new(&config);
    let mut snapshot = high_confidence_liquidity_snapshot_with_entry_at(64_000.0);

    for ts_ms in [
        117_500, 118_000, 118_400, 118_500, 119_000, 119_999, 120_000, 177_500, 178_000,
        178_500, 179_000, 179_500, 180_000,
    ] {
        snapshot.generated_at = Utc.timestamp_millis_opt(ts_ms).single().unwrap();
        collector.observe_snapshot(&snapshot);
    }

    let contents = std::fs::read_to_string(&path).expect("model boundary sample csv");
    let boundary_rows = contents
        .lines()
        .filter(|line| line.contains(",model_boundary,"))
        .collect::<Vec<_>>();
    assert_eq!(boundary_rows.len(), 8);
    assert!(
        boundary_rows
            .iter()
            .all(|line| !line.contains("00:02:00") && !line.contains("00:03:00")),
        "post-boundary observations must not be labeled as causal boundary coverage"
    );
    assert!(boundary_rows.iter().any(|line| line.contains("00:01:58")));
    assert!(boundary_rows.iter().any(|line| line.contains("00:02:58")));

    let _ = std::fs::remove_file(path);
}

#[test]
fn kernel_mode_registers_one_independent_task_per_microstructure_horizon() {
    let now = Utc.timestamp_millis_opt(18_000_000).single().unwrap();
    let mut config = isolated_test_config("microstructure_kernel_horizons");
    config.microstructure_samples.markout_horizons_secs = vec![30, 60, 180, 600];
    config.settlement.lanes.microstructure = crate::config::SettlementLaneMode::Kernel;
    let pending_path = std::path::PathBuf::from(format!(
        "{}.pending.json",
        config.alert.microstructure_markouts_csv_path
    ));
    let _ = std::fs::remove_file(&pending_path);
    let mut collector = microstructure_samples::MicrostructureSampleCollector::new(&config);
    let mut kernel = crate::settlement::SettlementKernel::new(
        crate::settlement::SqliteSettlementStore::open(
            &config.settlement.database_path,
            config.settlement.busy_timeout_ms,
        )
        .unwrap(),
    );
    let mut snapshot = high_confidence_liquidity_snapshot_with_entry_at(64_000.0);
    snapshot.generated_at = now;

    let refs = collector.observe_snapshot_with_kernel(&snapshot, &mut kernel);

    assert_eq!(refs.len(), 1);
    for horizon in [30, 60, 180, 600] {
        let id = crate::settlement::SettlementId::new(
            crate::config::SettlementLane::Microstructure,
            format!("{}:{horizon}", refs[0].observation_id),
        )
        .unwrap();
        let task = kernel.task(&id).unwrap().expect("registered task");
        assert_eq!(
            task.trace_id,
            format!("microstructure:{}:{horizon}", refs[0].observation_id)
        );
        assert!(!kernel.trace(id.as_str()).unwrap().is_empty());
        assert!(
            task.payload_json
                .get("sample")
                .and_then(serde_json::Value::as_object)
                .is_some_and(|sample| !sample.contains_key("next_horizon_index"))
        );
    }
    assert!(!pending_path.exists());
}

#[test]
fn kernel_microstructure_horizons_restart_and_ack_independently_with_exact_rows() {
    let now_ms = 18_000_000;
    let now = Utc.timestamp_millis_opt(now_ms).single().unwrap();
    let mut config = isolated_test_config("microstructure_kernel_delivery");
    config.microstructure_samples.markout_horizons_secs = vec![30, 60, 180, 600];
    config.microstructure_samples.max_markout_lag_ms = 250;
    config.settlement.lanes.microstructure = crate::config::SettlementLaneMode::Kernel;
    let mut collector = microstructure_samples::MicrostructureSampleCollector::new(&config);
    let mut registration_kernel = crate::settlement::SettlementKernel::new(
        crate::settlement::SqliteSettlementStore::open(
            &config.settlement.database_path,
            config.settlement.busy_timeout_ms,
        )
        .unwrap(),
    );
    let mut snapshot = high_confidence_liquidity_snapshot_with_entry_at(100.0);
    snapshot.generated_at = now;
    snapshot.snapshot.liquidity_map.current_price = 100.0;
    let refs = collector.observe_snapshot_with_kernel(&snapshot, &mut registration_kernel);
    let observation_id = refs[0].observation_id.clone();
    drop(registration_kernel);

    for (index, (horizon, price)) in [(30, 101.0), (60, 102.0), (180, 103.0), (600, 104.0)]
        .into_iter()
        .enumerate()
    {
        let actual_ts_ms = now_ms + horizon * 1_000;
        let mut restarted_kernel = crate::settlement::SettlementKernel::new(
            crate::settlement::SqliteSettlementStore::open(
                &config.settlement.database_path,
                config.settlement.busy_timeout_ms,
            )
            .unwrap(),
        );
        restarted_kernel
            .observe_trades([crate::settlement::SettlementTrade {
                aggregate_trade_id: index as i64 + 1,
                event_ts_ms: actual_ts_ms,
                price,
                source: "AggTradeLast".into(),
                aggressive_buy: None,
            }])
            .unwrap();

        let mut registry = crate::settlement::AdapterRegistry::new();
        registry
            .register(Box::new(
                super::super::microstructure_settlement::MicrostructureSettlementAdapter::new(
                    &config,
                    crate::config::SettlementLaneMode::Kernel,
                ),
            ))
            .unwrap();
        let mut dispatcher = crate::settlement::SettlementDispatcher::new(
            crate::settlement::SqliteSettlementStore::open(
                &config.settlement.database_path,
                config.settlement.busy_timeout_ms,
            )
            .unwrap(),
            registry,
            1,
            10,
        );
        let report = dispatcher.dispatch_due_report(actual_ts_ms).unwrap();
        assert_eq!(report.acknowledged_results.len(), 1);
        assert_eq!(
            report.acknowledged_results[0].settlement_id,
            crate::settlement::SettlementId::new(
                crate::config::SettlementLane::Microstructure,
                format!("{observation_id}:{horizon}"),
            )
            .unwrap()
        );
    }

    let contents = std::fs::read_to_string(&config.alert.microstructure_markouts_csv_path).unwrap();
    assert_eq!(contents.lines().count(), 5);
    assert!(contents.contains(",30,PathSignal,false,600,100.00,101.00,100.0000,"));
    assert!(contents.contains(",60,PathSignal,false,600,100.00,102.00,200.0000,"));
    assert!(contents.contains(",180,PathSignal,false,600,100.00,103.00,300.0000,"));
    assert!(contents.contains(",600,SettlementSignal,true,600,100.00,104.00,400.0000,"));
}

#[test]
fn late_kernel_microstructure_horizon_is_acked_without_markout_row() {
    let now_ms = 18_000_000;
    let mut config = isolated_test_config("microstructure_kernel_late");
    config.microstructure_samples.markout_horizons_secs = vec![30];
    config.microstructure_samples.max_markout_lag_ms = 100;
    config.settlement.lanes.microstructure = crate::config::SettlementLaneMode::Kernel;
    let mut collector = microstructure_samples::MicrostructureSampleCollector::new(&config);
    let mut kernel = crate::settlement::SettlementKernel::new(
        crate::settlement::SqliteSettlementStore::open(
            &config.settlement.database_path,
            config.settlement.busy_timeout_ms,
        )
        .unwrap(),
    );
    let mut snapshot = high_confidence_liquidity_snapshot_with_entry_at(100.0);
    snapshot.generated_at = Utc.timestamp_millis_opt(now_ms).single().unwrap();
    let refs = collector.observe_snapshot_with_kernel(&snapshot, &mut kernel);
    let late_ts_ms = now_ms + 30_101;
    kernel
        .observe_trades([crate::settlement::SettlementTrade {
            aggregate_trade_id: 1,
            event_ts_ms: late_ts_ms,
            price: 101.0,
            source: "AggTradeLast".into(),
            aggressive_buy: None,
        }])
        .unwrap();

    let mut registry = crate::settlement::AdapterRegistry::new();
    registry
        .register(Box::new(
            super::super::microstructure_settlement::MicrostructureSettlementAdapter::new(
                &config,
                crate::config::SettlementLaneMode::Kernel,
            ),
        ))
        .unwrap();
    let mut dispatcher = crate::settlement::SettlementDispatcher::new(
        crate::settlement::SqliteSettlementStore::open(
            &config.settlement.database_path,
            config.settlement.busy_timeout_ms,
        )
        .unwrap(),
        registry,
        1,
        10,
    );
    let report = dispatcher.dispatch_due_report(late_ts_ms).unwrap();

    assert_eq!(report.acknowledged_results.len(), 1);
    let result: super::super::microstructure_settlement::MicrostructureAdapterResult =
        serde_json::from_value(report.acknowledged_results[0].result_json.clone()).unwrap();
    assert_eq!(result.observation_id, refs[0].observation_id);
    assert!(!result.timely);
    assert_eq!(result.compatibility.outcome, "INVALID_LATE");
    assert!(!std::path::Path::new(&config.alert.microstructure_markouts_csv_path).exists());
    let slo_path = std::path::Path::new(&config.slo.artifacts_dir)
        .join("microstructure_markout_timeliness.jsonl");
    assert!(slo_path.exists());
}

#[test]
fn microstructure_sample_collector_writes_event_rows_between_periodic_ticks() {
    let now = Utc.timestamp_millis_opt(18_000_000).single().unwrap();
    let path = std::env::temp_dir().join(format!(
        "microstructure_event_samples_{}_{}.csv",
        std::process::id(),
        now.timestamp_millis()
    ));
    let _ = std::fs::remove_file(&path);
    let mut config = isolated_test_config("microstructure_events");
    config.alert.microstructure_state_samples_csv_path = path.to_string_lossy().to_string();
    config.microstructure_samples.interval_secs = 5;
    let mut collector = microstructure_samples::MicrostructureSampleCollector::new(&config);
    let mut snapshot = high_confidence_liquidity_snapshot_with_entry_at(64_000.0);

    snapshot.generated_at = now;
    collector.observe_snapshot(&snapshot);
    snapshot.generated_at = now + chrono::Duration::seconds(1);
    snapshot
        .snapshot
        .liquidity_map
        .monitor
        .as_mut()
        .expect("map monitor")
        .depth_pressure = DepthPressure::BuyStrengthening;
    snapshot
        .snapshot
        .monitor
        .as_mut()
        .expect("payload monitor")
        .depth_pressure = DepthPressure::BuyStrengthening;
    collector.observe_snapshot(&snapshot);

    let contents = std::fs::read_to_string(&path).expect("sample csv");
    let lines = contents.lines().collect::<Vec<_>>();
    assert_eq!(lines.len(), 3);
    assert!(contents.contains(",depth_event,"));
    assert!(contents.contains("depth_pressure_changed:Mixed->BuyStrengthening"));

    let _ = std::fs::remove_file(path);
}

#[test]
fn microstructure_sample_collector_writes_future_markout_rows() {
    let now = Utc.timestamp_millis_opt(18_000_000).single().unwrap();
    let sample_path = std::env::temp_dir().join(format!(
        "microstructure_markout_samples_{}_{}.csv",
        std::process::id(),
        now.timestamp_millis()
    ));
    let markout_path = std::env::temp_dir().join(format!(
        "microstructure_markouts_{}_{}.csv",
        std::process::id(),
        now.timestamp_millis()
    ));
    let _ = std::fs::remove_file(&sample_path);
    let _ = std::fs::remove_file(&markout_path);
    let pending_path = std::path::PathBuf::from(format!("{}.pending.json", markout_path.display()));
    let _ = std::fs::remove_file(&pending_path);
    let mut config = isolated_test_config("microstructure_markouts");
    config.alert.microstructure_state_samples_csv_path = sample_path.to_string_lossy().to_string();
    config.alert.microstructure_markouts_csv_path = markout_path.to_string_lossy().to_string();
    config.microstructure_samples.interval_secs = 60;
    config.microstructure_samples.markout_horizons_secs = vec![30, 600];
    let mut collector = microstructure_samples::MicrostructureSampleCollector::new(&config);
    let mut snapshot = high_confidence_liquidity_snapshot_with_entry_at(100.0);

    snapshot.generated_at = now;
    snapshot.snapshot.liquidity_map.current_price = 100.0;
    collector.observe_snapshot(&snapshot);
    snapshot.generated_at = now + chrono::Duration::seconds(30);
    snapshot.snapshot.liquidity_map.current_price = 101.0;
    collector.observe_snapshot(&snapshot);
    snapshot.generated_at = now + chrono::Duration::seconds(600);
    snapshot.snapshot.liquidity_map.current_price = 102.0;
    collector.observe_snapshot(&snapshot);

    let contents = std::fs::read_to_string(&markout_path).expect("markout csv");
    assert!(contents.contains(
        "sample_id,sample_time,target_markout_time,actual_markout_time,markout_lag_ms,horizon_sec,signal_role,is_settlement_signal,settlement_horizon_sec"
    ));
    for column in [
        "schema_version",
        "run_id",
        "observation_id",
        "event_cluster_id",
        "feature_version",
        "depth_update_id",
        "missing_feeds",
        "vp_10m_poc",
        "vp_10m_position",
        "vp_10m_delta",
        "market_session",
        "volatility_60s_bps",
        "sample_latency_ms",
        "sample_orderbook_age_ms",
        "research_action",
        "research_direction",
        "research_reason",
    ] {
        assert!(
            contents.contains(column),
            "missing markout context {column}"
        );
    }
    assert!(contents.contains(",30,PathSignal,false,600,100.00,101.00,100.0000,"));
    assert!(contents.contains(",600,SettlementSignal,true,600,100.00,102.00,200.0000,"));

    let _ = std::fs::remove_file(sample_path);
    let _ = std::fs::remove_file(markout_path);
    let _ = std::fs::remove_file(pending_path);
}

#[test]
fn microstructure_pending_markouts_survive_collector_restart() {
    let now = Utc.timestamp_millis_opt(18_000_000).single().unwrap();
    let suffix = format!("{}_{}", std::process::id(), now.timestamp_millis());
    let sample_path = std::env::temp_dir().join(format!("markout_restart_samples_{suffix}.csv"));
    let markout_path = std::env::temp_dir().join(format!("markout_restart_{suffix}.csv"));
    let pending_path = std::path::PathBuf::from(format!("{}.pending.json", markout_path.display()));
    for path in [&sample_path, &markout_path, &pending_path] {
        let _ = std::fs::remove_file(path);
    }
    let mut config = isolated_test_config("microstructure_pending");
    config.alert.microstructure_state_samples_csv_path = sample_path.to_string_lossy().to_string();
    config.alert.microstructure_markouts_csv_path = markout_path.to_string_lossy().to_string();
    config.microstructure_samples.interval_secs = 60;
    config.microstructure_samples.markout_horizons_secs = vec![600];
    let mut snapshot = high_confidence_liquidity_snapshot_with_entry_at(100.0);

    {
        let mut collector = microstructure_samples::MicrostructureSampleCollector::new(&config);
        snapshot.generated_at = now;
        snapshot.snapshot.liquidity_map.current_price = 100.0;
        collector.observe_snapshot(&snapshot);
    }
    assert!(pending_path.exists());

    let mut restored = microstructure_samples::MicrostructureSampleCollector::new(&config);
    snapshot.generated_at = now + chrono::Duration::seconds(603);
    snapshot.snapshot.liquidity_map.current_price = 101.0;
    restored.observe_snapshot(&snapshot);

    let contents = std::fs::read_to_string(&markout_path).expect("restored markout csv");
    assert!(contents.contains(",600,SettlementSignal,true,600,"));
    assert!(
        contents.contains(",3000,600,"),
        "markout lag should be 3000ms"
    );

    for path in [sample_path, markout_path, pending_path] {
        let _ = std::fs::remove_file(path);
    }
}

#[test]
fn overdue_microstructure_markout_is_dropped_instead_of_settled() {
    let now = Utc.timestamp_millis_opt(18_000_000).single().unwrap();
    let suffix = format!("{}_{}", std::process::id(), now.timestamp_millis());
    let sample_path = std::env::temp_dir().join(format!("late_sample_{suffix}.csv"));
    let markout_path = std::env::temp_dir().join(format!("late_markout_{suffix}.csv"));
    let pending_path = std::path::PathBuf::from(format!("{}.pending.json", markout_path.display()));
    let slo_dir = std::env::temp_dir().join(format!("late_markout_slo_{suffix}"));
    for path in [&sample_path, &markout_path, &pending_path] {
        let _ = std::fs::remove_file(path);
    }
    let _ = std::fs::remove_dir_all(&slo_dir);

    let mut config = isolated_test_config("late_microstructure_markout");
    config.alert.microstructure_state_samples_csv_path = sample_path.to_string_lossy().to_string();
    config.alert.microstructure_markouts_csv_path = markout_path.to_string_lossy().to_string();
    config.slo.artifacts_dir = slo_dir.to_string_lossy().to_string();
    config.microstructure_samples.interval_secs = 60;
    config.microstructure_samples.markout_horizons_secs = vec![30];
    config.microstructure_samples.max_markout_lag_ms = 5_000;
    let mut collector = microstructure_samples::MicrostructureSampleCollector::new(&config);
    let mut snapshot = high_confidence_liquidity_snapshot_with_entry_at(100.0);

    snapshot.generated_at = now;
    collector.observe_snapshot(&snapshot);
    snapshot.generated_at = now + chrono::Duration::seconds(36);
    snapshot.snapshot.liquidity_map.current_price = 101.0;
    collector.observe_snapshot(&snapshot);

    assert!(
        !markout_path.exists(),
        "late price must not create a settlement"
    );
    assert!(
        !pending_path.exists(),
        "expired pending markout must be removed"
    );
    let observations = crate::slo::load_feed_observations_jsonl(
        &slo_dir.join("microstructure_markout_timeliness.jsonl"),
    )
    .expect("late markout SLO");
    assert_eq!(observations, vec![crate::slo::FeedObservation::dropped(1)]);

    let _ = std::fs::remove_file(sample_path);
    let _ = std::fs::remove_dir_all(slo_dir);
}

#[test]
fn microstructure_write_failure_is_recorded_as_storage_slo() {
    let now = Utc.timestamp_millis_opt(18_000_000).single().unwrap();
    let suffix = format!("{}_{}", std::process::id(), now.timestamp_millis());
    let invalid_sample_path = std::env::temp_dir().join(format!("invalid_sample_dir_{suffix}"));
    let markout_path = std::env::temp_dir().join(format!("write_slo_markout_{suffix}.csv"));
    let slo_dir = std::env::temp_dir().join(format!("write_slo_{suffix}"));
    let _ = std::fs::create_dir_all(&invalid_sample_path);
    let _ = std::fs::remove_dir_all(&slo_dir);
    let mut config = isolated_test_config("microstructure_lineage");
    config.alert.microstructure_state_samples_csv_path =
        invalid_sample_path.to_string_lossy().to_string();
    config.alert.microstructure_markouts_csv_path = markout_path.to_string_lossy().to_string();
    config.slo.artifacts_dir = slo_dir.to_string_lossy().to_string();
    let mut collector = microstructure_samples::MicrostructureSampleCollector::new(&config);
    let mut snapshot = high_confidence_liquidity_snapshot_with_entry_at(100.0);
    snapshot.generated_at = now;

    collector.observe_snapshot(&snapshot);

    let observations =
        crate::slo::load_feed_observations_jsonl(&slo_dir.join("microstructure_storage.jsonl"))
            .expect("microstructure storage slo");
    assert_eq!(observations.len(), 1);
    assert!(observations[0].disconnected);
    assert_eq!(observations[0].dropped_events, 1);

    let _ = std::fs::remove_dir_all(invalid_sample_path);
    let _ = std::fs::remove_dir_all(slo_dir);
    let _ = std::fs::remove_file(markout_path);
}

#[test]
fn failed_markout_write_stays_pending_and_retries_on_next_snapshot() {
    let now = Utc.timestamp_millis_opt(18_000_000).single().unwrap();
    let suffix = format!("{}_{}", std::process::id(), now.timestamp_millis());
    let sample_path = std::env::temp_dir().join(format!("markout_retry_sample_{suffix}.csv"));
    let markout_path = std::env::temp_dir().join(format!("markout_retry_target_{suffix}"));
    let pending_path = std::path::PathBuf::from(format!("{}.pending.json", markout_path.display()));
    let slo_dir = std::env::temp_dir().join(format!("markout_retry_slo_{suffix}"));
    let _ = std::fs::remove_file(&sample_path);
    let _ = std::fs::remove_file(&pending_path);
    let _ = std::fs::remove_dir_all(&markout_path);
    let _ = std::fs::remove_dir_all(&slo_dir);

    let mut config = isolated_test_config("microstructure_depth_behavior");
    config.alert.microstructure_state_samples_csv_path = sample_path.to_string_lossy().to_string();
    config.alert.microstructure_markouts_csv_path = markout_path.to_string_lossy().to_string();
    config.slo.artifacts_dir = slo_dir.to_string_lossy().to_string();
    config.microstructure_samples.interval_secs = 60;
    config.microstructure_samples.markout_horizons_secs = vec![30];
    let mut collector = microstructure_samples::MicrostructureSampleCollector::new(&config);
    let mut snapshot = high_confidence_liquidity_snapshot_with_entry_at(100.0);

    snapshot.generated_at = now;
    collector.observe_snapshot(&snapshot);
    std::fs::create_dir_all(&markout_path).expect("create failing markout target");
    snapshot.generated_at = now + chrono::Duration::seconds(30);
    snapshot.snapshot.liquidity_map.current_price = 101.0;
    collector.observe_snapshot(&snapshot);
    std::fs::remove_dir_all(&markout_path).expect("remove failing markout target");
    snapshot.generated_at = now + chrono::Duration::seconds(31);
    snapshot.snapshot.liquidity_map.current_price = 102.0;
    collector.observe_snapshot(&snapshot);

    let contents = std::fs::read_to_string(&markout_path).expect("retried markout csv");
    assert!(
        contents.contains(",1000,30,"),
        "retry should record one-second lag"
    );
    let observations =
        crate::slo::load_feed_observations_jsonl(&slo_dir.join("microstructure_storage.jsonl"))
            .expect("markout failure slo");
    assert_eq!(observations.len(), 1);

    let _ = std::fs::remove_file(sample_path);
    let _ = std::fs::remove_file(markout_path);
    let _ = std::fs::remove_file(pending_path);
    let _ = std::fs::remove_dir_all(slo_dir);
}

#[test]
fn microstructure_markout_writer_rotates_legacy_schema_before_new_role_columns() {
    let now = Utc.timestamp_millis_opt(18_000_000).single().unwrap();
    let sample_path = std::env::temp_dir().join(format!(
        "microstructure_legacy_markout_samples_{}_{}.csv",
        std::process::id(),
        now.timestamp_millis()
    ));
    let markout_path = std::env::temp_dir().join(format!(
        "microstructure_legacy_markouts_{}_{}.csv",
        std::process::id(),
        now.timestamp_millis()
    ));
    let legacy_path =
        std::path::PathBuf::from(format!("{}.legacy", markout_path.to_string_lossy()));
    let _ = std::fs::remove_file(&sample_path);
    let _ = std::fs::remove_file(&markout_path);
    let _ = std::fs::remove_file(&legacy_path);
    std::fs::write(
        &markout_path,
        "sample_id,sample_time,markout_time,horizon_sec,price,future_price\nlegacy\n",
    )
    .expect("write legacy markout csv");

    let mut config = isolated_test_config("microstructure_recovery");
    config.alert.microstructure_state_samples_csv_path = sample_path.to_string_lossy().to_string();
    config.alert.microstructure_markouts_csv_path = markout_path.to_string_lossy().to_string();
    config.microstructure_samples.interval_secs = 60;
    config.microstructure_samples.markout_horizons_secs = vec![600];
    let mut collector = microstructure_samples::MicrostructureSampleCollector::new(&config);
    let mut snapshot = high_confidence_liquidity_snapshot_with_entry_at(100.0);

    snapshot.generated_at = now;
    snapshot.snapshot.liquidity_map.current_price = 100.0;
    collector.observe_snapshot(&snapshot);
    snapshot.generated_at = now + chrono::Duration::seconds(600);
    snapshot.snapshot.liquidity_map.current_price = 101.0;
    collector.observe_snapshot(&snapshot);

    let contents = std::fs::read_to_string(&markout_path).expect("new markout csv");
    let archived = std::fs::read_to_string(&legacy_path).expect("legacy markout csv");
    assert!(contents.contains("signal_role,is_settlement_signal,settlement_horizon_sec"));
    assert!(contents.contains(",600,SettlementSignal,true,600,100.00,101.00,100.0000,"));
    assert!(archived.contains("legacy"));

    let _ = std::fs::remove_file(sample_path);
    let _ = std::fs::remove_file(markout_path);
    let _ = std::fs::remove_file(legacy_path);
}
