use trading_system::liquidity::{
    depth_compact_archive::DepthSecondAccumulator,
    microstructure::{DepthBehaviorWindowRow, DepthDeltaTapeRow, PriceBucketSide},
};

fn depth_row(
    ts_ms: i64,
    update_id: u64,
    side: PriceBucketSide,
    add_qty: f64,
    cancel_qty: f64,
    execute_qty: f64,
    behavior: &str,
) -> DepthDeltaTapeRow {
    DepthDeltaTapeRow {
        schema_version: "depth.v3".into(),
        observation_id: format!("depth:BTCUSDT:{update_id}"),
        symbol: "BTCUSDT".into(),
        ts_ms,
        exchange_event_time_ms: Some(ts_ms.saturating_sub(2)),
        transaction_time_ms: Some(ts_ms.saturating_sub(1)),
        received_time_ms: ts_ms,
        first_update_id: update_id,
        final_update_id: update_id,
        previous_final_update_id: update_id.checked_sub(1),
        side,
        price: 65_000.0,
        old_qty: cancel_qty + execute_qty,
        new_qty: add_qty,
        add_qty,
        cancel_qty_est: cancel_qty,
        execute_qty_est: execute_qty,
        cancel_rate: cancel_qty,
        add_rate: add_qty,
        churn_score: add_qty + cancel_qty,
        vacuum_score: cancel_qty + execute_qty,
        behavior: behavior.into(),
    }
}

fn behavior_row(window_start_ms: i64) -> DepthBehaviorWindowRow {
    DepthBehaviorWindowRow {
        window_start_ms,
        window_secs: 1,
        row_count: 3,
        bid_pulling_count: 1,
        ask_pulling_count: 2,
        bid_refill_count: 3,
        ask_refill_count: 4,
        execute_count: 1,
        cancel_qty_est: 8.0,
        add_qty: 5.0,
        execute_qty_est: 2.0,
        max_churn_score: 8.0,
        max_vacuum_score: 7.0,
        bid_add_then_cancel_qty: 1.5,
        ask_add_then_cancel_qty: 2.5,
        bid_cancel_then_refill_qty: 0.5,
        ask_cancel_then_refill_qty: 0.75,
        bid_add_then_cancel_share: 0.30,
        ask_add_then_cancel_share: 0.40,
        bid_cancel_then_refill_share: 0.10,
        ask_cancel_then_refill_share: 0.12,
    }
}

#[test]
fn aggregation_sums_one_second_and_emits_on_boundary() {
    let mut accumulator = DepthSecondAccumulator::new("BTCUSDT");
    assert!(
        accumulator
            .push(
                depth_row(10_100, 10, PriceBucketSide::Bid, 2.0, 0.0, 0.0, "Refill"),
                Some(behavior_row(10_000))
            )
            .expect("first row")
            .is_none()
    );
    assert!(
        accumulator
            .push(
                depth_row(
                    10_600,
                    10,
                    PriceBucketSide::Ask,
                    0.0,
                    3.0,
                    1.0,
                    "AskPullingWithExecution"
                ),
                None
            )
            .expect("second row")
            .is_none()
    );

    let emitted = accumulator
        .push(
            depth_row(
                11_010,
                11,
                PriceBucketSide::Bid,
                0.0,
                1.0,
                0.0,
                "BidPulling",
            ),
            None,
        )
        .expect("boundary row")
        .expect("previous second emitted");

    assert_eq!(emitted.bucket_start_ms, 10_000);
    assert_eq!(emitted.bucket_end_ms, 11_000);
    assert_eq!(emitted.input_row_count, 2);
    assert_eq!(emitted.distinct_update_count, 1);
    assert_eq!(emitted.bid_add_qty, 2.0);
    assert_eq!(emitted.ask_cancel_qty, 3.0);
    assert_eq!(emitted.ask_execute_qty, 1.0);
    assert_eq!(emitted.bid_pulling_count, 1);
    assert_eq!(emitted.ask_pulling_count, 2);
    assert_eq!(emitted.bid_refill_count, 3);
    assert_eq!(emitted.ask_refill_count, 4);
    assert_eq!(emitted.bid_add_then_cancel_qty, 1.5);
    assert_eq!(emitted.ask_cancel_then_refill_qty, 0.75);
    assert_eq!(emitted.cancel_to_execute_ratio, Some(3.0));
    assert_eq!(emitted.cancel_asymmetry, Some(-1.0));
    assert_eq!(emitted.rapid_execution_count, 1);
    assert_eq!(emitted.suspected_spoof_count, 1);
}

#[test]
fn aggregation_keeps_zero_execution_ratio_missing() {
    let mut accumulator = DepthSecondAccumulator::new("BTCUSDT");
    accumulator
        .push(
            depth_row(
                20_100,
                20,
                PriceBucketSide::Bid,
                0.0,
                2.0,
                0.0,
                "BidPulling",
            ),
            None,
        )
        .expect("row");
    let emitted = accumulator.flush().expect("tail");
    assert_eq!(emitted.cancel_to_execute_ratio, None);
}

#[test]
fn aggregation_rejects_future_timestamp_and_late_row() {
    let mut accumulator = DepthSecondAccumulator::new("BTCUSDT");
    accumulator
        .push(
            depth_row(30_100, 30, PriceBucketSide::Bid, 1.0, 0.0, 0.0, "Refill"),
            None,
        )
        .expect("first row");
    accumulator
        .push(
            depth_row(31_100, 31, PriceBucketSide::Bid, 1.0, 0.0, 0.0, "Refill"),
            None,
        )
        .expect("rollover");

    assert!(
        accumulator
            .push(
                depth_row(30_900, 32, PriceBucketSide::Ask, 1.0, 0.0, 0.0, "Refill"),
                None
            )
            .expect("late row is counted, not fatal")
            .is_none()
    );
    assert_eq!(accumulator.stats().late_rows, 1);

    let mut invalid = depth_row(31_200, 33, PriceBucketSide::Ask, 1.0, 0.0, 0.0, "Refill");
    invalid.exchange_event_time_ms = Some(32_001);
    let error = accumulator
        .push(invalid, None)
        .expect_err("future event timestamp must fail closed");
    assert!(error.to_string().contains("bucket close"));
    assert_eq!(accumulator.stats().dropped_rows, 1);

    let tail = accumulator.flush().expect("current second");
    assert_eq!(tail.late_source_row_count, 1);
    assert_eq!(tail.dropped_source_row_count, 1);
}
