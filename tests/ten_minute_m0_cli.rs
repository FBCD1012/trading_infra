use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};

use trading_system::{
    alpha::ten_minute_m0_probability::{
        FrozenM0ProbabilityModelV1, M0ModelKind, M0TrainingSummary,
    },
    alpha::{
        TenMinuteCrossMarketFeaturesV1, TenMinuteOrderBookFeaturesV1, TenMinutePricingContextV1,
    },
    app::ten_minute_m0_cli::{format_m0_runtime_file, format_m0_runtime_snapshot},
    app::ten_minute_m0_lead5m_oos_cli::format_lead5m_future_report,
    app::ten_minute_m0_probability::{
        M0_RUNTIME_SCHEMA_VERSION, M0RuntimeChannelV1, M0RuntimeSnapshotV1, M0RuntimeValidationV1,
    },
    config::Config,
    research::{
        ten_minute_candidates::state::{CandidateInputProtocol, candidate_protocol_hash},
        ten_minute_m0_lead5m_oos::{
            Lead5mFutureBootstrapV1, Lead5mFutureCalibrationV1, Lead5mFutureIdentityV1,
            Lead5mFutureMetricV1, Lead5mFutureReadinessV1, Lead5mFutureReportV1,
            Lead5mFutureRequirementsV1, Lead5mFutureStateV1,
        },
        ten_minute_m0_probability::{load_m0_model, persist_m0_model_atomic},
        ten_minute_m0_validation::{
            M0HistoricalEvaluationKind, M0ProbabilityReadiness, M0ValidationReport,
            M0ValidationStateV1, load_m0_validation_state, persist_m0_validation_state_atomic,
        },
    },
    types::TenMinuteBaseFeaturesV1,
};

fn lead5m_oos_status_fixture(
    readiness: Lead5mFutureReadinessV1,
) -> (Lead5mFutureStateV1, Lead5mFutureReportV1) {
    let identity = Lead5mFutureIdentityV1 {
        schema_version: "ten_minute_m0_lead5m_future_identity.v1".into(),
        validation_protocol_version: "ten_minute_m0_lead5m_future_oos.v1".into(),
        reference_dataset_id: "lead-reference".into(),
        reference_manifest_sha256: "sha256:manifest".into(),
        core_csv_sha256: "sha256:core".into(),
        reference_poly_source_sha256: Default::default(),
        reference_poly_source_cutoff_ms: 1_799_999_000_000,
        frozen_at_ms: 1_800_000_000_000,
        horizon_ms: 600_000,
        max_capture_delay_ms: 2_000,
        max_quote_age_ms: 2_000,
        max_spread: 0.10,
        settlement_price_source: "AggTradeLast".into(),
        settlement_price_protocol: "first-post-boundary-agg-trade.v1".into(),
        protocol_version: "poly-two-leg-time-v1".into(),
        feature_version: "poly-two-leg-context-v3-anchor".into(),
        fixed_half_probability: 0.5,
        frozen_training_rate: 0.51,
        volatility_low_upper_bps: 10.0,
        volatility_mid_upper_bps: 20.0,
        requirements: Lead5mFutureRequirementsV1::default(),
    };
    let state = Lead5mFutureStateV1 {
        schema_version: "ten_minute_m0_lead5m_future_state.v1".into(),
        identity,
        identity_sha256: "sha256:identity".into(),
        consumed_event_ids: Default::default(),
        audited_source_row_sha256: Default::default(),
        rejection_counts: Default::default(),
        generation: 1,
    };
    let report = Lead5mFutureReportV1 {
        schema_version: "ten_minute_m0_lead5m_future_report.v1".into(),
        identity_sha256: state.identity_sha256.clone(),
        readiness,
        admitted_events: 120,
        first_target_ms: Some(1_800_000_600_000),
        last_target_ms: Some(1_800_086_400_000),
        elapsed_hours: 23.83,
        session_counts: Default::default(),
        volatility_counts: Default::default(),
        active_quote: Lead5mFutureMetricV1 {
            events: 120,
            brier: 0.244,
            log_loss: 0.681,
            auc: Some(0.58),
        },
        fixed_half: Lead5mFutureMetricV1 {
            events: 120,
            brier: 0.25,
            log_loss: std::f64::consts::LN_2,
            auc: Some(0.5),
        },
        frozen_training_rate: Lead5mFutureMetricV1::default(),
        raw_structural: Lead5mFutureMetricV1::default(),
        calibration: Lead5mFutureCalibrationV1::default(),
        slice_metrics: Default::default(),
        bootstrap: Lead5mFutureBootstrapV1::default(),
        source_parser_rejected_rows: 0,
        source_parser_rejection_counts: Default::default(),
        rejection_counts: Default::default(),
        blockers: vec!["future_events<240".into()],
    };
    (state, report)
}

#[test]
fn lead5m_oos_status_uses_only_approved_research_labels_and_no_direction() {
    for (readiness, label) in [
        (
            Lead5mFutureReadinessV1::WaitingFutureSamples,
            "等待未来样本",
        ),
        (Lead5mFutureReadinessV1::Accumulating, "Lead5m信号验证中"),
        (
            Lead5mFutureReadinessV1::RankingSignalPassed,
            "Lead5m排序信号通过",
        ),
        (Lead5mFutureReadinessV1::SignalFailed, "Lead5m信号失效"),
    ] {
        let (state, mut report) = lead5m_oos_status_fixture(readiness);
        if readiness == Lead5mFutureReadinessV1::WaitingFutureSamples {
            report.admitted_events = 0;
        }
        let output = format_lead5m_future_report(&state, &report);
        assert!(output.contains(label), "{output}");
        assert!(output.contains("研究专用"), "{output}");
        for forbidden in [
            "模型已验证",
            "UP",
            "DOWN",
            "买",
            "卖",
            "Paper可用",
            "Live可用",
        ] {
            assert!(
                !output.contains(forbidden),
                "forbidden={forbidden}\n{output}"
            );
        }
    }

    let status_source = include_str!("../src/app/ten_minute_m0_lead5m_oos_cli.rs");
    for forbidden in [
        "update_lead5m_future_oos",
        "initialize_lead5m_future_oos",
        "app::run(",
        "liquidity_serve",
        "std::process::Command",
    ] {
        assert!(
            !status_source.contains(forbidden),
            "read-only Lead5m status contains forbidden behavior: {forbidden}"
        );
    }
}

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
        historical_evaluation_kind: M0HistoricalEvaluationKind::HistoricalChronologicalHoldout,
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

#[test]
fn trainer_smoke_creates_research_artifacts_without_future_oos_approval() {
    let fixture = FixtureDir::new();
    let mut config = Config::default();
    let markouts = fixture.path("markouts-v4.csv");
    let internal = fixture.path("internal.json");
    let poly = fixture.path("poly.json");
    let validation = fixture.path("validation.json");
    config.ten_minute_pricing.markouts_path = markouts.display().to_string();
    config.ten_minute_m0_probability.internal_model_path = internal.display().to_string();
    config.ten_minute_m0_probability.poly_model_path = poly.display().to_string();
    config.ten_minute_m0_probability.validation_state_path = validation.display().to_string();
    config.ten_minute_m0_probability.predictions_path =
        fixture.path("predictions.csv").display().to_string();
    config.ten_minute_m0_probability.runtime_state_path =
        fixture.path("runtime.json").display().to_string();
    let source_protocol = candidate_protocol_hash(
        &config.ten_minute_candidate_mining,
        &CandidateInputProtocol::from(&config.ten_minute_pricing),
    );
    fs::write(
        &markouts,
        synthetic_v4_markouts(
            1_000,
            &config.ten_minute_candidate_mining.feature_version,
            &source_protocol,
            true,
        ),
    )
    .unwrap();
    let config_path = fixture.path("config.yaml");
    fs::write(&config_path, serde_yaml::to_string(&config).unwrap()).unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_trading_system"))
        .args([
            "ten-minute-m0-train",
            "--config",
            &config_path.display().to_string(),
            "--path",
            &markouts.display().to_string(),
            "--internal-model",
            &internal.display().to_string(),
            "--poly-model",
            &poly.display().to_string(),
            "--validation-state",
            &validation.display().to_string(),
        ])
        .output()
        .expect("run M0 trainer smoke test");

    assert!(
        output.status.success(),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(internal.exists());
    assert!(poly.exists());
    assert!(validation.exists());
    let state = load_m0_validation_state(
        &validation,
        &config.ten_minute_m0_probability.protocol_hash(),
    )
    .expect("load smoke validation state");
    assert_eq!(
        state.future_report.readiness,
        M0ProbabilityReadiness::ResearchProbability
    );
    assert!(state.future_internal_events.is_empty());
    assert_eq!(state.future_report.internal.events, 0);
    assert!(state.sealed_oos_report.internal.events >= 199);
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("研究概率"));
    assert!(stdout.contains("Paper/Live 未修改"));
}

#[test]
fn no_winner_preserves_existing_artifacts() {
    let fixture = FixtureDir::new();
    let mut config = Config::default();
    let markouts = fixture.path("markouts-v4.csv");
    let internal = fixture.path("internal.json");
    let poly = fixture.path("poly.json");
    let validation = fixture.path("validation.json");
    config.ten_minute_pricing.markouts_path = markouts.display().to_string();
    let source_protocol = candidate_protocol_hash(
        &config.ten_minute_candidate_mining,
        &CandidateInputProtocol::from(&config.ten_minute_pricing),
    );
    fs::write(
        &markouts,
        synthetic_v4_markouts(
            1_000,
            &config.ten_minute_candidate_mining.feature_version,
            &source_protocol,
            false,
        ),
    )
    .unwrap();
    fs::write(&internal, b"sentinel-internal").unwrap();
    fs::write(&poly, b"sentinel-poly").unwrap();
    fs::write(&validation, b"sentinel-validation").unwrap();
    let config_path = fixture.path("config.yaml");
    fs::write(&config_path, serde_yaml::to_string(&config).unwrap()).unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_trading_system"))
        .args([
            "ten-minute-m0-train",
            "--config",
            &config_path.display().to_string(),
            "--path",
            &markouts.display().to_string(),
            "--internal-model",
            &internal.display().to_string(),
            "--poly-model",
            &poly.display().to_string(),
            "--validation-state",
            &validation.display().to_string(),
        ])
        .output()
        .expect("run no-winner M0 audit");

    assert!(
        output.status.success(),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(fs::read(&internal).unwrap(), b"sentinel-internal");
    assert_eq!(fs::read(&poly).unwrap(), b"sentinel-poly");
    assert_eq!(fs::read(&validation).unwrap(), b"sentinel-validation");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("core_linear"));
    assert!(stdout.contains("all_linear"));
    assert!(stdout.contains("full_gam"));
    assert!(stdout.contains("无胜出模型"));
    assert!(stdout.contains("未覆盖已有模型"));
}

fn synthetic_v4_markouts(
    count: usize,
    feature_version: &str,
    protocol: &str,
    learnable: bool,
) -> String {
    const HEADER: &str = "schema_version,feature_version,protocol_hash,sample_id,event_cluster_id,sample_time,target_markout_time,lag_ms,timely,outcome,up_result_r,up_probability,raw_structural_up_probability,fair_up_probability,pricing_ready,calibrated,shadow_actionable,settlement_price_source,strike_price,settlement_price,context_json";
    let mut output = String::from(HEADER);
    output.push('\n');
    for index in 0..count {
        let window_start_ms = 1_700_000_000_000 + index as i64 * 600_000;
        let target_ms = window_start_ms + 600_000;
        let high_up = (index / 10) % 2 == 0;
        let within = index % 10;
        let up_win = if learnable {
            if high_up { within < 7 } else { within < 3 }
        } else {
            let mixed = (index as u64)
                .wrapping_mul(0x9e37_79b9_7f4a_7c15)
                .rotate_left(17)
                ^ (index as u64).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            mixed.count_ones() % 2 == 0
        };
        let mut base = TenMinuteBaseFeaturesV1::default();
        base.generated_at_ms = window_start_ms;
        base.ready = true;
        base.blockers.clear();
        base.window_start_ms = window_start_ms;
        base.target_settlement_ms = target_ms;
        base.strike_price = Some(65_000.0);
        base.current_price = Some(if high_up { 65_010.0 } else { 64_990.0 });
        base.distance_to_strike_bps = Some(if high_up { 1.5 } else { -1.5 });
        base.remaining_secs = 600;
        base.remaining_volatility_bps = Some([5.0, 10.0, 20.0][index % 3]);
        base.z_to_strike = Some(if high_up { 0.5 } else { -0.5 });
        let mut order_book = TenMinuteOrderBookFeaturesV1::default();
        order_book.generated_at_ms = window_start_ms;
        order_book.ready = true;
        order_book.execution_grade = true;
        order_book.blockers.clear();
        order_book.depth_imbalance_l5 = Some(if high_up { 0.2 } else { -0.2 });
        let mut cross_market = TenMinuteCrossMarketFeaturesV1::default();
        cross_market.generated_at_ms = window_start_ms;
        cross_market.ready = true;
        cross_market.blockers.clear();
        cross_market.source_market_key = format!("poly-{index}");
        cross_market.source_contract_horizon_secs = Some(600);
        cross_market.source_contract_start_time_ms = Some(window_start_ms);
        cross_market.source_contract_end_time_ms = Some(target_ms);
        cross_market.window_start_alignment_ms = Some(0);
        cross_market.settlement_alignment_ms = Some(0);
        cross_market.market_up_probability = Some(if high_up { 0.70 } else { 0.30 });
        cross_market.probability_change_10s = Some(if high_up { 0.01 } else { -0.01 });
        cross_market.probability_change_30s = Some(if high_up { 0.03 } else { -0.03 });
        cross_market.spread = Some(0.02);
        cross_market.quote_age_ms = Some(500);
        let context = TenMinutePricingContextV1 {
            schema_version: "ten_minute_pricing_context.v1".to_string(),
            generated_at_ms: window_start_ms,
            base,
            order_book,
            cross_market,
        };
        let settlement_price = if up_win { 65_001.0 } else { 64_999.0 };
        let fields = [
            "ten_minute_pricing_markout.v4".to_string(),
            feature_version.to_string(),
            protocol.to_string(),
            format!("tmp-v1-{window_start_ms}-0"),
            format!("tmp-event-v1-{window_start_ms}"),
            window_start_ms.to_string(),
            target_ms.to_string(),
            "0".to_string(),
            "true".to_string(),
            if up_win { "WIN" } else { "LOSS" }.to_string(),
            if up_win { "0.8" } else { "-1.0" }.to_string(),
            "0.5".to_string(),
            "0.5".to_string(),
            String::new(),
            "true".to_string(),
            "false".to_string(),
            "false".to_string(),
            "AggTradeLast".to_string(),
            "65000".to_string(),
            settlement_price.to_string(),
            serde_json::to_string(&context).unwrap(),
        ];
        output.push_str(
            &fields
                .iter()
                .map(|field| escape_csv(field))
                .collect::<Vec<_>>()
                .join(","),
        );
        output.push('\n');
    }
    output
}

fn escape_csv(value: &str) -> String {
    if value.contains(',') || value.contains('"') || value.contains('\n') {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}
