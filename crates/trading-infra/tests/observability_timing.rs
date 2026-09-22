use trading_infra::observability::{
    ObservabilitySettings, ProcessIdentity,
    compute::{ComputeIntervalMeasurement, ComputeObserver, ComputeOperation, ComputeOutput},
    init_observability, read_events,
};

#[test]
fn slow_measured_events_survive_disabled_debug_and_error_aggregation() {
    let root = std::env::temp_dir().join(format!("slow-compute-test-{}", std::process::id()));
    let guard = init_observability(
        ObservabilitySettings {
            directory: root.clone(),
            debug_enabled: false,
            terminal_enabled: false,
            ..Default::default()
        },
        ProcessIdentity::with_ids("test", "timing-session", "timing-run"),
    )
    .unwrap();
    let observer = ComputeObserver::new(
        ProcessIdentity::with_ids("test", "timing-session", "timing-run"),
        "timing-test",
        "v1",
    );
    for id in ["depth-1", "depth-2"] {
        observer
            .begin(ComputeOperation::new("delta").with_event_id(id))
            .complete_measured(
                ComputeOutput::new("depth.v3").with_quality("changed_rows", 46),
                ComputeIntervalMeasurement {
                    wall_us: 476_000,
                    thread_cpu_us: Some(1000),
                },
            );
    }
    observer
        .begin(ComputeOperation::new("delta").with_event_id("obsolete"))
        .reject_measured(
            "ANALYSIS_GENERATION_OBSOLETE",
            "publication was not admitted",
            ComputeOutput::new("depth.v3").with_quality(
                "phases",
                serde_json::json!({"recorder_enqueue":null,"behavior_publish":null}),
            ),
            ComputeIntervalMeasurement {
                wall_us: 100_000,
                thread_cpu_us: None,
            },
        );
    drop(observer);
    drop(guard);
    let events = read_events(&root).unwrap();
    let slow: Vec<_> = events
        .iter()
        .filter(|e| e.event_code == "compute.slow")
        .collect();
    assert_eq!(slow.len(), 3, "{events:?}");
    assert!(!events.iter().any(|e| e.event_code == "compute.completed"));
    assert_ne!(
        slow[0].fields["operation_id"],
        slow[1].fields["operation_id"]
    );
    for event in slow
        .iter()
        .filter(|e| e.event_id.as_deref() != Some("obsolete"))
    {
        assert_eq!(event.schema, "observability_event.v1");
        assert_eq!(event.level, "WARN");
        assert_eq!(event.fields["quality"]["timing"]["wall_us"], 476_000);
        assert_eq!(event.fields["quality"]["timing"]["thread_cpu_us"], 1000);
        assert_eq!(event.fields["quality"]["changed_rows"], 46);
    }
    let rejected = events
        .iter()
        .find(|e| e.event_code == "compute.rejected")
        .unwrap();
    assert_eq!(rejected.fields["status"], "rejected");
    assert_eq!(
        rejected.fields["rejection_reason"],
        "ANALYSIS_GENERATION_OBSOLETE"
    );
    assert!(rejected.fields["quality"]["timing"]["thread_cpu_us"].is_null());
    std::fs::remove_dir_all(root).unwrap();
}
