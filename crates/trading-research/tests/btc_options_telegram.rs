use trading_research::btc_options::{
    BTC_OPTION_LARGE_TRADE_WINDOW_SCHEMA_V1, BTC_OPTION_TRADE_SCHEMA_V1,
    BtcOptionLargeTradeWindowV1, BtcOptionTradeV1, LargeTradeClassV1, LargeTradeReasonV1,
    LargeTradeSourceV1, OptionTypeV1,
    analysis::BtcOptionsPortraitV1,
    telegram::{
        NotificationOriginV1, TelegramIntentKindV1, TenMinuteTelegramSchedulerV1,
        build_large_trade_intent, render_ten_minute_summary,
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
        .build_summary(&portrait, &window)
        .expect("first closed boundary");
    assert_eq!(
        first.id,
        format!("deribit:options-summary:{}", start + 600_000)
    );
    assert_eq!(first.kind, TelegramIntentKindV1::TenMinuteSummary);
    assert!(scheduler.build_summary(&portrait, &window).is_none());
}

#[test]
fn summary_preserves_missing_structure_values() {
    let start = 1_788_854_400_000;
    let portrait = BtcOptionsPortraitV1::empty(start + 600_001);
    let rendered = render_ten_minute_summary(&portrait, &window(start));

    assert!(rendered.contains("趋势：数据不足"));
    assert!(rendered.contains("信号：P/C OI=N/A · P/C量=N/A"));
    assert!(rendered.contains("关键位：N/A"));
    assert!(rendered.contains("大单：3笔 · 订单流偏多 · 权利金=88000 USDT"));
    assert!(rendered.contains("P/C OI=N/A"));
    assert!(!rendered.contains("窗口："));
    assert!(!rendered.contains("来源："));
    assert!(!rendered.contains("可用合约"));
    assert!(rendered.lines().count() <= 5);
}
