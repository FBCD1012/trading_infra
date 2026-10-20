use trading_research::rolling_entry::{
    backtest::evaluate_fold,
    contracts::TradeReference,
    dataset::{FrozenRollingContext, RollingEntryRowV1, build_row},
};

const START: i64 = 1_791_771_600_000;

fn trade(id: i64, time: i64, price: f64, buy: bool) -> TradeReference {
    TradeReference {
        aggregate_trade_id: id,
        event_time_ms: time,
        received_at_ms: time + 5,
        price,
        quantity: 1.0,
        buyer_is_maker: !buy,
    }
}

fn row(index: i64) -> RollingEntryRowV1 {
    let start = START + index * 600_000;
    let up = index % 3 != 0;
    let direction = if up { 1.0 } else { -1.0 };
    let closed_end = start + 180_000;
    let mut trades = (0..20)
        .map(|minute| {
            let cycle = if minute % 4 < 2 { 0.15 } else { -0.1 };
            trade(
                index * 100 + minute,
                closed_end - (20 - minute) * 60_000 + 1_000,
                100.0 + direction * minute as f64 * 0.03 + cycle,
                up,
            )
        })
        .collect::<Vec<_>>();
    let entry = 100.0 + direction * 0.7;
    trades.extend([
        trade(index * 100 + 90, start + 181_000, entry, up),
        trade(index * 100 + 91, start + 781_000, entry + direction, up),
    ]);
    build_row(
        FrozenRollingContext {
            window_start_ms: start,
            feature_as_of_ms: start + 181_000,
            fixed_window_probability: if up { 0.62 } else { 0.38 },
            fixed_context: vec![direction, index as f64 % 7.0],
            depth: None,
            depth_rejection: Some("PUBLIC_ARCHIVE_NO_DEPTH".into()),
            strike_price: 100.0,
            observed_high: 102.0,
            observed_low: 98.0,
            trade_history_contiguous_from_ms: closed_end - 20 * 60_000,
            provenance: "synthetic_backtest".into(),
        },
        &trades,
    )
    .unwrap()
}

#[test]
fn fold_rejects_any_training_label_crossing_test_start() {
    let rows = (0..60).map(row).collect::<Vec<_>>();
    let test_start = rows[40].identity.window_start_ms;
    let error = evaluate_fold("fold-leak", &rows[..=40], &rows[41..], test_start, 5)
        .err()
        .expect("training leakage must fail")
        .to_string();
    assert!(error.contains("ROLLING_BACKTEST_TRAINING_LEAK"));
}

#[test]
fn short_and_multiscale_models_use_the_exact_same_test_events() {
    let rows = (0..120).map(row).collect::<Vec<_>>();
    let test_start = rows[80].identity.window_start_ms;
    let fold = evaluate_fold("fold-paired", &rows[..78], &rows[80..], test_start, 5).unwrap();

    assert_eq!(fold.predictions.len(), 40);
    assert_eq!(fold.baseline.samples, 40);
    assert_eq!(fold.short.samples, 40);
    assert_eq!(fold.multiscale.samples, 40);
    assert!(fold.predictions.iter().all(|row| {
        row.window_start_ms >= test_start
            && row.short_probability.is_finite()
            && row.multiscale_probability.is_finite()
    }));
    assert!(!fold.actionable);
}

#[test]
fn ten_minute_embargo_is_visible_in_fold_identity() {
    let rows = (0..100).map(row).collect::<Vec<_>>();
    let test_start = rows[80].identity.window_start_ms;
    let fold = evaluate_fold("fold-embargo", &rows[..78], &rows[80..], test_start, 5).unwrap();
    assert!(fold.trained_through_ms <= test_start - 600_000);
    assert_eq!(fold.embargo_ms, 600_000);
}

#[test]
fn fold_rejects_training_label_inside_the_ten_minute_embargo() {
    let rows = (0..100).map(row).collect::<Vec<_>>();
    let test_start = rows[80].identity.window_start_ms;
    let error = evaluate_fold("fold-embargo-leak", &rows[..79], &rows[80..], test_start, 5)
        .err()
        .expect("training label inside embargo must fail")
        .to_string();
    assert!(error.contains("ROLLING_BACKTEST_TRAINING_LEAK"));
}
