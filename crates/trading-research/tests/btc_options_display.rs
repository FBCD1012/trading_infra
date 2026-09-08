use trading_research::btc_options::{
    analysis::{
        BtcOptionsPortraitV1, NearSpotExpiryChainV1, NearSpotOptionQuoteV1, NearSpotStrikeRowV1,
    },
    display::{OptionsDashboardHealthV1, render_deribit_near_spot_dashboard},
};

fn option(symbol: &str, bid: f64, ask: f64, iv: f64, oi: f64) -> NearSpotOptionQuoteV1 {
    NearSpotOptionQuoteV1 {
        symbol: symbol.into(),
        bid_price: Some(bid),
        ask_price: Some(ask),
        bid_iv: Some(iv - 0.01),
        ask_iv: Some(iv + 0.01),
        mark_price: Some((bid + ask) / 2.0),
        mark_iv: Some(iv),
        open_interest: Some(oi),
        volume: Some(12.0),
    }
}

#[test]
fn deribit_dashboard_separates_24h_aggregate_and_two_near_spot_expiries() {
    let mut portrait = BtcOptionsPortraitV1::empty(10_000);
    portrait.underlying_price = Some(79_400.0);
    portrait.atm_iv = Some(0.25);
    portrait.nearest_expiry_ms = Some(20_000);
    portrait.put_call_open_interest_ratio = Some(0.8);
    portrait.put_call_volume_ratio = Some(1.3);
    let chains = vec![
        NearSpotExpiryChainV1 {
            observed_at_ms: 10_000,
            expiry_ms: 20_000,
            spot: 79_400.0,
            atm_strike: 79_000.0,
            rows: vec![
                NearSpotStrikeRowV1 {
                    strike: 78_500.0,
                    is_atm: false,
                    call: Some(option("BTC-A-78500-C", 500.0, 510.0, 0.25, 20.0)),
                    put: Some(option("BTC-A-78500-P", 100.0, 110.0, 0.27, 30.0)),
                },
                NearSpotStrikeRowV1 {
                    strike: 79_000.0,
                    is_atm: true,
                    call: Some(option("BTC-A-79000-C", 300.0, 310.0, 0.24, 40.0)),
                    put: Some(option("BTC-A-79000-P", 200.0, 210.0, 0.26, 50.0)),
                },
            ],
        },
        NearSpotExpiryChainV1 {
            observed_at_ms: 10_000,
            expiry_ms: 30_000,
            spot: 79_400.0,
            atm_strike: 79_000.0,
            rows: vec![],
        },
    ];

    let rendered = render_deribit_near_spot_dashboard(
        &portrait,
        &chains,
        OptionsDashboardHealthV1 {
            rest: "正常",
            websocket: "监听中",
            persistence: "正常",
            ignored_historical_blocks: 0,
        },
    );

    assert!(rendered.contains("[24小时总览]"));
    assert!(rendered.contains("[最近到期]"));
    assert!(rendered.contains("[未来10分钟概率区间]"));
    assert!(rendered.contains("P80="));
    assert!(rendered.contains("P95="));
    assert!(rendered.contains("[最近到期近价链]"));
    assert!(rendered.contains("[次近到期近价链]"));
    assert!(rendered.contains("行权价 | CALL 买/卖 IV 标记 OI | PUT 买/卖 IV 标记 OI"));
    assert!(rendered.contains("ATM 79000"));
    assert!(rendered.contains("78500"));
    assert!(rendered.contains("25.0%"));
    assert!(rendered.contains("30"));
    assert!(!rendered.contains("做多"));
}
