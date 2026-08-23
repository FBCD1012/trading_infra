use std::{collections::BTreeMap, fs, path::PathBuf};

use trading_research::{
    ten_minute_m2::{
        M2_LIVE_SCHEMA_VERSION, M2_LIVE_STATE_FILE, M2Candidate, M2LiveCandidateState, M2LiveEvent,
        M2LiveLifecycle, M2LiveOutcome, M2LivePrediction, M2LiveSettlement, M2LiveState, M2Phase,
    },
    ten_minute_m4::{
        M4_FUTURE_EVENTS_FILE, M4_FUTURE_IDENTITY_FILE, M4_FUTURE_REPORT_FILE,
        M4_FUTURE_STATE_FILE, M4DualHeadDatasetRow, M4FitConfig, M4FutureOosEvent,
        M4RecoveryQuality, fit_m4_dual_head_model, initialize_m4_future_oos_at,
        load_m4_future_identity, load_m4_future_report, load_m4_future_state,
        update_m4_future_oos_at,
    },
};

#[test]
fn initialization_freezes_model_and_future_boundary() {
    let fixture = Fixture::new("initialization-freezes");

    let identity = initialize_m4_future_oos_at(
        &fixture.source,
        &fixture.model,
        &fixture.output,
        1_900_000_000_000,
    )
    .unwrap();

    assert_eq!(identity.oos_start_ms, 1_900_000_000_000);
    assert_eq!(identity.target_protocol, "btc-t0-fixed-t0-plus-600s.v1");
    assert!(!identity.actionable);
    assert_eq!(identity.source_identity_sha256, "sha256:live-source");
    assert!(identity.model_artifact_sha256.starts_with("sha256:"));
    assert!(identity.model_source_sha256.starts_with("sha256:"));
    assert!(fixture.output.join(M4_FUTURE_IDENTITY_FILE).is_file());
    assert!(fixture.output.join(M4_FUTURE_STATE_FILE).is_file());
    assert!(fixture.output.join(M4_FUTURE_REPORT_FILE).is_file());
    assert!(fixture.output.join(M4_FUTURE_EVENTS_FILE).is_file());
    assert!(
        fixture
            .output
            .join("model/m4_dual_head_blended_model_v3.json")
            .is_file()
    );

    let loaded = load_m4_future_identity(&fixture.output).unwrap();
    let state = load_m4_future_state(&fixture.output).unwrap();
    let report = load_m4_future_report(&fixture.output).unwrap();
    assert_eq!(loaded, identity);
    assert_eq!(state.identity_sha256, identity.identity_sha256);
    assert_eq!(state.prediction_rows, 0);
    assert_eq!(report.identity_sha256, identity.identity_sha256);
    assert_eq!(report.settled_rows, 0);
    assert!(!state.actionable && !report.actionable);
    assert_eq!(
        fs::read_to_string(fixture.output.join(M4_FUTURE_EVENTS_FILE)).unwrap(),
        "schema_version,event_cluster_id,phase,observation_time_ms,predicted_at_ms,target_settlement_ms,source_candidate,source_model_version,z_remaining,price_change_60s_bps,distance_to_strike_bps,up_probability,down_probability,actual_up,settled,actionable\n"
    );
    for (file, value) in [
        (
            M4_FUTURE_IDENTITY_FILE,
            serde_json::to_vec_pretty(&identity).unwrap(),
        ),
        (
            M4_FUTURE_STATE_FILE,
            serde_json::to_vec_pretty(&state).unwrap(),
        ),
        (
            M4_FUTURE_REPORT_FILE,
            serde_json::to_vec_pretty(&report).unwrap(),
        ),
    ] {
        let mut expected = value;
        expected.push(b'\n');
        assert_eq!(fs::read(fixture.output.join(file)).unwrap(), expected);
    }
}

#[test]
fn initialization_rejects_nonempty_output_and_bad_live_source_contract() {
    let fixture = Fixture::new("initialization-rejects");
    fs::create_dir_all(&fixture.output).unwrap();
    fs::write(fixture.output.join("keep.txt"), "owned").unwrap();
    assert!(
        initialize_m4_future_oos_at(
            &fixture.source,
            &fixture.model,
            &fixture.output,
            1_900_000_000_000,
        )
        .is_err()
    );
    assert_eq!(
        fs::read_to_string(fixture.output.join("keep.txt")).unwrap(),
        "owned"
    );

    let clean = Fixture::new("initialization-bad-source");
    let mut bad: M2LiveState =
        serde_json::from_slice(&fs::read(clean.source.join(M2_LIVE_STATE_FILE)).unwrap()).unwrap();
    bad.schema_version = "wrong".to_string();
    fs::write(
        clean.source.join(M2_LIVE_STATE_FILE),
        serde_json::to_vec_pretty(&bad).unwrap(),
    )
    .unwrap();
    assert!(
        initialize_m4_future_oos_at(
            &clean.source,
            &clean.model,
            &clean.output,
            1_900_000_000_000,
        )
        .is_err()
    );
    assert!(!clean.output.exists());
}

#[test]
fn update_records_only_new_live_m2_and_m3_predictions_idempotently() {
    let fixture = Fixture::new("update-future-only");
    let start = 1_900_000_000_000;
    initialize_m4_future_oos_at(&fixture.source, &fixture.model, &fixture.output, start).unwrap();
    fixture.write_live_events(vec![
        live_event("old", start - 600_000, start - 1, 1.0),
        live_event("future", start + 600_000, start + 780_000, 1.0),
    ]);

    let first = update_m4_future_oos_at(&fixture.output, start + 900_000).unwrap();
    assert_eq!(first.added_predictions, 2);
    assert_eq!(first.state.prediction_rows, 2);
    assert_eq!(first.state.events.len(), 2);
    assert!(first.state.events.iter().all(|row| {
        row.event_cluster_id == "future"
            && row.predicted_at_ms > start
            && row.up_probability > 0.5
            && !row.actionable
    }));
    assert!(
        first
            .state
            .events
            .iter()
            .any(|row| row.phase == M2Phase::M2 && row.z_remaining == Some(2.0))
    );
    assert!(
        first
            .state
            .events
            .iter()
            .any(|row| { row.phase == M2Phase::M3 && row.distance_to_strike_bps == Some(20.0) })
    );

    let repeated = update_m4_future_oos_at(&fixture.output, start + 901_000).unwrap();
    assert_eq!(repeated.added_predictions, 0);
    assert_eq!(repeated.state.events, first.state.events);
    assert_eq!(
        fs::read_to_string(fixture.output.join(M4_FUTURE_EVENTS_FILE))
            .unwrap()
            .lines()
            .count(),
        3
    );
    let expected_rows = repeated
        .state
        .events
        .iter()
        .map(expected_event_row)
        .collect::<String>();
    assert_eq!(
        fs::read_to_string(fixture.output.join(M4_FUTURE_EVENTS_FILE)).unwrap(),
        format!(
            "schema_version,event_cluster_id,phase,observation_time_ms,predicted_at_ms,target_settlement_ms,source_candidate,source_model_version,z_remaining,price_change_60s_bps,distance_to_strike_bps,up_probability,down_probability,actual_up,settled,actionable\n{expected_rows}"
        )
    );

    let lock_path = fixture.output.join("m4_future_oos_state_v1.lock");
    fs::write(&lock_path, b"held").unwrap();
    let error = update_m4_future_oos_at(&fixture.output, start + 902_000).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("M4 future OOS update is already running")
    );
    fs::remove_file(lock_path).unwrap();
}

#[test]
fn update_never_backfills_a_prediction_after_its_settlement_boundary() {
    let fixture = Fixture::new("reject-retrospective-backfill");
    let start = 1_900_000_000_000;
    initialize_m4_future_oos_at(&fixture.source, &fixture.model, &fixture.output, start).unwrap();
    fixture.write_live_events(vec![settle(
        live_event("already-finished", start + 600_000, start + 780_000, 1.0),
        true,
    )]);

    let update = update_m4_future_oos_at(&fixture.output, start + 1_200_001).unwrap();

    assert_eq!(update.added_predictions, 0);
    assert_eq!(update.newly_settled, 0);
    assert!(update.state.events.is_empty());
}

#[test]
fn restart_recovers_after_csv_and_state_precede_failed_report_persistence() {
    let fixture = Fixture::new("restart-after-csv");
    let start = 1_900_000_000_000;
    initialize_m4_future_oos_at(&fixture.source, &fixture.model, &fixture.output, start).unwrap();
    fixture.write_live_events(vec![live_event(
        "recoverable",
        start + 600_000,
        start + 780_000,
        1.0,
    )]);
    let report_path = fixture.output.join(M4_FUTURE_REPORT_FILE);
    let initial_report = fs::read(&report_path).unwrap();
    fs::remove_file(&report_path).unwrap();
    fs::create_dir(&report_path).unwrap();

    assert!(update_m4_future_oos_at(&fixture.output, start + 900_000).is_err());
    assert_eq!(
        fs::read_to_string(fixture.output.join(M4_FUTURE_EVENTS_FILE))
            .unwrap()
            .lines()
            .count(),
        3
    );

    assert_eq!(
        load_m4_future_state(&fixture.output).unwrap().events.len(),
        2
    );
    fs::remove_dir(&report_path).unwrap();
    fs::write(&report_path, initial_report).unwrap();

    let recovered = update_m4_future_oos_at(&fixture.output, start + 901_000).unwrap();
    assert_eq!(recovered.added_predictions, 0);
    assert_eq!(recovered.state.prediction_rows, 2);
    assert_eq!(
        fs::read_to_string(fixture.output.join(M4_FUTURE_EVENTS_FILE))
            .unwrap()
            .lines()
            .count(),
        3
    );
}

#[test]
fn settlement_updates_labels_and_reports_combined_and_phase_metrics() {
    let fixture = Fixture::new("settlement-metrics");
    let start = 1_900_000_000_000;
    initialize_m4_future_oos_at(&fixture.source, &fixture.model, &fixture.output, start).unwrap();
    let up = live_event("up", start + 600_000, start + 780_000, 1.0);
    let down = live_event("down", start + 1_200_000, start + 1_380_000, -1.0);
    fixture.write_live_events(vec![up.clone(), down.clone()]);
    update_m4_future_oos_at(&fixture.output, start + 900_000).unwrap();
    update_m4_future_oos_at(&fixture.output, start + 1_500_000).unwrap();

    fixture.write_live_events(vec![settle(up, true), settle(down, false)]);
    let settled = update_m4_future_oos_at(&fixture.output, start + 1_900_000).unwrap();
    assert_eq!(settled.newly_settled, 4);
    assert_eq!(settled.state.settled_rows, 4);
    assert_eq!(settled.state.pending_rows, 0);
    assert_eq!(settled.report.paired_settled_events, 2);
    let diagnostics = settled.report.diagnostics.as_ref().unwrap();
    assert_eq!(diagnostics.overall.row_count, 4);
    assert_eq!(diagnostics.overall.independent_events, 2);
    assert_eq!(diagnostics.m2.as_ref().unwrap().row_count, 2);
    assert_eq!(diagnostics.m3.as_ref().unwrap().row_count, 2);
    assert!(diagnostics.overall.brier < 0.25);
    assert!(diagnostics.overall.log_loss < std::f64::consts::LN_2);
    assert!(diagnostics.overall.auc > 0.5);
    let expected_rows = settled
        .state
        .events
        .iter()
        .map(expected_event_row)
        .collect::<String>();
    assert_eq!(
        fs::read_to_string(fixture.output.join(M4_FUTURE_EVENTS_FILE)).unwrap(),
        format!(
            "schema_version,event_cluster_id,phase,observation_time_ms,predicted_at_ms,target_settlement_ms,source_candidate,source_model_version,z_remaining,price_change_60s_bps,distance_to_strike_bps,up_probability,down_probability,actual_up,settled,actionable\n{expected_rows}"
        )
    );
}

#[test]
fn settlement_rejects_a_changed_label_for_an_already_settled_event() {
    let fixture = Fixture::new("settlement-conflict");
    let start = 1_900_000_000_000;
    initialize_m4_future_oos_at(&fixture.source, &fixture.model, &fixture.output, start).unwrap();
    let event = live_event("event", start + 600_000, start + 780_000, 1.0);
    fixture.write_live_events(vec![event.clone()]);
    update_m4_future_oos_at(&fixture.output, start + 900_000).unwrap();
    fixture.write_live_events(vec![settle(event.clone(), true)]);
    update_m4_future_oos_at(&fixture.output, start + 1_300_000).unwrap();
    fixture.write_live_events(vec![settle(event, false)]);
    assert!(update_m4_future_oos_at(&fixture.output, start + 1_301_000).is_err());
}

fn expected_event_row(event: &M4FutureOosEvent) -> String {
    let phase = match event.phase {
        M2Phase::M2 => "m2",
        M2Phase::M3 => "m3",
    };
    format!(
        "ten-minute-m4-future-oos-event.v1,{},{phase},{},{},{},{},{},{},{},{},{:.12},{:.12},{},{},false\n",
        trading_infra::storage::csv::escape_field(&event.event_cluster_id),
        event.observation_time_ms,
        event.predicted_at_ms,
        event.target_settlement_ms,
        event.source_candidate.name(),
        trading_infra::storage::csv::escape_field(&event.source_model_version),
        event
            .z_remaining
            .map_or_else(String::new, |value| value.to_string()),
        event
            .price_change_60s_bps
            .map_or_else(String::new, |value| value.to_string()),
        event
            .distance_to_strike_bps
            .map_or_else(String::new, |value| value.to_string()),
        event.up_probability,
        event.down_probability,
        event
            .actual_up
            .map_or_else(String::new, |value| value.to_string()),
        event.actual_up.is_some(),
    )
}

struct Fixture {
    root: PathBuf,
    source: PathBuf,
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
        let source = root.join("m2-live");
        fs::create_dir_all(&source).unwrap();
        let live_state = M2LiveState {
            schema_version: M2_LIVE_SCHEMA_VERSION.to_string(),
            identity_sha256: "sha256:live-source".to_string(),
            updated_at_ms: 1_900_000_000_000,
            events: Vec::new(),
            actionable: false,
        };
        fs::write(
            source.join(M2_LIVE_STATE_FILE),
            serde_json::to_vec_pretty(&live_state).unwrap(),
        )
        .unwrap();
        let model = root.join("m4_dual_head_blended_model_v3.json");
        fs::write(&model, serde_json::to_vec_pretty(&fitted_model()).unwrap()).unwrap();
        let output = root.join("oos");
        Self {
            root,
            source,
            model,
            output,
        }
    }

    fn write_live_events(&self, events: Vec<M2LiveEvent>) {
        let state = M2LiveState {
            schema_version: M2_LIVE_SCHEMA_VERSION.to_string(),
            identity_sha256: "sha256:live-source".to_string(),
            updated_at_ms: events
                .iter()
                .flat_map(|event| event.candidates.values())
                .filter_map(|candidate| candidate.prediction.as_ref())
                .map(|prediction| prediction.predicted_at_ms)
                .max()
                .unwrap_or(1_900_000_000_000),
            events,
            actionable: false,
        };
        fs::write(
            self.source.join(M2_LIVE_STATE_FILE),
            serde_json::to_vec_pretty(&state).unwrap(),
        )
        .unwrap();
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn fitted_model() -> trading_research::ten_minute_m4::M4DualHeadProbabilityModel {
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

fn live_event(event: &str, window_start_ms: i64, predicted_at_ms: i64, sign: f64) -> M2LiveEvent {
    let target = window_start_ms + 600_000;
    let mut candidates = BTreeMap::new();
    candidates.insert(
        M2Candidate::M2ZMomentum.name().to_string(),
        live_candidate(
            M2Candidate::M2ZMomentum,
            window_start_ms + 120_000,
            predicted_at_ms,
            vec![2.0 * sign, 0.2 * sign],
        ),
    );
    candidates.insert(
        M2Candidate::M3DistanceShadow.name().to_string(),
        live_candidate(
            M2Candidate::M3DistanceShadow,
            window_start_ms + 180_000,
            predicted_at_ms + 60_000,
            vec![20.0 * sign],
        ),
    );
    M2LiveEvent {
        event_cluster_id: event.to_string(),
        anchor_sample_time_ms: window_start_ms,
        window_start_ms,
        target_settlement_ms: target,
        strike_price: 65_000.0,
        m0_remaining_volatility_bps: 30.0,
        candidates,
        settlement: None,
        actionable: false,
    }
}

fn settle(mut event: M2LiveEvent, actual_up: bool) -> M2LiveEvent {
    let settlement_price = if actual_up { 65_100.0 } else { 64_900.0 };
    event.settlement = Some(M2LiveSettlement {
        target_settlement_ms: event.target_settlement_ms,
        settlement_time_ms: event.target_settlement_ms + 100,
        settlement_price_source: "AggTradeLast".to_string(),
        lag_ms: 100,
        strike_price: event.strike_price,
        settlement_price,
        price_change_usdt: settlement_price - event.strike_price,
        price_change_bps: (settlement_price / event.strike_price - 1.0) * 10_000.0,
        outcome: if actual_up {
            M2LiveOutcome::Up
        } else {
            M2LiveOutcome::Down
        },
    });
    event
}

fn live_candidate(
    candidate: M2Candidate,
    scheduled_observation_ms: i64,
    predicted_at_ms: i64,
    feature_values: Vec<f64>,
) -> M2LiveCandidateState {
    M2LiveCandidateState {
        candidate,
        lifecycle: M2LiveLifecycle::Predicted,
        scheduled_observation_ms,
        prediction: Some(M2LivePrediction {
            candidate,
            model_version: candidate.name().to_string(),
            scheduled_observation_ms,
            predicted_at_ms,
            snapshot_time_ms: scheduled_observation_ms,
            snapshot_age_ms: 0,
            observation_id: format!("obs-{scheduled_observation_ms}"),
            up_probability: 0.5,
            down_probability: 0.5,
            feature_values,
            actionable: false,
        }),
        reason: None,
        result: None,
        brier: None,
        actionable: false,
    }
}
