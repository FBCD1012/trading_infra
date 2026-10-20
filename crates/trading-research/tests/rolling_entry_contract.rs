use trading_research::rolling_entry::contracts::{
    ADMISSION_DEADLINE_OFFSET_MS, DECISION_OFFSET_MS, HOLD_MS, Outcome, RollingEntryIdentity,
    TradeReference, classify, path_outcome, select_reference,
};

const WINDOW_START_MS: i64 = 1_791_771_600_000;

fn trade(id: i64, event_time_ms: i64, price: f64) -> TradeReference {
    TradeReference {
        aggregate_trade_id: id,
        event_time_ms,
        received_at_ms: event_time_ms + 10,
        price,
        quantity: 1.0,
        buyer_is_maker: false,
    }
}

#[test]
fn entry_plus_ten_is_not_window_plus_ten() {
    let identity =
        RollingEntryIdentity::new(WINDOW_START_MS, trade(10, 1_791_771_781_537, 83_844.6)).unwrap();

    assert_eq!(identity.planned_decision_ms, 1_791_771_781_000);
    assert_eq!(identity.admission_deadline_ms, 1_791_771_782_000);
    assert_eq!(identity.target_ms, 1_791_772_381_537);
    assert_ne!(identity.target_ms, identity.window_start_ms + HOLD_MS);
    assert_eq!(DECISION_OFFSET_MS, 181_000);
    assert_eq!(ADMISSION_DEADLINE_OFFSET_MS, 182_000);
}

#[test]
fn ten_twenty_case_has_distinct_fixed_and_rolling_labels() {
    assert_eq!(classify(83_944.9, 83_818.4).unwrap(), Outcome::Down);
    assert_eq!(classify(83_844.6, 83_915.6).unwrap(), Outcome::Up);
    assert_eq!(classify(83_844.6, 83_844.6).unwrap(), Outcome::Flat);
}

#[test]
fn reference_is_first_trade_at_or_after_requested_time() {
    let rows = vec![
        trade(1, 999, 99.0),
        trade(2, 1_000, 100.0),
        trade(3, 1_001, 101.0),
    ];
    assert_eq!(
        select_reference(&rows, 1_000).unwrap().aggregate_trade_id,
        2
    );
}

#[test]
fn reference_more_than_two_seconds_late_is_rejected() {
    let rows = vec![trade(1, 3_001, 100.0)];
    let error = select_reference(&rows, 1_000).unwrap_err().to_string();
    assert!(error.contains("ROLLING_REFERENCE_LATE"));
}

#[test]
fn path_metrics_are_from_entry_and_preserve_reversal() {
    let entry = trade(1, 1_000, 100.0);
    let target = trade(5, 601_000, 101.0);
    let path = vec![
        entry.clone(),
        trade(2, 2_000, 101.5),
        trade(3, 3_000, 99.0),
        trade(4, 4_000, 100.5),
        target.clone(),
    ];
    let outcome = path_outcome(&entry, &target, &path).unwrap();

    assert_eq!(outcome.outcome, Outcome::Up);
    assert!((outcome.return_bps - 100.0).abs() < 1e-9);
    assert!((outcome.mfe_bps - 150.0).abs() < 1e-9);
    assert!((outcome.mae_bps - 100.0).abs() < 1e-9);
    assert_eq!(outcome.time_to_mfe_ms, 1_000);
    assert_eq!(outcome.time_to_mae_ms, 2_000);
    assert!(outcome.favorable_then_crossed_entry);
}

#[test]
fn invalid_prices_and_non_monotonic_path_fail_closed() {
    assert!(classify(0.0, 1.0).is_err());
    assert!(classify(1.0, f64::NAN).is_err());

    let entry = trade(1, 1_000, 100.0);
    let target = trade(3, 601_000, 101.0);
    let path = vec![entry.clone(), trade(2, 900, 99.0), target.clone()];
    assert!(path_outcome(&entry, &target, &path).is_err());
}
