use super::helpers::*;

#[test]
fn microstructure_sample_collector_writes_periodic_rows_in_five_hour_cycles() {
    let now = Utc.timestamp_millis_opt(18_000_000).single().unwrap();
    let path = std::env::temp_dir().join(format!(
        "microstructure_samples_{}_{}.csv",
        std::process::id(),
        now.timestamp_millis()
    ));
    let _ = std::fs::remove_file(&path);
    let mut config = Config::default();
    config.alert.microstructure_state_samples_csv_path = path.to_string_lossy().to_string();
    config.microstructure_samples.interval_secs = 5;
    config.microstructure_samples.cycle_hours = 5;
    let mut collector = microstructure_samples::MicrostructureSampleCollector::new(&config);
    let mut snapshot = high_confidence_liquidity_snapshot_with_entry_at(64_000.0);

    snapshot.generated_at = now;
    collector.observe_snapshot(&snapshot);
    snapshot.generated_at = now + chrono::Duration::seconds(4);
    collector.observe_snapshot(&snapshot);
    snapshot.generated_at = now + chrono::Duration::seconds(5);
    collector.observe_snapshot(&snapshot);

    let contents = std::fs::read_to_string(&path).expect("sample csv");
    let lines = contents.lines().collect::<Vec<_>>();
    assert_eq!(lines.len(), 3);
    assert!(lines[0].contains("cycle_id"));
    assert!(lines[0].contains("sample_type"));
    assert!(contents.contains(",periodic,"));
    assert!(contents.contains("19700101T050000Z"));

    let _ = std::fs::remove_file(path);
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
    let mut config = Config::default();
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
    let mut config = Config::default();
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
        "sample_id,sample_time,markout_time,horizon_sec,signal_role,is_settlement_signal,settlement_horizon_sec"
    ));
    assert!(contents.contains(",30,PathSignal,false,600,100.00,101.00,100.0000,"));
    assert!(contents.contains(",600,SettlementSignal,true,600,100.00,102.00,200.0000,"));

    let _ = std::fs::remove_file(sample_path);
    let _ = std::fs::remove_file(markout_path);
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

    let mut config = Config::default();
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
