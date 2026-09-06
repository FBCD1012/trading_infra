use trading_research::btc_options::{
    BtcOptionTradeInputV1, LargeTradeClassV1, LargeTradeClassifierV1, LargeTradePolicyV1,
    LargeTradeSourceV1, LargeTradeWindowAccumulatorV1, OptionTypeV1,
};

fn input(
    trade_id: u64,
    trade_time_ms: i64,
    premium_notional: f64,
    source: LargeTradeSourceV1,
) -> BtcOptionTradeInputV1 {
    BtcOptionTradeInputV1 {
        source,
        exchange_id: trade_id + 10_000,
        trade_id,
        symbol: "BTC-260925-80000-C".into(),
        trade_time_ms,
        event_time_ms: Some(trade_time_ms + 5),
        received_time_ms: trade_time_ms + 10,
        price: premium_notional,
        signed_quantity: 1.0,
        premium_notional,
        side: Some(1),
        option_type: OptionTypeV1::Call,
        expiry_ms: 1_800_000_000_000,
        strike: 80_000.0,
        underlying_price: Some(80_000.0),
        delta: Some(0.5),
    }
}

fn policy() -> LargeTradePolicyV1 {
    LargeTradePolicyV1 {
        absolute_floor_usdt: 100.0,
        quantile: 0.5,
        minimum_reference_samples: 3,
        reference_lookback_ms: 86_400_000,
        maximum_reference_samples_per_bucket: 100,
        moneyness_band_bps: 500.0,
        settlement_lateness_ms: 1_000,
    }
}

#[test]
fn official_block_is_counted_without_empirical_history() {
    let mut classifier = LargeTradeClassifierV1::new(policy()).unwrap();
    let row = classifier
        .classify(input(1, 1_000, 25.0, LargeTradeSourceV1::OfficialBlock))
        .unwrap()
        .unwrap();
    assert_eq!(row.classification, LargeTradeClassV1::OfficialBlock);
}

#[test]
fn sparse_history_is_unresolved_and_duplicate_is_ignored() {
    let mut classifier = LargeTradeClassifierV1::new(policy()).unwrap();
    let first = classifier
        .classify(input(1, 1_000, 150.0, LargeTradeSourceV1::PublicTrade))
        .unwrap()
        .unwrap();
    assert_eq!(first.classification, LargeTradeClassV1::Unresolved);
    assert!(
        classifier
            .classify(input(1, 1_000, 150.0, LargeTradeSourceV1::PublicTrade))
            .unwrap()
            .is_none()
    );
}

#[test]
fn same_exchange_trade_seen_from_stream_and_rest_is_counted_once() {
    let mut classifier = LargeTradeClassifierV1::new(policy()).unwrap();
    let stream = input(9, 1_000, 150.0, LargeTradeSourceV1::OfficialBlock);
    assert!(classifier.classify(stream).unwrap().is_some());
    let recovered = input(9, 1_000, 150.0, LargeTradeSourceV1::PublicTrade);
    assert!(classifier.classify(recovered).unwrap().is_none());
}

#[test]
fn tolerates_small_exchange_clock_skew_without_hiding_the_raw_clocks() {
    let mut classifier = LargeTradeClassifierV1::new(policy()).unwrap();
    let mut raw = input(10, 10_000, 150.0, LargeTradeSourceV1::PublicTrade);
    raw.event_time_ms = Some(10_010);
    raw.received_time_ms = 9_995;
    let row = classifier.classify(raw).unwrap().unwrap();
    assert_eq!(row.received_time_ms, 9_995);
    assert_eq!(row.event_time_ms, Some(10_010));
}

#[test]
fn empirical_threshold_uses_only_prior_comparable_trades() {
    let mut classifier = LargeTradeClassifierV1::new(policy()).unwrap();
    for (id, notional) in [(1, 10.0), (2, 20.0), (3, 30.0)] {
        classifier
            .classify(input(
                id,
                id as i64 * 1_000,
                notional,
                LargeTradeSourceV1::PublicTrade,
            ))
            .unwrap();
    }
    let large = classifier
        .classify(input(4, 4_000, 100.0, LargeTradeSourceV1::PublicTrade))
        .unwrap()
        .unwrap();
    assert_eq!(large.reference_sample_count, 3);
    assert_eq!(large.reference_quantile_usdt, Some(20.0));
    assert_eq!(large.classification, LargeTradeClassV1::EmpiricalLarge);

    let ordinary = classifier
        .classify(input(5, 5_000, 25.0, LargeTradeSourceV1::PublicTrade))
        .unwrap()
        .unwrap();
    assert_eq!(ordinary.reference_sample_count, 4);
    assert_eq!(ordinary.classification, LargeTradeClassV1::Ordinary);
}

#[test]
fn aggregates_large_trades_on_exact_ten_minute_boundaries() {
    let mut classifier = LargeTradeClassifierV1::new(policy()).unwrap();
    let block = classifier
        .classify(input(
            1,
            600_000,
            1_000.0,
            LargeTradeSourceV1::OfficialBlock,
        ))
        .unwrap()
        .unwrap();
    let mut windows = LargeTradeWindowAccumulatorV1::new(1_000).unwrap();
    windows.observe(&block).unwrap();
    let live = windows.snapshot_for_time(610_000).unwrap();
    assert_eq!(live.official_block_count, 1);
    assert!(windows.finalize_ready(1_200_999).unwrap().is_empty());
    let ready = windows.finalize_ready(1_201_000).unwrap();
    assert_eq!(ready.len(), 1);
    assert_eq!(ready[0].window_start_ms, 600_000);
    assert_eq!(ready[0].window_end_ms, 1_200_000);
    assert_eq!(ready[0].official_block_count, 1);
    assert_eq!(ready[0].empirical_large_count, 0);
    assert_eq!(ready[0].call_buy_count, 1);
    assert_eq!(ready[0].large_premium_notional_usdt, 1_000.0);
    assert_eq!(ready[0].signed_delta_notional_usdt, Some(40_000.0));
}

#[test]
fn missing_delta_does_not_invent_directional_notional() {
    let mut classifier = LargeTradeClassifierV1::new(policy()).unwrap();
    let mut raw = input(1, 600_000, 1_000.0, LargeTradeSourceV1::OfficialBlock);
    raw.delta = None;
    let row = classifier.classify(raw).unwrap().unwrap();
    let mut windows = LargeTradeWindowAccumulatorV1::new(0).unwrap();
    windows.observe(&row).unwrap();
    let summary = windows.finalize_ready(1_200_000).unwrap().remove(0);
    assert_eq!(summary.signed_delta_notional_usdt, None);
    assert_eq!(summary.missing_delta_count, 1);
}
