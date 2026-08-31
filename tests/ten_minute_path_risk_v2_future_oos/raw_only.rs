use super::*;
use trading_research::ten_minute_path_risk_v2::*;

fn fixture() -> Fixture {
    let mut f = Fixture::new(true);
    f.start_ms = (f.start_ms / 600_000 + 1) * 600_000;
    f.feature.observation_time_ms = f.start_ms + 120_000;
    f.feature.source_coverage_start_ms = f.feature.observation_time_ms - 180_000;
    f.feature.source_coverage_end_ms = f.feature.observation_time_ms;
    f
}

fn init(f: &Fixture) -> PathRiskV2FutureOosIdentityV2 {
    initialize_path_risk_v2_raw_oos_at(
        &f.candidate,
        &f.feature_tape,
        &f.settlement_tape,
        &f.output,
        f.start_ms - 1,
    )
    .unwrap()
}

#[test]
fn raw_only_init_is_isolated_and_waits_for_next_complete_window() {
    let f = fixture();
    f.append_feature();
    let id = initialize_path_risk_v2_raw_oos_at(
        &f.candidate,
        &f.feature_tape,
        &f.settlement_tape,
        &f.output,
        f.start_ms + 1000,
    )
    .unwrap();
    assert_eq!(id.oos_start_ms, f.start_ms + 600_000);
    assert_eq!(id.prediction_schema, PATH_RISK_V2_RAW_PREDICTION_SCHEMA);
    assert!(!id.actionable);
    let update = update_path_risk_v2_raw_oos_at(&f.output, f.start_ms + 121_000).unwrap();
    assert_eq!(update.added_predictions, 0);
    assert!(!f.output.join(PATH_RISK_V2_FUTURE_STATE_FILE).exists());
    assert!(f.output.join(PATH_RISK_V2_RAW_STATE_FILE).is_file());
    assert!(
        initialize_path_risk_v2_raw_oos_at(
            &f.candidate,
            &f.feature_tape,
            &f.settlement_tape,
            &f.output,
            f.start_ms + 1000
        )
        .is_err()
    );
}

#[test]
fn raw_only_prediction_settlement_recovery_and_idempotency() {
    let f = fixture();
    init(&f);
    let initial = fs::read(f.output.join(PATH_RISK_V2_RAW_STATE_FILE)).unwrap();
    f.append_feature();
    let predicted = update_path_risk_v2_raw_oos_at(&f.output, f.start_ms + 121_000).unwrap();
    assert_eq!(predicted.added_predictions, 1);
    let event = predicted.state.events[0].clone();
    let csv_before = fs::read(f.output.join(PATH_RISK_V2_RAW_EVENTS_FILE)).unwrap();
    assert!(!String::from_utf8_lossy(&csv_before).contains("calibrated"));
    // Simulate crash after durable prediction ledger, before state replacement.
    fs::write(f.output.join(PATH_RISK_V2_RAW_STATE_FILE), initial).unwrap();
    f.append_settlement();
    let recovered = update_path_risk_v2_raw_oos_at(&f.output, f.start_ms + 700_000).unwrap();
    assert_eq!(recovered.added_predictions, 0);
    assert_eq!(recovered.added_settlements, 1);
    assert_eq!(recovered.state.events[0].prediction, event.prediction);
    assert_eq!(
        recovered.state.events[0].predicted_at_ms,
        event.predicted_at_ms
    );
    assert_eq!(
        csv_before,
        fs::read(f.output.join(PATH_RISK_V2_RAW_EVENTS_FILE)).unwrap()
    );
    let repeated = update_path_risk_v2_raw_oos_at(&f.output, f.start_ms + 701_000).unwrap();
    assert_eq!(repeated.added_settlements, 0);
    assert_eq!(repeated.state.events, recovered.state.events);
    assert!(
        !serde_json::to_string(&repeated.report)
            .unwrap()
            .contains("calibrat")
    );
}

#[test]
fn raw_only_rejects_legacy_identity_hash_changes_and_artifact_changes() {
    for case in 0..4 {
        let f = fixture();
        init(&f);
        let path = f.output.join(PATH_RISK_V2_RAW_IDENTITY_FILE);
        let mut value: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        match case {
            0 => value["schema_version"] = "ten_minute_path_risk_v2_future_oos_identity.v1".into(),
            1 => value["oos_start_ms"] = 0.into(),
            2 => value["prediction_schema"] = "legacy".into(),
            _ => fs::write(
                f.output.join("frozen/path_risk_v2_volatility_head_v1.json"),
                b"{}",
            )
            .unwrap(),
        }
        fs::write(path, serde_json::to_vec(&value).unwrap()).unwrap();
        assert!(
            update_path_risk_v2_raw_oos_at(&f.output, f.start_ms + 1000).is_err(),
            "case {case}"
        );
    }
}

#[test]
fn raw_only_refuses_bad_ledgers_without_rotating_or_rewriting_them() {
    for case in 0..3 {
        let f = fixture();
        init(&f);
        f.append_feature();
        update_path_risk_v2_raw_oos_at(&f.output, f.start_ms + 121_000).unwrap();
        let path = f.output.join(PATH_RISK_V2_RAW_EVENTS_FILE);
        let text = fs::read_to_string(&path).unwrap();
        let damaged = match case {
            0 => format!("wrong_header\n{}", text.lines().nth(1).unwrap()),
            1 => format!("{text}{}\n", text.lines().nth(1).unwrap()),
            _ => format!("{text}partial"),
        };
        fs::write(&path, &damaged).unwrap();
        assert!(update_path_risk_v2_raw_oos_at(&f.output, f.start_ms + 122_000).is_err());
        assert_eq!(fs::read_to_string(path).unwrap(), damaged);
    }
}

#[test]
fn raw_only_cannot_backfill_or_join_wrong_settlement() {
    let f = fixture();
    init(&f);
    f.append_feature();
    assert!(
        update_path_risk_v2_raw_oos_at(&f.output, f.start_ms + 700_000)
            .unwrap_err()
            .to_string()
            .contains("not a live prediction")
    );
    update_path_risk_v2_raw_oos_at(&f.output, f.start_ms + 121_000).unwrap();
    f.append_settlement_with_target(f.start_ms + 1_200_000);
    assert!(
        update_path_risk_v2_raw_oos_at(&f.output, f.start_ms + 700_000)
            .unwrap_err()
            .to_string()
            .contains("settlement identity mismatch")
    );
}

#[test]
fn raw_only_rejects_old_output_directory_and_invalid_start() {
    let f = fixture();
    initialize_path_risk_v2_future_oos_at(
        &f.candidate,
        &f.feature_tape,
        &f.settlement_tape,
        &f.output,
        f.start_ms - 1,
    )
    .unwrap();
    let before = fs::read(f.output.join(PATH_RISK_V2_FUTURE_STATE_FILE)).unwrap();
    assert!(
        initialize_path_risk_v2_raw_oos_at(
            &f.candidate,
            &f.feature_tape,
            &f.settlement_tape,
            &f.output,
            f.start_ms
        )
        .is_err()
    );
    assert!(update_path_risk_v2_raw_oos_at(&f.output, f.start_ms).is_err());
    assert_eq!(
        before,
        fs::read(f.output.join(PATH_RISK_V2_FUTURE_STATE_FILE)).unwrap()
    );
    for time in [-1, i64::MAX] {
        assert!(
            initialize_path_risk_v2_raw_oos_at(
                &f.candidate,
                &f.feature_tape,
                &f.settlement_tape,
                &f.root.join("invalid"),
                time
            )
            .is_err()
        );
    }
}

#[test]
fn raw_only_lock_contention_and_duplicate_features_do_not_write_predictions() {
    let f = fixture();
    init(&f);
    let lock = trading_infra::process_lock::ExclusiveSentinelLock::acquire(
        &f.output.join("path_risk_v2_future_oos_state_v2.lock"),
        "test lock",
    )
    .unwrap();
    assert!(update_path_risk_v2_raw_oos_at(&f.output, f.start_ms + 121_000).is_err());
    drop(lock);
    f.append_feature();
    f.append_feature();
    assert!(
        update_path_risk_v2_raw_oos_at(&f.output, f.start_ms + 121_000)
            .unwrap_err()
            .to_string()
            .contains("duplicate record_id")
    );
    assert!(
        load_path_risk_v2_raw_state(&f.output)
            .unwrap()
            .events
            .is_empty()
    );
}
