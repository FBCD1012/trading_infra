use trading_infra::binance_options_ws::{
    OPTIONS_STREAM_IDLE_TIMEOUT, OptionStreamEvent, build_options_combined_url,
    build_options_raw_url, parse_options_stream_message,
};

#[test]
fn idle_timeout_allows_a_quiet_options_market_until_the_documented_ping() {
    assert!(OPTIONS_STREAM_IDLE_TIMEOUT >= std::time::Duration::from_secs(240));
}

#[test]
fn builds_raw_btc_options_trade_stream_url() {
    let url = build_options_raw_url("wss://fstream.binance.com", "btcusdt@optionTrade").unwrap();
    assert_eq!(
        url,
        "wss://fstream.binance.com/public/ws/btcusdt@optionTrade"
    );
}

#[test]
fn builds_one_combined_connection_for_btc_market_streams() {
    let url = build_options_combined_url(
        "wss://fstream.binance.com",
        &["btcusdt@optionTrade", "BTCUSDT@ticker"],
    )
    .unwrap();
    assert_eq!(
        url,
        "wss://fstream.binance.com/public/stream?streams=btcusdt@optionTrade/btcusdt@ticker"
    );
}

#[test]
fn decodes_btc_option_trade_without_losing_exchange_ids() {
    let event = parse_options_stream_message(
        r#"{"e":"trade","E":1762856064204,"T":1762856064203,
        "s":"BTC-251123-126000-C","t":4,"p":"1300.000","q":"0.1000",
        "X":"MARKET","S":"BUY","m":false}"#,
    )
    .unwrap();

    let OptionStreamEvent::Trade(trade) = event else {
        panic!("expected trade")
    };
    assert_eq!(trade.trade_id, 4);
    assert_eq!(trade.symbol, "BTC-251123-126000-C");
    assert_eq!(trade.quantity, 0.1);
    assert_eq!(trade.trade_time_ms, 1762856064203);
    assert_eq!(trade.trade_type.as_deref(), Some("MARKET"));
    assert_eq!(trade.direction.as_deref(), Some("BUY"));
    assert_eq!(trade.buyer_is_maker, Some(false));
}

#[test]
fn decodes_ticker_and_turns_zero_quotes_into_missing_values() {
    let event = parse_options_stream_message(
        r#"{"e":"24hrTicker","E":1657706425200,"s":"BTC-220930-18000-C",
        "c":"0.0200","Q":"0.0200","v":"0.016","A":"0.016",
        "b":"0","a":"0.0210","n":1}"#,
    )
    .unwrap();

    let OptionStreamEvent::Ticker(ticker) = event else {
        panic!("expected ticker")
    };
    assert_eq!(ticker.bid_price, None);
    assert_eq!(ticker.ask_price, Some(0.021));
    assert_eq!(ticker.trade_count, Some(1));
}

#[test]
fn rejects_non_btc_payloads() {
    let error = parse_options_stream_message(
        r#"{"e":"trade","E":1,"s":"ETH-200630-9000-P","t":1,
        "p":"1","q":"1","T":1}"#,
    )
    .unwrap_err();
    assert!(error.to_string().contains("non-BTC"));
}
