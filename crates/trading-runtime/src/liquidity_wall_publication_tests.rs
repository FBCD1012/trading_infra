use super::*;
use crate::{
    config::WallV2Config,
    liquidity_wall_v2::engine::{
        LiquidityWallV2Engine, LiquidityWallV2EnginePolicy, WallDepthFrameV2,
    },
};
use std::{sync::mpsc, time::Duration};
use trading_core::liquidity_wall_v2::WallLifecycleStateV2;
use trading_infra::observability::ProcessIdentity;

fn source() -> OrderedAnalysisWorker<()> {
    OrderedAnalysisWorker::start((), 16, 1, |_| {}, |_| {}, || {}).unwrap()
}

fn token(worker: &OrderedAnalysisWorker<()>) -> Generation {
    let (tx, rx) = mpsc::channel();
    assert!(worker.offer(false, move |_, generation| {
        tx.send(generation.clone()).unwrap()
    }));
    rx.recv_timeout(Duration::from_secs(2)).unwrap()
}

fn snapshot(at_ms: i64, state: WallLifecycleStateV2) -> LiquidityApiSnapshotV2 {
    let mut engine = LiquidityWallV2Engine::new(
        LiquidityWallV2EnginePolicy::from_config(&WallV2Config::default()).unwrap(),
    );
    let side = |start: f64, step: f64| {
        (0..30)
            .map(|i| (start + i as f64 * step, if i == 4 { 2000.0 } else { 10.0 }))
            .collect()
    };
    engine.observe_depth(WallDepthFrameV2 {
        observed_at_ms: 1000,
        update_id: 1,
        mid_price: 100.0,
        bids: side(99.99, -0.01),
        asks: side(100.01, 0.01),
        depth_sequence_continuous: true,
        depth_age_ms: 0,
        book_ticker_age_ms: 0,
        agg_trade_age_ms: 0,
        agg_trade_stream_healthy: true,
    });
    let mut result = engine
        .snapshot(1000)
        .to_api_snapshot("BTCUSDT", "test", "hash", false, at_ms);
    assert!(
        !result.walls.is_empty(),
        "fixture must contain real calculated walls"
    );
    // These inputs represent already-computed ordered lifecycle transitions.
    for wall in &mut result.walls {
        wall.state = state;
        wall.last_depth_update_id = at_ms as u64;
    }
    result
}

fn publisher(
    capacity: usize,
) -> (
    WallPublicationWorker,
    watch::Receiver<LiquidityApiSnapshotV2>,
    broadcast::Receiver<LiquidityApiEventV2>,
) {
    let mut initial = snapshot(0, WallLifecycleStateV2::Forming);
    initial.walls.clear();
    let (tx, rx) = watch::channel(initial.clone());
    let (event_tx, event_rx) = broadcast::channel(256);
    let observer = ComputeObserver::new(
        ProcessIdentity::with_ids("test", "test", "test"),
        "liquidity-wall-publish",
        "test",
    );
    (
        WallPublicationWorker::start(
            WallPublicationState::new(observer, initial, tx, event_tx, None),
            capacity,
        )
        .unwrap(),
        rx,
        event_rx,
    )
}

fn wait_until(mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(2);
    while !condition() {
        assert!(
            Instant::now() < deadline,
            "bounded publication wait timed out"
        );
        std::thread::yield_now();
    }
}

#[test]
fn publication_drains_every_lifecycle_transition_in_fifo_order() {
    let worker = source();
    let generation = token(&worker);
    let (publisher, rx, mut events) = publisher(16);
    let states = [
        WallLifecycleStateV2::Forming,
        WallLifecycleStateV2::Standing,
        WallLifecycleStateV2::Refilling,
        WallLifecycleStateV2::Withdrawn,
    ];
    for (i, state) in states.into_iter().enumerate() {
        assert!(publisher.enqueue(snapshot(i as i64 + 1, state), None, &generation));
    }
    publisher.shutdown().unwrap();
    let mut by_wall = std::collections::HashMap::<String, Vec<_>>::new();
    while let Ok(event) = events.try_recv() {
        by_wall
            .entry(event.event.wall_id.clone())
            .or_default()
            .push(event.event);
    }
    assert!(!by_wall.is_empty());
    for transitions in by_wall.values() {
        assert_eq!(transitions.len(), 4);
        for (i, event) in transitions.iter().enumerate() {
            assert_eq!(event.current_state, states[i]);
            assert_eq!(
                event.previous_state,
                if i == 0 { None } else { Some(states[i - 1]) }
            );
            assert_eq!(event.observation.last_depth_update_id, i as u64 + 1);
        }
    }
    assert!(
        rx.borrow()
            .walls
            .iter()
            .all(|w| w.last_depth_update_id == 4)
    );
    worker.shutdown().unwrap();
}

#[test]
fn queued_old_output_is_skipped_after_source_reset() {
    let worker = source();
    let old = token(&worker);
    let (publisher, rx, mut events) = publisher(16);
    let guard = rx.borrow();
    assert!(publisher.enqueue(snapshot(1, WallLifecycleStateV2::Forming), None, &old));
    wait_until(|| publisher.worker.metrics()["queued"] == 0);
    assert!(publisher.enqueue(snapshot(2, WallLifecycleStateV2::Standing), None, &old));
    worker.reset();
    let new = token(&worker);
    assert!(!old.is_current());
    assert!(publisher.enqueue(snapshot(3, WallLifecycleStateV2::Forming), None, &new));
    drop(guard);
    publisher.shutdown().unwrap();
    let observed = std::iter::from_fn(|| events.try_recv().ok()).collect::<Vec<_>>();
    assert!(
        !observed
            .iter()
            .any(|e| e.event.observation.last_depth_update_id == 2),
        "queued obsolete transition was delivered after reset"
    );
    let recovered = observed
        .iter()
        .filter(|e| e.event.observation.last_depth_update_id == 3)
        .collect::<Vec<_>>();
    assert!(!recovered.is_empty());
    assert!(
        recovered.iter().all(|e| e.event.previous_state.is_none()),
        "new source generation inherited old lifecycle comparison"
    );
    assert!(
        rx.borrow()
            .walls
            .iter()
            .all(|w| w.last_depth_update_id == 3)
    );
    worker.shutdown().unwrap();
}

#[test]
fn publication_queue_full_invalidates_source_and_recovers_only_in_new_epoch() {
    let worker = source();
    let generation = token(&worker);
    let (publisher, rx, _) = publisher(1);
    let guard = rx.borrow();
    assert!(publisher.enqueue(
        snapshot(1, WallLifecycleStateV2::Forming),
        None,
        &generation
    ));
    wait_until(|| publisher.worker.metrics()["queued"] == 0);
    assert!(publisher.enqueue(
        snapshot(2, WallLifecycleStateV2::Standing),
        None,
        &generation
    ));
    assert!(!publisher.enqueue(
        snapshot(3, WallLifecycleStateV2::Refilling),
        None,
        &generation
    ));
    assert!(!generation.is_current());
    assert!(
        worker.failed(),
        "source kept claiming healthy after publication loss"
    );
    assert!(!worker.validity().is_current());
    drop(guard);
    wait_until(|| {
        publisher.worker.metrics()["queued"] == 0
            && publisher.worker.metrics()["completed"].as_u64().unwrap() >= 1
    });
    worker.reset();
    publisher.reset();
    let fresh = token(&worker);
    assert!(publisher.enqueue(snapshot(4, WallLifecycleStateV2::Forming), None, &fresh));
    publisher.shutdown().unwrap();
    assert!(fresh.is_current());
    assert!(worker.validity().is_current());
    assert!(
        rx.borrow()
            .walls
            .iter()
            .all(|w| w.last_depth_update_id == 4)
    );
    worker.shutdown().unwrap();
}

#[test]
fn full_publication_queue_cannot_block_analysis_recovery_on_a_reader() {
    let initial = snapshot(0, WallLifecycleStateV2::Forming);
    let (wall_tx, rx) = watch::channel(initial.clone());
    let (events, _) = broadcast::channel(256);
    let observer = ComputeObserver::new(
        ProcessIdentity::with_ids("test", "test", "test"),
        "liquidity-wall-publish",
        "test",
    );
    let publisher = WallPublicationWorker::start(
        WallPublicationState::new(observer, initial, wall_tx.clone(), events, None),
        1,
    )
    .unwrap();
    let worker = OrderedAnalysisWorker::start(
        (),
        16,
        1,
        |_| {},
        |_| {},
        crate::liquidity_driver::analysis_failure_observer(),
    )
    .unwrap();
    let generation = token(&worker);
    let guard = rx.borrow();
    assert!(publisher.enqueue(
        snapshot(1, WallLifecycleStateV2::Forming),
        None,
        &generation
    ));
    wait_until(|| publisher.worker.metrics()["queued"] == 0);
    assert!(publisher.enqueue(
        snapshot(2, WallLifecycleStateV2::Standing),
        None,
        &generation
    ));
    assert!(!publisher.enqueue(
        snapshot(3, WallLifecycleStateV2::Refilling),
        None,
        &generation
    ));
    assert!(!worker.validity().is_current());
    worker.reset();
    let (tx, progress) = mpsc::channel();
    assert!(worker.offer(false, move |_, current| {
        tx.send(current.is_current()).unwrap();
    }));
    let before_release = progress.recv_timeout(Duration::from_millis(150));
    drop(guard);
    publisher.shutdown().ok();
    worker.shutdown().unwrap();
    assert_eq!(
        before_release,
        Ok(true),
        "failure callback blocked recovered scientific work on an output reader"
    );
}

#[test]
fn stale_downstream_failure_cannot_invalidate_recovered_source() {
    let worker = source();
    let old = token(&worker);
    worker.reset();
    let fresh = token(&worker);
    assert!(!old.invalidate());
    assert!(fresh.is_current());
    assert!(fresh.invalidate());
    assert!(worker.failed());
    assert!(worker.shutdown().is_err());
}

#[test]
fn publisher_panic_immediately_invalidates_its_source() {
    let worker = source();
    let generation = token(&worker);
    run_publication(&generation, || panic!("injected publisher failure"));
    assert!(!generation.is_current());
    assert!(worker.failed());
    assert!(worker.shutdown().is_err());
}

#[test]
fn obsolete_publisher_panic_does_not_invalidate_new_source() {
    let worker = source();
    let old = token(&worker);
    worker.reset();
    let fresh = token(&worker);
    run_publication(&old, || panic!("injected obsolete publisher failure"));
    assert!(fresh.is_current());
    worker.shutdown().unwrap();
}
