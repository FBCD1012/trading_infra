use std::{path::PathBuf, time::Duration};

use trading_infra::observability::{
    HealthState, ModuleContext, ModuleDescriptor, ModuleKind, OBSERVABILITY_EVENT_SCHEMA_V1,
    ObservabilityFollower, ObservabilityLayer, ObservabilityQuery, ObservabilitySettings,
    ProcessIdentity,
    compute::{ComputeInput, ComputeObserver, ComputeOperation, ComputeOutput},
    doctor_observability, init_observability, query_events, read_events, redact_sensitive,
};

#[test]
fn defaults_match_the_local_observability_contract() {
    let settings = ObservabilitySettings::default();

    assert_eq!(settings.directory, PathBuf::from("logs/observability"));
    assert_eq!(settings.debug_sample_interval, Duration::from_secs(1));
    assert_eq!(settings.duplicate_error_window, Duration::from_secs(60));
    assert_eq!(settings.trace_max_duration, Duration::from_secs(15 * 60));
    assert_eq!(settings.retention_days, 7);
    assert_eq!(settings.max_total_bytes, 2 * 1024 * 1024 * 1024);
    assert!(settings.debug_enabled);
    assert!(settings.terminal_enabled);
    assert_eq!(settings.minimum_free_bytes, 1024 * 1024 * 1024);
}

#[test]
fn query_filters_by_correlation_fields() {
    let identity = ProcessIdentity::with_ids("query-test", "session-query", "run-query");
    let context = ModuleContext::new(
        identity,
        ModuleDescriptor::new(
            "path-raw",
            ObservabilityLayer::Research,
            "v3",
            ModuleKind::ResearchTask,
        ),
    )
    .with_symbol("BTCUSDT")
    .with_window_id("window-match");
    let matching = context.event(tracing::Level::INFO, "research.persist", "stored");
    let other = context.clone().with_window_id("window-other").event(
        tracing::Level::INFO,
        "research.persist",
        "stored",
    );
    let query = ObservabilityQuery {
        session_id: Some("session-query".to_owned()),
        module: Some("path-raw".to_owned()),
        window_id: Some("window-match".to_owned()),
        ..ObservabilityQuery::default()
    };

    let filtered = query.apply(vec![other, matching]);
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].window_id.as_deref(), Some("window-match"));

    let missing = std::env::temp_dir().join("observability-query-missing");
    assert!(query_events(&missing, &query).is_err());
}

#[test]
fn query_session_includes_events_linked_from_a_reused_process() {
    let context = ModuleContext::new(
        ProcessIdentity::with_ids("gateway", "older-service-session", "gateway-run"),
        ModuleDescriptor::new(
            "binance-rest-gateway",
            ObservabilityLayer::Infrastructure,
            "v2",
            ModuleKind::Gateway,
        ),
    );
    let mut linked = context.event(tracing::Level::DEBUG, "market.ingest.completed", "request");
    linked.fields.insert(
        "request_session_id".to_owned(),
        "path-session".to_owned().into(),
    );
    let query = ObservabilityQuery {
        session_id: Some("path-session".to_owned()),
        ..ObservabilityQuery::default()
    };

    let filtered = query.apply(vec![linked]);
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].run_id, "gateway-run");
}

#[test]
fn query_session_expands_transitive_source_sessions() {
    let path = ModuleContext::new(
        ProcessIdentity::with_ids("path", "path-session", "path-run"),
        ModuleDescriptor::new(
            "path-source",
            ObservabilityLayer::Analysis,
            "v1",
            ModuleKind::Analyzer,
        ),
    );
    let mut bridge = path.event(
        tracing::Level::DEBUG,
        "analysis.evaluate.completed",
        "snapshot consumed",
    );
    bridge.fields.insert(
        "source_session_id".to_owned(),
        "liquidity-session".to_owned().into(),
    );
    let gateway = ModuleContext::new(
        ProcessIdentity::with_ids("gateway", "liquidity-session", "gateway-run"),
        ModuleDescriptor::new(
            "binance-rest-gateway",
            ObservabilityLayer::Infrastructure,
            "v2",
            ModuleKind::Gateway,
        ),
    )
    .event(
        tracing::Level::DEBUG,
        "market.ingest.completed",
        "upstream response",
    );
    let sibling = ModuleContext::new(
        ProcessIdentity::with_ids("path", "other-path-session", "other-path-run"),
        ModuleDescriptor::new(
            "path-source",
            ObservabilityLayer::Analysis,
            "v1",
            ModuleKind::Analyzer,
        ),
    );
    let mut sibling = sibling.event(
        tracing::Level::DEBUG,
        "analysis.evaluate.completed",
        "other consumer snapshot",
    );
    sibling.fields.insert(
        "source_session_id".to_owned(),
        "liquidity-session".to_owned().into(),
    );
    let query = ObservabilityQuery {
        session_id: Some("path-session".to_owned()),
        ..ObservabilityQuery::default()
    };

    let filtered = query.apply(vec![gateway, sibling, bridge]);
    assert_eq!(filtered.len(), 2);
    assert!(
        filtered
            .iter()
            .any(|event| event.event_code == "market.ingest.completed")
    );
    assert!(
        filtered
            .iter()
            .all(|event| event.session_id != "other-path-session")
    );
}

#[test]
fn query_keeps_only_the_most_recent_requested_events() {
    let query = ObservabilityQuery {
        limit: 2,
        ..ObservabilityQuery::default()
    };
    let context = ModuleContext::new(
        ProcessIdentity::with_ids("query-test", "session-query", "run-query"),
        ModuleDescriptor::new(
            "path-raw",
            ObservabilityLayer::Research,
            "v3",
            ModuleKind::ResearchTask,
        ),
    );
    let events = (0..3)
        .map(|index| context.event(tracing::Level::INFO, format!("test.event.{index}"), "event"))
        .collect();

    let filtered = query.apply(events);
    assert_eq!(filtered.len(), 2);
    assert_eq!(filtered[0].event_code, "test.event.1");
    assert_eq!(filtered[1].event_code, "test.event.2");
}

#[test]
fn query_compares_rfc3339_bounds_as_instants() {
    let context = ModuleContext::new(
        ProcessIdentity::with_ids("query-test", "session-query", "run-query"),
        ModuleDescriptor::new(
            "path-raw",
            ObservabilityLayer::Research,
            "v3",
            ModuleKind::ResearchTask,
        ),
    );
    let mut before = context.event(tracing::Level::INFO, "test.before", "before");
    before.timestamp = "2026-09-15T00:15:00Z".to_owned();
    let mut inside = context.event(tracing::Level::INFO, "test.inside", "inside");
    inside.timestamp = "2026-09-15T00:45:00Z".to_owned();
    let query = ObservabilityQuery {
        since: Some("2026-09-15T08:30:00+08:00".to_owned()),
        until: Some("2026-09-15T09:00:00+08:00".to_owned()),
        ..ObservabilityQuery::default()
    };

    let filtered = query.apply(vec![before, inside]);
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].event_code, "test.inside");
}

#[test]
fn follower_continues_when_hourly_rotation_reuses_the_active_path() {
    use std::io::Write;

    use flate2::{Compression, write::GzEncoder};

    let directory = std::env::temp_dir().join(format!(
        "trading-observability-follower-test-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).expect("test directory created");
    let active = directory.join("service.run.active.jsonl");
    let archived = directory.join("service.run.20260915T01.jsonl.gz");
    let context = ModuleContext::new(
        ProcessIdentity::with_ids("query-test", "session-query", "run-query"),
        ModuleDescriptor::new(
            "path-raw",
            ObservabilityLayer::Research,
            "v3",
            ModuleKind::ResearchTask,
        ),
    );
    let first = context.event(tracing::Level::INFO, "test.first", "first");
    let second = context.event(tracing::Level::INFO, "test.second", "second");
    std::fs::write(
        &active,
        format!("{}\n", serde_json::to_string(&first).expect("first JSON")),
    )
    .expect("first active log written");

    let mut follower = ObservabilityFollower::new(directory.clone());
    let initial = follower
        .poll(&ObservabilityQuery::default())
        .expect("first poll");
    assert_eq!(initial.len(), 1);
    let target = std::fs::File::create(&archived).expect("archive created");
    let mut encoder = GzEncoder::new(target, Compression::fast());
    encoder
        .write_all(format!("{}\n", serde_json::to_string(&first).unwrap()).as_bytes())
        .expect("archive written");
    encoder.finish().expect("archive finalized");
    // Truncate and rewrite the same file so its identity is preserved. The
    // prefix digest, rather than a lucky inode change, must detect replacement.
    std::fs::write(
        &active,
        format!("{}\n", serde_json::to_string(&second).expect("second JSON")),
    )
    .expect("new active log written");

    let after_rotation = follower
        .poll(&ObservabilityQuery::default())
        .expect("poll after rotation");
    assert_eq!(after_rotation.len(), 1);
    assert_eq!(after_rotation[0].event_code, "test.second");
    std::fs::remove_dir_all(directory).expect("test directory removed");
}

#[test]
fn follower_backfills_bounded_source_history_when_link_appears_later() {
    let directory = std::env::temp_dir().join(format!(
        "trading-observability-linked-follower-test-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).unwrap();
    let active = directory.join("service.run.active.jsonl");
    let source = ModuleContext::new(
        ProcessIdentity::with_ids("gateway", "liquidity-session", "source-run"),
        ModuleDescriptor::new(
            "gateway",
            ObservabilityLayer::Infrastructure,
            "v1",
            ModuleKind::Gateway,
        ),
    )
    .event(tracing::Level::DEBUG, "market.ingest.completed", "source");
    std::fs::write(
        &active,
        format!("{}\n", serde_json::to_string(&source).unwrap()),
    )
    .unwrap();
    let query = ObservabilityQuery {
        session_id: Some("path-session".to_owned()),
        ..ObservabilityQuery::default()
    };
    let mut follower = ObservabilityFollower::new(directory.clone());
    assert!(follower.poll(&query).unwrap().is_empty());

    let path = ModuleContext::new(
        ProcessIdentity::with_ids("path", "path-session", "path-run"),
        ModuleDescriptor::new(
            "path-source",
            ObservabilityLayer::Analysis,
            "v1",
            ModuleKind::Analyzer,
        ),
    );
    let mut bridge = path.event(
        tracing::Level::DEBUG,
        "analysis.evaluate.completed",
        "bridge",
    );
    bridge.fields.insert(
        "source_session_id".to_owned(),
        "liquidity-session".to_owned().into(),
    );
    use std::io::Write as _;
    writeln!(
        std::fs::OpenOptions::new()
            .append(true)
            .open(&active)
            .unwrap(),
        "{}",
        serde_json::to_string(&bridge).unwrap()
    )
    .unwrap();

    let events = follower.poll(&query).unwrap();
    assert_eq!(events.len(), 2);
    assert!(
        events
            .iter()
            .any(|event| event.event_code == "market.ingest.completed")
    );
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn follower_recovers_an_unread_tail_from_the_hourly_archive() {
    use std::io::Write;

    use flate2::{Compression, write::GzEncoder};

    let directory = std::env::temp_dir().join(format!(
        "trading-observability-follower-tail-test-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).expect("test directory created");
    let active = directory.join("service.run.active.jsonl");
    let archive = directory.join("service.run.20260915T01.jsonl.gz");
    let context = ModuleContext::new(
        ProcessIdentity::with_ids("query-test", "session-query", "run-query"),
        ModuleDescriptor::new(
            "path-raw",
            ObservabilityLayer::Research,
            "v3",
            ModuleKind::ResearchTask,
        ),
    );
    let first =
        serde_json::to_string(&context.event(tracing::Level::INFO, "test.first", "first")).unwrap();
    let second =
        serde_json::to_string(&context.event(tracing::Level::INFO, "test.second", "second"))
            .unwrap();
    let third =
        serde_json::to_string(&context.event(tracing::Level::INFO, "test.third", "third")).unwrap();
    std::fs::write(&active, format!("{first}\n{second}"))
        .expect("active log with partial tail written");
    let mut follower = ObservabilityFollower::new(directory.clone());
    assert_eq!(
        follower.poll(&ObservabilityQuery::default()).unwrap().len(),
        1
    );

    let target = std::fs::File::create(&archive).unwrap();
    let mut encoder = GzEncoder::new(target, Compression::fast());
    encoder
        .write_all(format!("{first}\n{second}\n").as_bytes())
        .unwrap();
    encoder.finish().unwrap();
    std::fs::remove_file(&active).unwrap();
    std::fs::write(&active, format!("{third}\n")).unwrap();

    let recovered = follower.poll(&ObservabilityQuery::default()).unwrap();
    assert_eq!(
        recovered
            .iter()
            .map(|event| event.event_code.as_str())
            .collect::<Vec<_>>(),
        vec!["test.second", "test.third"]
    );
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn follower_keeps_cursor_until_an_in_progress_archive_is_published() {
    use std::io::Write;

    use flate2::{Compression, write::GzEncoder};

    let directory = std::env::temp_dir().join(format!(
        "trading-observability-follower-publish-gap-test-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).unwrap();
    let active = directory.join("service.run.active.jsonl");
    let finalizing = directory.join("service.run.20260915T01.jsonl.finalizing");
    let archive = directory.join("service.run.20260915T01.jsonl.gz");
    let context = ModuleContext::new(
        ProcessIdentity::with_ids("query-test", "session-query", "run-query"),
        ModuleDescriptor::new(
            "path-raw",
            ObservabilityLayer::Research,
            "v3",
            ModuleKind::ResearchTask,
        ),
    );
    let first =
        serde_json::to_string(&context.event(tracing::Level::INFO, "test.first", "first")).unwrap();
    let second =
        serde_json::to_string(&context.event(tracing::Level::INFO, "test.second", "second"))
            .unwrap();
    let third =
        serde_json::to_string(&context.event(tracing::Level::INFO, "test.third", "third")).unwrap();
    std::fs::write(&active, format!("{first}\n{second}")).unwrap();
    let mut follower = ObservabilityFollower::new(directory.clone());
    assert_eq!(
        follower.poll(&ObservabilityQuery::default()).unwrap().len(),
        1
    );

    std::fs::rename(&active, &finalizing).unwrap();
    std::fs::write(&active, format!("{third}\n")).unwrap();
    assert!(
        follower
            .poll(&ObservabilityQuery::default())
            .unwrap()
            .is_empty()
    );
    let target = std::fs::File::create(&archive).unwrap();
    let mut encoder = GzEncoder::new(target, Compression::fast());
    encoder
        .write_all(format!("{first}\n{second}\n").as_bytes())
        .unwrap();
    encoder.finish().unwrap();
    std::fs::remove_file(finalizing).unwrap();

    let recovered = follower.poll(&ObservabilityQuery::default()).unwrap();
    assert_eq!(
        recovered
            .iter()
            .map(|event| event.event_code.as_str())
            .collect::<Vec<_>>(),
        vec!["test.second", "test.third"]
    );
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn protocol_event_contains_the_required_cross_process_identity() {
    let identity = ProcessIdentity::with_ids("path-raw", "session-a", "run-b");
    let descriptor = ModuleDescriptor::new(
        "path_window",
        ObservabilityLayer::Research,
        "v2",
        ModuleKind::ResearchTask,
    );
    let context = ModuleContext::new(identity, descriptor)
        .with_symbol("BTCUSDT")
        .with_window_id("window-42")
        .with_dataset_id("dataset-7")
        .with_model_id("path-risk-v2");

    let event = context.event(
        tracing::Level::INFO,
        "module.healthy",
        "path window collector healthy",
    );
    let json = serde_json::to_value(event).expect("event serializes");

    assert_eq!(json["schema"], OBSERVABILITY_EVENT_SCHEMA_V1);
    assert_eq!(json["service"], "path-raw");
    assert_eq!(json["module"], "path_window");
    assert_eq!(json["layer"], "research");
    assert_eq!(json["session_id"], "session-a");
    assert_eq!(json["run_id"], "run-b");
    assert_eq!(json["event_code"], "module.healthy");
    assert_eq!(json["symbol"], "BTCUSDT");
    assert_eq!(json["window_id"], "window-42");
    assert!(json["pid"].as_u64().is_some());
    assert!(json["timestamp"].as_str().is_some());
}

#[test]
fn secrets_and_sensitive_url_parameters_are_redacted() {
    let raw = "token=abc123 api_key=qwerty https://host/path?signature=deadbeef&symbol=BTCUSDT Authorization: Bearer top-secret json={\"token\":\"json-secret\"} Authorization: Basic base64-secret";
    let redacted = redact_sensitive(raw);

    assert!(!redacted.contains("abc123"));
    assert!(!redacted.contains("qwerty"));
    assert!(!redacted.contains("deadbeef"));
    assert!(!redacted.contains("top-secret"));
    assert!(!redacted.contains("json-secret"));
    assert!(!redacted.contains("base64-secret"));
    assert!(redacted.contains("symbol=BTCUSDT"));
    assert!(redacted.contains("[REDACTED]"));
}

#[test]
fn health_states_have_stable_wire_names() {
    assert_eq!(
        serde_json::to_string(&HealthState::Starting).unwrap(),
        "\"STARTING\""
    );
    assert_eq!(
        serde_json::to_string(&HealthState::Healthy).unwrap(),
        "\"HEALTHY\""
    );
    assert_eq!(
        serde_json::to_string(&HealthState::Degraded).unwrap(),
        "\"DEGRADED\""
    );
    assert_eq!(
        serde_json::to_string(&HealthState::Recovering).unwrap(),
        "\"RECOVERING\""
    );
    assert_eq!(
        serde_json::to_string(&HealthState::Unavailable).unwrap(),
        "\"UNAVAILABLE\""
    );
    assert_eq!(
        serde_json::to_string(&HealthState::Stopped).unwrap(),
        "\"STOPPED\""
    );
}

#[test]
fn structured_error_contains_the_complete_cause_chain() {
    use anyhow::Context;

    let identity = ProcessIdentity::with_ids("error-test", "session", "run");
    let context = ModuleContext::new(
        identity,
        ModuleDescriptor::new(
            "calculator",
            ObservabilityLayer::Compute,
            "v1",
            ModuleKind::Calculator,
        ),
    );
    let error = Err::<(), _>(anyhow::anyhow!("socket closed"))
        .context("market input unavailable")
        .unwrap_err();
    let event = context.error_event("compute.failed", "calculation failed", &error);

    assert_eq!(
        event.fields["error_causes"],
        serde_json::json!(["market input unavailable", "socket closed"])
    );
    assert!(
        event.fields["error_chain"]
            .as_str()
            .is_some_and(|chain| chain.contains("socket closed"))
    );
}

#[test]
fn compute_guard_persists_structured_events_and_flushes_on_drop() {
    let directory =
        std::env::temp_dir().join(format!("trading-observability-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&directory);
    let settings = ObservabilitySettings {
        directory: directory.clone(),
        duplicate_error_window: Duration::from_millis(10),
        ..ObservabilitySettings::default()
    };
    let identity = ProcessIdentity::with_ids("writer-test", "session-test", "run-test");
    let descriptor = ModuleDescriptor::new(
        "test-module",
        ObservabilityLayer::Infrastructure,
        "v1",
        ModuleKind::Runtime,
    );
    let context = ModuleContext::new(identity.clone(), descriptor.clone());
    let guard = init_observability(settings, identity).expect("observability starts");
    let compute = ComputeObserver::new(
        ProcessIdentity::with_ids("writer-test", "session-test", "run-test"),
        "liquidity-snapshot",
        "v1",
    );
    compute
        .begin(
            ComputeOperation::new("liquidity.snapshot")
                .with_symbol("BTCUSDT")
                .with_window_id("window-1")
                .with_input(ComputeInput::fresh("depth", 12)),
        )
        .complete(
            ComputeOutput::new("liquidity_api_snapshot.v1")
                .with_event_id("snapshot-1")
                .with_quality("execution_grade", true),
        );
    compute
        .begin(ComputeOperation::new("liquidity.rejected"))
        .reject("INPUT_STALE", "token=compute-secret input rejected");
    let compute_error = anyhow::anyhow!("source calculation exploded");
    compute
        .begin(ComputeOperation::new("liquidity.failed"))
        .fail(&compute_error);
    drop(compute.begin(ComputeOperation::new("liquidity.cancelled")));
    let observed_module = guard.module(descriptor);
    let subscriber_module = guard.module(ModuleDescriptor::new(
        "subscriber-test",
        ObservabilityLayer::Analysis,
        "v9",
        ModuleKind::Analyzer,
    ));
    observed_module.health(HealthState::Healthy, "test module ready");
    let mut direct = context.event(tracing::Level::WARN, "test.warning", "safe warning");
    direct.fields.insert(
        "nested".to_owned(),
        serde_json::json!({"authorization": "Bearer nested-secret"}),
    );
    direct
        .fields
        .insert("token".to_owned(), "top-level-secret".into());
    guard.record(direct).expect("event queued");
    tracing::warn!(
        event_code = "test.subscriber",
        module = "subscriber-test",
        "captured warning"
    );
    tracing::error!(
        event_code = "test.duplicate",
        module = "subscriber-test",
        "same error"
    );
    tracing::error!(
        event_code = "test.duplicate",
        module = "subscriber-test",
        "same error"
    );
    std::thread::sleep(Duration::from_millis(15));
    tracing::error!(
        event_code = "test.duplicate",
        module = "subscriber-test",
        "same error"
    );
    std::thread::sleep(Duration::from_millis(1_100));
    let running_health = trading_infra::observability::read_health_snapshot(&directory)
        .expect("running writer health");
    assert_eq!(running_health.writer_state, "RUNNING");
    assert!(!running_health.updated_at.is_empty());
    drop(observed_module);
    drop(subscriber_module);
    drop(guard);

    let events = read_events(&directory).expect("events readable");
    assert!(events.iter().any(|event| {
        event.event_code == "test.warning"
            && event.session_id == "session-test"
            && event.run_id == "run-test"
    }));
    let compute_started = events
        .iter()
        .find(|event| event.event_code == "compute.started")
        .expect("compute start persisted");
    let compute_completed = events
        .iter()
        .find(|event| event.event_code == "compute.completed")
        .expect("compute completion persisted");
    assert_eq!(compute_started.module, "liquidity-snapshot");
    assert_eq!(compute_started.symbol.as_deref(), Some("BTCUSDT"));
    assert_eq!(compute_started.window_id.as_deref(), Some("window-1"));
    assert_eq!(compute_started.fields["phase"], "liquidity.snapshot");
    assert_eq!(compute_started.fields["inputs"][0]["source"], "depth");
    assert_eq!(compute_started.fields["inputs"][0]["age_ms"], 12);
    assert_eq!(
        compute_started.fields["operation_id"],
        compute_completed.fields["operation_id"]
    );
    assert_eq!(compute_completed.event_id.as_deref(), Some("snapshot-1"));
    assert_eq!(
        compute_completed.protocol_version.as_deref(),
        Some("liquidity_api_snapshot.v1")
    );
    assert_eq!(compute_completed.fields["status"], "completed");
    assert!(compute_completed.fields["latency_ms"].as_u64().is_some());
    assert_eq!(compute_completed.fields["quality"]["execution_grade"], true);
    assert!(events.iter().any(|event| {
        event.event_code == "compute.rejected"
            && event.fields["status"] == "rejected"
            && event.fields["rejection_reason"] == "INPUT_STALE"
    }));
    assert!(events.iter().any(|event| {
        event.event_code == "compute.failed"
            && event.fields["status"] == "failed"
            && event.fields["error_chain"] == "source calculation exploded"
    }));
    assert!(events.iter().any(|event| {
        event.event_code == "compute.cancelled" && event.fields["status"] == "cancelled"
    }));
    assert!(events.iter().all(|event| {
        !serde_json::to_string(event)
            .expect("compute event JSON")
            .contains("compute-secret")
    }));
    assert!(events.iter().any(|event| {
        event.event_code == "test.subscriber"
            && event.module == "subscriber-test"
            && event.layer == ObservabilityLayer::Analysis
            && event.module_kind == ModuleKind::Analyzer
            && event.module_version == "v9"
    }));
    assert!(events.iter().all(|event| {
        !serde_json::to_string(event)
            .expect("event JSON")
            .contains("nested-secret")
            && !serde_json::to_string(event)
                .expect("event JSON")
                .contains("top-level-secret")
    }));
    assert!(
        events
            .iter()
            .any(|event| event.event_code == "test.subscriber")
    );
    assert_eq!(
        events
            .iter()
            .filter(|event| event.event_code == "test.duplicate")
            .count(),
        1
    );
    let summary = events
        .iter()
        .find(|event| event.event_code == "observability.error_summary")
        .expect("duplicate error summary");
    assert_eq!(summary.fields["suppressed_count"], 1);
    assert!(directory.join("health.json").is_file());
    let doctor = doctor_observability(&directory).expect("doctor report");
    assert!(doctor.healthy, "{doctor:?}");
    assert_eq!(doctor.registered_modules, 3);
    assert_eq!(doctor.unhealthy_writers, 0);

    std::fs::remove_dir_all(directory).expect("test directory removed");
}
