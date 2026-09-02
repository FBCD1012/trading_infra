use trading_research::btc_options::{
    BTC_OPTIONS_QUOTE_SCHEMA_V1, BtcOptionContractV1, BtcOptionQuoteV1, OptionTypeV1,
};

fn contract(underlying: &str) -> BtcOptionContractV1 {
    BtcOptionContractV1 {
        schema_version: "btc_option_contract.v1".into(),
        symbol: "BTC-260925-80000-C".into(),
        underlying: underlying.into(),
        expiry_ms: 1_790_294_400_000,
        strike: 80_000.0,
        option_type: OptionTypeV1::Call,
        status: "TRADING".into(),
    }
}

#[test]
fn accepts_only_valid_btc_option_contracts() {
    let call = contract("BTCUSDT");
    assert_eq!(call.option_type, OptionTypeV1::Call);
    assert!(call.validate().is_ok());

    let mut non_btc = call;
    non_btc.underlying = "ETHUSDT".into();
    assert!(non_btc.validate().is_err());
}

#[test]
fn quote_round_trip_preserves_missing_exchange_analytics() {
    let quote = BtcOptionQuoteV1 {
        schema_version: BTC_OPTIONS_QUOTE_SCHEMA_V1.into(),
        symbol: "BTC-260925-80000-C".into(),
        event_time_ms: 1_788_300_000_000,
        received_time_ms: 1_788_300_000_025,
        underlying_price: Some(79_950.0),
        mark_price: Some(1_234.5),
        bid_price: Some(1_230.0),
        bid_quantity: Some(2.0),
        ask_price: Some(1_240.0),
        ask_quantity: Some(3.0),
        mark_iv: Some(0.462),
        bid_iv: None,
        ask_iv: None,
        delta: None,
        gamma: None,
        theta: None,
        vega: None,
        open_interest: None,
        volume: None,
    };
    quote.validate().unwrap();
    let json = serde_json::to_string(&quote).unwrap();
    let decoded: BtcOptionQuoteV1 = serde_json::from_str(&json).unwrap();
    assert_eq!(decoded, quote);
    assert_eq!(decoded.delta, None);
    assert_eq!(decoded.open_interest, None);
}

#[test]
fn rejects_crossed_or_non_finite_quotes() {
    let mut quote = BtcOptionQuoteV1 {
        schema_version: BTC_OPTIONS_QUOTE_SCHEMA_V1.into(),
        symbol: "BTC-260925-80000-P".into(),
        event_time_ms: 100,
        received_time_ms: 120,
        underlying_price: Some(80_000.0),
        mark_price: None,
        bid_price: Some(15.0),
        bid_quantity: Some(1.0),
        ask_price: Some(14.0),
        ask_quantity: Some(1.0),
        mark_iv: None,
        bid_iv: None,
        ask_iv: None,
        delta: None,
        gamma: None,
        theta: None,
        vega: None,
        open_interest: None,
        volume: None,
    };
    assert!(quote.validate().is_err());
    quote.ask_price = Some(16.0);
    quote.gamma = Some(f64::NAN);
    assert!(quote.validate().is_err());
}
