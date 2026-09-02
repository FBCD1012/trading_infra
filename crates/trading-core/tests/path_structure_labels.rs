use trading_core::path_structure::{
    PATH_STRUCTURE_SCHEMA_V1, PathStructureClassV1, PathStructureFirstTouchV1,
    PathStructureLabelPolicyV1, PathStructureObservationV1, PathStructurePhaseV1,
    PathStructureTrajectoryPointV1, derive_path_structure_labels,
};

#[test]
fn derives_one_sided_up_and_first_touch_time() {
    let observation = observation(2.0);
    let points = points(&[3.0, 8.0, 12.0]);
    let result = derive_path_structure_labels(&observation, &points, &policy()).unwrap();
    assert!(result.trainable);
    assert_eq!(result.first_touch_side, PathStructureFirstTouchV1::Upper);
    assert_eq!(result.time_to_upper_touch_ms, Some(2_000));
    assert_eq!(result.path_class, PathStructureClassV1::OneSidedUp);
    assert_eq!(result.settled_up, Some(true));
}

#[test]
fn detects_two_sided_path_and_repeated_strike_crossing() {
    let observation = observation(2.0);
    let points = points(&[8.0, -6.0, 9.0]);
    let result = derive_path_structure_labels(&observation, &points, &policy()).unwrap();
    assert_eq!(result.first_touch_side, PathStructureFirstTouchV1::Upper);
    assert_eq!(result.strike_cross_count, 2);
    assert!(result.strike_crossed);
    assert_eq!(result.path_class, PathStructureClassV1::RepeatedCross);
}

#[test]
fn detects_spike_reclaim_when_price_returns_to_initial_strike_side() {
    let observation = observation(3.0);
    let points = points(&[2.0, -4.0, 4.0]);
    let result = derive_path_structure_labels(&observation, &points, &policy()).unwrap();
    assert!(result.cross_then_reclaim);
    assert_eq!(result.path_class, PathStructureClassV1::SpikeReclaim);
}

#[test]
fn rejects_out_of_order_points_and_marks_insufficient_coverage_unavailable() {
    let observation = observation(2.0);
    let mut unordered = points(&[3.0, 4.0]);
    unordered.swap(0, 1);
    assert!(derive_path_structure_labels(&observation, &unordered, &policy()).is_err());

    let mut strict = policy();
    strict.minimum_coverage_ratio = 0.95;
    let result = derive_path_structure_labels(&observation, &points(&[3.0]), &strict).unwrap();
    assert!(!result.trainable);
    assert_eq!(result.path_class, PathStructureClassV1::Unavailable);
    assert_eq!(
        result.unavailable_reason.as_deref(),
        Some("trajectory_coverage_below_minimum")
    );
}

fn policy() -> PathStructureLabelPolicyV1 {
    PathStructureLabelPolicyV1 {
        minimum_coverage_ratio: 0.0,
        maximum_gap_ms: 10_000,
        ..PathStructureLabelPolicyV1::default()
    }
}

fn observation(distance: f64) -> PathStructureObservationV1 {
    PathStructureObservationV1 {
        schema_version: PATH_STRUCTURE_SCHEMA_V1.into(),
        event_id: "event:m2".into(),
        phase: PathStructurePhaseV1::M2,
        window_start_ms: 1_000_000,
        target_settlement_ms: 1_600_000,
        observation_time_ms: 1_120_000,
        strike_price: 100.0,
        current_price: 100.0 * (1.0 + distance / 10_000.0),
        signed_distance_to_strike_bps: distance,
        price_change_10s_bps: Some(1.0),
        price_change_30s_bps: Some(1.0),
        price_change_60s_bps: Some(1.0),
        price_change_120s_bps: Some(1.0),
        realized_volatility_bps: 8.0,
        jump_variation_bps: 1.0,
        aggressive_buy_notional: 10.0,
        aggressive_sell_notional: 9.0,
        aggressive_trade_imbalance: 1.0 / 19.0,
        trade_count: 3,
        trade_arrival_intensity: 0.1,
        consecutive_trade_direction: 1,
        largest_trade_signed_notional: 3.0,
        path_upper_bps: [4.0, 10.0, 20.0],
        path_lower_bps: [4.0, 10.0, 20.0],
        path_predicted_scale_bps: 8.0,
        volatility_regime: "medium".into(),
        m2_to_current_price_change_bps: None,
        m2_to_current_flow_change: None,
        m2_to_current_scale_change_bps: None,
        pricing_source_identity: "pricing".into(),
        path_source_identity: "path".into(),
        source_as_of_ms: 1_120_000,
        source_age_ms: 0,
        source_sequence_continuous: true,
        source_coverage_ratio: 1.0,
        withheld_features: vec!["liquidity_wall_v2".into()],
        config_hash: "config".into(),
        actionable: false,
    }
}

fn points(distances: &[f64]) -> Vec<PathStructureTrajectoryPointV1> {
    distances
        .iter()
        .enumerate()
        .map(|(index, distance)| PathStructureTrajectoryPointV1 {
            schema_version: PATH_STRUCTURE_SCHEMA_V1.into(),
            event_id: "event:m2".into(),
            phase: PathStructurePhaseV1::M2,
            window_start_ms: 1_000_000,
            target_settlement_ms: 1_600_000,
            second_ms: 1_121_000 + index as i64 * 1_000,
            as_of_ms: 1_120_900 + index as i64 * 1_000,
            reference_price: 100.0 * (1.0 + distance / 10_000.0),
            signed_distance_to_strike_bps: *distance,
            aggressive_buy_notional: 1.0,
            aggressive_sell_notional: 1.0,
            trade_count: 1,
            max_trade_notional: 1.0,
            source_age_ms: 100,
            sequence_continuous: true,
            valid: true,
            actionable: false,
        })
        .collect()
}
