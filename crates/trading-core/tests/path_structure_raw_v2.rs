use trading_core::path_structure_raw_v2::{
    PATH_STRUCTURE_RAW_SCHEMA_V2, PathStructureRawLabelPolicyV2, PathStructureRawObservationV2,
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
        actionable: false,
    };
    value.validate().unwrap();
    let json = serde_json::to_value(value).unwrap();
    assert!(json.get("phase").is_none());
    assert!(json.get("path_upper_bps").is_none());
    assert!(json.get("path_source_identity").is_none());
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
    assert!(settlement.trainable);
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
        actionable: false,
    };
    point.validate().unwrap();
}
