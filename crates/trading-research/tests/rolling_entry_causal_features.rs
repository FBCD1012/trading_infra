use trading_research::rolling_entry::{
    contracts::TradeReference,
    dataset::{
        FrozenRollingContext, build_row, project_candle_features, project_timeline_features,
    },
};

const START: i64 = 1_791_771_600_000;
const CUTOFF: i64 = START + 181_000;

fn trade(id: i64, event_time_ms: i64, price: f64) -> TradeReference {
    TradeReference {
        aggregate_trade_id: id,
        event_time_ms,
        received_at_ms: event_time_ms + 10,
        price,
        quantity: 1.0 + (id % 3) as f64,
        buyer_is_maker: id % 2 == 0,
    }
}

fn causal_history() -> Vec<TradeReference> {
    let closed_end = CUTOFF.div_euclid(60_000) * 60_000;
    let mut rows = Vec::new();
    let mut id = 1;
    for minute in 0..20 {
        let start = closed_end - (20 - minute) * 60_000;
        rows.push(trade(id, start + 1_000, 83_800.0 + minute as f64 * 3.0));
        id += 1;
        rows.push(trade(id, start + 40_000, 83_801.0 + minute as f64 * 3.0));
        id += 1;
    }
    rows.extend([
        trade(id, CUTOFF - 179_000, 83_861.0),
        trade(id + 1, CUTOFF - 59_000, 83_866.0),
        trade(id + 2, CUTOFF - 4_000, 83_870.0),
        trade(id + 3, CUTOFF, 83_871.0),
        trade(id + 4, CUTOFF + 600_000, 83_900.0),
    ]);
    rows.sort_by_key(|row| (row.event_time_ms, row.aggregate_trade_id));
    rows
}

fn context() -> FrozenRollingContext {
    FrozenRollingContext {
        window_start_ms: START,
        feature_as_of_ms: CUTOFF,
        fixed_window_probability: 0.58,
        fixed_context: vec![0.1, 0.2],
        depth: None,
        depth_rejection: Some("TEST_DEPTH_UNAVAILABLE".into()),
        strike_price: 83_850.0,
        observed_high: 83_900.0,
        observed_low: 83_780.0,
        trade_history_contiguous_from_ms: CUTOFF.div_euclid(60_000) * 60_000 - 1_200_000,
        provenance: "test_live_history".into(),
    }
}

#[test]
fn public_timeline_projection_matches_frozen_historical_row() {
    let trades = causal_history();
    let row = build_row(context(), &trades).unwrap();
    assert_eq!(
        project_timeline_features(&trades, CUTOFF).unwrap(),
        row.timeline_features
    );
}

#[test]
fn public_candle_projection_matches_frozen_historical_row() {
    let trades = causal_history();
    let row = build_row(context(), &trades).unwrap();
    assert_eq!(
        project_candle_features(&trades, CUTOFF).unwrap(),
        row.candle_features
    );
}

#[test]
fn open_decision_minute_is_excluded_from_closed_candles() {
    let base = causal_history();
    let expected = project_candle_features(&base, CUTOFF).unwrap();
    let mut changed = base;
    changed.push(trade(10_000, CUTOFF + 1, 99_999.0));
    changed.sort_by_key(|row| (row.event_time_ms, row.aggregate_trade_id));
    assert_eq!(project_candle_features(&changed, CUTOFF).unwrap(), expected);
}
