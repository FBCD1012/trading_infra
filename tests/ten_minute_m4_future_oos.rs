use std::{fs, path::PathBuf};

use trading_system::research::{
    ten_minute_m2::M2Phase,
    ten_minute_m4::{
        M4DualHeadDatasetRow, M4FitConfig, M4RecoveryQuality,
        M4_FUTURE_EVENTS_FILE, M4_FUTURE_IDENTITY_FILE, M4_FUTURE_REPORT_FILE,
        M4_FUTURE_STATE_FILE, fit_m4_dual_head_model, initialize_m4_future_oos_at,
        load_m4_future_identity, load_m4_future_report, load_m4_future_state,
    },
};

#[test]
fn initialization_freezes_model_and_future_boundary() {
    let fixture = Fixture::new("initialization-freezes");

    let identity = initialize_m4_future_oos_at(
        &fixture.ledger,
        &fixture.model,
        &fixture.output,
        1_900_000_000_000,
    )
    .unwrap();

    assert_eq!(identity.oos_start_ms, 1_900_000_000_000);
    assert_eq!(identity.target_protocol, "btc-t0-fixed-t0-plus-600s.v1");
    assert!(!identity.actionable);
    assert!(identity.model_artifact_sha256.starts_with("sha256:"));
    assert!(identity.model_source_sha256.starts_with("sha256:"));
    assert!(fixture.output.join(M4_FUTURE_IDENTITY_FILE).is_file());
    assert!(fixture.output.join(M4_FUTURE_STATE_FILE).is_file());
    assert!(fixture.output.join(M4_FUTURE_REPORT_FILE).is_file());
    assert!(fixture.output.join(M4_FUTURE_EVENTS_FILE).is_file());
    assert!(fixture
        .output
        .join("model/m4_dual_head_blended_model_v3.json")
        .is_file());

    let loaded = load_m4_future_identity(&fixture.output).unwrap();
    let state = load_m4_future_state(&fixture.output).unwrap();
    let report = load_m4_future_report(&fixture.output).unwrap();
    assert_eq!(loaded, identity);
    assert_eq!(state.identity_sha256, identity.identity_sha256);
    assert_eq!(state.prediction_rows, 0);
    assert_eq!(report.identity_sha256, identity.identity_sha256);
    assert_eq!(report.settled_rows, 0);
    assert!(!state.actionable && !report.actionable);
}

#[test]
fn initialization_rejects_nonempty_output_and_bad_ledger_contract() {
    let fixture = Fixture::new("initialization-rejects");
    fs::create_dir_all(&fixture.output).unwrap();
    fs::write(fixture.output.join("keep.txt"), "owned").unwrap();
    assert!(initialize_m4_future_oos_at(
        &fixture.ledger,
        &fixture.model,
        &fixture.output,
        1_900_000_000_000,
    )
    .is_err());
    assert_eq!(fs::read_to_string(fixture.output.join("keep.txt")).unwrap(), "owned");

    let clean = Fixture::new("initialization-bad-ledger");
    fs::write(&clean.ledger, "wrong,header\n").unwrap();
    assert!(initialize_m4_future_oos_at(
        &clean.ledger,
        &clean.model,
        &clean.output,
        1_900_000_000_000,
    )
    .is_err());
    assert!(!clean.output.exists());
}

struct Fixture {
    root: PathBuf,
    ledger: PathBuf,
    model: PathBuf,
    output: PathBuf,
}

impl Fixture {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "m4-future-oos-{name}-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        fs::create_dir_all(&root).unwrap();
        let ledger = root.join("m2_future_feature_ledger_v3.csv");
        fs::write(&ledger, feature_header()).unwrap();
        let model = root.join("m4_dual_head_blended_model_v3.json");
        fs::write(&model, serde_json::to_vec_pretty(&fitted_model()).unwrap()).unwrap();
        let output = root.join("oos");
        Self { root, ledger, model, output }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn feature_header() -> &'static str {
    "schema_version,event_cluster_id,phase,observation_time_ms,scheduled_phase_time_ms,target_settlement_ms,strike_price,current_price,distance_to_strike_bps,remaining_volatility_bps,remaining_secs,z_remaining,price_change_60s_bps,actual_up,snapshot_age_ms,source_model_versions,actionable\n"
}

fn fitted_model() -> trading_system::research::ten_minute_m4::M4DualHeadProbabilityModel {
    fit_m4_dual_head_model("sha256:fixture", &training_rows(), &M4FitConfig::default()).unwrap()
}

fn training_rows() -> Vec<M4DualHeadDatasetRow> {
    let mut rows = Vec::new();
    for index in 0..40 {
        let actual_up = index % 2 == 0;
        let sign = if actual_up { 1.0 } else { -1.0 };
        let target = 1_800_000_600_000 + i64::from(index) * 600_000;
        rows.push(row(
            &format!("event-{index}"),
            M2Phase::M2,
            target,
            Some(2.0 * sign),
            Some(0.2 * sign),
            None,
            actual_up,
        ));
        rows.push(row(
            &format!("event-{index}"),
            M2Phase::M3,
            target,
            None,
            None,
            Some(20.0 * sign),
            actual_up,
        ));
    }
    rows
}

fn row(
    event: &str,
    phase: M2Phase,
    target: i64,
    z_remaining: Option<f64>,
    momentum: Option<f64>,
    distance: Option<f64>,
    actual_up: bool,
) -> M4DualHeadDatasetRow {
    M4DualHeadDatasetRow {
        event_cluster_id: event.to_string(),
        phase,
        observation_time_ms: target - i64::from(phase.remaining_secs()) * 1_000,
        target_settlement_ms: target,
        z_remaining,
        price_change_60s_bps: momentum,
        distance_to_strike_bps: distance,
        actual_up,
        event_weight: 0.5,
        source_quality: M4RecoveryQuality::Exact,
        actionable: false,
    }
}
