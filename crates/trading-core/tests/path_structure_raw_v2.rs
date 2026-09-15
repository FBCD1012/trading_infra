use trading_core::path_structure_raw_v2::{
    LEGACY_PATH_STRUCTURE_RAW_COLLECTOR_BUILD_SHA, LEGACY_PATH_STRUCTURE_RAW_COLLECTOR_PROTOCOL,
    PATH_STRUCTURE_RAW_COLLECTOR_PROTOCOL_V3, PATH_STRUCTURE_RAW_SCHEMA_V2,
    PathStructureRawLabelPolicyV2, PathStructureRawObservationV2,
    PathStructureRawTrajectoryPointV2, derive_raw_path_structure_labels,
};

#[test]
fn raw_observation_is_frozen_at_t0_without_model_or_phase_fields() {
    let value = PathStructureRawObservationV2 {
        schema_version: PATH_STRUCTURE_RAW_SCHEMA_V2.into(),
        event_id: "path-raw-v2:BTCUSDT:1200000".into(),
        symbol: "BTCUSDT".into(),
        window_start_ms: 1_200_000,
        target_settlement_ms: 1_800_000,
        observation_time_ms: 1_200_000,
        strike_price: 100.0,
        source_as_of_ms: 1_200_000,
        source_age_ms: 0,
        source_sequence_continuous: true,
        config_hash: "sha256:test".into(),
        collector_protocol: PATH_STRUCTURE_RAW_COLLECTOR_PROTOCOL_V3.into(),
        collector_build_sha: "a".repeat(64),
        actionable: false,
    };
    value.validate().unwrap();
    let json = serde_json::to_value(value).unwrap();
    assert!(json.get("phase").is_none());
    assert!(json.get("path_upper_bps").is_none());
    assert!(json.get("path_source_identity").is_none());
}

#[test]
fn legacy_observation_json_gets_an_explicit_unversioned_collector_identity() {
    let legacy = serde_json::json!({
        "schema_version": PATH_STRUCTURE_RAW_SCHEMA_V2,
        "event_id": "path-raw-v2:BTCUSDT:1200000",
        "symbol": "BTCUSDT",
        "window_start_ms": 1_200_000,
        "target_settlement_ms": 1_800_000,
        "observation_time_ms": 1_200_000,
        "strike_price": 100.0,
        "source_as_of_ms": 1_200_000,
        "source_age_ms": 0,
        "source_sequence_continuous": true,
        "config_hash": "sha256:test",
        "actionable": false
    });

    let observation: PathStructureRawObservationV2 = serde_json::from_value(legacy).unwrap();

    assert_eq!(
        observation.collector_protocol,
        LEGACY_PATH_STRUCTURE_RAW_COLLECTOR_PROTOCOL
    );
    assert_eq!(
        observation.collector_build_sha,
        LEGACY_PATH_STRUCTURE_RAW_COLLECTOR_BUILD_SHA
    );
    observation.validate().unwrap();
}

#[test]
fn rejects_a_mixed_or_unknown_collector_identity() {
    let mut value = observation();
    value.collector_build_sha = LEGACY_PATH_STRUCTURE_RAW_COLLECTOR_BUILD_SHA.into();
    assert!(value.validate().is_err());

    value.collector_protocol = "unknown-collector".into();
    value.collector_build_sha = "a".repeat(64);
    assert!(value.validate().is_err());
}

#[test]
fn derives_raw_path_labels_from_t0_without_prediction_inputs() {
    let observation = observation();
    let points = [
        point(1_200_000, 0.0),
        point(1_201_000, 6.0),
        point(1_202_000, -7.0),
        point(1_800_000, 2.0),
    ];
    let settlement = derive_raw_path_structure_labels(
        &observation,
        &points,
        &PathStructureRawLabelPolicyV2 {
            minimum_coverage_ratio: 0.0,
            maximum_gap_ms: 600_000,
            ..PathStructureRawLabelPolicyV2::default()
        },
    )
    .unwrap();
    assert_eq!(settlement.max_upper_excursion_bps, Some(6.0));
    assert_eq!(settlement.max_lower_excursion_bps, Some(7.0));
    assert_eq!(settlement.settled_up, Some(true));
    assert_eq!(
        settlement.collector_protocol,
        observation.collector_protocol
    );
    assert_eq!(
        settlement.collector_build_sha,
        observation.collector_build_sha
    );
    assert!(settlement.trainable);
}

#[test]
fn accepts_an_isolated_invalid_second_when_coverage_gap_and_boundaries_pass() {
    let observation = observation();
    let mut points = complete_points();
    points[300].valid = false;

    let settlement = derive_raw_path_structure_labels(
        &observation,
        &points,
        &PathStructureRawLabelPolicyV2::default(),
    )
    .unwrap();

    assert!(settlement.trainable);
    assert_eq!(settlement.maximum_gap_ms, 2_000);
    assert!(settlement.trajectory_coverage_ratio >= 0.95);
}

#[test]
fn rejects_when_the_valid_path_does_not_reach_the_settlement_boundary() {
    let observation = observation();
    let mut points = complete_points();
    points.last_mut().unwrap().valid = false;

    let settlement = derive_raw_path_structure_labels(
        &observation,
        &points,
        &PathStructureRawLabelPolicyV2::default(),
    )
    .unwrap();

    assert!(!settlement.trainable);
    assert_eq!(
        settlement.unavailable_reason.as_deref(),
        Some("raw_trajectory_boundary_missing")
    );
}

#[test]
fn rejects_consecutive_invalid_seconds_that_exceed_the_gap_limit() {
    let observation = observation();
    let mut points = complete_points();
    points[300].valid = false;
    points[301].valid = false;

    let settlement = derive_raw_path_structure_labels(
        &observation,
        &points,
        &PathStructureRawLabelPolicyV2::default(),
    )
    .unwrap();

    assert!(!settlement.trainable);
    assert_eq!(settlement.maximum_gap_ms, 3_000);
}

fn complete_points() -> Vec<PathStructureRawTrajectoryPointV2> {
    (0..=600)
        .map(|second| point(1_200_000 + second * 1_000, second as f64 / 100.0))
        .collect()
}

fn observation() -> PathStructureRawObservationV2 {
    PathStructureRawObservationV2 {
        schema_version: PATH_STRUCTURE_RAW_SCHEMA_V2.into(),
        event_id: "path-raw-v2:BTCUSDT:1200000".into(),
        symbol: "BTCUSDT".into(),
        window_start_ms: 1_200_000,
        target_settlement_ms: 1_800_000,
        observation_time_ms: 1_200_000,
        strike_price: 100.0,
        source_as_of_ms: 1_200_000,
        source_age_ms: 0,
        source_sequence_continuous: true,
        config_hash: "sha256:test".into(),
        collector_protocol: PATH_STRUCTURE_RAW_COLLECTOR_PROTOCOL_V3.into(),
        collector_build_sha: "a".repeat(64),
        actionable: false,
    }
}

fn point(second_ms: i64, distance: f64) -> PathStructureRawTrajectoryPointV2 {
    PathStructureRawTrajectoryPointV2 {
        schema_version: PATH_STRUCTURE_RAW_SCHEMA_V2.into(),
        event_id: "path-raw-v2:BTCUSDT:1200000".into(),
        window_start_ms: 1_200_000,
        target_settlement_ms: 1_800_000,
        second_ms,
        as_of_ms: second_ms,
        reference_price: 100.0 * (1.0 + distance / 10_000.0),
        signed_distance_to_strike_bps: distance,
        aggressive_buy_notional: 1.0,
        aggressive_sell_notional: 1.0,
        trade_count: 1,
        max_trade_notional: 1.0,
        source_age_ms: 0,
        sequence_continuous: true,
        valid: true,
        collector_protocol: PATH_STRUCTURE_RAW_COLLECTOR_PROTOCOL_V3.into(),
        collector_build_sha: "a".repeat(64),
        actionable: false,
    }
}

#[test]
fn raw_trajectory_starts_at_window_t0() {
    let point = PathStructureRawTrajectoryPointV2 {
        schema_version: PATH_STRUCTURE_RAW_SCHEMA_V2.into(),
        event_id: "path-raw-v2:BTCUSDT:1200000".into(),
        window_start_ms: 1_200_000,
        target_settlement_ms: 1_800_000,
        second_ms: 1_200_000,
        as_of_ms: 1_200_000,
        reference_price: 100.0,
        signed_distance_to_strike_bps: 0.0,
        aggressive_buy_notional: 0.0,
        aggressive_sell_notional: 0.0,
        trade_count: 1,
        max_trade_notional: 0.0,
        source_age_ms: 0,
        sequence_continuous: true,
        valid: true,
        collector_protocol: PATH_STRUCTURE_RAW_COLLECTOR_PROTOCOL_V3.into(),
        collector_build_sha: "a".repeat(64),
        actionable: false,
    };
    point.validate().unwrap();
}
