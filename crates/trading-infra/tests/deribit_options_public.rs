use serde_json::Value;
use trading_infra::{
    deribit_options_rest::{parse_book_summaries, parse_instruments, parse_trade_history},
    deribit_options_ws::{
        DeribitOptionStreamEvent, build_public_subscription, parse_subscription_message,
    },
};

#[test]
fn instruments_are_btc_options_and_bounded_to_next_24_hours() {
    let now_ms = 1_000_000;
    let body = r#"{"jsonrpc":"2.0","result":[
      {"instrument_name":"BTC-8SEP26-80000-C","kind":"option","base_currency":"BTC","quote_currency":"BTC","expiration_timestamp":87400000,"strike":80000.0,"option_type":"call","is_active":true},
      {"instrument_name":"BTC-9SEP26-80000-P","kind":"option","base_currency":"BTC","quote_currency":"BTC","expiration_timestamp":87400001,"strike":80000.0,"option_type":"put","is_active":true},
      {"instrument_name":"ETH-8SEP26-4000-C","kind":"option","base_currency":"ETH","quote_currency":"ETH","expiration_timestamp":2000000,"strike":4000.0,"option_type":"call","is_active":true},
      {"instrument_name":"BTC-X","kind":"future","base_currency":"BTC","quote_currency":"USD","expiration_timestamp":2000000,"strike":0.0,"option_type":"call","is_active":true}
    ]}"#;
    let rows = parse_instruments(body, now_ms, 86_400_000).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].instrument_name, "BTC-8SEP26-80000-C");
    assert_eq!(rows[0].option_type, "call");
}

#[test]
fn book_summary_preserves_exchange_and_receive_clocks_and_missingness() {
    let body = r#"{"jsonrpc":"2.0","result":[{
      "creation_timestamp":1234,"instrument_name":"BTC-8SEP26-80000-C",
      "underlying_price":80100.0,"mark_price":0.012,"bid_price":0.011,
      "ask_price":0.013,"mark_iv":42.5,"open_interest":17.0,"volume":3.0,
      "greeks":{"delta":0.51,"gamma":0.00012,"theta":-12.0,"vega":21.0}
    },{
      "creation_timestamp":1235,"instrument_name":"BTC-8SEP26-79000-P",
      "underlying_price":80100.0,"mark_price":0.008,"open_interest":0.0
    }]}"#;
    let rows = parse_book_summaries(body, 1300).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].exchange_time_ms, 1234);
    assert_eq!(rows[0].received_time_ms, 1300);
    assert_eq!(rows[0].open_interest, Some(17.0));
    assert_eq!(rows[0].gamma, Some(0.00012));
    assert_eq!(rows[0].mark_iv, Some(0.425));
    assert_eq!(rows[1].bid_price, None);
    assert_eq!(rows[1].gamma, None);
}

#[test]
fn historical_trade_parser_keeps_aggressor_and_block_identity() {
    let body = r#"{"jsonrpc":"2.0","result":{"has_more":false,"trades":[{
      "trade_seq":77,"trade_id":"BTC-abc","timestamp":1234,
      "instrument_name":"BTC-8SEP26-80000-C","direction":"buy",
      "price":0.01,"amount":2.5,"index_price":80000.0,"mark_price":0.009,
      "iv":40.0,"block_trade_id":"block-9"
    }]}}"#;
    let page = parse_trade_history(body, 1300).unwrap();
    assert!(!page.has_more);
    assert_eq!(page.trades[0].trade_seq, 77);
    assert_eq!(page.trades[0].direction, "buy");
    assert_eq!(page.trades[0].iv, Some(0.4));
    assert_eq!(page.trades[0].block_trade_id.as_deref(), Some("block-9"));
}

#[test]
fn websocket_subscription_and_notifications_are_strict_and_source_specific() {
    let request = build_public_subscription(
        7,
        &[
            "trades.option.BTC.100ms".into(),
            "ticker.BTC-8SEP26-80000-C.100ms".into(),
            "deribit_price_index.btc_usd".into(),
        ],
    )
    .unwrap();
    let json: Value = serde_json::from_str(&request).unwrap();
    assert_eq!(json["method"], "public/subscribe");
    assert_eq!(json["params"]["channels"].as_array().unwrap().len(), 3);

    let ticker = r#"{"jsonrpc":"2.0","method":"subscription","params":{"channel":"ticker.BTC-8SEP26-80000-C.100ms","data":{"timestamp":1234,"instrument_name":"BTC-8SEP26-80000-C","best_bid_price":0.01,"best_bid_amount":2.0,"best_ask_price":0.011,"best_ask_amount":3.0,"underlying_price":80000.0,"mark_price":0.0105,"mark_iv":40.0,"open_interest":10.0,"greeks":{"delta":0.5,"gamma":0.0001,"theta":-1.0,"vega":2.0},"stats":{"volume":5.0}}}}"#;
    let event = parse_subscription_message(ticker, 1300).unwrap().unwrap();
    let DeribitOptionStreamEvent::Ticker(row) = event else {
        panic!("ticker expected")
    };
    assert_eq!(row.received_time_ms, 1300);
    assert_eq!(row.bid_quantity, Some(2.0));
    assert_eq!(row.mark_iv, Some(0.4));

    let index = r#"{"jsonrpc":"2.0","method":"subscription","params":{"channel":"deribit_price_index.btc_usd","data":{"timestamp":1235,"price":80001.0,"index_name":"btc_usd"}}}"#;
    assert!(matches!(
        parse_subscription_message(index, 1301).unwrap(),
        Some(DeribitOptionStreamEvent::Index(_))
    ));
}

#[test]
fn rejects_non_finite_or_negative_market_values() {
    let negative = r#"{"jsonrpc":"2.0","result":[{"creation_timestamp":1234,"instrument_name":"BTC-8SEP26-80000-C","mark_price":-1.0}]}"#;
    assert!(parse_book_summaries(negative, 1300).is_err());
    assert!(build_public_subscription(1, &[]).is_err());
}
