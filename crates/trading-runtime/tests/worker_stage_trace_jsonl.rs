#[path = "../src/liquidity_worker_diagnostics.rs"]
mod liquidity_worker_diagnostics;
use liquidity_worker_diagnostics::{TaskCompletion, TaskKind, WorkerDiagnostics};
use trading_infra::observability::{
    ObservabilitySettings, ProcessIdentity,
    compute::{ComputeIntervalTimer, DiagnosticStage, TaskTraceCapture},
    init_observability, read_events,
};

#[test]
fn slow_task_keeps_each_four_hundred_ms_stage_in_jsonl_with_debug_disabled() {
    let root = std::env::temp_dir().join(format!("worker-stage-jsonl-{}", std::process::id()));
    let guard = init_observability(
        ObservabilitySettings {
            directory: root.clone(),
            debug_enabled: false,
            terminal_enabled: false,
            ..Default::default()
        },
        ProcessIdentity::with_ids("test", "stage-session", "stage-run"),
    )
    .unwrap();
    let worker = WorkerDiagnostics::default();
    let phases = [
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
    ];
    for (i, phase) in phases.iter().enumerate() {
        let id = i as u64 + 1;
        worker.started(id, TaskKind::Depth, 2, 7);
        let timer = ComputeIntervalTimer::start();
        let capture = TaskTraceCapture::begin();
        {
            let _parent = DiagnosticStage::start("delta.complete", Some("depth:test:400"));
            let _stage = DiagnosticStage::start(phase, None);
            std::thread::sleep(std::time::Duration::from_millis(400));
        }
        let measured = timer.finish();
        let trace = capture.finish();
        worker.finished_with_trace(measured, false, Some(&trace));
        worker.emit_completion_traced(
            "analysis",
            TaskCompletion {
                id,
                kind: TaskKind::Depth,
                epoch: 2,
                queue_wait_us: 7,
                measured,
                panicked: false,
            },
            Some(&trace),
        );
    }
    let saved = worker.snapshot();
    assert_eq!(saved["max_task"]["trace_available"], true);
    assert_eq!(saved["max_task"]["task_trace"]["omitted_stages"], 0);
    worker.started(100, TaskKind::Trade, 2, 0);
    worker.finished(
        trading_infra::observability::compute::ComputeIntervalMeasurement {
            wall_us: 1,
            thread_cpu_us: Some(0),
        },
        false,
    );
    assert_eq!(worker.snapshot()["max_task"], saved["max_task"]);
    let capture = TaskTraceCapture::begin();
    assert!(
        std::panic::catch_unwind(|| {
            let _phase = DiagnosticStage::start("reset.partial", Some("depth:test:failed"));
            panic!("injected fast panic");
        })
        .is_err()
    );
    let trace = capture.finish();
    worker.emit_completion_traced(
        "analysis",
        TaskCompletion {
            id: 101,
            kind: TaskKind::Other,
            epoch: 2,
            queue_wait_us: 0,
            measured: trading_infra::observability::compute::ComputeIntervalMeasurement {
                wall_us: 10,
                thread_cpu_us: Some(0),
            },
            panicked: true,
        },
        Some(&trace),
    );
    drop(guard);
    let events = read_events(&root).unwrap();
    let slow: Vec<_> = events
        .iter()
        .filter(|e| e.event_code == "worker.task_slow")
        .collect();
    assert_eq!(slow.len(), phases.len(), "{events:?}");
    for (event, phase) in slow.iter().zip(phases) {
        assert_eq!(event.session_id, "stage-session");
        assert_eq!(event.fields["trace_available"], true);
        let stages = event.fields["task_trace"]["stages"].as_array().unwrap();
        let stage = stages.iter().find(|s| s["phase"] == phase).unwrap();
        assert_eq!(stage["event_id"], "depth:test:400");
        assert!(stage["wall_us"].as_u64().unwrap() >= 390_000);
        assert!(stage.get("thread_cpu_us").is_some());
    }
    let failed = events
        .iter()
        .find(|event| event.event_code == "worker.task_failed")
        .expect("fast panic evidence must persist with DEBUG disabled");
    assert_eq!(failed.level, "ERROR");
    assert_eq!(failed.fields["panicked"], true);
    assert_eq!(
        failed.fields["task_trace"]["stages"][0]["event_id"],
        "depth:test:failed"
    );
    std::fs::remove_dir_all(root).unwrap();
}
