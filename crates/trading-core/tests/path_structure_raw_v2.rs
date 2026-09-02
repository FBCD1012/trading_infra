use trading_core::path_structure_raw_v2::{
    PATH_STRUCTURE_RAW_SCHEMA_V2, PathStructureRawObservationV2, PathStructureRawTrajectoryPointV2,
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
