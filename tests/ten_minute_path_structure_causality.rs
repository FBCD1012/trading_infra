use trading_core::{
    path_risk_v2_features::PathRiskV2TradeV1,
    path_structure::{PATH_STRUCTURE_SCHEMA_V1, PathStructurePhaseV1},
};
use trading_research::ten_minute_path_structure::{
    PathStructureFreezeInputV1, build_path_structure_observation,
};

#[test]
fn future_trades_cannot_change_frozen_observation() {
    let input = freeze_input(PathStructurePhaseV1::M2, trades_through(1_120_000));
    let baseline = build_path_structure_observation(input.clone()).unwrap();
    let mut with_future = input;
    with_future
        .trades
        .push(trade(10_001, 1_121_000, 200.0, true));
    let actual = build_path_structure_observation(with_future).unwrap();
    assert_eq!(actual, baseline);
    assert_eq!(actual.schema_version, PATH_STRUCTURE_SCHEMA_V1);
    assert_eq!(actual.m2_to_current_price_change_bps, None);
    assert_eq!(actual.withheld_features, ["liquidity_wall_v2"]);
}

#[test]
fn m3_uses_only_the_frozen_m2_deltas() {
    let m2 = build_path_structure_observation(freeze_input(
        PathStructurePhaseV1::M2,
        trades_through(1_120_000),
    ))
    .unwrap();
    let mut input = freeze_input(PathStructurePhaseV1::M3, trades_through(1_180_000));
    input.frozen_m2 = Some(m2.clone());
    let m3 = build_path_structure_observation(input).unwrap();
    assert_eq!(m3.phase, PathStructurePhaseV1::M3);
    assert_eq!(
        m3.m2_to_current_price_change_bps.unwrap(),
        (m3.current_price / m2.current_price - 1.0) * 10_000.0
    );
    assert_eq!(
        m3.m2_to_current_flow_change.unwrap(),
        m3.aggressive_trade_imbalance - m2.aggressive_trade_imbalance
    );
}

#[test]
fn rejects_incomplete_or_gapped_trade_history() {
    let mut short = freeze_input(PathStructurePhaseV1::M2, trades_through(1_120_000));
    short.trades.retain(|trade| trade.timestamp_ms >= 1_100_000);
    assert!(build_path_structure_observation(short).is_err());

    let mut gapped = freeze_input(PathStructurePhaseV1::M2, trades_through(1_120_000));
    gapped.trades.remove(50);
    assert!(build_path_structure_observation(gapped).is_err());
}

fn freeze_input(
    phase: PathStructurePhaseV1,
    trades: Vec<PathRiskV2TradeV1>,
) -> PathStructureFreezeInputV1 {
    let observation_time_ms = 1_000_000 + phase.elapsed_ms();
    PathStructureFreezeInputV1 {
        event_id: format!("event:{phase:?}"),
        phase,
        window_start_ms: 1_000_000,
        target_settlement_ms: 1_600_000,
        observation_time_ms,
        strike_price: 100.0,
        path_upper_bps: [4.0, 10.0, 20.0],
        path_lower_bps: [4.0, 10.0, 20.0],
        path_predicted_scale_bps: 8.0,
        volatility_regime: "medium".into(),
        pricing_source_identity: "pricing:v1".into(),
        path_source_identity: "path:v2".into(),
        source_as_of_ms: observation_time_ms,
        source_sequence_continuous: true,
        source_coverage_ratio: 1.0,
        config_hash: "sha256:test".into(),
        max_observation_age_ms: 1_000,
        trades,
        frozen_m2: None,
    }
}

fn trades_through(end_ms: i64) -> Vec<PathRiskV2TradeV1> {
    let start = end_ms - 181_000;
    (0..=181)
        .map(|index| {
            trade(
                index + 1,
                start + index as i64 * 1_000,
                100.0 + index as f64 * 0.001,
                index % 3 != 0,
            )
        })
        .collect()
}

fn trade(id: u64, timestamp_ms: i64, price: f64, aggressive_buy: bool) -> PathRiskV2TradeV1 {
    PathRiskV2TradeV1 {
        aggregate_trade_id: id,
        timestamp_ms,
        price,
        quantity: 1.0,
        aggressive_buy,
    }
}
