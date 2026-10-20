use std::time::Duration;

use chrono::Utc;
use trading_core::liquidity_wall_v2::LiquidityApiSnapshotV2;
use trading_infra::{
    observability::{
        ObservabilityQuery, ObservabilitySettings, ProcessIdentity,
        compute::{ComputeObserver, ComputeOperation},
        init_observability, read_events,
    },
    orderbook::{DepthSnapshot, OrderBook, OrderBookLevel},
};
use trading_runtime::{
    liquidity_compute_observability::{
        LiquidityComputeObservers, engine_snapshot_operation, engine_snapshot_output,
        wall_snapshot_operation, wall_snapshot_output,
    },
    liquidity_engine_snapshot::{LiquiditySnapshotPolicy, build_engine_snapshot_with_policy},
    liquidity_engine_state::{LiquidityEngineState, LiquidityEngineStatePolicy},
    liquidity_levels::LiquidityLevelPolicy,
    liquidity_monitor::LiquidityMonitorPolicy,
};

#[test]
fn liquidity_compute_observability_reconstructs_jsonl_chain_without_market_payloads() {
    let directory = std::env::temp_dir().join(format!(
        "liquidity-compute-observability-{}-{}",
        std::process::id(),
        Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    let _ = std::fs::remove_dir_all(&directory);
    let identity = ProcessIdentity::with_ids("liquidity-test", "session-compute", "run-compute");
    let guard = init_observability(
        ObservabilitySettings {
            directory: directory.clone(),
            debug_sample_interval: Duration::ZERO,
            terminal_enabled: false,
            ..ObservabilitySettings::default()
        },
        identity.clone(),
    )
    .expect("observability starts");
    let observers = LiquidityComputeObservers::new(identity.clone(), "test-v1");
    let mut state = state_with_depth();
    let policy = snapshot_policy();

    let engine_operation = observers
        .engine_snapshot()
        .begin(engine_snapshot_operation("BTCUSDT", &state));
    let engine_snapshot = build_engine_snapshot_with_policy(&policy, 1_000, &mut state);
    engine_operation.complete(engine_snapshot_output(&engine_snapshot));

    let now_ms = Utc::now().timestamp_millis();
    let wall_operation = observers
        .wall_snapshot()
        .begin(wall_snapshot_operation("BTCUSDT", now_ms, &state));
    let wall_snapshot = unready_wall_snapshot(now_ms);
    wall_operation.complete(wall_snapshot_output(&wall_snapshot));

    let rejector = ComputeObserver::new(identity, "quality-gate-test", "test-v1");
    rejector
        .begin(ComputeOperation::new("test.quality_gate").with_symbol("BTCUSDT"))
        .reject("TEST_INPUT_STALE", "test input rejected");
    drop(rejector);
    drop(observers);
    drop(guard);

    let events = read_events(&directory).expect("JSONL events readable");
    assert_compute_pair(
        &events,
        "liquidity-engine-snapshot",
        "liquidity.engine_snapshot",
    );
    assert_compute_pair(
        &events,
        "liquidity-wall-v2-snapshot",
        "liquidity.wall_v2_snapshot",
    );

    let engine_started = events
        .iter()
        .find(|event| {
            event.module == "liquidity-engine-snapshot" && event.event_code == "compute.started"
        })
        .expect("engine start");
    assert_eq!(engine_started.session_id, "session-compute");
    assert_eq!(engine_started.run_id, "run-compute");
    assert_eq!(engine_started.symbol.as_deref(), Some("BTCUSDT"));
    let depth = engine_started.fields["inputs"]
        .as_array()
        .expect("inputs")
        .iter()
        .find(|input| input["source"] == "depth")
        .expect("depth input");
    assert!(depth["age_ms"].as_u64().is_some());
    assert_eq!(depth["complete"], true);

    let engine_completed = events
        .iter()
        .find(|event| {
            event.module == "liquidity-engine-snapshot" && event.event_code == "compute.completed"
        })
        .expect("engine completion");
    assert!(engine_completed.fields["latency_ms"].as_u64().is_some());
    assert_eq!(
        engine_completed.protocol_version.as_deref(),
        Some("liquidity_api_snapshot.v1")
    );
    assert!(
        engine_completed
            .event_id
            .as_deref()
            .is_some_and(|value| value.starts_with("liquidity:"))
    );

    let wall_completed = events
        .iter()
        .find(|event| {
            event.module == "liquidity-wall-v2-snapshot" && event.event_code == "compute.completed"
        })
        .expect("wall completion");
    assert_eq!(wall_completed.fields["quality"]["warmed_up"], false);
    assert!(!events.iter().any(|event| {
        event.module == "liquidity-wall-v2-snapshot" && event.event_code == "compute.rejected"
    }));

    let rejected = ObservabilityQuery {
        module: Some("quality-gate-test".to_owned()),
        event_code: Some("compute.rejected".to_owned()),
        ..ObservabilityQuery::default()
    }
    .apply(events.clone());
    assert_eq!(rejected.len(), 1);
    assert_eq!(rejected[0].fields["rejection_reason"], "TEST_INPUT_STALE");

    let serialized = serde_json::to_string(&events).expect("events serialize");
    for forbidden in [
        "bid_price",
        "ask_price",
        "recent_agg_trades",
        "bid_segments",
        "ask_segments",
        "vacuum_regions",
        "feature_vector",
    ] {
        assert!(
            !serialized.contains(forbidden),
            "observability leaked {forbidden}"
        );
    }

    std::fs::remove_dir_all(directory).expect("test directory removed");
}

fn assert_compute_pair(
    events: &[trading_infra::observability::ObservabilityEvent],
    module: &str,
    phase: &str,
) {
    let started_index = events
        .iter()
        .position(|event| event.module == module && event.event_code == "compute.started")
        .expect("start event");
    let completed_index = events
        .iter()
        .position(|event| event.module == module && event.event_code == "compute.completed")
        .expect("completion event");
    assert!(started_index < completed_index);
    assert_eq!(events[started_index].fields["phase"], phase);
    assert_eq!(
        events[started_index].fields["operation_id"],
        events[completed_index].fields["operation_id"]
    );
}

fn state_with_depth() -> LiquidityEngineState {
    let mut state = LiquidityEngineState::new(
        &LiquidityEngineStatePolicy {
            futures_1m_capacity: 32,
            depth_behavior_window_secs: vec![10, 30],
        },
        None,
    );
    state.orderbook = Some(OrderBook::from_snapshot(DepthSnapshot {
        last_update_id: 42,
        bids: vec![OrderBookLevel {
            price: 99_999.0,
            quantity: 1.0,
        }],
        asks: vec![OrderBookLevel {
            price: 100_001.0,
            quantity: 1.0,
        }],
    }));
    state.needs_orderbook_resync = false;
    state
}

fn snapshot_policy() -> LiquiditySnapshotPolicy {
    LiquiditySnapshotPolicy {
        symbol: "BTCUSDT".to_owned(),
        levels: LiquidityLevelPolicy {
            range_window_1m: 60,
            swing_left_right: 2,
            equal_level_tolerance_bps: 2.0,
            wall_search_bps: 25.0,
            top_n_levels: 10,
            profile_top_n: 10,
        },
        monitor: LiquidityMonitorPolicy {
            agg_trade_idle_timeout_ms: 30_000,
        },
        max_signal_latency_ms: 1_000,
        max_orderbook_age_ms: 1_000,
        open_interest_stale_after_secs: 60,
    }
}

fn unready_wall_snapshot(now_ms: i64) -> LiquidityApiSnapshotV2 {
    LiquidityApiSnapshotV2 {
        trade_input: None,
        aggregate_depth: None,
        adaptive_depth: None,
        near_book: None,
        schema_version: "liquidity_api_snapshot.v2".to_owned(),
        generated_at: chrono::DateTime::from_timestamp_millis(now_ms).unwrap_or_else(Utc::now),
        symbol: "BTCUSDT".to_owned(),
        run_id: "wall-test".to_owned(),
        config_hash: "sha256:test".to_owned(),
        warmed_up: false,
        trustworthy_bid_coverage_bps: 0.0,
        trustworthy_ask_coverage_bps: 0.0,
        topology_observed_at: None,
        depth_sequence_continuous: false,
        depth_age_ms: None,
        book_ticker_age_ms: None,
        agg_trade_age_ms: None,
        pending_attributions: 0,
        persistence_paused_low_disk: false,
        persistence_available_bytes: None,
        persistence_last_error: None,
        persistence_worker_running: false,
        persistence_topology_rows_rejected: 0,
        persistence_topology_logical_bytes: 0,
        persistence_topology_compressed_bytes: 0,
        persistence_topology_compression_ratio: None,
        persistence_topology_projected_bytes_per_day: None,
        bid_segments: Vec::new(),
        ask_segments: Vec::new(),
        vacuum_regions: Vec::new(),
        walls: Vec::new(),
    }
}
