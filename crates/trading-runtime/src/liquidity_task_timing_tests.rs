use super::*;
use std::sync::Mutex;

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<serde_json::Value>>>);
impl tracing::Subscriber for Capture {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        struct Payload(Option<serde_json::Value>);
        impl tracing::field::Visit for Payload {
            fn record_debug(&mut self, f: &tracing::field::Field, v: &dyn std::fmt::Debug) {
                if f.name() == "observability_payload" {
                    self.0 = Some(serde_json::from_str(&format!("{v:?}")).unwrap());
                }
            }
        }
        let mut payload = Payload(None);
        event.record(&mut payload);
        if let Some(payload) = payload.0 {
            self.0.lock().unwrap().push(payload);
        }
    }
}

#[tokio::test]
async fn empty_delta_does_not_report_a_recorder_enqueue_that_never_happened() {
    let mut fixture = fixture();
    let capture = Capture::default();
    let dispatch = tracing::Dispatch::new(capture.clone());
    let mut frame = input(1, 20, Arc::from([]), Arc::from([]));
    frame.old_bids = frame.bids.clone();
    frame.old_asks = frame.asks.clone();
    let start = frame.execution_since_ms.unwrap();
    let end = frame.metadata.transaction_time_ms.unwrap();
    fixture.state.trade(
        trade(1, DateTime::from_timestamp_millis(start - 1).unwrap()),
        true,
    );
    fixture.state.trade(
        trade(2, DateTime::from_timestamp_millis(end + 1).unwrap()),
        true,
    );
    let worker = OrderedAnalysisWorker::start(
        fixture.state,
        8,
        4,
        DepthAnalysisState::reset,
        DepthAnalysisState::finish,
        || {},
    )
    .unwrap();
    let initial_dispatch = dispatch.clone();
    worker.offer(true, move |state, generation| {
        tracing::dispatcher::with_default(&initial_dispatch, || state.depth(frame, generation))
    });
    fixture
        .delta_ready_rx
        .recv_timeout(Duration::from_secs(2))
        .unwrap();
    let commit_dispatch = dispatch.clone();
    worker.offer(false, move |state, generation| {
        tracing::dispatcher::with_default(&commit_dispatch, || state.tick(generation))
    });
    let (done_tx, done_rx) = mpsc::channel();
    worker.offer(false, move |_, _| done_tx.send(()).unwrap());
    done_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    worker.shutdown().unwrap();
    fixture.maintenance.shutdown().await.unwrap();
    fixture.maintenance_task.await.unwrap();
    assert!(!fixture.root.join("delta.csv").exists());
    std::fs::remove_dir_all(fixture.root).unwrap();
    let events = capture.0.lock().unwrap();
    let completed = events
        .iter()
        .find(|e| e["event_code"] == "compute.completed" && e["module"] == "liquidity-depth-delta")
        .unwrap();
    let quality = &completed["fields"]["quality"];
    assert_eq!(quality["changed_rows"], 0);
    assert!(quality["phases"]["recorder_enqueue"].is_null(), "{quality}");
    assert!(quality["phases"]["behavior_publish"]["wall_us"].is_u64());
}

#[tokio::test]
async fn blocked_behavior_publish_is_attributed_to_its_own_phase() {
    let mut fixture = fixture();
    let capture = Capture::default();
    let dispatch = tracing::Dispatch::new(capture.clone());
    let receiver = fixture.state.behavior_tx.subscribe();
    let guard = receiver.borrow();
    let frame = input(1, 20, Arc::from([]), Arc::from([]));
    let start = frame.execution_since_ms.unwrap();
    let end = frame.metadata.transaction_time_ms.unwrap();
    fixture.state.trade(
        trade(1, DateTime::from_timestamp_millis(start - 1).unwrap()),
        true,
    );
    fixture.state.trade(
        trade(2, DateTime::from_timestamp_millis(end + 1).unwrap()),
        true,
    );
    let worker = OrderedAnalysisWorker::start(
        fixture.state,
        8,
        4,
        DepthAnalysisState::reset,
        DepthAnalysisState::finish,
        || {},
    )
    .unwrap();
    let initial_dispatch = dispatch.clone();
    worker.offer(true, move |state, generation| {
        tracing::dispatcher::with_default(&initial_dispatch, || state.depth(frame, generation));
    });
    fixture
        .delta_ready_rx
        .recv_timeout(Duration::from_secs(2))
        .unwrap();
    let (entered_tx, entered_rx) = mpsc::channel();
    let commit_dispatch = dispatch.clone();
    worker.offer(false, move |state, generation| {
        tracing::dispatcher::with_default(&commit_dispatch, || {
            entered_tx.send(()).unwrap();
            state.tick(generation);
        });
    });
    entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    std::thread::sleep(Duration::from_millis(400));
    let during = worker.metrics();
    drop(guard);
    let (done_tx, done_rx) = mpsc::channel();
    worker.offer(false, move |_, _| done_tx.send(()).unwrap());
    done_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    let after = worker.metrics();
    worker.shutdown().unwrap();
    fixture.maintenance.shutdown().await.unwrap();
    fixture.maintenance_task.await.unwrap();
    std::fs::remove_dir_all(fixture.root).unwrap();
    let events = capture.0.lock().unwrap();
    let completed = events
        .iter()
        .find(|e| e["event_code"] == "compute.completed" && e["module"] == "liquidity-depth-delta")
        .expect("delta completion");
    let quality = &completed["fields"]["quality"];
    assert!(
        quality["phases"]["behavior_publish"]["wall_us"]
            .as_u64()
            .is_some(),
        "{completed}"
    );
    assert!(
        quality["phases"]["behavior_publish"]["wall_us"]
            .as_u64()
            .unwrap()
            >= 100_000
    );
    for phase in [
        "row_build",
        "behavior_windows",
        "recorder_enqueue",
        "behavior_publish",
    ] {
        assert!(
            quality["phases"][phase]["wall_us"].is_u64(),
            "{phase}: {quality}"
        );
        assert!(quality["phases"][phase].get("thread_cpu_us").is_some());
    }
    assert!(
        quality["timing"]["wall_us"].as_u64().unwrap()
            >= quality["phases"]["behavior_publish"]["wall_us"]
                .as_u64()
                .unwrap()
    );
    assert!(during["active_task"]["age_us"].as_u64().unwrap() >= 100_000);
    // The compute event now measures off-thread row construction plus the
    // ordered commit. The worker metric covers only that ordered commit task.
    assert!(
        after["max_task"]["wall_us"].as_u64().unwrap()
            >= quality["phases"]["commit"]["wall_us"].as_u64().unwrap()
    );
    assert!(after["last_completed_task"].get("thread_cpu_us").is_some());
    assert!(after["active_task"].is_null());
    assert_eq!(after["max_task"]["trace_available"], true);
    let stages = after["max_task"]["task_trace"]["stages"]
        .as_array()
        .unwrap();
    let blocked = stages
        .iter()
        .find(|s| s["phase"] == "delta.behavior_publish")
        .unwrap();
    assert_eq!(blocked["event_id"], "depth:BTCUSDT:1");
    assert!(blocked["wall_us"].as_u64().unwrap() >= 300_000, "{blocked}");
    assert!(
        events
            .iter()
            .any(|e| e["event_code"] == "compute.slow" && e["event_id"] == "depth:BTCUSDT:1")
    );
}

#[tokio::test]
async fn obsolete_generation_does_not_invent_publication_timings() {
    let mut fixture = fixture();
    let capture = Capture::default();
    let dispatch = tracing::Dispatch::new(capture.clone());
    let frame = input(1, 20, Arc::from([]), Arc::from([]));
    let start = frame.execution_since_ms.unwrap();
    let end = frame.metadata.transaction_time_ms.unwrap();
    fixture.state.trade(
        trade(1, DateTime::from_timestamp_millis(start - 1).unwrap()),
        true,
    );
    fixture.state.trade(
        trade(2, DateTime::from_timestamp_millis(end + 1).unwrap()),
        true,
    );
    let worker = OrderedAnalysisWorker::start(
        fixture.state,
        8,
        4,
        DepthAnalysisState::reset,
        DepthAnalysisState::finish,
        || {},
    )
    .unwrap();
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let initial_dispatch = dispatch.clone();
    worker.offer(true, move |state, generation| {
        entered_tx.send(()).unwrap();
        release_rx.recv().unwrap();
        tracing::dispatcher::with_default(&initial_dispatch, || state.depth(frame, generation));
    });
    entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    worker.reset();
    release_tx.send(()).unwrap();
    fixture
        .delta_ready_rx
        .recv_timeout(Duration::from_secs(2))
        .unwrap();
    let commit_dispatch = dispatch.clone();
    worker.offer(false, move |state, generation| {
        tracing::dispatcher::with_default(&commit_dispatch, || state.tick(generation))
    });
    let (done_tx, done_rx) = mpsc::channel();
    worker.offer(false, move |_, _| done_tx.send(()).unwrap());
    done_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    worker.shutdown().unwrap();
    fixture.maintenance.shutdown().await.unwrap();
    fixture.maintenance_task.await.unwrap();
    assert!(!fixture.root.join("delta.csv").exists());
    std::fs::remove_dir_all(fixture.root).unwrap();
    let events = capture.0.lock().unwrap();
    let rejected = events
        .iter()
        .find(|e| e["event_code"] == "compute.rejected" && e["module"] == "liquidity-depth-delta")
        .unwrap();
    assert_eq!(
        rejected["fields"]["rejection_reason"],
        "ANALYSIS_GENERATION_OBSOLETE"
    );
    let phases = &rejected["fields"]["quality"]["phases"];
    assert!(phases["row_build"]["wall_us"].is_u64());
    assert!(phases["recorder_enqueue"].is_null());
    assert!(phases["behavior_publish"].is_null());
}
