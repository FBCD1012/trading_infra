use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use trading_system::{
    alpha::ten_minute_m0_probability::{
        FrozenM0ProbabilityModelV1, M0ModelKind, M0TrainingSummary,
    },
    app::ten_minute_m0_cli::{format_m0_runtime_file, format_m0_runtime_snapshot},
    app::ten_minute_m0_probability::{
        M0_RUNTIME_SCHEMA_VERSION, M0RuntimeChannelV1, M0RuntimeSnapshotV1, M0RuntimeValidationV1,
    },
    research::{
        ten_minute_m0_probability::{load_m0_model, persist_m0_model_atomic},
        ten_minute_m0_validation::{
            M0ProbabilityReadiness, M0ValidationReport, M0ValidationStateV1,
            load_m0_validation_state, persist_m0_validation_state_atomic,
        },
    },
};

static FIXTURE_SEQUENCE: AtomicU64 = AtomicU64::new(0);

struct FixtureDir(PathBuf);

impl FixtureDir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "ten-minute-m0-cli-{}-{}",
            std::process::id(),
            FIXTURE_SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for FixtureDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn model(version: &str, protocol: &str) -> FrozenM0ProbabilityModelV1 {
    FrozenM0ProbabilityModelV1 {
        schema_version: "ten-minute-m0-probability-model.v1".to_string(),
        model_version: version.to_string(),
        model_kind: M0ModelKind::Internal,
        protocol_hash: protocol.to_string(),
        trained_through_ms: 1_000,
        feature_specs: Vec::new(),
        coefficients: vec![0.0],
        platt_intercept: 0.0,
        platt_slope: 1.0,
        training_summary: M0TrainingSummary::default(),
    }
}

#[test]
fn model_and_validation_state_round_trip_through_atomic_json() {
    let fixture = FixtureDir::new();
    let model_path = fixture.path("nested/internal.json");
    let state_path = fixture.path("nested/validation.json");
    let protocol = "sha256:test-protocol";
    let expected_model = model("m0-test-v1", protocol);
    persist_m0_model_atomic(
        &model_path,
        &expected_model,
        M0ModelKind::Internal,
        protocol,
    )
    .expect("persist model");
    assert_eq!(
        load_m0_model(&model_path, M0ModelKind::Internal, protocol).expect("load model"),
        expected_model
    );

    let state = M0ValidationStateV1 {
        schema_version: "ten-minute-m0-validation.v1".to_string(),
        protocol_hash: protocol.to_string(),
        internal_model_version: "m0-test-v1".to_string(),
        poly_model_version: None,
        frozen_at_ms: 2_000,
        sealed_oos_internal_events: Vec::new(),
        sealed_oos_poly_events: Vec::new(),
        sealed_oos_report: empty_validation_report(),
        future_internal_events: Vec::new(),
        future_poly_events: Vec::new(),
        future_report: M0ValidationReport {
            readiness: M0ProbabilityReadiness::ResearchProbability,
            internal: Default::default(),
            session_events: Default::default(),
            volatility_events: Default::default(),
            slice_metrics: Default::default(),
            poly_comparison: None,
            blockers: vec!["events<240".to_string()],
        },
    };
    persist_m0_validation_state_atomic(&state_path, &state, protocol)
        .expect("persist validation state");
    assert_eq!(
        load_m0_validation_state(&state_path, protocol).expect("load validation state"),
        state
    );
    assert!(fs::read_to_string(state_path).unwrap().ends_with('\n'));
}

fn empty_validation_report() -> M0ValidationReport {
    M0ValidationReport {
        readiness: M0ProbabilityReadiness::ResearchProbability,
        internal: Default::default(),
        session_events: Default::default(),
        volatility_events: Default::default(),
        slice_metrics: Default::default(),
        poly_comparison: None,
        blockers: Vec::new(),
    }
}

#[test]
fn invalid_candidate_never_replaces_the_previous_model() {
    let fixture = FixtureDir::new();
    let path = fixture.path("internal.json");
    let protocol = "sha256:test-protocol";
    persist_m0_model_atomic(
        &path,
        &model("stable", protocol),
        M0ModelKind::Internal,
        protocol,
    )
    .expect("persist stable model");
    let before = fs::read(&path).unwrap();

    let error = persist_m0_model_atomic(
        &path,
        &model("invalid-candidate", "sha256:wrong"),
        M0ModelKind::Internal,
        protocol,
    )
    .expect_err("protocol mismatch must be rejected before replacement");

    assert!(error.to_string().contains("protocol"));
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_no_temporary_files(&fixture.0);
}

fn assert_no_temporary_files(root: &Path) {
    for entry in fs::read_dir(root).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_dir() {
            assert_no_temporary_files(&entry.path());
        } else {
            assert!(
                !entry.file_name().to_string_lossy().contains(".tmp."),
                "temporary file was left behind: {}",
                entry.path().display()
            );
        }
    }
}

fn runtime_snapshot(readiness: M0ProbabilityReadiness) -> M0RuntimeSnapshotV1 {
    M0RuntimeSnapshotV1 {
        schema_version: M0_RUNTIME_SCHEMA_VERSION.to_string(),
        generated_at_ms: 1_800_000_000_000,
        event_cluster_id: "tmp-event-v1-1800000000000".to_string(),
        window_start_ms: 1_800_000_000_000,
        target_settlement_ms: 1_800_000_600_000,
        protocol_hash: "sha256:test-protocol".to_string(),
        raw_structural_up_probability: Some(0.54),
        internal: M0RuntimeChannelV1 {
            available: true,
            model_version: Some("internal-v1".to_string()),
            up_probability: Some(0.562),
            down_probability: Some(0.438),
            blockers: Vec::new(),
        },
        poly: M0RuntimeChannelV1 {
            available: true,
            model_version: Some("poly-v1".to_string()),
            up_probability: Some(0.581),
            down_probability: Some(0.419),
            blockers: Vec::new(),
        },
        validation: M0RuntimeValidationV1 {
            readiness,
            future_events: 231,
            required_future_events: 240,
            metrics: trading_system::research::ten_minute_m0_validation::M0MetricSummary {
                events: 231,
                brier: 0.238,
                log_loss: 0.664,
                ece: 0.031,
                ..Default::default()
            },
            blockers: vec!["events<240".to_string()],
        },
        order_book_ready: true,
        poly_quote_age_ms: Some(500),
        blockers: vec!["events<240".to_string()],
    }
}

#[test]
fn monitor_formats_provisional_validated_stale_and_missing_model_states() {
    let provisional = format_m0_runtime_snapshot(
        &runtime_snapshot(M0ProbabilityReadiness::ResearchProbability),
        1_800_000_000_500,
    );
    assert!(provisional.contains("Internal UP 56.2% / DOWN 43.8%"));
    assert!(provisional.contains("OOS验证中"));
    assert!(provisional.contains("231/240"));
    assert!(provisional.contains("研究概率 · 非实盘指令"));

    let mut validated = runtime_snapshot(M0ProbabilityReadiness::FutureOosPassed);
    validated.validation.future_events = 286;
    validated.validation.metrics.events = 286;
    validated.validation.blockers.clear();
    validated.blockers.clear();
    let validated = format_m0_runtime_snapshot(&validated, 1_800_000_000_500);
    assert!(validated.contains("已通过未来 OOS"));
    assert!(validated.contains("预测 UP 56.2% / DOWN 43.8%"));

    let mut stale = runtime_snapshot(M0ProbabilityReadiness::ResearchProbability);
    stale.poly.available = false;
    stale.poly.up_probability = None;
    stale.poly.down_probability = None;
    stale.poly.blockers = vec!["poly_quote_stale".to_string()];
    stale.poly_quote_age_ms = Some(3_400);
    let stale = format_m0_runtime_snapshot(&stale, 1_800_000_000_500);
    assert!(stale.contains("Poly增强"));
    assert!(stale.contains("报价陈旧 3.4s"));

    let mut missing = runtime_snapshot(M0ProbabilityReadiness::ResearchProbability);
    missing.internal = M0RuntimeChannelV1 {
        blockers: vec!["failed to read M0 model".to_string()],
        ..Default::default()
    };
    let missing = format_m0_runtime_snapshot(&missing, 1_800_000_000_500);
    assert!(missing.contains("Internal不可用"));
    assert!(missing.contains("failed to read M0 model"));
}

#[test]
fn monitor_missing_file_waits_for_main_pipeline_and_source_is_read_only() {
    let fixture = FixtureDir::new();
    let output = format_m0_runtime_file(&fixture.path("missing.json"), 1_800_000_000_500);
    assert!(output.contains("等待主管道数据源"));

    let monitor_source = include_str!("../src/app/ten_minute_m0_cli.rs");
    for forbidden in [
        "app::run(",
        "liquidity_serve",
        "ProcessCommand",
        "std::process::Command",
        "restart",
        "supervisor",
    ] {
        assert!(
            !monitor_source.contains(forbidden),
            "read-only monitor contains forbidden behavior: {forbidden}"
        );
    }
}
