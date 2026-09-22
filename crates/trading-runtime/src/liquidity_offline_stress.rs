//! Opt-in, network-free pressure tests. No production paths or artifacts touched.
use std::{hint::black_box, io::Write, time::Instant};

use chrono::{Duration, Utc};
use serde_json::{Value, json};
use trading_core::market_data::Candle;
use trading_infra::{
    binance_ws::{AggTradeEvent, BookTickerEvent},
    orderbook::{DepthSnapshot, DepthUpdate, OrderBook, OrderBookLevel},
};

use crate::{
    liquidity_engine_snapshot::{
        LiquiditySnapshotPolicy, build_engine_snapshot_with_policy,
        build_latency_snapshot_with_policy,
    },
    liquidity_engine_state::{LiquidityEngineState, LiquidityEngineStatePolicy},
    liquidity_ingest::agg_trade_sample_from_event,
    liquidity_levels::LiquidityLevelPolicy,
    liquidity_monitor::LiquidityMonitorPolicy,
    liquidity_processing_timing::ProcessingStarted,
};

pub(crate) fn distribution(mut nanos: Vec<u64>) -> Value {
    assert!(!nanos.is_empty());
    nanos.sort_unstable();
    let percentile =
        |p: usize| nanos[((nanos.len() * p).div_ceil(100)).saturating_sub(1)] as f64 / 1000.0;
    json!({"samples": nanos.len(), "p50_us": percentile(50), "p95_us": percentile(95), "p99_us": percentile(99), "max_us": *nanos.last().unwrap() as f64 / 1000.0})
}

pub(crate) fn report(name: &str, fields: Value) {
    writeln!(
        std::io::stdout(),
        "OFFLINE_STRESS {}",
        json!({"scenario": name, "metrics": fields})
    )
    .unwrap();
}

/// Test-only Darwin diagnostic. ABI/clock ID match the installed libc bindings.
/// CPU versus wall time distinguishes execution from off-CPU time, not lock
/// waiting versus scheduler preemption. No production dependency is introduced.
#[cfg(all(target_os = "macos", target_pointer_width = "64"))]
pub(crate) fn thread_cpu_ns() -> Option<u64> {
    #[repr(C)]
    struct Timespec {
        seconds: i64,
        nanos: i64,
    }
    unsafe extern "C" {
        fn clock_gettime(clock: u32, value: *mut Timespec) -> i32;
    }
    let mut value = Timespec {
        seconds: 0,
        nanos: 0,
    };
    // SAFETY: correct Darwin timespec layout, writable stack storage, no alias.
    let result = unsafe { clock_gettime(16, &mut value) };
    if result != 0 || value.seconds < 0 || value.nanos < 0 {
        return None;
    }
    (value.seconds as u64)
        .checked_mul(1_000_000_000)?
        .checked_add(value.nanos as u64)
}

#[cfg(not(all(target_os = "macos", target_pointer_width = "64")))]
pub(crate) fn thread_cpu_ns() -> Option<u64> {
    None
}

#[test]
#[ignore = "opt-in offline release pressure test; initializes test-process tracing"]
fn offline_stress_observability_jsonl_burst() {
    use std::{thread, time::Duration as StdDuration};
    use trading_infra::observability::{
        ModuleContext, ModuleDescriptor, ModuleKind, ObservabilityLayer, ObservabilitySettings,
        ProcessIdentity, init_observability, read_events,
    };
    let root = std::env::temp_dir().join(format!(
        "trace-pressure-{}-{}",
        std::process::id(),
        Utc::now().timestamp_nanos_opt().unwrap()
    ));
    let identity =
        ProcessIdentity::with_ids("offline-pressure", "offline-pressure", "offline-pressure");
    let guard = init_observability(
        ObservabilitySettings {
            directory: root.clone(),
            queue_capacity: 256,
            terminal_enabled: false,
            minimum_free_bytes: 0,
            ..Default::default()
        },
        identity.clone(),
    )
    .unwrap();
    let context = ModuleContext::new(
        identity,
        ModuleDescriptor::new(
            "offline-timing-writer",
            ObservabilityLayer::Compute,
            "1",
            ModuleKind::Calculator,
        ),
    );
    let mut accepted = 0;
    let mut nanos = Vec::new();
    let started = Instant::now();
    for id in 0..50_000 {
        let mut event = context.event(
            tracing::Level::DEBUG,
            "offline.timing",
            "timing summary pressure",
        );
        event.event_id = Some(id.to_string());
        event.fields.insert("feed_timing".into(), json!({"schema_version": "feed_timing.v2", "event_age_ms": id, "queue_delay_ms": 5, "processing_latency_us": 2000, "engine_latency_ms": 7}));
        let at = Instant::now();
        accepted += usize::from(guard.record(event).is_ok());
        nanos.push(at.elapsed().as_nanos() as u64);
    }
    let offer_elapsed = started.elapsed().as_secs_f64();
    let drained = Instant::now();
    while guard.health_snapshot().queued_events != 0 {
        assert!(drained.elapsed() < StdDuration::from_secs(3));
        thread::sleep(StdDuration::from_millis(1));
    }
    let health = guard.health_snapshot();
    assert!(health.writer_healthy);
    assert!(health.last_error.is_none());
    assert_eq!(health.dropped_debug_trace, 50_000 - accepted as u64);
    assert_eq!(health.dropped_critical, 0);
    drop(guard);
    let events = read_events(&root).unwrap();
    assert_eq!(events.len(), accepted);
    for event in &events {
        assert_eq!(event.schema, "observability_event.v1");
        assert_eq!(
            event.fields["feed_timing"]["schema_version"],
            "feed_timing.v2"
        );
        assert_eq!(event.fields["feed_timing"]["engine_latency_ms"], 7);
        assert_eq!(event.fields["feed_timing"]["processing_latency_us"], 2000);
    }
    let gzip_files = std::fs::read_dir(&root)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "gz"))
        .count();
    assert!(gzip_files >= 1);
    report(
        "trace_jsonl_burst",
        json!({"queue_capacity": 256, "offered_debug_events": 50_000, "accepted_and_read_back": accepted, "dropped_debug_counted": health.dropped_debug_trace, "dropped_critical": health.dropped_critical, "offer_elapsed_s": offer_elapsed, "record": distribution(nanos), "gzip_files_validated": gzip_files, "drain_and_read_s": drained.elapsed().as_secs_f64(), "timing_fields_preserved": true, "terminal_enabled": false}),
    );
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
#[ignore = "opt-in offline release pressure test"]
fn offline_stress_three_feeds_snapshot_and_json() {
    let policy = LiquiditySnapshotPolicy {
        symbol: "BTCUSDT".into(),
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
        max_signal_latency_ms: 2000,
        max_orderbook_age_ms: 2000,
        open_interest_stale_after_secs: 60,
    };
    let mut state = LiquidityEngineState::new(
        &LiquidityEngineStatePolicy {
            futures_1m_capacity: 120,
            depth_behavior_window_secs: vec![1, 5, 10],
        },
        None,
    );
    let minute = Utc::now().timestamp_millis().div_euclid(60_000) * 60_000;
    for i in 0..120 {
        let close_time = minute - (120 - i) * 60_000 - 1;
        state.futures_1m.push(Candle {
            open_time: close_time - 59_999,
            close_time,
            open: 60_000.0,
            high: 60_010.0,
            low: 59_990.0,
            close: 60_000.0 + (i % 5) as f64,
            volume: 1.0,
            is_closed: true,
        });
    }
    let levels = |sign: f64| {
        (1..=1000)
            .map(|i| OrderBookLevel {
                price: 60_000.0 + sign * i as f64,
                quantity: 1.0 + (i % 10) as f64,
            })
            .collect()
    };
    state.orderbook = Some(OrderBook::from_snapshot(DepthSnapshot {
        last_update_id: 1,
        bids: levels(-1.0),
        asks: levels(1.0),
    }));
    let mut ingest_ns = Vec::new();
    let mut snapshot_ns = Vec::new();
    let mut json_ns = Vec::new();
    let mut exported_bytes = 0;
    let started = Instant::now();
    for id in 1..=30_000_u64 {
        let stage = Instant::now();
        let received = Utc::now();
        let event_ms = received.timestamp_millis() - 13;
        let wire = format!(
            r#"{{"a":{id},"f":{id},"l":{id},"E":{event_ms},"s":"BTCUSDT","p":"60000.5","q":"0.001","m":false,"T":{event_ms}}}"#
        );
        let mut event: AggTradeEvent = serde_json::from_str(&wire).unwrap();
        event.local_received_at = received;
        let timing = ProcessingStarted::new(id, received);
        let sample = agg_trade_sample_from_event(&event).unwrap();
        state.realized_volatility.observe(sample.ts, sample.price);
        state.minute_volume_buckets.push(sample.clone());
        state.trade_buffer.push(sample);
        state.processing_timings.agg_trade = Some(timing.finish());
        let timing = ProcessingStarted::new(id, received);
        assert!(state.orderbook.as_mut().unwrap().apply_update(DepthUpdate {
            event_time: event_ms,
            transaction_time: Some(event_ms),
            local_received_at: received,
            first_update_id: id,
            final_update_id: id,
            previous_final_update_id: (id > 1).then_some(id - 1),
            bids: vec![OrderBookLevel {
                price: 59_999.0,
                quantity: (id % 10 + 1) as f64
            }],
            asks: vec![OrderBookLevel {
                price: 60_001.0,
                quantity: 1.0
            }],
        }));
        state.processing_timings.depth = Some(timing.finish());
        let timing = ProcessingStarted::new(id, received);
        state.latest_book_ticker = Some(BookTickerEvent {
            event_time: event_ms,
            transaction_time: event_ms,
            update_id: id,
            symbol: "BTCUSDT".into(),
            bid_price: "59999".into(),
            bid_qty: "1".into(),
            ask_price: "60001".into(),
            ask_qty: "1".into(),
            local_received_at: received,
        });
        state.processing_timings.book_ticker = Some(timing.finish());
        ingest_ns.push(stage.elapsed().as_nanos() as u64);
        if id % 100 == 0 {
            let stage = Instant::now();
            let snapshot = build_engine_snapshot_with_policy(&policy, 250, &mut state);
            snapshot_ns.push(stage.elapsed().as_nanos() as u64);
            assert!(snapshot.latency.is_execution_grade);
            for feed in [
                &snapshot.latency.depth,
                &snapshot.latency.agg_trade,
                &snapshot.latency.book_ticker,
            ]
            .into_iter()
            .flatten()
            {
                let measured = feed.timing_v2.as_ref().unwrap();
                assert!(measured.queue_delay_ms.is_some());
                assert!(measured.processing_latency_us.is_some());
                assert!(measured.processing_completed_at.is_some());
            }
            let stage = Instant::now();
            let bytes = serde_json::to_vec(&snapshot.to_api_snapshot()).unwrap();
            exported_bytes += bytes.len();
            black_box(bytes);
            json_ns.push(stage.elapsed().as_nanos() as u64);
        }
    }
    let now = Utc::now();
    let latency = |clock| {
        build_latency_snapshot_with_policy(
            &policy,
            state.orderbook.as_ref(),
            state.trade_buffer.last(),
            state.latest_book_ticker.as_ref(),
            clock,
            clock,
        )
    };
    let mut before = latency(now);
    let mut after = latency(now + Duration::seconds(30));
    for metrics in [&mut before, &mut after] {
        state
            .processing_timings
            .apply_to(metrics, [Some(30_000); 3]);
    }
    assert_eq!(before.max_total_latency_ms, after.max_total_latency_ms);
    assert_eq!(
        before.agg_trade.as_ref().unwrap().engine_latency_ms,
        after.agg_trade.as_ref().unwrap().engine_latency_ms
    );
    assert_eq!(
        after.max_event_age_ms().unwrap() - before.max_event_age_ms().unwrap(),
        30_000
    );
    assert!(!after.is_execution_grade);
    report(
        "three_feeds_snapshot_json",
        json!({"trade_events": 30_000, "depth_events": 30_000, "book_ticker_events": 30_000, "snapshot_count": snapshot_ns.len(), "book_levels_per_side": 1000, "trade_buffer_final": state.trade_buffer.len(), "exported_bytes": exported_bytes, "elapsed_s": started.elapsed().as_secs_f64(), "ingest_three_feeds": distribution(ingest_ns), "snapshot": distribution(snapshot_ns), "json": distribution(json_ns), "quiet_age_increase_ms": 30_000, "quiet_measured_latency_unchanged": true, "wall_v2_enabled": false}),
    );
}
