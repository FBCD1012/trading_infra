use trading_infra::binance_options_rest::{
    OptionContractWire, OptionMarkWire, OptionTickerWire, OptionsExchangeInfo,
};
use trading_research::btc_options::{
    collector::BtcOptionsCollectorV1, display::render_options_portrait,
};

#[test]
fn requires_catalogue_then_merges_quotes_by_symbol() {
    let mut collector = BtcOptionsCollectorV1::new(5_000);
    assert!(collector.portrait(10_000).is_err());
    collector
        .replace_catalogue(OptionsExchangeInfo {
            exchange_time_ms: 9_000,
            contracts: vec![OptionContractWire {
                symbol: "BTC-X-C".into(),
                expiry_time_ms: 20_000,
                strike_price: 80_000.0,
                option_side: "CALL".into(),
                underlying: "BTCUSDT".into(),
                quote_asset: "USDT".into(),
                contract_type: None,
                underlying_type: None,
            }],
        })
        .unwrap();
    collector
        .merge_marks(vec![OptionMarkWire {
            observed_at_ms: 9_900,
            symbol: "BTC-X-C".into(),
            mark_price: Some(100.0),
            bid_iv: Some(0.49),
            ask_iv: Some(0.51),
            mark_iv: Some(0.50),
            delta: Some(0.5),
            gamma: Some(0.001),
            theta: None,
            vega: None,
            risk_free_interest: None,
        }])
        .unwrap();
    collector
        .merge_tickers(vec![OptionTickerWire {
            observed_at_ms: 9_901,
            symbol: "BTC-X-C".into(),
            bid_price: Some(99.0),
            ask_price: Some(101.0),
            last_price: Some(100.0),
            last_quantity: Some(1.0),
            volume: Some(3.0),
            quote_amount: Some(300.0),
            trade_count: Some(2),
            underlying_price: Some(80_100.0),
        }])
        .unwrap();
    let portrait = collector.portrait(10_000).unwrap();
    assert_eq!(portrait.usable_contracts, 1);
    assert_eq!(portrait.atm_iv, Some(0.5));
}

#[test]
fn renderer_is_research_only_and_contains_no_directional_instruction() {
    let text = render_options_portrait(
        &trading_research::btc_options::analysis::BtcOptionsPortraitV1::empty(10_000),
    );
    assert!(text.contains("RESEARCH ONLY · NO TRADE"));
    for forbidden in ["BUY", "SELL", "做多", "做空"] {
        assert!(!text.contains(forbidden));
    }
}
