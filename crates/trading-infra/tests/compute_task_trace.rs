use trading_infra::observability::compute::{DiagnosticStage, TaskTraceCapture};

#[test]
fn four_hundred_ms_wait_is_attributed_without_debug_subscriber() {
    for phase in [
        "worker.dispatch",
        "worker.state_reset",
        "delta.row_build",
        "delta.behavior_windows",
        "delta.recorder_enqueue",
        "delta.behavior_publish",
        "delta.diagnostic_output",
        "delta.maintenance_enqueue",
        "depth.input_prepare",
        "wall.attribution",
        "wall.topology",
        "wall.candidates",
        "wall.lifecycle",
        "depth.context_enqueue",
        "depth.snapshot",
        "depth.publication_enqueue",
        "depth.diagnostic_output",
        "diagnostic.begin",
        "diagnostic.finish",
    ] {
        let capture = TaskTraceCapture::begin();
        {
            let _parent = DiagnosticStage::start("complete_delta", Some("depth:test:17"));
            let _phase = DiagnosticStage::start(phase, None);
            std::thread::sleep(std::time::Duration::from_millis(400));
        }
        let trace = capture.finish();
        let slow = trace.stages.iter().find(|s| s.phase == phase).unwrap();
        assert!(slow.wall_us >= 390_000, "{trace:?}");
        assert_eq!(slow.event_id.as_deref(), Some("depth:test:17"));
        assert!(slow.parent_id.is_some());
        assert_eq!(trace.omitted_stages, 0);
        assert!(trace.covered_us <= trace.elapsed_us);
        assert!(trace.covered_us >= slow.wall_us);
        assert!(
            trace.covered_us < slow.wall_us + 100_000,
            "nested time counted twice"
        );
    }
}

#[test]
fn panic_keeps_finished_and_unwound_stages_and_multiple_event_ids() {
    let capture = TaskTraceCapture::begin();
    let result = std::panic::catch_unwind(|| {
        {
            let _first = DiagnosticStage::start("delta", Some("depth:1"));
        }
        let _second = DiagnosticStage::start("delta", Some("depth:2"));
        panic!("diagnostic test");
    });
    assert!(result.is_err());
    let trace = capture.finish();
    assert_eq!(trace.stages.len(), 2);
    assert_eq!(trace.stages[0].event_id.as_deref(), Some("depth:1"));
    assert_eq!(trace.stages[1].event_id.as_deref(), Some("depth:2"));
    assert!(trace.stages[1].panicked);
}

#[test]
fn bounded_capture_reports_truncation_and_does_not_leak_into_next_task() {
    let capture = TaskTraceCapture::begin();
    for _ in 0..300 {
        let _stage = DiagnosticStage::start("stage", None);
    }
    let trace = capture.finish();
    assert_eq!(trace.stages.len(), 256);
    assert_eq!(trace.omitted_stages, 44);
    assert!(TaskTraceCapture::begin().finish().stages.is_empty());
}

#[test]
fn real_mutex_acquisition_wait_is_separate_from_hold() {
    use trading_infra::observability::compute::diagnostic_mutex_lock;
    let lock = std::sync::Arc::new(std::sync::Mutex::new(0));
    let held = lock.lock().unwrap();
    let child_lock = lock.clone();
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let child = std::thread::spawn(move || {
        let capture = TaskTraceCapture::begin();
        let _parent = DiagnosticStage::start("maintenance", Some("depth:lock"));
        entered_tx.send(()).unwrap();
        {
            let mut guard = diagnostic_mutex_lock(&child_lock, "schedule").unwrap();
            *guard += 1;
        }
        drop(_parent);
        capture.finish()
    });
    entered_rx.recv().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(400));
    drop(held);
    let trace = child.join().unwrap();
    let wait = trace
        .stages
        .iter()
        .find(|s| s.phase == "schedule.wait")
        .unwrap();
    let hold = trace
        .stages
        .iter()
        .find(|s| s.phase == "schedule.hold")
        .unwrap();
    assert!(wait.wall_us >= 390_000, "{trace:?}");
    assert!(hold.start_us >= wait.end_us);
}
