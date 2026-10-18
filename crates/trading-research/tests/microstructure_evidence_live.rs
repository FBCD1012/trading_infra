use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};
use trading_core::microstructure_evidence::{
    ComponentAvailabilityV1, ContinuousDepthFactsV1, EvidenceClockV1, EvidenceComponentV1,
    MicrostructureEvidenceV1, PriceResponseFactsV1, RegimeContextFactsV1, TradeHorizonFactsV1,
    TradeImpulseFactsV1, WallLifecycleFactsV1,
};
use trading_research::microstructure_evidence_live::LiveEvidenceSidecar;

fn temp_root(label: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    std::env::temp_dir().join(format!(
        "microstructure-evidence-live-{label}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ))
}

fn clock(as_of_ms: i64) -> EvidenceClockV1 {
    EvidenceClockV1 {
        exchange_event_at_ms: Some(as_of_ms - 100),
        received_at_ms: as_of_ms - 90,
        durable_at_ms: as_of_ms - 70,
        available_at_ms: as_of_ms - 50,
    }
}

fn available<T>(source: &str, as_of_ms: i64, facts: T) -> EvidenceComponentV1<T> {
    EvidenceComponentV1 {
        availability: ComponentAvailabilityV1::Available,
        source_identity: source.into(),
        quality_epoch: 7,
        clock: clock(as_of_ms),
        facts: Some(facts),
    }
}

fn unavailable<T>(source: &str, as_of_ms: i64, reason: &str) -> EvidenceComponentV1<T> {
    EvidenceComponentV1 {
        availability: ComponentAvailabilityV1::Unavailable {
            reason: reason.into(),
        },
        source_identity: source.into(),
        quality_epoch: 7,
        clock: clock(as_of_ms),
        facts: None,
    }
}

fn horizon(seconds: u16, pressure: f64) -> TradeHorizonFactsV1 {
    TradeHorizonFactsV1 {
        horizon_seconds: seconds,
        trade_count: 20,
        quote_notional: 100_000.0,
        signed_notional_ratio: pressure,
        displacement_bps: 1.0,
        path_length_bps: 2.0,
        path_efficiency: 0.5,
    }
}

fn snapshot(as_of_ms: i64, pressure: f64, wall_reason: &str) -> MicrostructureEvidenceV1 {
    let horizons = [5, 15, 30, 60, 120, 180]
        .into_iter()
        .map(|seconds| horizon(seconds, pressure))
        .collect();
    let mut snapshot = MicrostructureEvidenceV1 {
        protocol: "microstructure_evidence.v1".into(),
        identity_sha256: String::new(),
        symbol: "BTCUSDT".into(),
        as_of_ms,
        trade: available("trade", as_of_ms, TradeImpulseFactsV1 { horizons }),
        response: available(
            "trade",
            as_of_ms,
            PriceResponseFactsV1 {
                short_horizon_seconds: 5,
                medium_horizon_seconds: 30,
                signed_response_short_bps: 1.0,
                signed_response_medium_bps: 1.0,
                efficiency_short: 0.5,
                efficiency_medium: 0.5,
            },
        ),
        depth: available(
            "depth",
            as_of_ms,
            ContinuousDepthFactsV1 {
                common_certified_radius_bps: 4.0,
                bid_notional: 2_000_000.0,
                ask_notional: 1_800_000.0,
                imbalance: 0.0526,
                bid_level_count: 40,
                ask_level_count: 38,
                bid_notional_change: 50_000.0,
                ask_notional_change: 20_000.0,
                imbalance_change: 0.01,
            },
        ),
        wall: unavailable::<WallLifecycleFactsV1>("wall", as_of_ms, wall_reason),
        regime: available(
            "regime",
            as_of_ms,
            RegimeContextFactsV1 {
                closed_candle_count: 20,
                return_5m_bps: 3.0,
                return_20m_bps: 7.0,
                realized_volatility_20m_bps: 8.0,
                path_efficiency_20m: 0.3,
                direction_change_ratio_20m: 0.4,
            },
        ),
    };
    snapshot.seal_identity().unwrap();
    snapshot
}

fn write_input(root: &Path, name: &str, snapshot: &MicrostructureEvidenceV1) {
    fs::create_dir_all(root).unwrap();
    fs::write(root.join(name), serde_json::to_vec(snapshot).unwrap()).unwrap();
}

fn read(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

struct Fixture {
    root: PathBuf,
    input: PathBuf,
    output: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = temp_root("fixture");
        let input = root.join("input");
        let output = root.join("output");
        fs::create_dir_all(&input).unwrap();
        Self {
            root,
            input,
            output,
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn sidecar_publishes_each_durable_identity_once_and_resumes_idempotently() {
    let fixture = Fixture::new();
    let evidence = snapshot(1_800_000, 0.4, "WALL_SOURCE_NOT_READY");
    write_input(&fixture.input, "1800000.json", &evidence);
    let input_before = fs::read(fixture.input.join("1800000.json")).unwrap();

    let mut sidecar = LiveEvidenceSidecar::open(&fixture.input, &fixture.output).unwrap();
    let first = sidecar.scan_once(1_800_100).unwrap();
    assert_eq!((first.discovered, first.emitted, first.existing), (1, 1, 0));
    let record = fixture.output.join("records/1800000");
    assert_eq!(read(&record.join("evidence.json")), json!(evidence));
    assert_eq!(
        read(&record.join("state.json"))["evidence_identity_sha256"],
        evidence.identity_sha256
    );
    let record_before = fs::read(record.join("evidence.json")).unwrap();
    let second = sidecar.scan_once(1_800_200).unwrap();
    assert_eq!(
        (second.discovered, second.emitted, second.existing),
        (1, 0, 1)
    );
    assert_eq!(
        fs::read(record.join("evidence.json")).unwrap(),
        record_before
    );
    assert_eq!(
        fs::read(fixture.input.join("1800000.json")).unwrap(),
        input_before
    );
    sidecar.shutdown(1_800_300).unwrap();
    drop(sidecar);

    let mut resumed = LiveEvidenceSidecar::open(&fixture.input, &fixture.output).unwrap();
    let result = resumed.scan_once(1_800_400).unwrap();
    assert_eq!((result.emitted, result.existing), (0, 1));
}

#[test]
fn source_health_failure_remains_component_unavailability_not_market_state() {
    let fixture = Fixture::new();
    let evidence = snapshot(1_800_000, 0.4, "WALL_SOURCE_NOT_READY");
    write_input(&fixture.input, "1800000.json", &evidence);
    let mut sidecar = LiveEvidenceSidecar::open(&fixture.input, &fixture.output).unwrap();
    sidecar.scan_once(1_800_100).unwrap();
    let persisted = read(&fixture.output.join("records/1800000/evidence.json"));
    assert_eq!(
        persisted["wall"]["availability"]["UNAVAILABLE"]["reason"],
        "WALL_SOURCE_NOT_READY"
    );
    assert_eq!(persisted["wall"]["facts"], Value::Null);
    let state = read(&fixture.output.join("records/1800000/state.json"));
    assert_ne!(state["label"], "WALL_SOURCE_NOT_READY");
}

#[test]
fn invalid_or_partial_input_is_never_exposed_as_latest() {
    let fixture = Fixture::new();
    let first = snapshot(1_800_000, 0.4, "WALL_SOURCE_NOT_READY");
    write_input(&fixture.input, "1800000.json", &first);
    let mut sidecar = LiveEvidenceSidecar::open(&fixture.input, &fixture.output).unwrap();
    sidecar.scan_once(1_800_100).unwrap();
    let report_before = fs::read(fixture.output.join("report.json")).unwrap();

    let mut invalid = snapshot(2_400_000, -0.4, "WALL_SOURCE_NOT_READY");
    invalid.identity_sha256 = "sha256:broken".into();
    write_input(&fixture.input, "2400000.json", &invalid);
    let error = sidecar.scan_once(2_400_100).unwrap_err().to_string();
    assert!(error.contains("EVIDENCE_IDENTITY_HASH"));
    assert!(!fixture.output.join("records/2400000").exists());
    assert_eq!(
        fs::read(fixture.output.join("report.json")).unwrap(),
        report_before
    );
}

#[test]
fn identity_conflict_fails_closed_without_rewriting_existing_record() {
    let fixture = Fixture::new();
    let first = snapshot(1_800_000, 0.4, "WALL_SOURCE_NOT_READY");
    write_input(&fixture.input, "1800000.json", &first);
    let mut sidecar = LiveEvidenceSidecar::open(&fixture.input, &fixture.output).unwrap();
    sidecar.scan_once(1_800_100).unwrap();
    let persisted = fs::read(fixture.output.join("records/1800000/evidence.json")).unwrap();

    let conflicting = snapshot(1_800_000, -0.4, "WALL_SOURCE_NOT_READY");
    write_input(&fixture.input, "1800000.json", &conflicting);
    let error = sidecar.scan_once(1_800_200).unwrap_err().to_string();
    assert!(error.contains("LIVE_EVIDENCE_IDENTITY_CONFLICT"));
    assert_eq!(
        fs::read(fixture.output.join("records/1800000/evidence.json")).unwrap(),
        persisted
    );
}

#[test]
fn sidecar_has_its_own_lock_and_never_touches_model_or_settlement_files() {
    let fixture = Fixture::new();
    let evidence = snapshot(1_800_000, 0.4, "WALL_SOURCE_NOT_READY");
    write_input(&fixture.input, "1800000.json", &evidence);
    let model = fixture.root.join("model.json");
    let settlement = fixture.root.join("settlement.json");
    fs::write(&model, b"{\"probability\":0.61}\n").unwrap();
    fs::write(&settlement, b"{\"actual_up\":true}\n").unwrap();
    let model_before = fs::read(&model).unwrap();
    let settlement_before = fs::read(&settlement).unwrap();

    let mut sidecar = LiveEvidenceSidecar::open(&fixture.input, &fixture.output).unwrap();
    assert!(LiveEvidenceSidecar::open(&fixture.input, &fixture.output).is_err());
    sidecar.scan_once(1_800_100).unwrap();
    assert_eq!(fs::read(&model).unwrap(), model_before);
    assert_eq!(fs::read(&settlement).unwrap(), settlement_before);
    assert!(!fixture.output.join("predictions.json").exists());
    assert!(!fixture.output.join("settlements.json").exists());
}

#[test]
fn once_mode_publishes_then_records_clean_shutdown() {
    let fixture = Fixture::new();
    let evidence = snapshot(1_800_000, 0.4, "WALL_SOURCE_NOT_READY");
    write_input(&fixture.input, "1800000.json", &evidence);
    let result = Command::new(env!("CARGO_BIN_EXE_microstructure_evidence_live"))
        .args([
            "--input-dir",
            fixture.input.to_str().unwrap(),
            "--output-dir",
            fixture.output.to_str().unwrap(),
            "--once",
        ])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let report = read(&fixture.output.join("report.json"));
    assert_eq!(report["runtime_status"], "STOPPED");
    assert_eq!(report["records"], 1);
    assert_eq!(report["probability_changed"], false);
}
