use trading_infra::{
    deribit_options_rest::{
        DeribitOptionInstrumentWire, DeribitOptionSummaryWire, DeribitOptionTradeWire,
    },
    deribit_options_ws::DeribitOptionTickerWire,
};
use trading_research::btc_options::{
    LargeTradeSourceV1, OptionTypeV1, collector::BtcOptionsCollectorV1,
};

fn collector() -> BtcOptionsCollectorV1 {
    let mut collector = BtcOptionsCollectorV1::new(5_000);
    collector
        .replace_deribit_catalogue(
            1_000,
            vec![DeribitOptionInstrumentWire {
                instrument_name: "BTC-8SEP26-80000-C".into(),
                expiration_timestamp: 100_000,
                strike: 80_000.0,
                option_type: "call".into(),
            }],
        )
        .unwrap();
    collector
}

#[test]
fn deribit_catalogue_and_summary_feed_existing_structure_engine() {
    let mut collector = collector();
    collector
        .merge_deribit_summaries(vec![DeribitOptionSummaryWire {
            exchange_time_ms: 1_100,
            received_time_ms: 1_120,
            instrument_name: "BTC-8SEP26-80000-C".into(),
            underlying_price: Some(80_100.0),
            mark_price: Some(0.01),
            bid_price: Some(0.009),
            ask_price: Some(0.011),
            mark_iv: Some(0.42),
            delta: Some(0.51),
            gamma: Some(0.0001),
            theta: Some(-1.0),
            vega: Some(2.0),
            open_interest: Some(17.0),
            volume: Some(3.0),
        }])
        .unwrap();
    let portrait = collector.portrait(1_200).unwrap();
    assert_eq!(collector.contracts()[0].option_type, OptionTypeV1::Call);
    assert_eq!(portrait.usable_contracts, 1);
    assert_eq!(portrait.atm_iv, Some(0.42));
    assert_eq!(portrait.strike_liquidity[0].call_open_interest, 17.0);
}

#[test]
fn deribit_ticker_updates_receive_clock_and_preserves_missing_values() {
    let mut collector = collector();
    collector
        .merge_deribit_ticker(DeribitOptionTickerWire {
            exchange_time_ms: 1_100,
            received_time_ms: 1_140,
            instrument_name: "BTC-8SEP26-80000-C".into(),
            bid_price: Some(0.009),
            bid_quantity: Some(2.0),
            ask_price: Some(0.011),
            ask_quantity: Some(3.0),
            underlying_price: Some(80_000.0),
            mark_price: Some(0.01),
            mark_iv: None,
            open_interest: None,
            volume: None,
            delta: None,
            gamma: None,
            theta: None,
            vega: None,
        })
        .unwrap();
    let quote = &collector.quotes()[0];
    assert_eq!(quote.event_time_ms, 1_100);
    assert_eq!(quote.received_time_ms, 1_140);
    assert_eq!(quote.bid_quantity, Some(2.0));
    assert_eq!(quote.open_interest, None);
}

#[test]
fn deribit_trade_uses_aggressor_side_and_usd_premium() {
    let mut collector = collector();
    collector
        .merge_deribit_summaries(vec![DeribitOptionSummaryWire {
            exchange_time_ms: 1_100,
            received_time_ms: 1_120,
            instrument_name: "BTC-8SEP26-80000-C".into(),
            underlying_price: Some(79_900.0),
            mark_price: Some(0.01),
            bid_price: None,
            ask_price: None,
            mark_iv: None,
            delta: Some(0.5),
            gamma: None,
            theta: None,
            vega: None,
            open_interest: None,
            volume: None,
        }])
        .unwrap();
    let input = collector
        .normalize_deribit_trade(DeribitOptionTradeWire {
            trade_seq: 77,
            trade_id: "BTC-abc".into(),
            timestamp_ms: 1_150,
            received_time_ms: 1_180,
            instrument_name: "BTC-8SEP26-80000-C".into(),
            direction: "buy".into(),
            price: 0.01,
            amount: 2.5,
            index_price: Some(80_000.0),
            mark_price: Some(0.009),
            iv: Some(40.0),
            block_trade_id: Some("block-9".into()),
        })
        .unwrap();
    assert_eq!(input.source, LargeTradeSourceV1::OfficialBlock);
    assert_eq!(input.exchange_id, 77);
    assert_eq!(input.side, Some(1));
    assert_eq!(input.signed_quantity, 2.5);
    assert_eq!(input.underlying_price, Some(80_000.0));
    assert_eq!(input.premium_notional, 2_000.0);
    assert_eq!(input.delta, Some(0.5));
}

#[test]
fn unknown_deribit_contract_is_not_silently_accepted() {
    let collector = collector();
    let error = collector
        .normalize_deribit_trade(DeribitOptionTradeWire {
            trade_seq: 1,
            trade_id: "unknown".into(),
            timestamp_ms: 1_100,
            received_time_ms: 1_110,
            instrument_name: "BTC-8SEP26-90000-P".into(),
            direction: "sell".into(),
            price: 0.01,
            amount: 1.0,
            index_price: Some(80_000.0),
            mark_price: None,
            iv: None,
            block_trade_id: None,
        })
        .unwrap_err();
    assert!(error.to_string().contains("unknown BTC option contract"));
}
