use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

use trading_research::ten_minute_m0_probability::persist_m0_model_atomic;
use trading_system::{
    alpha::{
        FrozenM0ProbabilityModelV1, M0ModelKind, M0TrainingSummary, TenMinuteCrossMarketFeaturesV1,
        TenMinuteOrderBookFeaturesV1, TenMinutePricingContextV1,
    },
    app::ten_minute_m0_probability::{
        M0_RUNTIME_SCHEMA_VERSION, M0ProbabilityRuntime, M0RuntimeSnapshotV1,
    },
    config::TenMinuteM0ProbabilityConfig,
    types::TenMinuteBaseFeaturesV1,
};

const WINDOW_START_MS: i64 = 1_800_000_000_000;
static FIXTURE_SEQUENCE: AtomicU64 = AtomicU64::new(0);

struct FixtureDir(PathBuf);

impl FixtureDir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "ten-minute-m0-runtime-{}-{}",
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

fn runtime_config(fixture: &FixtureDir) -> TenMinuteM0ProbabilityConfig {
    TenMinuteM0ProbabilityConfig {
        internal_model_path: fixture.path("internal.json").display().to_string(),
        poly_model_path: fixture.path("poly.json").display().to_string(),
        validation_state_path: fixture.path("validation.json").display().to_string(),
        predictions_path: fixture.path("predictions.csv").display().to_string(),
        runtime_state_path: fixture.path("runtime.json").display().to_string(),
        ..Default::default()
    }
}

fn model(
    kind: M0ModelKind,
    protocol_hash: &str,
    trained_through_ms: i64,
    probability: f64,
) -> FrozenM0ProbabilityModelV1 {
    FrozenM0ProbabilityModelV1 {
        schema_version: "ten-minute-m0-probability-model.v1".to_string(),
        model_version: format!("{kind:?}-{probability:.2}"),
        model_kind: kind,
        protocol_hash: protocol_hash.to_string(),
        trained_through_ms,
        feature_specs: Vec::new(),
        coefficients: vec![0.0],
        platt_intercept: (probability / (1.0 - probability)).ln(),
        platt_slope: 1.0,
        training_summary: M0TrainingSummary::default(),
    }
}

fn context() -> TenMinutePricingContextV1 {
    let mut base = TenMinuteBaseFeaturesV1::default();
    base.generated_at_ms = WINDOW_START_MS;
    base.ready = true;
    base.blockers.clear();
    base.window_start_ms = WINDOW_START_MS;
    base.target_settlement_ms = WINDOW_START_MS + 600_000;
    base.remaining_secs = 600;
    base.strike_price = Some(65_000.0);
    base.current_price = Some(65_010.0);
    base.z_to_strike = Some(0.2);
    base.remaining_volatility_bps = Some(8.0);

    let mut order_book = TenMinuteOrderBookFeaturesV1::default();
    order_book.generated_at_ms = WINDOW_START_MS;
    order_book.ready = true;
    order_book.execution_grade = true;
    order_book.blockers.clear();

    let mut cross_market = TenMinuteCrossMarketFeaturesV1::default();
    cross_market.generated_at_ms = WINDOW_START_MS;
    cross_market.ready = true;
    cross_market.blockers.clear();
    cross_market.source_market_key = "btc-updown-10m".to_string();
    cross_market.source_contract_horizon_secs = Some(600);
    cross_market.source_contract_start_time_ms = Some(WINDOW_START_MS);
    cross_market.source_contract_end_time_ms = Some(WINDOW_START_MS + 600_000);
    cross_market.window_start_alignment_ms = Some(0);
    cross_market.settlement_alignment_ms = Some(0);
    cross_market.market_up_probability = Some(0.61);
    cross_market.quote_age_ms = Some(500);

    TenMinutePricingContextV1 {
        schema_version: "ten_minute_pricing_context.v1".to_string(),
        generated_at_ms: WINDOW_START_MS,
        base,
        order_book,
        cross_market,
    }
}

fn persist_models(config: &TenMinuteM0ProbabilityConfig) {
    let protocol = config.protocol_hash();
    persist_m0_model_atomic(
        config.internal_model_path.as_ref(),
        &model(M0ModelKind::Internal, &protocol, WINDOW_START_MS - 1, 0.60),
        M0ModelKind::Internal,
        &protocol,
    )
    .unwrap();
    persist_m0_model_atomic(
        config.poly_model_path.as_ref(),
        &model(
            M0ModelKind::PolyChallenger,
            &protocol,
            WINDOW_START_MS - 1,
            0.65,
        ),
        M0ModelKind::PolyChallenger,
        &protocol,
    )
    .unwrap();
}

#[test]
fn runtime_emits_exactly_once_at_m0_and_never_at_later_phases() {
    let fixture = FixtureDir::new();
    let config = runtime_config(&fixture);
    persist_models(&config);
    let mut runtime = M0ProbabilityRuntime::new(&config);

    let first = runtime.observe_context(&context()).expect("M0 snapshot");
    assert!(first.is_some());
    assert!(runtime.observe_context(&context()).unwrap().is_none());

    let mut m3 = context();
    m3.generated_at_ms += 180_000;
    m3.base.generated_at_ms = m3.generated_at_ms;
    m3.order_book.generated_at_ms = m3.generated_at_ms;
    m3.cross_market.generated_at_ms = m3.generated_at_ms;
    assert!(runtime.observe_context(&m3).unwrap().is_none());
}

#[test]
fn future_trained_or_protocol_mismatched_internal_model_is_unavailable() {
    let fixture = FixtureDir::new();
    let config = runtime_config(&fixture);
    let protocol = config.protocol_hash();
    persist_m0_model_atomic(
        config.internal_model_path.as_ref(),
        &model(M0ModelKind::Internal, &protocol, WINDOW_START_MS, 0.60),
        M0ModelKind::Internal,
        &protocol,
    )
    .unwrap();
    let mut runtime = M0ProbabilityRuntime::new(&config);
    let snapshot = runtime.observe_context(&context()).unwrap().unwrap();
    assert!(!snapshot.internal.available);
    assert!(
        snapshot
            .internal
            .blockers
            .iter()
            .any(|value| value.contains("strictly prior"))
    );

    let fixture = FixtureDir::new();
    let config = runtime_config(&fixture);
    let wrong_protocol = "sha256:wrong";
    persist_m0_model_atomic(
        config.internal_model_path.as_ref(),
        &model(
            M0ModelKind::Internal,
            wrong_protocol,
            WINDOW_START_MS - 1,
            0.60,
        ),
        M0ModelKind::Internal,
        wrong_protocol,
    )
    .unwrap();
    let mut runtime = M0ProbabilityRuntime::new(&config);
    let snapshot = runtime.observe_context(&context()).unwrap().unwrap();
    assert!(!snapshot.internal.available);
    assert!(
        snapshot
            .internal
            .blockers
            .iter()
            .any(|value| value.contains("protocol"))
    );
}

#[test]
fn stale_poly_disables_only_the_challenger() {
    let fixture = FixtureDir::new();
    let config = runtime_config(&fixture);
    persist_models(&config);
    let mut stale = context();
    stale.cross_market.quote_age_ms = Some(config.poly_quote_max_age_ms + 1);

    let snapshot = M0ProbabilityRuntime::new(&config)
        .observe_context(&stale)
        .unwrap()
        .unwrap();

    assert!(snapshot.internal.available);
    assert!(!snapshot.poly.available);
    assert!(
        snapshot
            .poly
            .blockers
            .iter()
            .any(|value| value == "poly_quote_stale")
    );
}

#[test]
fn unavailable_order_book_keeps_raw_structural_probability_visible() {
    let fixture = FixtureDir::new();
    let config = runtime_config(&fixture);
    persist_models(&config);
    let mut unavailable = context();
    unavailable.order_book.ready = false;
    unavailable.order_book.execution_grade = false;

    let snapshot = M0ProbabilityRuntime::new(&config)
        .observe_context(&unavailable)
        .unwrap()
        .unwrap();

    assert!(snapshot.raw_structural_up_probability.is_some());
    assert!(!snapshot.internal.available);
    assert!(
        snapshot
            .internal
            .blockers
            .iter()
            .any(|value| value == "order_book_not_ready")
    );
}

#[test]
fn prediction_csv_rotates_bad_header_and_runtime_json_replaces_atomically() {
    let fixture = FixtureDir::new();
    let config = runtime_config(&fixture);
    persist_models(&config);
    fs::write(&config.predictions_path, "old_header\nold_row\n").unwrap();

    let snapshot = M0ProbabilityRuntime::new(&config)
        .observe_context(&context())
        .unwrap()
        .unwrap();
    let restored: M0RuntimeSnapshotV1 =
        serde_json::from_slice(&fs::read(&config.runtime_state_path).unwrap()).unwrap();

    assert_eq!(restored, snapshot);
    assert_eq!(restored.schema_version, M0_RUNTIME_SCHEMA_VERSION);
    assert!(
        fs::read_to_string(&config.predictions_path)
            .unwrap()
            .starts_with("schema_version,event_cluster_id,")
    );
    assert!(fs::read_dir(&fixture.0).unwrap().any(|entry| {
        entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .contains("predictions.legacy")
    }));
    assert!(!fs::read_dir(&fixture.0).unwrap().any(|entry| {
        entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .contains(".tmp.")
    }));
}

#[test]
fn runtime_write_failure_is_isolated_from_the_existing_pricing_collector() {
    let fixture = FixtureDir::new();
    let mut config = runtime_config(&fixture);
    persist_models(&config);
    let blocked_parent = fixture.path("not-a-directory");
    fs::write(&blocked_parent, "file").unwrap();
    config.runtime_state_path = blocked_parent.join("runtime.json").display().to_string();

    assert!(
        M0ProbabilityRuntime::new(&config)
            .observe_context(&context())
            .is_err(),
        "the fixture must exercise a real runtime persistence failure"
    );

    let scan_source = include_str!("../crates/trading-runtime/src/app/scan.rs");
    let function = scan_source
        .split("fn observe_ten_minute_pricing_context")
        .nth(1)
        .expect("pricing observation function");
    let runtime_call = function
        .find("if let Err(error) = self.ten_minute_m0_probability.observe_context(&context)")
        .expect("M0 runtime errors must be caught");
    let collector_call = function
        .find("observe_context_with_kernel(context, &mut self.settlement_kernel)")
        .expect("existing pricing collector must still be called");
    assert!(
        runtime_call < collector_call,
        "M0 failure handling must not return before the existing collector"
    );
}
