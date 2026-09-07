use trading_infra::deribit_options_rest::DeribitOptionTradeWire;
use trading_research::btc_options::{
    BTC_OPTIONS_CONTRACT_SCHEMA_V1, BTC_OPTIONS_QUOTE_SCHEMA_V1, BtcOptionContractV1,
    BtcOptionQuoteV1, OptionTypeV1,
    deribit_runtime::{DeribitFeedHealthV1, DeribitTradeCursorV1, build_subscription_plan},
};

fn contract(symbol: &str, strike: f64) -> BtcOptionContractV1 {
    BtcOptionContractV1 {
        schema_version: BTC_OPTIONS_CONTRACT_SCHEMA_V1.into(),
        symbol: symbol.into(),
        underlying: "BTC-USD".into(),
        expiry_ms: 100_000,
        strike,
        option_type: if symbol.ends_with('C') {
            OptionTypeV1::Call
        } else {
            OptionTypeV1::Put
        },
        status: "TRADING".into(),
    }
}

fn quote(symbol: &str, underlying: f64, gamma: f64, oi: f64) -> BtcOptionQuoteV1 {
    BtcOptionQuoteV1 {
        schema_version: BTC_OPTIONS_QUOTE_SCHEMA_V1.into(),
        symbol: symbol.into(),
        event_time_ms: 1_000,
        received_time_ms: 1_010,
        underlying_price: Some(underlying),
        mark_price: Some(0.01),
        bid_price: None,
        bid_quantity: None,
        ask_price: None,
        ask_quantity: None,
        mark_iv: Some(40.0),
        bid_iv: None,
        ask_iv: None,
        delta: None,
        gamma: Some(gamma),
        theta: None,
        vega: None,
        open_interest: Some(oi),
        volume: None,
    }
}

#[test]
fn subscription_plan_has_all_tickers_and_bounded_high_information_books() {
    let contracts = vec![
        contract("BTC-X-79000-P", 79_000.0),
        contract("BTC-X-80000-C", 80_000.0),
        contract("BTC-X-81000-C", 81_000.0),
    ];
    let quotes = vec![
        quote("BTC-X-79000-P", 80_000.0, 0.0001, 10.0),
        quote("BTC-X-80000-C", 80_000.0, 0.0005, 100.0),
        quote("BTC-X-81000-C", 80_000.0, 0.0001, 10.0),
    ];
    let plan = build_subscription_plan(&contracts, &quotes, 2).unwrap();
    assert!(plan.channels.contains(&"trades.option.BTC.100ms".into()));
    assert!(
        plan.channels
            .contains(&"deribit_price_index.btc_usd".into())
    );
    assert_eq!(
        plan.channels
            .iter()
            .filter(|channel| channel.starts_with("ticker."))
            .count(),
        3
    );
    assert_eq!(
        plan.channels
            .iter()
            .filter(|channel| channel.starts_with("book."))
            .count(),
        2
    );
    assert!(plan.channels.contains(&"book.BTC-X-80000-C.100ms".into()));
    let unique = plan
        .channels
        .iter()
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(unique.len(), plan.channels.len());
}

#[test]
fn feed_health_rejects_stale_and_future_clocks() {
    let good = DeribitFeedHealthV1 {
        last_rest_exchange_ms: Some(9_900),
        last_rest_receive_ms: Some(9_950),
        last_stream_exchange_ms: Some(9_980),
        last_stream_receive_ms: Some(9_990),
        maximum_rest_age_ms: 5_000,
        maximum_stream_age_ms: 2_000,
        maximum_future_skew_ms: 100,
    };
    assert!(good.is_execution_grade(10_000));
    assert!(
        !DeribitFeedHealthV1 {
            last_stream_exchange_ms: Some(7_000),
            ..good
        }
        .is_execution_grade(10_000)
    );
    assert!(
        !DeribitFeedHealthV1 {
            last_rest_exchange_ms: Some(10_200),
            ..good
        }
        .is_execution_grade(10_000)
    );
}

#[test]
fn reconnect_cursor_backfills_overlap_and_deduplicates_by_instrument_sequence() {
    let mut cursor = DeribitTradeCursorV1::default();
    let trade = |symbol: &str, seq: u64, timestamp_ms: i64| DeribitOptionTradeWire {
        trade_seq: seq,
        trade_id: format!("{symbol}-{seq}"),
        timestamp_ms,
        received_time_ms: 2_000,
        instrument_name: symbol.into(),
        direction: "buy".into(),
        price: 0.01,
        amount: 1.0,
        index_price: Some(80_000.0),
        mark_price: None,
        iv: None,
        block_trade_id: None,
    };
    let accepted = cursor.accept_batch(vec![
        trade("BTC-X-80000-C", 10, 1_000),
        trade("BTC-X-80000-C", 10, 1_000),
        trade("BTC-X-80000-C", 11, 1_100),
        trade("BTC-X-79000-P", 3, 1_050),
    ]);
    assert_eq!(accepted.len(), 3);
    assert_eq!(cursor.backfill_start_ms(), Some(1_000));
    assert!(
        cursor
            .accept_batch(vec![trade("BTC-X-80000-C", 11, 1_100)])
            .is_empty()
    );
    assert_eq!(
        cursor
            .accept_batch(vec![trade("BTC-X-80000-C", 12, 1_200)])
            .len(),
        1
    );
}
