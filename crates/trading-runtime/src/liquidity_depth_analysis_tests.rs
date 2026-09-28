use super::*;
use crate::liquidity_depth_delta::build_depth_delta_tape_rows;
use crate::{
    config::Config,
    liquidity_analysis_worker::OrderedAnalysisWorker,
    liquidity_offline_stress::{distribution, report},
    liquidity_wall_publication::{WallPublicationState, WallPublicationWorker},
    liquidity_wall_v2::engine::{LiquidityWallV2Engine, LiquidityWallV2EnginePolicy},
};
use std::{
    path::PathBuf,
    sync::mpsc,
    time::{Duration, Instant},
};
use tokio::sync::broadcast;
use trading_core::liquidity_wall_v2::LiquidityApiSnapshotV2;
use trading_infra::{
    depth_tape_recorder::DepthTapeRecorderConfig,
    liquidity_wall_storage::LiquidityWallRecorderConfigV2, observability::ProcessIdentity,
};

#[path = "liquidity_task_timing_tests.rs"]
mod task_timing;

struct Fixture {
    state: DepthAnalysisState,
    delta_ready_rx: mpsc::Receiver<()>,
    root: PathBuf,
    snapshot_rx: watch::Receiver<LiquidityApiSnapshotV2>,
    maintenance: StorageMaintenance,
    maintenance_task: tokio::task::JoinHandle<()>,
}

#[tokio::test]
async fn slow_wall_publication_does_not_block_ordered_analysis() {
    let fixture = fixture();
    let worker = OrderedAnalysisWorker::start(
        fixture.state,
        8,
        4,
        DepthAnalysisState::reset,
        DepthAnalysisState::finish,
        || {},
    )
    .unwrap();
    let (progress_tx, progress_rx) = mpsc::channel();
    let (progressed_before_release, progress_ms) = {
        // Real watch writer contention, not a mocked publisher. A slow reader
        // holds this guard for 300ms, including the bounded progress check.
        let guard = fixture.snapshot_rx.borrow();
        let started = Instant::now();
        assert!(worker.offer(true, move |state, generation| {
            state.depth(input(1, 1000, Arc::from([]), Arc::from([])), generation);
        }));
        assert!(worker.offer(false, move |_, _| progress_tx.send(()).unwrap()));
        let progress = progress_rx.recv_timeout(Duration::from_millis(150));
        let progress_ms = started.elapsed().as_secs_f64() * 1000.0;
        std::thread::sleep(Duration::from_millis(300).saturating_sub(started.elapsed()));
        drop(guard);
        (progress.is_ok(), progress_ms)
    };
    // Always unblock and drain before reporting a regression failure.
    worker.shutdown().unwrap();
    fixture.maintenance.shutdown().await.unwrap();
    fixture.maintenance_task.await.unwrap();
    std::fs::remove_dir_all(fixture.root).unwrap();
    report(
        "wall_publication_isolation",
        serde_json::json!({
            "reader_hold_ms": 300, "next_analysis_progress_ms": progress_ms,
            "progressed_before_release": progressed_before_release,
        }),
    );
    assert!(
        progressed_before_release,
        "slow output publication blocked the next ordered analysis job"
    );
}

#[tokio::test]
async fn obsolete_depth_job_cannot_persist_computed_context() {
    let fixture = fixture();
    let worker = OrderedAnalysisWorker::start(
        fixture.state,
        8,
        4,
        DepthAnalysisState::reset,
        DepthAnalysisState::finish,
        || {},
    )
    .unwrap();
    let frame = input(1, 100, Arc::from([]), Arc::from([]));
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    worker.offer(true, move |state, generation| {
        entered_tx.send(()).unwrap();
        release_rx.recv().unwrap();
        state.depth(frame, generation);
    });
    entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    worker.reset();
    release_tx.send(()).unwrap();
    worker.shutdown().unwrap();
    fixture.maintenance.shutdown().await.unwrap();
    fixture.maintenance_task.await.unwrap();
    let context = std::fs::read_to_string(fixture.root.join("context.csv")).unwrap_or_default();
    assert!(
        context.lines().count() <= 1,
        "obsolete computation entered persistence"
    );
    std::fs::remove_dir_all(fixture.root).unwrap();
}

#[tokio::test]
async fn empty_receipt_queue_without_trade_coverage_cannot_infer_cancellations() {
    let fixture = fixture();
    let worker = OrderedAnalysisWorker::start(
        fixture.state,
        8,
        4,
        DepthAnalysisState::reset,
        DepthAnalysisState::finish,
        || {},
    )
    .unwrap();
    let mut frame = input(1, 100, Arc::from([]), Arc::from([]));
    frame.old_asks = Arc::from([OrderBookLevel {
        price: 100000.01,
        quantity: 5.0,
    }]);
    worker.offer(true, move |state, generation| {
        state.depth(frame, generation)
    });
    worker.shutdown().unwrap();
    fixture.maintenance.shutdown().await.unwrap();
    fixture.maintenance_task.await.unwrap();
    assert!(
        !fixture.root.join("delta.csv").exists(),
        "queue emptiness fabricated trade completeness"
    );
    std::fs::remove_dir_all(fixture.root).unwrap();
}

#[tokio::test]
async fn incomplete_interval_clears_cached_behavior() {
    let fixture = fixture();
    let worker = OrderedAnalysisWorker::start(
        fixture.state,
        8,
        4,
        DepthAnalysisState::reset,
        DepthAnalysisState::finish,
        || {},
    )
    .unwrap();
    let mut frame = input(1, 100, Arc::from([]), Arc::from([]));
    frame.receipt_interval_complete = false;
    let (tx, rx) = mpsc::channel();
    worker.offer(true, move |state, generation| {
        let at = frame.metadata.received_time_ms;
        let rows = build_depth_delta_tape_rows(
            at,
            &frame.metadata,
            &frame.old_bids,
            &frame.old_asks,
            &frame.bids,
            &frame.asks,
            &state.state.trade_buffer,
            frame.since,
            DateTime::from_timestamp_millis(at).unwrap(),
        );
        state.state.depth_behavior_windows.observe(at, &rows);
        let closed = state
            .state
            .depth_behavior_windows
            .observe(at + 600000, &rows);
        state.state.latest_depth_behavior = Some(DepthBehaviorSnapshotV1::from_window(&closed[0]));
        state.depth(frame, generation);
        tx.send(state.state.latest_depth_behavior.is_none())
            .unwrap();
    });
    let cleared = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    worker.shutdown().unwrap();
    fixture.maintenance.shutdown().await.unwrap();
    fixture.maintenance_task.await.unwrap();
    std::fs::remove_dir_all(fixture.root).unwrap();
    assert!(cleared, "old cached behavior survived an input gap");
}

#[tokio::test]
async fn late_execution_is_attributed_after_real_frontier_not_to_cancel() {
    let fixture = fixture();
    let worker = OrderedAnalysisWorker::start(
        fixture.state,
        16,
        4,
        DepthAnalysisState::reset,
        DepthAnalysisState::finish,
        || {},
    )
    .unwrap();
    let mut frame = input(1, 100, Arc::from([]), Arc::from([]));
    frame.old_asks = Arc::from([OrderBookLevel {
        price: 100000.01,
        quantity: 5.0,
    }]);
    let start = frame.execution_since_ms.unwrap();
    let end = frame.metadata.transaction_time_ms.unwrap();
    worker.offer(false, move |state, _| {
        state.trade(
            trade(1, DateTime::from_timestamp_millis(start - 1).unwrap()),
            true,
        )
    });
    let (tx, rx) = mpsc::channel();
    let path = fixture.root.join("delta.csv");
    worker.offer(true, move |state, generation| {
        state.depth(frame, generation);
        tx.send(!path.exists()).unwrap();
    });
    assert!(
        rx.recv_timeout(Duration::from_secs(5)).unwrap(),
        "attribution preceded the consumed frontier"
    );
    let mut execution = trade(2, DateTime::from_timestamp_millis(end - 1).unwrap());
    execution.price = 100000.01;
    execution.quantity = 4.0;
    execution.local_received_at = Utc::now();
    worker.offer(false, move |state, generation| {
        state.trade(execution, true);
        state.tick(generation);
    });
    worker.offer(false, move |state, generation| {
        state.trade(
            trade(3, DateTime::from_timestamp_millis(end + 1).unwrap()),
            true,
        );
        state.tick(generation);
    });
    worker.shutdown().unwrap();
    fixture.maintenance.shutdown().await.unwrap();
    fixture.maintenance_task.await.unwrap();
    let csv = std::fs::read_to_string(fixture.root.join("delta.csv")).unwrap();
    let mut lines = csv.lines();
    let headers = lines.next().unwrap().split(',').collect::<Vec<_>>();
    let price = headers.iter().position(|h| *h == "price").unwrap();
    let cancel = headers.iter().position(|h| *h == "cancel_qty_est").unwrap();
    let executed = headers
        .iter()
        .position(|h| *h == "execute_qty_est")
        .unwrap();
    let row = lines
        .map(|line| line.split(',').collect::<Vec<_>>())
        .find(|row| row[price].parse::<f64>().unwrap() == 100000.01)
        .unwrap();
    assert_eq!(row[cancel].parse::<f64>().unwrap(), 0.0);
    assert_eq!(row[executed].parse::<f64>().unwrap(), 4.0);
    std::fs::remove_dir_all(fixture.root).unwrap();
}

#[tokio::test]
async fn newer_rejected_frame_cannot_be_bridged_by_older_pending_attribution() {
    let fixture = fixture();
    let worker = OrderedAnalysisWorker::start(
        fixture.state,
        16,
        4,
        DepthAnalysisState::reset,
        DepthAnalysisState::finish,
        || {},
    )
    .unwrap();
    let a = input(1, 100, Arc::from([]), Arc::from([]));
    let start = a.execution_since_ms.unwrap();
    let end = a.metadata.transaction_time_ms.unwrap();
    worker.offer(false, move |state, _| {
        state.trade(
            trade(1, DateTime::from_timestamp_millis(start - 1).unwrap()),
            true,
        )
    });
    worker.offer(true, move |state, generation| state.depth(a, generation));
    let mut c = input(2, 100, Arc::from([]), Arc::from([]));
    c.trade_stream_healthy = false;
    c.metadata.received_time_ms = end + 1;
    worker.offer(true, move |state, generation| state.depth(c, generation));
    worker.offer(false, move |state, generation| {
        state.trade(
            trade(2, DateTime::from_timestamp_millis(end + 2).unwrap()),
            true,
        );
        state.tick(generation);
    });
    worker.shutdown().unwrap();
    fixture.maintenance.shutdown().await.unwrap();
    fixture.maintenance_task.await.unwrap();
    let delta = std::fs::read_to_string(fixture.root.join("delta.csv")).unwrap_or_default();
    assert!(
        delta.lines().count() <= 1,
        "old pending frame crossed a newer rejected interval"
    );
    std::fs::remove_dir_all(fixture.root).unwrap();
}

#[tokio::test]
async fn rejected_interval_uses_exchange_boundary_and_next_interval_recovers() {
    let fixture = fixture();
    let delta_path = fixture.root.join("delta.csv");
    let worker = OrderedAnalysisWorker::start(
        fixture.state,
        16,
        4,
        DepthAnalysisState::reset,
        DepthAnalysisState::finish,
        || {},
    )
    .unwrap();

    let mut rejected = input(1, 100, Arc::from([]), Arc::from([]));
    let rejected_end = rejected.metadata.transaction_time_ms.unwrap() - 500;
    rejected.metadata.exchange_event_time_ms = Some(rejected_end);
    rejected.metadata.transaction_time_ms = Some(rejected_end);
    rejected.trade_stream_healthy = false;
    rejected.metadata.received_time_ms = rejected_end + 50;
    worker.offer(true, move |state, generation| {
        state.depth(rejected, generation)
    });

    let mut recovered = input(2, 100, Arc::from([]), Arc::from([]));
    let recovered_end = rejected_end + 100;
    recovered.execution_since_ms = Some(rejected_end);
    recovered.since = DateTime::from_timestamp_millis(rejected_end).unwrap();
    recovered.metadata.exchange_event_time_ms = Some(recovered_end);
    recovered.metadata.transaction_time_ms = Some(recovered_end);
    recovered.metadata.received_time_ms = recovered_end + 50;
    let before = trade(
        1,
        DateTime::from_timestamp_millis(rejected_end - 1).unwrap(),
    );
    let after = trade(
        2,
        DateTime::from_timestamp_millis(recovered_end + 1).unwrap(),
    );
    worker.offer(false, move |state, _| state.trade(before, true));
    worker.offer(false, move |state, _| state.trade(after, true));
    worker.offer(true, move |state, generation| {
        state.depth(recovered, generation)
    });
    fixture
        .delta_ready_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("recovered interval should enter delta computation");
    worker.offer(false, |state, generation| state.tick(generation));

    worker.shutdown().unwrap();
    fixture.maintenance.shutdown().await.unwrap();
    fixture.maintenance_task.await.unwrap();
    let delta = std::fs::read_to_string(&delta_path).unwrap_or_default();
    assert!(
        delta.lines().count() > 1,
        "a clean exchange-time interval after a rejected interval did not recover"
    );
    std::fs::remove_dir_all(fixture.root).unwrap();
}

#[tokio::test]
async fn live_trade_id_gap_revokes_wall_attribution_generation() {
    let fixture = fixture();
    let worker = OrderedAnalysisWorker::start(
        fixture.state,
        16,
        4,
        DepthAnalysisState::reset,
        DepthAnalysisState::finish,
        || {},
    )
    .unwrap();
    let frame = input(1, 100, Arc::from([]), Arc::from([]));
    let at = DateTime::from_timestamp_millis(frame.metadata.received_time_ms - 200).unwrap();
    worker.offer(false, move |state, _| state.trade(trade(1, at), true));
    worker.offer(true, move |state, generation| {
        state.depth(frame, generation)
    });
    let (tx, rx) = mpsc::channel();
    worker.offer(false, move |state, _| {
        state.trade(trade(3, at + chrono::Duration::milliseconds(300)), true);
        let engine = state.state.wall_v2.as_ref().unwrap();
        tx.send(engine.depth_source_timing(Utc::now().timestamp_millis()).1)
            .unwrap();
    });
    let continuous = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    worker.shutdown().unwrap();
    fixture.maintenance.shutdown().await.unwrap();
    fixture.maintenance_task.await.unwrap();
    std::fs::remove_dir_all(fixture.root).unwrap();
    assert!(
        !continuous,
        "trade gap left old Wall attribution evidence usable"
    );
}

fn fixture() -> Fixture {
    let root = std::env::temp_dir().join(format!(
        "analysis-test-{}-{}",
        std::process::id(),
        Utc::now().timestamp_nanos_opt().unwrap()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let mut config = Config::default();
    config.wall_v2.enabled = true;
    let mut policy = crate::liquidity::engine::watch_policy_from_config(&config);
    policy.depth_delta_tape_path = root.join("delta.csv");
    policy.depth_behavior_windows_path = root.join("behavior.csv");
    policy.slo_artifacts_dir = root.join("slo");
    policy.storage_retention.max_file_bytes = u64::MAX;
    policy.research_budget_bytes = u64::MAX;
    let engine_policy = LiquidityWallV2EnginePolicy::from_config(&config.wall_v2).unwrap();
    let mut engine = LiquidityWallV2Engine::new(engine_policy);
    engine.require_trade_progress();
    let previous = engine
        .snapshot(0)
        .to_api_snapshot("BTCUSDT", "test", "hash", false, 0);
    let (snapshot_tx, snapshot_rx) = watch::channel(previous.clone());
    let (event_tx, _) = broadcast::channel(256);
    let (behavior_tx, _) = watch::channel(
        trading_core::liquidity_microstructure::DepthBehaviorPublicationV1::default(),
    );
    let (delta_ready_tx, delta_ready_rx) = mpsc::channel();
    let (maintenance, maintenance_task) = StorageMaintenance::start(64);
    let depth_recorder = DepthTapeRecorder::start(DepthTapeRecorderConfig {
        depth_path: policy.depth_delta_tape_path.clone(),
        behavior_path: policy.depth_behavior_windows_path.clone(),
        slo_dir: policy.slo_artifacts_dir.clone(),
        queue_capacity: 512,
        compact: None,
    });
    let wall_recorder = Some(Arc::new(
        LiquidityWallRecorderV2::start(LiquidityWallRecorderConfigV2 {
            depth_context_path: root.join("context.csv"),
            agg_trade_evidence_path: root.join("trades.csv"),
            permanent_archive_root: root.join("wall"),
            symbol: "BTCUSDT".into(),
            run_id: "test".into(),
            config_hash: "hash".into(),
            minimum_free_disk_gib: 1,
            channel_capacity: 8_192,
        })
        .unwrap(),
    ));
    let observers =
        LiquidityComputeObservers::new(ProcessIdentity::with_ids("test", "test", "test"), "test");
    let publisher = WallPublicationWorker::start(
        WallPublicationState::new(
            observers.wall_publish().clone(),
            previous,
            snapshot_tx,
            event_tx,
            wall_recorder.clone(),
        ),
        64,
    )
    .unwrap();
    let state = DepthAnalysisState {
        delta: Default::default(),
        delta_compute: start_delta_compute_pool(move || {
            let _ = delta_ready_tx.send(());
        })
        .unwrap(),
        state: LiquidityEngineState::new(&policy.state, Some(engine)),
        policy,
        seen_trade_ids: Default::default(),
        recent_trade_ids: Default::default(),
        run_id: "test".into(),
        config_hash: "hash".into(),
        depth_recorder,
        wall_recorder,
        maintenance: maintenance.clone(),
        observers,
        publisher,
        behavior_tx,
    };
    Fixture {
        state,
        delta_ready_rx,
        root,
        snapshot_rx,
        maintenance,
        maintenance_task,
    }
}

fn trade(id: u64, at: DateTime<Utc>) -> AggTradeSample {
    AggTradeSample {
        aggregate_trade_id: Some(id),
        first_trade_id: Some(id),
        last_trade_id: Some(id),
        ts: at,
        price: 100_000.03,
        quantity: 0.001,
        aggressive_buy: true,
        exchange_event_time: Some(at),
        transaction_time: Some(at),
        local_received_at: at,
    }
}

fn input(
    id: u64,
    count: usize,
    old_bids: Arc<[OrderBookLevel]>,
    old_asks: Arc<[OrderBookLevel]>,
) -> DepthAnalysisInput {
    let now = Utc::now();
    let received = now - chrono::Duration::milliseconds(10);
    let bids: Arc<[OrderBookLevel]> = (1..=count)
        .map(|index| OrderBookLevel {
            price: 100_000.0 - index as f64 * 0.01,
            quantity: if index == id as usize % 50 + 1 {
                2_000.0
            } else {
                1.0
            },
        })
        .collect::<Vec<_>>()
        .into();
    let asks: Arc<[OrderBookLevel]> = (1..=count)
        .map(|index| OrderBookLevel {
            price: 100_000.0 + index as f64 * 0.01,
            quantity: 1.0,
        })
        .collect::<Vec<_>>()
        .into();
    DepthAnalysisInput {
        execution_since_ms: Some(received.timestamp_millis() - 100),
        trade_connection_ms: None,
        metadata: DepthDeltaTapeMetadata {
            schema_version: "depth.v3".into(),
            observation_id: format!("depth:BTCUSDT:{id}"),
            symbol: "BTCUSDT".into(),
            exchange_event_time_ms: Some(received.timestamp_millis()),
            transaction_time_ms: Some(received.timestamp_millis()),
            received_time_ms: received.timestamp_millis(),
            first_update_id: id,
            final_update_id: id,
            previous_final_update_id: Some(id.saturating_sub(1)),
        },
        since: received - chrono::Duration::milliseconds(100),
        old_bids,
        old_asks,
        bids,
        asks,
        book_ticker: Some(BookTickerEvent {
            event_time: received.timestamp_millis(),
            transaction_time: received.timestamp_millis(),
            update_id: id,
            symbol: "BTCUSDT".into(),
            bid_price: "99999.99".into(),
            ask_price: "100000.01".into(),
            bid_qty: "1".into(),
            ask_qty: "1".into(),
            local_received_at: received,
        }),
        trade_stream_healthy: true,
        consumed_trade_through_ms: Some(received.timestamp_millis() - 20),
        receipt_interval_complete: true,
    }
}

#[tokio::test]
async fn worker_full_depth_result_matches_synchronous_engine_and_keeps_source_identity() {
    let mut fixture = fixture();
    let mut expected = LiquidityWallV2Engine::new(fixture.state.policy.wall_v2.clone().unwrap());
    expected.require_trade_progress();
    let worker = OrderedAnalysisWorker::start(
        fixture.state,
        32,
        8,
        DepthAnalysisState::reset,
        DepthAnalysisState::finish,
        || {},
    )
    .unwrap();
    let frame = input(1, 1000, Arc::from([]), Arc::from([]));
    let r = frame.metadata.received_time_ms;
    let expected_frame = WallDepthFrameV2 {
        observed_at_ms: r,
        update_id: 1,
        mid_price: 100_000.0,
        bids: frame
            .bids
            .iter()
            .map(|level| (level.price, level.quantity))
            .collect(),
        asks: frame
            .asks
            .iter()
            .map(|level| (level.price, level.quantity))
            .collect(),
        depth_sequence_continuous: true,
        depth_age_ms: 0,
        book_ticker_age_ms: 0,
        agg_trade_age_ms: i64::MAX,
        agg_trade_stream_healthy: true,
    };
    let (tx, rx) = mpsc::channel();
    assert!(worker.offer(true, move |state, generation| {
        state.depth(frame, generation);
        tx.send(()).unwrap();
    }));
    rx.recv_timeout(Duration::from_secs(5)).unwrap();
    tokio::time::timeout(Duration::from_secs(5), fixture.snapshot_rx.changed())
        .await
        .unwrap()
        .unwrap();
    let result = fixture.snapshot_rx.borrow().clone();
    expected.observe_depth_at(expected_frame, result.generated_at.timestamp_millis());
    let pure = expected.snapshot(result.generated_at.timestamp_millis());
    assert_eq!(result.bid_segments, pure.bid_segments);
    assert_eq!(result.ask_segments, pure.ask_segments);
    assert_eq!(result.walls.len(), pure.walls.len());
    for (actual, expected) in result.walls.iter().zip(pure.walls) {
        assert_eq!(actual.wall_id, expected.wall_id);
        assert_eq!(actual.last_depth_update_id, 1);
        assert_eq!(actual.state, expected.state);
        assert_eq!(actual.current_quantity, expected.current_quantity);
    }
    tokio::task::spawn_blocking(move || worker.shutdown())
        .await
        .unwrap()
        .unwrap();
    fixture.maintenance.shutdown().await.unwrap();
    fixture.maintenance_task.await.unwrap();
    std::fs::remove_dir_all(fixture.root).unwrap();
}

#[tokio::test]
async fn recovered_trade_batch_deduplicates_live_evidence_and_preserves_order() {
    let mut fixture = fixture();
    let now = Utc::now();
    fixture.state.trade(trade(1, now), true);
    fixture
        .state
        .recovered_trades((1..=1000).map(|id| trade(id, now)).collect());
    assert_eq!(fixture.state.state.trade_buffer.len(), 1000);
    let ids = fixture
        .state
        .state
        .trade_buffer
        .iter()
        .map(|sample| sample.aggregate_trade_id.unwrap())
        .collect::<Vec<_>>();
    assert_eq!(ids, (1..=1000).collect::<Vec<_>>());
    assert_eq!(fixture.state.seen_trade_ids.len(), 1000);
    fixture.state.finish();
    fixture.maintenance.shutdown().await.unwrap();
    fixture.maintenance_task.await.unwrap();
    std::fs::remove_dir_all(fixture.root).unwrap();
}

#[tokio::test]
#[ignore = "opt-in release pressure: enabled Wall, 6000 levels/side, lifecycle history, burst trades and both persistence workers"]
async fn offline_stress_full_analysis_worker_deep_book_and_trade_bursts() {
    let fixture = fixture();
    let worker = OrderedAnalysisWorker::start(
        fixture.state,
        4096,
        64,
        DepthAnalysisState::reset,
        DepthAnalysisState::finish,
        || {},
    )
    .unwrap();
    let mut old_bids = Arc::from([]);
    let mut old_asks = Arc::from([]);
    let mut previous_received_ms = None;
    let mut offers = Vec::new();
    let mut work = Vec::new();
    let mut queue = Vec::new();
    let started = Instant::now();
    for frame_id in 1..=50 {
        let now = Utc::now() - chrono::Duration::milliseconds(50);
        for offset in 0..256 {
            let sample = trade(frame_id * 256 + offset, now);
            let at = Instant::now();
            assert!(worker.offer(false, move |state, _| state.trade(sample, true)));
            offers.push(at.elapsed().as_nanos() as u64);
        }
        let mut frame = input(frame_id, 6000, old_bids, old_asks);
        if let Some(previous) = previous_received_ms {
            frame.since = DateTime::from_timestamp_millis(previous).unwrap();
            frame.execution_since_ms = Some(previous);
        }
        previous_received_ms = Some(frame.metadata.received_time_ms);
        old_bids = frame.bids.clone();
        old_asks = frame.asks.clone();
        let (tx, rx) = mpsc::channel();
        let queued_at = Instant::now();
        assert!(worker.offer(true, move |state, generation| {
            let wait = queued_at.elapsed().as_nanos() as u64;
            let at = Instant::now();
            state.depth(frame, generation);
            tx.send((wait, at.elapsed().as_nanos() as u64)).unwrap();
        }));
        let (wait, elapsed) = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        queue.push(wait);
        work.push(elapsed);
    }
    let final_snapshot = {
        let mut rx = fixture.snapshot_rx.clone();
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let snapshot = rx.borrow_and_update().clone();
                if snapshot
                    .walls
                    .iter()
                    .any(|wall| wall.last_depth_update_id == 50)
                {
                    break snapshot;
                }
                rx.changed().await.unwrap();
            }
        })
        .await
        .unwrap()
    };
    assert!(final_snapshot.walls.len() >= 25);
    assert!(
        final_snapshot
            .walls
            .iter()
            .any(|wall| wall.last_depth_update_id == 50)
    );
    let metrics = worker.metrics();
    assert!(!worker.failed());
    assert_eq!(metrics["dropped"], 0);
    report(
        "full_analysis_worker",
        serde_json::json!({"frames": 50, "levels_per_side": 6000, "trades": 12800,
        "wall_enabled": true, "retained_wall_histories": final_snapshot.walls.len(), "offer": distribution(offers),
        "analysis_queue_wait": distribution(queue), "full_depth_analysis": distribution(work), "worker": metrics,
        "elapsed_s": started.elapsed().as_secs_f64()}),
    );
    tokio::task::spawn_blocking(move || worker.shutdown())
        .await
        .unwrap()
        .unwrap();
    fixture.maintenance.shutdown().await.unwrap();
    fixture.maintenance_task.await.unwrap();
    assert!(
        std::fs::metadata(fixture.root.join("context.csv"))
            .unwrap()
            .len()
            > 1000
    );
    assert!(
        std::fs::metadata(fixture.root.join("delta.csv"))
            .unwrap()
            .len()
            > 1000
    );
    std::fs::remove_dir_all(fixture.root).unwrap();
}
