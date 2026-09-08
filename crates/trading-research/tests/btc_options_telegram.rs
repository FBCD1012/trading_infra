use trading_research::btc_options::{
    BTC_OPTION_LARGE_TRADE_WINDOW_SCHEMA_V1, BTC_OPTION_TRADE_SCHEMA_V1,
    BtcOptionLargeTradeWindowV1, BtcOptionTradeV1, LargeTradeClassV1, LargeTradeReasonV1,
    LargeTradeSourceV1, OptionTypeV1,
    analysis::{BtcOptionsPortraitV1, StrikeLiquidityNodeV1},
    telegram::{
        NotificationOriginV1, TelegramIntentKindV1, TenMinuteTelegramSchedulerV1,
        build_large_trade_intent, build_startup_intent, render_ten_minute_summary,
    },
};

fn large_trade(classification: LargeTradeClassV1) -> BtcOptionTradeV1 {
    BtcOptionTradeV1 {
        schema_version: BTC_OPTION_TRADE_SCHEMA_V1.into(),
        source: match classification {
            LargeTradeClassV1::OfficialBlock => LargeTradeSourceV1::OfficialBlock,
            _ => LargeTradeSourceV1::PublicTrade,
        },
        exchange_id: 7,
        trade_id: 42,
        symbol: "BTC-8SEP26-80000-C".into(),
        trade_time_ms: 1_788_854_400_000,
        event_time_ms: None,
        received_time_ms: 1_788_854_400_100,
        price: 0.0125,
        signed_quantity: 3.0,
        premium_notional_usdt: 3_000.0,
        side: Some(1),
        option_type: OptionTypeV1::Call,
        expiry_ms: 1_788_940_800_000,
        strike: 80_000.0,
        underlying_price: Some(80_100.0),
        delta: Some(0.42),
        classification,
        reason: match classification {
            LargeTradeClassV1::OfficialBlock => LargeTradeReasonV1::OfficialBlockSource,
            _ => LargeTradeReasonV1::MeetsAbsoluteAndQuantileThresholds,
        },
        reference_sample_count: 120,
        reference_quantile_usdt: Some(2_000.0),
    }
}

fn near_chain() -> trading_research::btc_options::analysis::NearSpotExpiryChainV1 {
    use trading_research::btc_options::analysis::{NearSpotOptionQuoteV1, NearSpotStrikeRowV1};
    let quote = |symbol: &str, oi: f64| NearSpotOptionQuoteV1 {
        symbol: symbol.into(),
        bid_price: Some(10.0),
        ask_price: Some(12.0),
        bid_iv: Some(0.25),
        ask_iv: Some(0.27),
        mark_price: Some(11.0),
        mark_iv: Some(0.26),
        open_interest: Some(oi),
        volume: Some(1.0),
    };
    trading_research::btc_options::analysis::NearSpotExpiryChainV1 {
        observed_at_ms: 1_788_855_000_001,
        expiry_ms: 1_788_940_800_000,
        spot: 79_448.0,
        atm_strike: 79_500.0,
        rows: vec![
            NearSpotStrikeRowV1 {
                strike: 79_000.0,
                is_atm: false,
                call: Some(quote("BTC-A-79000-C", 10.0)),
                put: Some(quote("BTC-A-79000-P", 80.0)),
            },
            NearSpotStrikeRowV1 {
                strike: 79_500.0,
                is_atm: true,
                call: Some(quote("BTC-A-79500-C", 100.0)),
                put: Some(quote("BTC-A-79500-P", 20.0)),
            },
            NearSpotStrikeRowV1 {
                strike: 80_000.0,
                is_atm: false,
                call: Some(quote("BTC-A-80000-C", 150.0)),
                put: Some(quote("BTC-A-80000-P", 10.0)),
            },
        ],
    }
}

#[test]
fn startup_intent_confirms_the_collector_and_notification_scope() {
    let intent = build_startup_intent(1_788_854_400_000);

    assert_eq!(intent.id, "deribit:options-startup:1788854400000");
    assert_eq!(intent.kind, TelegramIntentKindV1::Startup);
    assert!(intent.text.contains("BTC期权采集已启动"));
    assert!(intent.text.contains("Deribit"));
    assert!(intent.text.contains("大单即时"));
    assert!(intent.text.contains("趋势每10分钟"));
}

fn window(start: i64) -> BtcOptionLargeTradeWindowV1 {
    BtcOptionLargeTradeWindowV1 {
        schema_version: BTC_OPTION_LARGE_TRADE_WINDOW_SCHEMA_V1.into(),
        window_start_ms: start,
        window_end_ms: start + 600_000,
        raw_trade_count: 9,
        unresolved_trade_count: 0,
        official_block_count: 1,
        empirical_large_count: 2,
        call_buy_count: 2,
        call_sell_count: 0,
        put_buy_count: 0,
        put_sell_count: 1,
        unresolved_side_count: 0,
        large_premium_notional_usdt: 88_000.0,
        signed_delta_notional_usdt: Some(41_000.0),
        missing_delta_count: 0,
    }
}

#[test]
fn official_and_empirical_large_trades_render_distinct_immediate_alerts() {
    let official = build_large_trade_intent(
        "deribit",
        &large_trade(LargeTradeClassV1::OfficialBlock),
        NotificationOriginV1::LiveStream,
    )
    .expect("official block intent");
    let empirical = build_large_trade_intent(
        "deribit",
        &large_trade(LargeTradeClassV1::EmpiricalLarge),
        NotificationOriginV1::LiveStream,
    )
    .expect("empirical intent");

    assert_eq!(official.id, "deribit:trade:42");
    assert_eq!(official.kind, TelegramIntentKindV1::LargeTrade);
    assert!(official.text.contains("官方 Block"));
    assert!(official.text.contains("CALL · 主动买入"));
    assert!(official.text.contains("BTC-8SEP26-80000-C"));
    assert!(empirical.text.contains("普通大单"));
}

#[test]
fn recovery_and_ordinary_trades_do_not_create_alerts() {
    assert!(
        build_large_trade_intent(
            "deribit",
            &large_trade(LargeTradeClassV1::OfficialBlock),
            NotificationOriginV1::Recovery,
        )
        .is_none()
    );
    assert!(
        build_large_trade_intent(
            "deribit",
            &large_trade(LargeTradeClassV1::Ordinary),
            NotificationOriginV1::LiveStream,
        )
        .is_none()
    );
}

#[test]
fn ten_minute_scheduler_emits_each_closed_boundary_once() {
    let start = 1_788_854_400_000;
    let mut scheduler = TenMinuteTelegramSchedulerV1::default();
    let portrait = BtcOptionsPortraitV1::empty(start + 600_001);
    let window = window(start);

    let first = scheduler
        .build_summary(&portrait, &[near_chain()], &window)
        .expect("first closed boundary");
    assert_eq!(
        first.id,
        format!("deribit:options-summary:{}", start + 600_000)
    );
    assert_eq!(first.kind, TelegramIntentKindV1::TenMinuteSummary);
    assert!(
        scheduler
            .build_summary(&portrait, &[near_chain()], &window)
            .is_none()
    );
}

#[test]
fn summary_preserves_missing_structure_values() {
    let start = 1_788_854_400_000;
    let portrait = BtcOptionsPortraitV1::empty(start + 600_001);
    let rendered = render_ten_minute_summary(&portrait, &[], &window(start));

    assert!(rendered.contains("趋势：数据不足"));
    assert!(rendered.contains("倾向：持仓未知 · 近期成交未知"));
    assert!(rendered.contains("上方：N/A"));
    assert!(rendered.contains("下方：N/A"));
    assert!(rendered.contains("大单：3笔 · 订单流偏多 · 权利金=88000 USDT"));
    assert!(!rendered.contains("窗口："));
    assert!(!rendered.contains("来源："));
    assert!(!rendered.contains("可用合约"));
    assert!(rendered.lines().count() <= 7);
}

#[test]
fn summary_translates_ratios_and_lists_heaviest_levels_above_and_below_spot() {
    let start = 1_788_854_400_000;
    let mut portrait = BtcOptionsPortraitV1::empty(start + 600_001);
    portrait.underlying_price = Some(79_448.0);
    portrait.put_call_open_interest_ratio = Some(0.72);
    portrait.put_call_volume_ratio = Some(1.35);
    portrait.strike_liquidity = vec![
        StrikeLiquidityNodeV1 {
            strike: 82_000.0,
            call_open_interest: 0.0,
            put_open_interest: 271.0,
            call_volume: 0.0,
            put_volume: 0.0,
            gamma_open_interest: 0.0,
        },
        StrikeLiquidityNodeV1 {
            strike: 81_000.0,
            call_open_interest: 50.0,
            put_open_interest: 20.0,
            call_volume: 0.0,
            put_volume: 0.0,
            gamma_open_interest: 0.0,
        },
        StrikeLiquidityNodeV1 {
            strike: 78_500.0,
            call_open_interest: 80.0,
            put_open_interest: 30.0,
            call_volume: 0.0,
            put_volume: 0.0,
            gamma_open_interest: 0.0,
        },
    ];

    let rendered = render_ten_minute_summary(&portrait, &[], &window(start));

    assert!(rendered.contains("现价：79448"));
    assert!(rendered.contains("倾向：持仓偏多 · 近期成交偏空"));
    assert!(rendered.contains("上方：2档：82000（C0/P271） · 81000（C50/P20）"));
    assert!(rendered.contains("下方：1档：78500（C80/P30）"));
    assert!(!rendered.contains("P/C OI="));
}

#[test]
fn summary_uses_the_nearest_expiry_atm_and_nearby_levels_when_available() {
    let start = 1_788_854_400_000;
    let mut portrait = BtcOptionsPortraitV1::empty(start + 600_001);
    portrait.underlying_price = Some(79_448.0);
    portrait.atm_iv = Some(0.26);
    portrait.nearest_expiry_ms = Some(1_788_940_800_000);
    portrait.put_call_open_interest_ratio = Some(0.72);
    portrait.put_call_volume_ratio = Some(1.35);

    let rendered = render_ten_minute_summary(&portrait, &[near_chain()], &window(start));

    assert!(rendered.contains("最近到期ATM：79500"));
    assert!(rendered.contains("最近到期："));
    assert!(rendered.contains("10分钟P80="));
    assert!(rendered.contains("P95="));
    assert!(rendered.contains("上方：80000"));
    assert!(rendered.contains("下方：79000"));
    assert!(!rendered.contains("行权价 |"));
}
