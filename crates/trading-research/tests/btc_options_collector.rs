use trading_infra::binance_options_rest::{
    OptionBlockTradeWire, OptionContractWire, OptionMarkWire, OptionTickerWire, OptionsExchangeInfo,
};
use trading_infra::binance_options_ws::OptionTradeWire;
use trading_research::btc_options::analysis::{BtcOptionsPortraitV1, StrikeLiquidityNodeV1};
use trading_research::btc_options::{
    BtcOptionLargeTradeWindowV1, LargeTradeSourceV1,
    collector::BtcOptionsCollectorV1,
    display::{
        OptionsDashboardHealthV1, render_current_structure_dashboard, render_dashboard_frame,
        render_large_trade_window, render_options_portrait,
    },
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

#[test]
fn normalizes_public_and_block_trades_with_latest_causal_contract_context() {
    let mut collector = BtcOptionsCollectorV1::new(5_000);
    collector
        .replace_catalogue(OptionsExchangeInfo {
            exchange_time_ms: 9_000,
            contracts: vec![OptionContractWire {
                symbol: "BTC-260925-80000-C".into(),
                expiry_time_ms: 1_800_000_000_000,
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
            symbol: "BTC-260925-80000-C".into(),
            mark_price: Some(1_000.0),
            bid_iv: None,
            ask_iv: None,
            mark_iv: Some(0.5),
            delta: Some(0.5),
            gamma: None,
            theta: None,
            vega: None,
            risk_free_interest: None,
        }])
        .unwrap();
    collector
        .merge_tickers(vec![OptionTickerWire {
            observed_at_ms: 9_901,
            symbol: "BTC-260925-80000-C".into(),
            bid_price: Some(999.0),
            ask_price: Some(1_001.0),
            last_price: Some(1_000.0),
            last_quantity: Some(2.0),
            volume: Some(2.0),
            quote_amount: Some(2_000.0),
            trade_count: Some(1),
            underlying_price: Some(80_000.0),
        }])
        .unwrap();

    let public = collector
        .normalize_public_trade(
            OptionTradeWire {
                event_time_ms: 10_000,
                trade_time_ms: 9_995,
                symbol: "BTC-260925-80000-C".into(),
                trade_id: 7,
                price: 1_000.0,
                quantity: -2.0,
                buy_order_id: Some(1),
                sell_order_id: Some(2),
                trade_type: Some("MARKET".into()),
                direction: Some("SELL".into()),
                buyer_is_maker: Some(true),
            },
            10_010,
        )
        .unwrap();
    assert_eq!(public.source, LargeTradeSourceV1::PublicTrade);
    assert_eq!(public.premium_notional, 2_000.0);
    assert_eq!(public.side, Some(-1));
    assert_eq!(public.delta, Some(0.5));

    let stream_block = collector
        .normalize_public_trade(
            OptionTradeWire {
                event_time_ms: 10_001,
                trade_time_ms: 9_996,
                symbol: "BTC-260925-80000-C".into(),
                trade_id: 8,
                price: 1_100.0,
                quantity: 3.0,
                buy_order_id: None,
                sell_order_id: None,
                trade_type: Some("BLOCK".into()),
                direction: Some("BUY".into()),
                buyer_is_maker: Some(false),
            },
            10_011,
        )
        .unwrap();
    assert_eq!(stream_block.source, LargeTradeSourceV1::OfficialBlock);

    let block = collector
        .normalize_block_trade(OptionBlockTradeWire {
            id: 99,
            trade_id: 8,
            symbol: "BTC-260925-80000-C".into(),
            price: 1_100.0,
            quantity: 3.0,
            quote_quantity: 3_300.0,
            side: 1,
            trade_time_ms: 9_996,
            received_time_ms: 10_020,
        })
        .unwrap();
    assert_eq!(block.source, LargeTradeSourceV1::OfficialBlock);
    assert_eq!(block.exchange_id, 99);
    assert_eq!(block.premium_notional, 3_300.0);
}

#[test]
fn block_batch_keeps_known_contracts_and_summarizes_unknown_expired_contracts() {
    let mut collector = BtcOptionsCollectorV1::new(5_000);
    collector
        .replace_catalogue(OptionsExchangeInfo {
            exchange_time_ms: 9_000,
            contracts: vec![OptionContractWire {
                symbol: "BTC-260925-80000-C".into(),
                expiry_time_ms: 1_800_000_000_000,
                strike_price: 80_000.0,
                option_side: "CALL".into(),
                underlying: "BTCUSDT".into(),
                quote_asset: "USDT".into(),
                contract_type: None,
                underlying_type: None,
            }],
        })
        .unwrap();
    let row = |symbol: &str, id: u64| OptionBlockTradeWire {
        id,
        trade_id: id,
        symbol: symbol.into(),
        price: 1.0,
        quantity: 1.0,
        quote_quantity: 1.0,
        side: 1,
        trade_time_ms: 9_500,
        received_time_ms: 10_000,
    };

    let batch = collector.normalize_block_trade_batch(vec![
        row("BTC-260903-77750-P", 1),
        row("BTC-260904-79500-C", 2),
        row("BTC-260925-80000-C", 3),
    ]);
    assert_eq!(batch.trades.len(), 1);
    assert_eq!(batch.trades[0].symbol, "BTC-260925-80000-C");
    assert_eq!(batch.ignored_unknown_contracts, 2);
}

#[test]
fn renders_large_trade_counts_without_emitting_a_trade_instruction() {
    let summary = BtcOptionLargeTradeWindowV1 {
        schema_version: "btc_option_large_trade_window.v1".into(),
        window_start_ms: 600_000,
        window_end_ms: 1_200_000,
        raw_trade_count: 21,
        unresolved_trade_count: 4,
        official_block_count: 3,
        empirical_large_count: 7,
        call_buy_count: 4,
        call_sell_count: 2,
        put_buy_count: 3,
        put_sell_count: 1,
        unresolved_side_count: 0,
        large_premium_notional_usdt: 1_280_000.0,
        signed_delta_notional_usdt: Some(420_000.0),
        missing_delta_count: 1,
    };
    let text = render_large_trade_window(&summary);
    assert!(text.contains("官方Block=3"));
    assert!(text.contains("普通大单=7"));
    assert!(text.contains("CALL买/卖=4/2"));
    assert!(text.contains("PUT买/卖=3/1"));
    assert!(text.contains("Delta名义=+420000"));
    for forbidden in ["做多", "做空", "建议买", "建议卖"] {
        assert!(!text.contains(forbidden));
    }
}

#[test]
fn current_structure_dashboard_is_fixed_height_bounded_and_has_no_ten_minute_output() {
    let mut portrait = BtcOptionsPortraitV1::empty(10_000);
    portrait.underlying_price = Some(80_200.0);
    portrait.usable_contracts = 48;
    portrait.put_call_open_interest_ratio = Some(1.4);
    portrait.put_call_volume_ratio = Some(1.5);
    portrait.skew_25d_vol_points = Some(3.0);
    portrait.strike_liquidity = vec![StrikeLiquidityNodeV1 {
        strike: 80_000.0,
        call_open_interest: 140.0,
        put_open_interest: 180.0,
        call_volume: 10.0,
        put_volume: 15.0,
        gamma_open_interest: 0.66,
    }];
    let dashboard = render_current_structure_dashboard(
        &portrait,
        OptionsDashboardHealthV1 {
            rest: "正常",
            websocket: "正常",
            persistence: "正常",
            ignored_historical_blocks: 8,
        },
    );
    let lines = dashboard.lines().collect::<Vec<_>>();
    assert_eq!(lines.len(), 6, "unexpected dashboard: {dashboard}");
    assert!(lines.iter().all(|line| line.chars().count() <= 100));
    assert!(dashboard.contains("[BTC期权结构] 时间=1970-01-01 08:00:10 北京时间"));
    assert!(dashboard.contains("OI聚集"));
    assert!(dashboard.contains("总量=320"));
    assert!(dashboard.contains("Call=140"));
    assert!(dashboard.contains("Put=180"));
    assert!(dashboard.contains("Gamma聚集"));
    assert!(dashboard.contains("结构结论] 偏看跌"));
    assert!(dashboard.contains("过期Block忽略=8"));
    assert!(!dashboard.contains("10分钟"));
    assert!(!dashboard.contains("官方Block="));
}

#[test]
fn source_aware_dashboard_identifies_deribit_without_a_trade_instruction() {
    let dashboard =
        trading_research::btc_options::display::render_current_structure_dashboard_with_source(
            &BtcOptionsPortraitV1::empty(10_000),
            OptionsDashboardHealthV1 {
                rest: "正常",
                websocket: "监听中",
                persistence: "正常",
                ignored_historical_blocks: 0,
            },
            "Deribit",
        );
    assert!(dashboard.contains("来源=Deribit"));
    assert!(!dashboard.contains("做多"));
    assert!(!dashboard.contains("做空"));
}

#[test]
fn dashboard_frame_uses_cursor_redraw_only_for_an_interactive_terminal() {
    let dashboard = "a\nb\nc\nd\ne\nf";
    let first = render_dashboard_frame(dashboard, true, false);
    assert!(!first.contains("\x1b[6A"));
    let update = render_dashboard_frame(dashboard, true, true);
    assert!(update.starts_with("\x1b[6A"));
    assert_eq!(update.matches("\x1b[2K").count(), 6);
    let redirected = render_dashboard_frame(dashboard, false, true);
    assert!(!redirected.contains('\x1b'));
    assert_eq!(redirected, "a\nb\nc\nd\ne\nf\n");
}

#[test]
fn launcher_exposes_large_trade_controls_and_stays_single_purpose() {
    let script = include_str!("../../../scripts/start_btc_options_research.sh");
    assert!(script.contains("btc_options_research_v3"));
    for required in [
        "--market-refresh-sec",
        "--large-trade-min-notional-usdt",
        "--large-trade-quantile",
        "--block-trade-interval-sec",
    ] {
        assert!(
            script.contains(required),
            "missing launcher option {required}"
        );
    }
    for unrelated in [
        "start_ten_minute_joint",
        "start_ten_minute_path",
        "start_liquidity",
    ] {
        assert!(
            !script.contains(unrelated),
            "launcher starts unrelated service"
        );
    }
}

#[test]
fn live_binary_uses_current_dashboard_and_aggregates_historical_block_noise() {
    let source = include_str!("../src/bin/btc_options_research.rs");
    assert!(source.contains("render_current_structure_dashboard"));
    assert!(source.contains("render_dashboard_frame"));
    assert!(source.contains("ignored_historical_blocks"));
    assert!(!source.contains("[忽略] BTC期权Block无法归一化"));
    assert!(!source.contains("[大单窗口结算]"));
    assert!(!source.contains("render_options_live_line"));
}
