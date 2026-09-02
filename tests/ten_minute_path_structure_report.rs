use trading_core::path_structure::{
    PATH_STRUCTURE_SCHEMA_V1, PathStructureClassV1, PathStructureFirstTouchV1,
    PathStructureLabelPolicyV1, PathStructureObservationV1, PathStructurePhaseV1,
    PathStructureSettlementV1,
};
use trading_research::ten_minute_path_structure::{
    PathStructureRecorderStateV1, build_path_structure_coverage_report,
};

#[test]
fn reports_coverage_quality_regimes_and_rare_classes_without_trading_metrics() {
    let mut state = PathStructureRecorderStateV1::empty_for_report(1_000_000, "sha256:test");
    state.observations = vec![
        observation("a", PathStructurePhaseV1::M2, "low"),
        observation("b", PathStructurePhaseV1::M3, "high"),
    ];
    state.settlements = vec![
        settlement(
            "a",
            PathStructurePhaseV1::M2,
            PathStructureClassV1::RepeatedCross,
            true,
            None,
        ),
        settlement(
            "b",
            PathStructurePhaseV1::M3,
            PathStructureClassV1::Unavailable,
            false,
            Some("trajectory_gap_above_maximum"),
        ),
    ];
    let report = build_path_structure_coverage_report(&state, 2_200_000).unwrap();
    assert_eq!(report.theoretical_windows, 2);
    assert_eq!(report.phase_observations["m2"], 1);
    assert_eq!(report.phase_observations["m3"], 1);
    assert_eq!(report.trainable_settlements, 1);
    assert_eq!(report.rejection_reasons["trajectory_gap_above_maximum"], 1);
    assert_eq!(report.regime_observations["low"], 1);
    assert_eq!(report.regime_observations["high"], 1);
    assert_eq!(report.path_classes["repeated_cross"], 1);
    assert_eq!(report.training_gate.minimum_total, 1_000);
    assert!(!report.training_gate.passed);
}

fn observation(id: &str, phase: PathStructurePhaseV1, regime: &str) -> PathStructureObservationV1 {
    PathStructureObservationV1 {
        schema_version: PATH_STRUCTURE_SCHEMA_V1.into(),
        event_id: id.into(),
        phase,
        window_start_ms: 1_000_000,
        target_settlement_ms: 1_600_000,
        observation_time_ms: 1_000_000 + phase.elapsed_ms(),
        strike_price: 100.0,
        current_price: 100.0,
        signed_distance_to_strike_bps: 0.0,
        price_change_10s_bps: Some(0.0),
        price_change_30s_bps: Some(0.0),
        price_change_60s_bps: Some(0.0),
        price_change_120s_bps: Some(0.0),
        realized_volatility_bps: 1.0,
        jump_variation_bps: 0.0,
        aggressive_buy_notional: 1.0,
        aggressive_sell_notional: 1.0,
        aggressive_trade_imbalance: 0.0,
        trade_count: 2,
        trade_arrival_intensity: 1.0,
        consecutive_trade_direction: 1,
        largest_trade_signed_notional: 1.0,
        path_upper_bps: [1.0, 2.0, 3.0],
        path_lower_bps: [1.0, 2.0, 3.0],
        path_predicted_scale_bps: 2.0,
        volatility_regime: regime.into(),
        m2_to_current_price_change_bps: (phase == PathStructurePhaseV1::M3).then_some(0.0),
        m2_to_current_flow_change: (phase == PathStructurePhaseV1::M3).then_some(0.0),
        m2_to_current_scale_change_bps: (phase == PathStructurePhaseV1::M3).then_some(0.0),
        pricing_source_identity: "pricing".into(),
        path_source_identity: "path".into(),
        source_as_of_ms: 1_000_000 + phase.elapsed_ms(),
        source_age_ms: 0,
        source_sequence_continuous: true,
        source_coverage_ratio: 1.0,
        withheld_features: vec!["liquidity_wall_v2".into()],
        config_hash: "sha256:test".into(),
        actionable: false,
    }
}

fn settlement(
    id: &str,
    phase: PathStructurePhaseV1,
    class: PathStructureClassV1,
    trainable: bool,
    reason: Option<&str>,
) -> PathStructureSettlementV1 {
    let mut value = PathStructureSettlementV1::unavailable(
        id.into(),
        phase,
        1_000_000,
        1_600_000,
        PathStructureLabelPolicyV1::default(),
        reason.unwrap_or("unavailable").into(),
    );
    if trainable {
        value.first_touch_side = PathStructureFirstTouchV1::Upper;
        value.path_class = class;
        value.settled_up = Some(true);
        value.max_upper_excursion_bps = Some(5.0);
        value.max_lower_excursion_bps = Some(1.0);
        value.trainable = true;
        value.unavailable_reason = None;
    }
    value
}
