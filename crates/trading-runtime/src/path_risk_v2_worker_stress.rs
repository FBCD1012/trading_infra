//! Pressure only: uses production queue/recorder, never live feeds.
use super::*;
use crate::liquidity_offline_stress::{distribution, report, thread_cpu_ns};
use chrono::{TimeZone, Utc};
use serde_json::json;

fn context() -> ModuleContext {
    ModuleContext::new(
        ProcessIdentity::with_ids("offline-stress", "offline-stress", "offline-stress"),
        ModuleDescriptor::new(
            "offline-research-worker",
            ObservabilityLayer::Research,
            "1",
            ModuleKind::ResearchTask,
        ),
    )
}

#[test]
#[ignore = "opt-in offline release pressure test"]
fn offline_stress_stalled_writer_full_production_queue() {
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let (finish_tx, finish_rx) = mpsc::channel();
    let worker = OrderedWorker::spawn(
        4096,
        context(),
        || Ok(()),
        move |_, _: u64| {
            entered_tx.send(()).unwrap();
            release_rx.recv().unwrap();
            Ok(())
        },
        move |_, failed| {
            finish_tx.send(failed).unwrap();
            Ok(())
        },
    )
    .unwrap();
    assert!(worker.try_enqueue(0));
    entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    let (result_tx, result_rx) = mpsc::channel();
    let producer = thread::spawn(move || {
        let started = Instant::now();
        let mut accepted = 0;
        let mut enqueue_ns = Vec::new();
        for id in 1..=100_000 {
            let at = Instant::now();
            accepted += usize::from(worker.try_enqueue(id));
            enqueue_ns.push(at.elapsed().as_nanos() as u64);
        }
        result_tx
            .send((
                accepted,
                enqueue_ns,
                started.elapsed().as_secs_f64(),
                worker.health.queued.load(Ordering::Acquire),
                worker.health.dropped.load(Ordering::Acquire),
            ))
            .unwrap();
        worker.shutdown()
    });
    let result = result_rx.recv_timeout(Duration::from_secs(2));
    let stalled_ms = 200;
    thread::sleep(Duration::from_millis(stalled_ms));
    let _ = release_tx.send(());
    // Producer return is required before the blocked writer is released.
    producer.join().unwrap().unwrap();
    let (accepted, nanos, elapsed, queued, dropped) =
        result.expect("producer blocked on full queue");
    assert_eq!(accepted, 4096);
    assert_eq!(queued, 4096);
    assert_eq!(dropped, 1);
    assert!(finish_rx.recv_timeout(Duration::from_secs(2)).unwrap());
    report(
        "stalled_writer_full_queue",
        json!({"capacity": 4096, "offered_after_stall": 100_000, "accepted_after_stall": accepted, "rejected_after_stall": 100_000 - accepted, "overflow_transitions": dropped, "producer_elapsed_s": elapsed, "writer_held_at_least_ms": stalled_ms, "producer_returned_before_release": true, "enqueue_or_disabled_fast_path": distribution(nanos), "finalizer_received_failed": true}),
    );
}

#[test]
#[ignore = "opt-in offline release pressure test"]
fn offline_stress_real_recorder_sustained_and_drain() {
    let batches = std::env::var("TRADING_OFFLINE_STRESS_BATCHES")
        .ok()
        .map(|value| value.parse::<u64>().expect("invalid pressure batch count"))
        .unwrap_or(600);
    assert!((600..=6000).contains(&batches));
    let root = std::env::temp_dir().join(format!(
        "path-pressure-{}-{}",
        std::process::id(),
        Utc::now().timestamp_nanos_opt().unwrap()
    ));
    let mut worker = PathRiskV2Worker::start(
        PathRiskV2FeatureTapeConfig {
            feature_path: root.join("features.csv"),
            state_path: root.join("state.json"),
            settlement_path: root.join("settlements.csv"),
            max_observation_age_ms: 2000,
            settlement_grace_ms: 5000,
        },
        "BTCUSDT",
    )
    .unwrap();
    let health = Arc::clone(&worker.worker.health);
    let ready = Instant::now();
    while !health.running.load(Ordering::Acquire) {
        assert!(!health.failed.load(Ordering::Acquire));
        assert!(ready.elapsed() < Duration::from_secs(2));
        thread::sleep(Duration::from_millis(1));
    }
    let mut candles = Vec::new();
    for i in 0..120 {
        let close_time = 1_140_000 - (120 - i) * 60_000;
        let close = 60_000.0 + (i % 7) as f64;
        candles.push(Candle {
            open_time: close_time - 59_999,
            close_time,
            open: close,
            high: close,
            low: close,
            close,
            volume: 1.0,
            is_closed: true,
        });
    }
    let mut trades = std::collections::VecDeque::new();
    let mut nanos = Vec::new();
    let mut long_calls = Vec::new();
    let mut max_call = json!(null);
    let mut max_wall_ns = 0;
    let mut maximum_queue = 0;
    let mut commands = 0;
    let started = Instant::now();
    for batch in 0..batches {
        for offset in 1..=100 {
            let id = batch * 100 + offset;
            let ms = 1_140_000 + id as i64 * 100;
            let ts = Utc.timestamp_millis_opt(ms).single().unwrap();
            let price = 60_000.0 + (id % 17) as f64;
            let sample = AggTradeSample {
                aggregate_trade_id: Some(id),
                first_trade_id: Some(id),
                last_trade_id: Some(id),
                ts,
                price,
                quantity: 0.001,
                aggressive_buy: id % 2 == 0,
                exchange_event_time: Some(ts),
                transaction_time: Some(ts),
                local_received_at: ts,
                committed_frame: None,
            };
            let cpu_before = thread_cpu_ns();
            let at = Instant::now();
            worker.try_observe_trade(&sample);
            let wall_ns = at.elapsed().as_nanos() as u64;
            let cpu_ns = thread_cpu_ns()
                .zip(cpu_before)
                .and_then(|(after, before)| after.checked_sub(before));
            let diagnostic = json!({"trade_id": id, "wall_us": wall_ns as f64 / 1000.0, "cpu_us": cpu_ns.map(|value| value as f64 / 1000.0), "off_cpu_estimate_us": cpu_ns.map(|value| wall_ns.saturating_sub(value) as f64 / 1000.0)});
            if wall_ns > max_wall_ns {
                max_wall_ns = wall_ns;
                max_call = diagnostic.clone();
            }
            if wall_ns >= 1_000_000 {
                long_calls.push(diagnostic);
            }
            nanos.push(wall_ns);
            commands += 1;
            trades.push_back(sample);
            if trades.len() > 6000 {
                trades.pop_front();
            }
            if ms % 60_000 == 0 {
                candles.push(Candle {
                    open_time: ms - 59_999,
                    close_time: ms,
                    open: price,
                    high: price,
                    low: price,
                    close: price,
                    volume: 1.0,
                    is_closed: true,
                });
                if candles.len() > 120 {
                    candles.remove(0);
                }
            }
        }
        let ms = 1_140_000 + (batch + 1) as i64 * 10_000;
        worker.try_tick(ms, || (candles.clone(), trades.iter().cloned().collect()));
        commands += 1;
        maximum_queue = maximum_queue.max(health.queued.load(Ordering::Acquire));
        assert!(
            !health.failed.load(Ordering::Acquire),
            "healthy stream overflowed or writer failed"
        );
        let deadline = started + Duration::from_millis((batch + 1) * 10);
        if let Some(wait) = deadline.checked_duration_since(Instant::now()) {
            thread::sleep(wait);
        }
    }
    let offer_elapsed = started.elapsed().as_secs_f64();
    let drain = Instant::now();
    worker.shutdown().unwrap();
    assert_eq!(health.processed.load(Ordering::Acquire), commands);
    assert_eq!(health.queued.load(Ordering::Acquire), 0);
    assert_eq!(health.dropped.load(Ordering::Acquire), 0);
    assert!(!health.failed.load(Ordering::Acquire));
    let features = std::fs::read_to_string(root.join("features.csv")).unwrap();
    let settlements = std::fs::read_to_string(root.join("settlements.csv")).unwrap();
    let state: serde_json::Value =
        serde_json::from_slice(&std::fs::read(root.join("state.json")).unwrap()).unwrap();
    assert_eq!(
        state["schema_version"],
        "path_risk_v2_feature_tape_state.v1"
    );
    assert!(features.matches(",accepted,").count() >= 18);
    assert!(settlements.matches(",accepted,").count() >= 16);
    let output_bytes: u64 = ["features.csv", "settlements.csv", "state.json"]
        .into_iter()
        .map(|name| std::fs::metadata(root.join(name)).unwrap().len())
        .sum();
    report(
        "real_recorder_sustained",
        json!({"trades": batches * 100, "commands": commands, "target_trades_per_s": 10_000, "observed_trades_per_s": (batches * 100) as f64 / offer_elapsed, "offer_elapsed_s": offer_elapsed, "max_sampled_queue": maximum_queue, "dropped": 0, "processed": health.processed.load(Ordering::Acquire), "enqueue": distribution(nanos), "max_call_cpu_diagnostic": max_call, "calls_ge_1ms": long_calls, "drain_s": drain.elapsed().as_secs_f64(), "accepted_features": features.matches(",accepted,").count(), "accepted_settlements": settlements.matches(",accepted,").count(), "output_bytes": output_bytes, "last_queue_wait_us": health.last_queue_wait_us.load(Ordering::Acquire), "last_processing_us": health.last_processing_us.load(Ordering::Acquire)}),
    );
    // Only this explicitly generated temporary test directory is removed.
    std::fs::remove_dir_all(&root).unwrap();
}
