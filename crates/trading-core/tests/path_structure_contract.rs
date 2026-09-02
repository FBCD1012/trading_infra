use trading_core::path_structure::{
    PATH_STRUCTURE_SCHEMA_V1, PathStructureLabelPolicyV1, PathStructureObservationV1,
    PathStructurePhaseV1, PathStructureSettlementV1, PathStructureTrajectoryPointV1,
};

#[test]
fn validates_causal_m2_observation_and_round_trips() {
    let value = observation(PathStructurePhaseV1::M2, 1_000_000, 1_120_000);
    value.validate().unwrap();
    let encoded = serde_json::to_vec(&value).unwrap();
    assert_eq!(
        serde_json::from_slice::<PathStructureObservationV1>(&encoded).unwrap(),
        value
    );
}

#[test]
fn rejects_late_or_actionable_observation() {
    let mut late = observation(PathStructurePhaseV1::M3, 1_000_000, 1_181_001);
    assert!(late.validate().is_err());
    late.observation_time_ms = 1_180_000;
    late.actionable = true;
    assert!(late.validate().is_err());
}

#[test]
fn validates_trajectory_and_settlement_identity() {
    let point = PathStructureTrajectoryPointV1 {
        schema_version: PATH_STRUCTURE_SCHEMA_V1.into(),
        event_id: "event:m2".into(),
        phase: PathStructurePhaseV1::M2,
        window_start_ms: 1_000_000,
        target_settlement_ms: 1_600_000,
        second_ms: 1_121_000,
        as_of_ms: 1_120_950,
        reference_price: 100.2,
        signed_distance_to_strike_bps: 20.0,
        aggressive_buy_notional: 12_000.0,
        aggressive_sell_notional: 8_000.0,
        trade_count: 4,
        max_trade_notional: 6_000.0,
        source_age_ms: 50,
        sequence_continuous: true,
        valid: true,
        actionable: false,
    };
    point.validate().unwrap();

    let settlement = PathStructureSettlementV1::unavailable(
        "event:m2".into(),
        PathStructurePhaseV1::M2,
        1_000_000,
        1_600_000,
        PathStructureLabelPolicyV1::default(),
        "trajectory_coverage_below_minimum".into(),
    );
    settlement.validate().unwrap();
    assert!(!settlement.trainable);
}

fn observation(
    phase: PathStructurePhaseV1,
    window_start_ms: i64,
    observation_time_ms: i64,
) -> PathStructureObservationV1 {
    PathStructureObservationV1 {
        schema_version: PATH_STRUCTURE_SCHEMA_V1.into(),
        event_id: format!("event:{phase:?}"),
        phase,
        window_start_ms,
        target_settlement_ms: window_start_ms + 600_000,
        observation_time_ms,
        strike_price: 100.0,
        current_price: 100.2,
        signed_distance_to_strike_bps: 20.0,
        price_change_10s_bps: Some(2.0),
        price_change_30s_bps: Some(4.0),
        price_change_60s_bps: Some(5.0),
        price_change_120s_bps: Some(7.0),
        realized_volatility_bps: 8.0,
        jump_variation_bps: 1.0,
        aggressive_buy_notional: 20_000.0,
        aggressive_sell_notional: 10_000.0,
        aggressive_trade_imbalance: 1.0 / 3.0,
        trade_count: 30,
        trade_arrival_intensity: 0.5,
        consecutive_trade_direction: 3,
        largest_trade_signed_notional: 4_000.0,
        path_upper_bps: [4.0, 10.0, 20.0],
        path_lower_bps: [5.0, 11.0, 22.0],
        path_predicted_scale_bps: 8.0,
        volatility_regime: "medium".into(),
        m2_to_current_price_change_bps: None,
        m2_to_current_flow_change: None,
        m2_to_current_scale_change_bps: None,
        pricing_source_identity: "pricing:sha256".into(),
        path_source_identity: "path:sha256".into(),
        source_as_of_ms: observation_time_ms,
        source_age_ms: 0,
        source_sequence_continuous: true,
        source_coverage_ratio: 1.0,
        withheld_features: vec!["liquidity_wall_v2".into()],
        config_hash: "sha256:config".into(),
        actionable: false,
    }
}
