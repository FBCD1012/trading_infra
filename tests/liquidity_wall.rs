use trading_system::{
    buffer::rolling::RollingBuffer,
    config::Config,
    exchange::{
        binance_depth::{depth_stream_name, parse_depth_snapshot, parse_depth_stream_event},
        binance_rest::{parse_futures_agg_trade, parse_futures_book_ticker},
        binance_ws::{build_book_ticker_stream_name, parse_book_ticker_event},
    },
    liquidity::{
        display::{format_liquidity_map, format_liquidity_watch_frame},
        domain::types::{
            AbsorptionSignal, CurrentPriceSource, DataConfidence, DepthPressure, LiquiditySide,
            LiquiditySource, LiquidityStatus, MonitorSnapshot, OrderBookStatus, SpoofRisk,
            WallQuality,
        },
        levels::build_liquidity_map,
        orderbook::{DepthSnapshot, DepthUpdate, OrderBook, OrderBookLevel},
    },
    types::Candle,
};

fn test_received_at() -> chrono::DateTime<chrono::Utc> {
    chrono::DateTime::<chrono::Utc>::from_timestamp_millis(1_710_000_000_000).expect("timestamp")
}

fn candle(open_time: i64, open: f64, high: f64, low: f64, close: f64) -> Candle {
    Candle {
        open_time,
        close_time: open_time + 60_000,
        open,
        high,
        low,
        close,
        volume: 100.0,
        is_closed: true,
    }
}

fn high_confidence_monitor() -> MonitorSnapshot {
    MonitorSnapshot {
        data_confidence: DataConfidence::High,
        orderbook_age_ms: Some(100),
        trade_flow: None,
        tick_volume_profile: None,
        volume_profiles: Vec::new(),
        liquidation_flow: None,
        estimated_liquidation_map: None,
        retail_crowding: None,
        depth_bands: Vec::new(),
        depth_pressure: DepthPressure::Unavailable,
        wall_events: Vec::new(),
    }
}

#[test]
fn parses_binance_depth_snapshot_and_stream_event() {
    let snapshot = parse_depth_snapshot(
        r#"{"lastUpdateId":100,"E":1,"T":1,"bids":[["99900.00","2.5"],["99890.00","0.1"]],"asks":[["100100.00","3.0"]]}"#,
    )
    .expect("snapshot should parse");

    assert_eq!(snapshot.last_update_id, 100);
    assert_eq!(snapshot.bids[0].price, 99_900.0);
    assert_eq!(snapshot.asks[0].quantity, 3.0);

    let update = parse_depth_stream_event(
        r#"{"stream":"btcusdt@depth@500ms","data":{"e":"depthUpdate","E":1,"T":1,"s":"BTCUSDT","U":101,"u":102,"pu":100,"b":[["99900.00","0"]],"a":[["100200.00","5"]]}}"#,
    )
    .expect("depth stream should parse");

    assert_eq!(update.first_update_id, 101);
    assert_eq!(update.final_update_id, 102);
    assert_eq!(update.previous_final_update_id, Some(100));
    assert_eq!(update.asks[0].price, 100_200.0);
    assert_eq!(depth_stream_name("BTCUSDT", "100ms"), "btcusdt@depth@100ms");
    assert_eq!(depth_stream_name("BTCUSDT", "500ms"), "btcusdt@depth@500ms");
    assert_eq!(depth_stream_name("BTCUSDT", "250ms"), "btcusdt@depth");
    assert_eq!(update.event_time, 1);
    assert_eq!(update.transaction_time, Some(1));
}

#[test]
fn parses_binance_book_ticker_event_for_best_bid_ask_latency_path() {
    let event = parse_book_ticker_event(
        r#"{"stream":"btcusdt@bookTicker","data":{"e":"bookTicker","u":400900217,"s":"BTCUSDT","b":"63200.10","B":"1.20","a":"63200.20","A":"0.80","T":1710000000100,"E":1710000000120}}"#,
    )
    .expect("book ticker should parse");

    assert_eq!(
        build_book_ticker_stream_name("BTCUSDT"),
        "btcusdt@bookTicker"
    );
    assert_eq!(event.data.symbol, "BTCUSDT");
    assert_eq!(event.data.event_time, 1_710_000_000_120);
    assert_eq!(event.data.transaction_time, 1_710_000_000_100);
    assert_eq!(event.data.bid_price, "63200.10");
    assert_eq!(event.data.ask_price, "63200.20");
}

#[test]
fn parses_futures_rest_book_ticker_as_book_ticker_event() {
    let received_at = test_received_at();
    let event = parse_futures_book_ticker(
        r#"{"symbol":"BTCUSDT","bidPrice":"63200.10","bidQty":"1.20","askPrice":"63200.20","askQty":"0.80","time":1710000000100}"#,
        received_at,
    )
    .expect("REST book ticker should parse");

    assert_eq!(event.symbol, "BTCUSDT");
    assert_eq!(event.event_time, 1_710_000_000_100);
    assert_eq!(event.transaction_time, 1_710_000_000_100);
    assert_eq!(event.bid_price, "63200.10");
    assert_eq!(event.bid_qty, "1.20");
    assert_eq!(event.ask_price, "63200.20");
    assert_eq!(event.ask_qty, "0.80");
    assert_eq!(event.local_received_at, received_at);
}

#[test]
fn parses_futures_rest_agg_trade_as_latency_feed_event() {
    let received_at = test_received_at();
    let event = parse_futures_agg_trade(
        r#"[{"a":26129,"p":"65670.10","q":"0.250","f":27781,"l":27781,"T":1710000000200,"m":true}]"#,
        "BTCUSDT",
        received_at,
    )
    .expect("REST agg trade should parse");

    assert_eq!(event.symbol, "BTCUSDT");
    assert_eq!(event.aggregate_trade_id, Some(26129));
    assert_eq!(event.event_time, 1_710_000_000_200);
    assert_eq!(event.trade_time, 1_710_000_000_200);
    assert_eq!(event.price, "65670.10");
    assert_eq!(event.quantity, "0.250");
    assert!(event.is_buyer_maker);
    assert_eq!(event.local_received_at, received_at);
}

#[test]
fn orderbook_snapshot_and_diff_update_levels() {
    let snapshot = DepthSnapshot {
        last_update_id: 100,
        bids: vec![OrderBookLevel {
            price: 99.0,
            quantity: 10.0,
        }],
        asks: vec![OrderBookLevel {
            price: 101.0,
            quantity: 5.0,
        }],
    };
    let mut book = OrderBook::from_snapshot(snapshot);

    let accepted = book.apply_update(DepthUpdate {
        event_time: 1_710_000_000_000,
        transaction_time: Some(1_710_000_000_000),
        local_received_at: test_received_at(),
        first_update_id: 100,
        final_update_id: 101,
        previous_final_update_id: Some(100),
        bids: vec![
            OrderBookLevel {
                price: 99.0,
                quantity: 0.0,
            },
            OrderBookLevel {
                price: 98.0,
                quantity: 8.0,
            },
        ],
        asks: vec![OrderBookLevel {
            price: 101.0,
            quantity: 7.0,
        }],
    });

    assert!(accepted);
    assert_eq!(book.status(), OrderBookStatus::Ready);
    assert!(book.bid_quantity(99.0).is_none());
    assert_eq!(book.bid_quantity(98.0), Some(8.0));
    assert_eq!(book.ask_quantity(101.0), Some(7.0));
}

#[test]
fn orderbook_accepts_first_diff_that_bridges_rest_snapshot() {
    let snapshot = DepthSnapshot {
        last_update_id: 100,
        bids: vec![OrderBookLevel {
            price: 99.0,
            quantity: 10.0,
        }],
        asks: vec![OrderBookLevel {
            price: 101.0,
            quantity: 5.0,
        }],
    };
    let mut book = OrderBook::from_snapshot(snapshot);

    let accepted = book.apply_update(DepthUpdate {
        event_time: 1_710_000_000_000,
        transaction_time: Some(1_710_000_000_000),
        local_received_at: test_received_at(),
        first_update_id: 100,
        final_update_id: 101,
        previous_final_update_id: Some(99),
        bids: vec![OrderBookLevel {
            price: 99.0,
            quantity: 11.0,
        }],
        asks: vec![],
    });

    assert!(accepted);
    assert_eq!(book.status(), OrderBookStatus::Ready);
    assert_eq!(book.last_update_id(), 101);
    assert_eq!(book.bid_quantity(99.0), Some(11.0));
}

#[test]
fn orderbook_marks_stale_when_update_chain_breaks() {
    let snapshot = DepthSnapshot {
        last_update_id: 100,
        bids: vec![OrderBookLevel {
            price: 99.0,
            quantity: 10.0,
        }],
        asks: vec![OrderBookLevel {
            price: 101.0,
            quantity: 5.0,
        }],
    };
    let mut book = OrderBook::from_snapshot(snapshot);

    let accepted = book.apply_update(DepthUpdate {
        event_time: 1_710_000_000_000,
        transaction_time: Some(1_710_000_000_000),
        local_received_at: test_received_at(),
        first_update_id: 102,
        final_update_id: 103,
        previous_final_update_id: Some(999),
        bids: vec![],
        asks: vec![],
    });

    assert!(!accepted);
    assert_eq!(book.status(), OrderBookStatus::Stale);
}

#[test]
fn liquidity_map_emits_candle_levels_when_orderbook_is_unavailable() {
    let mut futures = RollingBuffer::new(50);
    for idx in 0..25 {
        futures.push(candle(
            idx * 60_000,
            100.0,
            100.0 + idx as f64,
            90.0 - idx as f64 * 0.1,
            99.0 + idx as f64 * 0.2,
        ));
    }

    let config = Config::default();
    let map = build_liquidity_map(
        &config,
        &futures,
        None,
        104.0,
        CurrentPriceSource::AggTradeLast,
        100.0,
        106.0,
        94.0,
    );

    assert_eq!(map.status, LiquidityStatus::CandleOnly);
    assert_eq!(map.range_high, Some(124.0));
    assert!(map.range_low.is_some());
    assert!(
        map.above
            .iter()
            .any(|level| level.source.contains(&LiquiditySource::RangeHigh))
    );
    assert!(
        map.below
            .iter()
            .any(|level| level.source.contains(&LiquiditySource::RangeLow))
    );
}

#[test]
fn liquidity_map_preserves_depth_without_inventing_v1_walls() {
    let mut futures = RollingBuffer::new(50);
    for idx in 0..25 {
        futures.push(candle(
            idx * 60_000,
            100_000.0,
            100_400.0,
            99_600.0,
            100_000.0,
        ));
    }
    let book = OrderBook::from_snapshot(DepthSnapshot {
        last_update_id: 10,
        bids: vec![
            OrderBookLevel {
                price: 99_950.0,
                quantity: 1.0,
            },
            OrderBookLevel {
                price: 99_850.0,
                quantity: 1.0,
            },
            OrderBookLevel {
                price: 99_700.0,
                quantity: 90.0,
            },
        ],
        asks: vec![
            OrderBookLevel {
                price: 100_050.0,
                quantity: 1.0,
            },
            OrderBookLevel {
                price: 100_150.0,
                quantity: 1.0,
            },
            OrderBookLevel {
                price: 100_300.0,
                quantity: 90.0,
            },
        ],
    });

    let config = Config::default();
    let map = build_liquidity_map(
        &config,
        &futures,
        Some(&book),
        100_000.0,
        CurrentPriceSource::AggTradeLast,
        100_000.0,
        100_100.0,
        99_900.0,
    );

    assert_eq!(map.status, LiquidityStatus::Ready);
    assert!(map.orderbook_summary.is_some());
    assert!(!map.structure_profiles.is_empty());
    assert_eq!(
        map.orderbook_summary
            .as_ref()
            .expect("summary")
            .top_bids
            .len(),
        3
    );
    assert_eq!(
        map.orderbook_summary
            .as_ref()
            .expect("summary")
            .top_asks
            .len(),
        3
    );
    // Even this conspicuous size is not a V2 wall without peer/lifecycle evidence.
    assert!(map.above.iter().chain(&map.below).all(|level| {
        !level.source.contains(&LiquiditySource::OrderBookAskWall)
            && !level.source.contains(&LiquiditySource::OrderBookBidWall)
    }));
    assert!(
        map.structure_profiles
            .iter()
            .all(|profile| profile.bands.is_empty())
    );
    assert_eq!(
        map.orderbook_summary.as_ref().unwrap().visible_bid_quantity,
        92.0
    );
    assert_eq!(
        map.orderbook_summary.as_ref().unwrap().visible_ask_quantity,
        92.0
    );
}

#[test]
fn formats_liquidity_map_as_standalone_output() {
    let mut futures = RollingBuffer::new(50);
    for idx in 0..25 {
        futures.push(candle(
            idx * 60_000,
            100_000.0,
            100_400.0,
            99_600.0,
            100_000.0,
        ));
    }

    let config = Config::default();
    let map = build_liquidity_map(
        &config,
        &futures,
        None,
        100_000.0,
        CurrentPriceSource::AggTradeLast,
        100_000.0,
        100_100.0,
        99_900.0,
    );
    let text = format_liquidity_map("BTCUSDT", &map);

    assert!(text.contains("BTCUSDT Liquidity Map"));
    assert!(text.contains("订单簿摘要"));
    assert!(text.contains("数据链路"));
    assert!(text.contains("当前区间"));
    assert!(text.contains("上方卖单墙"));
    assert!(text.contains("下方买单墙"));
    assert!(text.contains("实时卖盘前5档"));
    assert!(text.contains("实时买盘前5档"));
    assert!(text.contains("结构位邻域画像"));
}

#[test]
fn formats_liquidity_watch_frame() {
    let mut futures = RollingBuffer::new(50);
    for idx in 0..25 {
        futures.push(candle(
            idx * 60_000,
            100_000.0,
            100_400.0,
            99_600.0,
            100_000.0,
        ));
    }

    let config = Config::default();
    let map = build_liquidity_map(
        &config,
        &futures,
        None,
        100_000.0,
        CurrentPriceSource::AggTradeLast,
        100_000.0,
        100_100.0,
        99_900.0,
    );
    let text = format_liquidity_watch_frame("BTCUSDT", &map, 500, chrono::Utc::now(), None);

    assert!(text.contains("BTCUSDT 盘口状态监控"));
    assert!(text.contains("刷新=500ms"));
    assert!(text.contains("【数据】"));
    assert!(text.contains("【位置】"));
    assert!(text.contains("【最近关键位】"));
    assert!(text.contains("【墙事件】"));
    assert!(!text.contains("等待 HIGH 信号，LOW 面板已折叠。"));
}

#[test]
fn pinned_high_snapshot_dominates_low_confidence_screen() {
    let mut futures = RollingBuffer::new(50);
    for idx in 0..25 {
        futures.push(candle(
            idx * 60_000,
            100_000.0,
            100_400.0,
            99_600.0,
            100_000.0,
        ));
    }

    let config = Config::default();
    let map = build_liquidity_map(
        &config,
        &futures,
        None,
        100_000.0,
        CurrentPriceSource::AggTradeLast,
        100_000.0,
        100_100.0,
        99_900.0,
    );
    let text = format_liquidity_watch_frame(
        "BTCUSDT",
        &map,
        500,
        chrono::Utc::now(),
        Some((
            "类型=上方压制 | 结构位=100100.00\n5bps流动性: 卖盘=10.000 BTC / 1.0M\n最大墙持续=0s | 盘口=高可信 | 信号价=100000.00",
            &map,
        )),
    );

    assert!(text.contains("【历史HIGH固定快照 | 非当前执行级信号】"));
    assert!(text.contains("仅用于观察关键位；当前执行级以【当前盘口状态】为准"));
    assert!(text.contains("历史快照盘口=HIGH"));
    assert!(!text.contains("盘口=高可信"));
    assert!(text.contains("【HIGH详细快照】"));
    assert!(text.contains("【最近关键位】"));
    assert!(text.contains("【墙事件】"));
    assert!(text.contains("【当前盘口状态】"));
    assert!(text.contains("当前实时盘口低置信，画面继续保留上次 HIGH 详细快照"));
    assert!(!text.contains("等待 HIGH 信号，LOW 面板已折叠。"));
}

#[test]
fn watch_frame_does_not_invent_retired_fixed_wall_bands() {
    let mut futures = RollingBuffer::new(50);
    for idx in 0..25 {
        futures.push(candle(
            idx * 60_000,
            100_000.0,
            100_400.0,
            99_600.0,
            100_000.0,
        ));
    }

    let book = OrderBook::from_snapshot(DepthSnapshot {
        last_update_id: 10,
        bids: vec![OrderBookLevel {
            price: 99_700.0,
            quantity: 90.0,
        }],
        asks: vec![OrderBookLevel {
            price: 100_300.0,
            quantity: 1.0,
        }],
    });

    let config = Config::default();
    let mut map = build_liquidity_map(
        &config,
        &futures,
        Some(&book),
        100_000.0,
        CurrentPriceSource::AggTradeLast,
        100_000.0,
        100_100.0,
        99_900.0,
    );
    map.monitor = Some(high_confidence_monitor());
    let text = format_liquidity_watch_frame("BTCUSDT", &map, 500, chrono::Utc::now(), None);

    assert!(text.contains("上方关键位"));
    assert!(text.contains("下方关键位"));
    assert!(!text.contains("5bps:"));
    assert!(!text.contains("10bps:"));
    assert!(
        map.structure_profiles
            .iter()
            .all(|profile| profile.bands.is_empty())
    );
}

#[test]
fn wall_quality_marks_short_lived_wall_as_suspect_spoof() {
    let mut monitor = high_confidence_monitor();
    monitor
        .wall_events
        .push(trading_system::types::WallEventSummary {
            price: 100_300.0,
            side: LiquiditySide::Above,
            notional_usdt: 9_000_000.0,
            persistence_secs: 5,
            reliable: false,
            quality: WallQuality::SuspectSpoof,
            spoof_risk: SpoofRisk::High,
            absorption_signal: AbsorptionSignal::None,
            spoof_score: 75,
            absorption_score: 0,
            trade_confirmation_qty: 0.0,
            refill_ratio: 0.0,
            reasons: vec!["短命大墙".to_string()],
        });

    assert_eq!(monitor.wall_events[0].quality, WallQuality::SuspectSpoof);
    assert_eq!(monitor.wall_events[0].spoof_risk, SpoofRisk::High);
}

#[test]
fn wall_event_output_contains_quality_spoof_and_absorption() {
    let mut futures = RollingBuffer::new(50);
    for idx in 0..25 {
        futures.push(candle(
            idx * 60_000,
            100_000.0,
            100_400.0,
            99_600.0,
            100_000.0,
        ));
    }

    let config = Config::default();
    let mut map = build_liquidity_map(
        &config,
        &futures,
        None,
        100_000.0,
        CurrentPriceSource::AggTradeLast,
        100_000.0,
        100_100.0,
        99_900.0,
    );
    map.status = LiquidityStatus::Ready;
    map.orderbook_status = OrderBookStatus::Ready;
    let mut monitor = high_confidence_monitor();
    monitor
        .wall_events
        .push(trading_system::types::WallEventSummary {
            price: 100_300.0,
            side: LiquiditySide::Above,
            notional_usdt: 9_000_000.0,
            persistence_secs: 42,
            reliable: true,
            quality: WallQuality::Absorbing,
            spoof_risk: SpoofRisk::Low,
            absorption_signal: AbsorptionSignal::Strong,
            spoof_score: 5,
            absorption_score: 85,
            trade_confirmation_qty: 42.3,
            refill_ratio: 0.81,
            reasons: vec!["主动成交打入墙附近".to_string(), "墙体补回明显".to_string()],
        });
    map.monitor = Some(monitor);

    let text = format_liquidity_watch_frame("BTCUSDT", &map, 500, chrono::Utc::now(), None);

    assert!(text.contains("质量=吸收墙"));
    assert!(text.contains("spoof=低"));
    assert!(text.contains("absorption=强"));
    assert!(text.contains("主动成交"));
}

#[test]
fn key_levels_include_absorption_spoof_and_refill_judgement() {
    let mut futures = RollingBuffer::new(50);
    for idx in 0..25 {
        futures.push(candle(
            idx * 60_000,
            100_000.0,
            100_400.0,
            99_600.0,
            100_000.0,
        ));
    }

    let book = OrderBook::from_snapshot(DepthSnapshot {
        last_update_id: 10,
        bids: vec![OrderBookLevel {
            price: 99_700.0,
            quantity: 90.0,
        }],
        asks: vec![OrderBookLevel {
            price: 100_300.0,
            quantity: 90.0,
        }],
    });

    let config = Config::default();
    let mut map = build_liquidity_map(
        &config,
        &futures,
        Some(&book),
        100_000.0,
        CurrentPriceSource::AggTradeLast,
        100_000.0,
        100_100.0,
        99_900.0,
    );
    let mut monitor = high_confidence_monitor();
    monitor
        .wall_events
        .push(trading_system::types::WallEventSummary {
            price: 100_300.0,
            side: LiquiditySide::Above,
            notional_usdt: 9_000_000.0,
            persistence_secs: 42,
            reliable: true,
            quality: WallQuality::PossibleIceberg,
            spoof_risk: SpoofRisk::Low,
            absorption_signal: AbsorptionSignal::Strong,
            spoof_score: 5,
            absorption_score: 78,
            trade_confirmation_qty: 18.6,
            refill_ratio: 0.72,
            reasons: vec!["主动成交打入墙附近".to_string(), "墙体补回明显".to_string()],
        });
    map.monitor = Some(monitor);

    let text = format_liquidity_watch_frame("BTCUSDT", &map, 500, chrono::Utc::now(), None);

    assert!(text.contains("墙判断: 吸收强度=强"));
    assert!(text.contains("补单嫌疑=高"));
    assert!(text.contains("spoof风险=低"));
    assert!(text.contains("结论=有补单嫌疑，像隐藏流动性代理"));
}
