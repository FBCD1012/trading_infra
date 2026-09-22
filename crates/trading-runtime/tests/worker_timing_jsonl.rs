// Exercise the actual private diagnostic implementation without adding a
// public production API solely for a test or sharing a global test subscriber.
#[path = "../src/liquidity_worker_diagnostics.rs"]
mod liquidity_worker_diagnostics;
use liquidity_worker_diagnostics::{TaskCompletion, TaskKind, WorkerDiagnostics};
use trading_infra::observability::{
    ObservabilitySettings, ProcessIdentity, compute::ComputeIntervalMeasurement,
    init_observability, read_events,
};

#[test]
fn worker_slow_jsonl_preserves_null_cpu_and_separate_same_named_instances() {
    let root = std::env::temp_dir().join(format!("worker-timing-jsonl-{}", std::process::id()));
    let guard = init_observability(
        ObservabilitySettings {
            directory: root.clone(),
            debug_enabled: false,
            terminal_enabled: false,
            ..Default::default()
        },
        ProcessIdentity::with_ids("test", "worker-session", "worker-run"),
    )
    .unwrap();
    let first = WorkerDiagnostics::default();
    let second = WorkerDiagnostics::default();
    for worker in [&first, &second] {
        worker.emit_completion(
            "same-worker",
            TaskCompletion {
                id: 1,
                kind: TaskKind::Trade,
                epoch: 2,
                queue_wait_us: 0,
                measured: ComputeIntervalMeasurement {
                    wall_us: 100_000,
                    thread_cpu_us: None,
                },
                panicked: false,
            },
        );
    }
    first.emit_completion(
        "same-worker",
        TaskCompletion {
            id: 2,
            kind: TaskKind::Tick,
            epoch: 2,
            queue_wait_us: 0,
            measured: ComputeIntervalMeasurement {
                wall_us: 100_000,
                thread_cpu_us: Some(0),
            },
            panicked: false,
        },
    );
    drop(guard);
    let events = read_events(&root).unwrap();
    let slow: Vec<_> = events
        .iter()
        .filter(|e| e.event_code == "worker.task_slow")
        .collect();
    assert_eq!(slow.len(), 3, "{events:?}");
    assert_ne!(
        slow[0].fields["worker_instance_id"],
        slow[1].fields["worker_instance_id"]
    );
    for event in &slow[..2] {
        assert_eq!(event.module, "trading_runtime::liquidity_analysis_worker");
        assert!(event.fields.get("thread_cpu_us").unwrap().is_null());
        assert_eq!(event.fields["cpu_time_available"], false);
    }
    assert_eq!(slow[2].fields["thread_cpu_us"], 0);
    assert_eq!(slow[2].fields["cpu_time_available"], true);
    std::fs::remove_dir_all(root).unwrap();
}
