use trading_research::rolling_entry::{
    contracts::{Outcome, TradeReference},
    dataset::{
        CLOSED_CANDLE_LAGS, FrozenRollingContext, MICRO_HORIZONS_SECONDS, REGIME_CANDLE_WINDOWS,
        RollingEntryRowV1, build_row, build_rows, candle_feature_names, timeline_feature_names,
    },
};

const START: i64 = 1_791_771_600_000;

fn trade(id: i64, time: i64, price: f64) -> TradeReference {
    TradeReference {
        aggregate_trade_id: id,
        event_time_ms: time,
        received_at_ms: time + 10,
        price,
        quantity: 1.0,
        buyer_is_maker: id % 2 == 0,
    }
}

fn history() -> Vec<TradeReference> {
    let closed_end = START + 180_000;
    (0..20)
        .map(|minute| {
            trade(
                minute + 1,
                closed_end - (20 - minute) * 60_000 + 1_000,
                83_800.0 + minute as f64 * 2.0,
            )
        })
        .collect()
}

fn context(depth: Option<Vec<f64>>) -> FrozenRollingContext {
    let depth_rejection = depth
        .is_none()
        .then(|| "TEST_NO_QUALIFIED_DEPTH".to_string());
    FrozenRollingContext {
        window_start_ms: START,
        feature_as_of_ms: START + 181_000,
        fixed_window_probability: 0.222_320_753_876_634_44,
        fixed_context: vec![0.22, 0.37, 0.19, -0.4],
        depth,
        depth_rejection,
        strike_price: 83_944.9,
        observed_high: 83_950.0,
        observed_low: 83_820.0,
        trade_history_contiguous_from_ms: START + 180_000 - 20 * 60_000,
        provenance: "live_received".into(),
    }
}

fn ten_twenty_trades() -> Vec<TradeReference> {
    let mut rows = history();
    rows.extend([
        trade(100, START + 180_900, 83_845.0),
        trade(101, START + 181_537, 83_844.6),
        trade(102, START + 300_000, 83_744.9),
        trade(103, START + 600_000, 83_818.4),
        trade(104, START + 781_500, 83_915.0),
        trade(105, START + 781_600, 83_915.6),
    ]);
    rows
}

#[test]
fn recorded_case_builds_entry_plus_ten_up_label() {
    let row = build_row(context(Some(vec![4.0, -0.2])), &ten_twenty_trades()).unwrap();

    assert_eq!(row.identity.entry.aggregate_trade_id, 101);
    assert_eq!(row.target.aggregate_trade_id, 105);
    assert_eq!(row.path.outcome, Outcome::Up);
    assert!(row.fixed_window_probability < 0.5);
    assert!((row.pre_entry_displacement_bps + 11.948_314).abs() < 1e-5);
}

#[test]
fn target_can_arrive_within_two_second_tolerance() {
    let mut trades = ten_twenty_trades();
    trades.pop();
    trades.push(trade(105, START + 783_537, 83_915.6));
    let row = build_row(context(None), &trades).unwrap();
    assert_eq!(row.target.event_time_ms, row.identity.target_ms + 2_000);
}

#[test]
fn target_more_than_two_seconds_late_is_rejected() {
    let mut trades = ten_twenty_trades();
    trades.pop();
    trades.push(trade(105, START + 783_538, 83_915.6));
    assert!(
        build_row(context(None), &trades)
            .unwrap_err()
            .to_string()
            .contains("ROLLING_REFERENCE_LATE")
    );
}

#[test]
fn features_must_be_frozen_no_later_than_decision() {
    let mut c = context(None);
    c.feature_as_of_ms += 1;
    assert!(
        build_row(c, &ten_twenty_trades())
            .unwrap_err()
            .to_string()
            .contains("ROLLING_FEATURE_CUTOFF")
    );
}

#[test]
fn missing_depth_is_explicit_and_never_zero_filled() {
    let mut c = context(None);
    c.depth_rejection = Some("CONTINUOUS_OBSERVED_BARRIER".into());
    let row = build_row(c, &ten_twenty_trades()).unwrap();
    assert_eq!(row.depth, None);
    assert_eq!(
        row.depth_rejection.as_deref(),
        Some("CONTINUOUS_OBSERVED_BARRIER")
    );
}

#[test]
fn duplicate_windows_and_entry_trades_are_rejected() {
    let row: RollingEntryRowV1 = build_row(context(Some(vec![4.0])), &ten_twenty_trades()).unwrap();
    let error = build_rows(vec![row.clone(), row]).unwrap_err().to_string();
    assert!(error.contains("ROLLING_DUPLICATE"));
}

#[test]
fn dataset_serialization_is_deterministic() {
    let row = build_row(context(Some(vec![4.0])), &ten_twenty_trades()).unwrap();
    assert_eq!(
        serde_json::to_vec(&row).unwrap(),
        serde_json::to_vec(&row).unwrap()
    );
}

#[test]
fn feature_protocol_contains_micro_and_multi_candle_market_state() {
    let row = build_row(context(Some(vec![4.0])), &ten_twenty_trades()).unwrap();

    assert_eq!(MICRO_HORIZONS_SECONDS, [5, 15, 30, 60, 120, 180]);
    assert_eq!(CLOSED_CANDLE_LAGS, 6);
    assert_eq!(REGIME_CANDLE_WINDOWS, [5, 10, 20]);
    assert_eq!(row.timeline_features.len(), timeline_feature_names().len());
    assert_eq!(row.candle_features.len(), candle_feature_names().len());
    assert!(
        timeline_feature_names()
            .iter()
            .any(|name| name.contains("180s"))
    );
    assert!(
        candle_feature_names()
            .iter()
            .any(|name| name.contains("regime_20m"))
    );
}

#[test]
fn trades_after_decision_cannot_change_any_inference_feature() {
    let base = ten_twenty_trades();
    let mut changed_future = base.clone();
    changed_future.push(trade(106, START + 182_000, 90_000.0));
    changed_future.sort_by_key(|row| (row.event_time_ms, row.aggregate_trade_id));

    let before = build_row(context(Some(vec![4.0])), &base)
        .unwrap()
        .features();
    let after = build_row(context(Some(vec![4.0])), &changed_future)
        .unwrap()
        .features();
    assert_eq!(before, after);
}

#[test]
fn incomplete_twenty_minute_history_is_rejected() {
    let trades = ten_twenty_trades()
        .into_iter()
        .filter(|row| row.event_time_ms >= START - 5 * 60_000)
        .collect::<Vec<_>>();
    assert!(
        build_row(context(None), &trades)
            .unwrap_err()
            .to_string()
            .contains("ROLLING_TIMELINE_HISTORY")
    );
}
