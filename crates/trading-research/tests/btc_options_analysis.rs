use trading_research::btc_options::{
    BtcOptionContractV1, BtcOptionQuoteV1, OptionTypeV1,
    analysis::{OptionsPortraitPolicyV1, build_options_portrait},
};

fn contract(
    symbol: &str,
    expiry_ms: i64,
    strike: f64,
    option_type: OptionTypeV1,
) -> BtcOptionContractV1 {
    BtcOptionContractV1 {
        schema_version: "btc_option_contract.v1".into(),
        symbol: symbol.into(),
        underlying: "BTCUSDT".into(),
        expiry_ms,
        strike,
        option_type,
        status: "TRADING".into(),
    }
}

fn quote(symbol: &str, delta: f64, iv: f64, gamma: f64, oi: f64, volume: f64) -> BtcOptionQuoteV1 {
    BtcOptionQuoteV1 {
        schema_version: "btc_option_quote.v1".into(),
        symbol: symbol.into(),
        event_time_ms: 9_900,
        received_time_ms: 9_950,
        underlying_price: Some(80_200.0),
        mark_price: Some(100.0),
        bid_price: Some(99.0),
        bid_quantity: Some(1.0),
        ask_price: Some(101.0),
        ask_quantity: Some(1.0),
        mark_iv: Some(iv),
        bid_iv: None,
        ask_iv: None,
        delta: Some(delta),
        gamma: Some(gamma),
        theta: None,
        vega: None,
        open_interest: Some(oi),
        volume: Some(volume),
    }
}

fn chain() -> (Vec<BtcOptionContractV1>, Vec<BtcOptionQuoteV1>) {
    let contracts = vec![
        contract("BTC-A-80000-C", 20_000, 80_000.0, OptionTypeV1::Call),
        contract("BTC-A-80000-P", 20_000, 80_000.0, OptionTypeV1::Put),
        contract("BTC-A-85000-C", 20_000, 85_000.0, OptionTypeV1::Call),
        contract("BTC-A-75000-P", 20_000, 75_000.0, OptionTypeV1::Put),
        contract("BTC-B-80000-C", 30_000, 80_000.0, OptionTypeV1::Call),
        contract("BTC-B-80000-P", 30_000, 80_000.0, OptionTypeV1::Put),
    ];
    let quotes = vec![
        quote("BTC-A-80000-C", 0.52, 0.50, 0.002, 100.0, 10.0),
        quote("BTC-A-80000-P", -0.48, 0.52, 0.003, 120.0, 15.0),
        quote("BTC-A-85000-C", 0.24, 0.49, 0.001, 50.0, 8.0),
        quote("BTC-A-75000-P", -0.26, 0.54, 0.001, 80.0, 12.0),
        quote("BTC-B-80000-C", 0.50, 0.56, 0.001, 40.0, 4.0),
        quote("BTC-B-80000-P", -0.50, 0.58, 0.001, 60.0, 6.0),
    ];
    (contracts, quotes)
}

#[test]
fn derives_deterministic_chain_portrait() {
    let (contracts, quotes) = chain();
    let portrait = build_options_portrait(
        &contracts,
        &quotes,
        10_000,
        OptionsPortraitPolicyV1::default(),
    )
    .unwrap();
    assert_eq!(portrait.nearest_expiry_ms, Some(20_000));
    assert_eq!(portrait.atm_strike, Some(80_000.0));
    assert_eq!(portrait.atm_iv, Some(0.51));
    assert_eq!(portrait.term_structure.len(), 2);
    assert_eq!(portrait.skew_25d_vol_points, Some(5.0));
    assert_eq!(portrait.put_call_open_interest_ratio, Some(260.0 / 190.0));
    assert_eq!(portrait.put_call_volume_ratio, Some(33.0 / 22.0));
    assert_eq!(portrait.gamma_concentration_strike, Some(80_000.0));
    assert_eq!(portrait.usable_contracts, 6);
    let mut rc = contracts.clone();
    let mut rq = quotes.clone();
    rc.reverse();
    rq.reverse();
    assert_eq!(
        portrait,
        build_options_portrait(&rc, &rq, 10_000, OptionsPortraitPolicyV1::default()).unwrap()
    );
}

#[test]
fn excludes_stale_crossed_and_missing_iv_rows() {
    let (contracts, mut quotes) = chain();
    quotes[0].event_time_ms = 1;
    quotes[1].bid_price = Some(102.0);
    quotes[1].ask_price = Some(101.0);
    quotes[2].mark_iv = None;
    let portrait = build_options_portrait(
        &contracts,
        &quotes,
        10_000,
        OptionsPortraitPolicyV1 {
            max_quote_age_ms: 1_000,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(portrait.usable_contracts, 3);
    assert_eq!(portrait.rejected_stale, 1);
    assert_eq!(portrait.rejected_invalid, 1);
    assert_eq!(portrait.rejected_missing_iv, 1);
}
