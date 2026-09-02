use trading_infra::binance_options_ws::{
    OptionStreamEvent, build_options_combined_url, parse_options_stream_message,
};

#[test]
fn builds_one_combined_connection_for_btc_market_streams() {
    let url = build_options_combined_url(
        "wss://nbstream.binance.com/eoptions",
        &["BTC@trade", "BTC@ticker"],
    )
    .unwrap();
    assert_eq!(
        url,
        "wss://nbstream.binance.com/eoptions/stream?streams=btc@trade/btc@ticker"
    );
}

#[test]
fn decodes_btc_option_trade_without_losing_exchange_ids() {
    let event = parse_options_stream_message(
        r#"{"stream":"btc@trade","data":{"e":"trade","E":1591677941092,
        "s":"BTC-200630-9000-P","t":17,"p":"1000","q":"-0.1",
        "b":4611875134427365377,"a":4611875134427365376,"T":1591677941091,"S":"-1"}}"#,
    )
    .unwrap();

    let OptionStreamEvent::Trade(trade) = event else {
        panic!("expected trade")
    };
    assert_eq!(trade.trade_id, 17);
    assert_eq!(trade.symbol, "BTC-200630-9000-P");
    assert_eq!(trade.quantity, -0.1);
    assert_eq!(trade.trade_time_ms, 1591677941091);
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
