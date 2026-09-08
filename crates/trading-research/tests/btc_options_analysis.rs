use trading_research::btc_options::{
    BtcOptionContractV1, BtcOptionQuoteV1, OptionTypeV1,
    analysis::{
        OptionsPortraitPolicyV1, OptionsStructureConclusionV1, build_options_portrait,
        derive_current_options_structure, derive_near_spot_chains,
    },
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

#[test]
fn near_spot_chains_keep_the_two_nearest_expiries_and_real_strike_ladder() {
    let mut contracts = Vec::new();
    let mut quotes = Vec::new();
    for (expiry, tag) in [(20_000, "A"), (30_000, "B")] {
        for strike in [78_000.0, 79_000.0, 80_000.0, 81_000.0, 82_000.0] {
            for option_type in [OptionTypeV1::Call, OptionTypeV1::Put] {
                let side = match option_type {
                    OptionTypeV1::Call => "C",
                    OptionTypeV1::Put => "P",
                };
                let symbol = format!("BTC-{tag}-{strike:.0}-{side}");
                contracts.push(contract(&symbol, expiry, strike, option_type));
                let mut row = quote(&symbol, 0.5, 0.5, 0.001, strike / 1_000.0, 1.0);
                row.underlying_price = Some(79_400.0);
                if option_type == OptionTypeV1::Put {
                    row.bid_price = Some(strike / 10_000.0);
                    row.ask_price = Some(strike / 9_000.0);
                }
                quotes.push(row);
            }
        }
    }

    let chains = derive_near_spot_chains(
        &contracts,
        &quotes,
        10_000,
        OptionsPortraitPolicyV1::default(),
        2,
        2,
    )
    .unwrap();

    assert_eq!(chains.len(), 2);
    assert_eq!(chains[0].expiry_ms, 20_000);
    assert_eq!(chains[1].expiry_ms, 30_000);
    assert_eq!(chains[0].spot, 79_400.0);
    assert_eq!(chains[0].atm_strike, 79_000.0);
    assert_eq!(
        chains[0]
            .rows
            .iter()
            .map(|row| row.strike)
            .collect::<Vec<_>>(),
        vec![78_000.0, 79_000.0, 80_000.0, 81_000.0]
    );
    let atm = chains[0].rows.iter().find(|row| row.is_atm).unwrap();
    assert_eq!(atm.call.as_ref().unwrap().bid_price, Some(99.0));
    assert_eq!(atm.put.as_ref().unwrap().bid_price, Some(7.9));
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

#[test]
fn current_structure_preserves_concentration_quantities_and_signed_bps_distance() {
    let (contracts, quotes) = chain();
    let portrait = build_options_portrait(
        &contracts,
        &quotes,
        10_000,
        OptionsPortraitPolicyV1::default(),
    )
    .unwrap();

    let structure = derive_current_options_structure(&portrait);
    let oi = structure.oi_concentration.unwrap();
    assert_eq!(oi.strike, 80_000.0);
    assert_eq!(oi.total_open_interest, 320.0);
    assert_eq!(oi.call_open_interest, 140.0);
    assert_eq!(oi.put_open_interest, 180.0);
    assert!((oi.distance_bps + 24.93765586).abs() < 1e-6);
    let gamma = structure.gamma_concentration.unwrap();
    assert_eq!(gamma.strike, 80_000.0);
    assert!((gamma.gamma_open_interest - 0.66).abs() < 1e-9);
    assert_eq!(structure.conclusion, OptionsStructureConclusionV1::Bearish);
}

#[test]
fn current_structure_conclusion_requires_quorum_and_exposes_conflict() {
    let mut portrait = trading_research::btc_options::analysis::BtcOptionsPortraitV1::empty(10_000);
    portrait.underlying_price = Some(80_000.0);

    portrait.put_call_open_interest_ratio = Some(1.30);
    assert_eq!(
        derive_current_options_structure(&portrait).conclusion,
        OptionsStructureConclusionV1::InsufficientData
    );

    portrait.put_call_volume_ratio = Some(1.25);
    assert_eq!(
        derive_current_options_structure(&portrait).conclusion,
        OptionsStructureConclusionV1::Bearish
    );

    portrait.put_call_volume_ratio = Some(0.70);
    assert_eq!(
        derive_current_options_structure(&portrait).conclusion,
        OptionsStructureConclusionV1::Conflicting
    );

    portrait.put_call_open_interest_ratio = Some(0.75);
    assert_eq!(
        derive_current_options_structure(&portrait).conclusion,
        OptionsStructureConclusionV1::Bullish
    );

    portrait.put_call_open_interest_ratio = Some(1.0);
    portrait.put_call_volume_ratio = Some(1.0);
    portrait.skew_25d_vol_points = Some(0.5);
    assert_eq!(
        derive_current_options_structure(&portrait).conclusion,
        OptionsStructureConclusionV1::Neutral
    );
}
