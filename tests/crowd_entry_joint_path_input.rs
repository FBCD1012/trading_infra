use std::{fs, path::PathBuf};

use chrono::{TimeZone, Utc};
use trading_research::crowd_entry_joint_path::dataset::HISTORICAL_JOINT_PATH_FEATURE_NAMES_V1;
use trading_system::{
    config::Config,
    crowd_entry::{
        joint_path::JOINT_FRAME_SCHEMA_VERSION,
        joint_path_frame_recorder::JointPathFrameRecorder,
        joint_path_input::{
            JointPathInputLimitsV1, JointPathLiveAdapterV1, JointPathLiveFrameStatusV1,
            LIVE_JOINT_PATH_FEATURE_NAMES_V1,
        },
        monte_carlo_input::MonteCarloTradeV1,
        recorder::CrowdEntryOutputLayout,
        trade_reservoir::{TradeReservoirDiagnosticsV1, TradeReservoirSnapshotV1},
    },
    liquidity::{
        domain::types::{
            CurrentPriceSource, CvdTrend, DataConfidence, DepthBandTrend, DepthPressure,
            LiquidityMap, LiquidityStatus, MonitorSnapshot, MultiWindowFlowState, OrderBookStatus,
            OrderBookSummary, PriceVolumeRelation, TradeFlowSummary, TradeWindowFlow,
        },
        microstructure::DepthBehaviorSnapshotV1,
        service::{
            HighSignalDisplayMode, LiquidityApiSnapshotV1, LiquidityLatencySnapshot,
            LiquiditySnapshotPayloadV1, MarketClockSnapshot,
        },
    },
};

fn limits() -> JointPathInputLimitsV1 {
    JointPathInputLimitsV1 {
        max_snapshot_age_ms: 2_000,
        max_orderbook_age_ms: 1_000,
        max_trade_age_ms: 2_000,
        max_depth_behavior_age_ms: 5_000,
    }
}

#[test]
fn live_and_historical_adapters_produce_same_feature_order() {
    assert_eq!(
        LIVE_JOINT_PATH_FEATURE_NAMES_V1,
        HISTORICAL_JOINT_PATH_FEATURE_NAMES_V1
    );

    let at_ms = 1_800_000_000_000;
    let mut adapter = JointPathLiveAdapterV1::new("live-run").unwrap();
    let first = snapshot(at_ms, 100_000.0);
    let first_trades = reservoir(at_ms, 100_000.0);
    assert!(matches!(
        adapter
            .observe(&first, &first_trades, at_ms, limits())
            .unwrap(),
        JointPathLiveFrameStatusV1::NotReady { .. }
    ));
    let next = snapshot(at_ms + 5_000, 100_010.0);
    let next_trades = reservoir(at_ms + 5_000, 100_010.0);

    let JointPathLiveFrameStatusV1::Ready(frame) = adapter
        .observe(&next, &next_trades, at_ms + 5_000, limits())
        .unwrap()
    else {
        panic!("second contiguous observation should produce a frame");
    };

    assert_eq!(frame.schema_version, JOINT_FRAME_SCHEMA_VERSION);
    assert_eq!(frame.end_ts_ms, at_ms + 5_000);
    assert!(frame.depth_behavior.is_some());
    let depth = frame.depth_behavior.as_ref().unwrap();
    assert_eq!(depth.bid_add_then_cancel_share, 0.30);
    assert_eq!(depth.ask_add_then_cancel_share, 0.10);
    assert_eq!(depth.bid_cancel_then_refill_share, 0.05);
    assert_eq!(depth.ask_cancel_then_refill_share, 0.20);
    assert!(LIVE_JOINT_PATH_FEATURE_NAMES_V1.contains(&"cancel_to_execute_log_ratio"));
    assert!(LIVE_JOINT_PATH_FEATURE_NAMES_V1.contains(&"suspected_spoof_liquidity"));
}

#[test]
fn stale_book_or_trade_data_returns_not_ready_without_partial_frame() {
    let at_ms = 1_800_000_000_000;
    let mut adapter = JointPathLiveAdapterV1::new("live-run").unwrap();
    let mut stale_book = snapshot(at_ms, 100_000.0);
    stale_book.snapshot.latency.max_orderbook_age_ms = Some(5_000);

    let status = adapter
        .observe(&stale_book, &reservoir(at_ms, 100_000.0), at_ms, limits())
        .unwrap();
    assert!(matches!(
        status,
        JointPathLiveFrameStatusV1::NotReady { .. }
    ));

    let mut stale_trades = reservoir(at_ms + 5_000, 100_010.0);
    stale_trades.diagnostics.newest_trade_age_ms = Some(5_000);
    let status = adapter
        .observe(
            &snapshot(at_ms + 5_000, 100_010.0),
            &stale_trades,
            at_ms + 5_000,
            limits(),
        )
        .unwrap();
    assert!(matches!(
        status,
        JointPathLiveFrameStatusV1::NotReady { .. }
    ));
}

#[test]
fn absent_optional_oi_does_not_become_zero() {
    let at_ms = 1_800_000_000_000;
    let mut adapter = JointPathLiveAdapterV1::new("live-run").unwrap();
    adapter
        .observe(
            &snapshot(at_ms, 100_000.0),
            &reservoir(at_ms, 100_000.0),
            at_ms,
            limits(),
        )
        .unwrap();
    let status = adapter
        .observe(
            &snapshot(at_ms + 5_000, 100_010.0),
            &reservoir(at_ms + 5_000, 100_010.0),
            at_ms + 5_000,
            limits(),
        )
        .unwrap();
    let JointPathLiveFrameStatusV1::Ready(frame) = status else {
        panic!("frame should be ready");
    };

    assert_eq!(frame.open_interest, None);
    assert_eq!(frame.open_interest_change, None);
    assert_eq!(frame.liquidation_buy_qty, None);
    assert_eq!(frame.liquidation_sell_qty, None);
}

#[test]
fn recorder_writes_exactly_one_completed_frame_per_five_second_slot() {
    let path = temp_csv("dedup");
    let frame = ready_frame(1_800_000_000_000);
    let mut duplicate = frame.clone();
    duplicate.sequence_id = "another-sequence".to_owned();
    duplicate.frame_index += 1;
    let mut recorder = JointPathFrameRecorder::open(&path).unwrap();

    assert!(recorder.append(&frame).unwrap());
    assert!(!recorder.append(&duplicate).unwrap());

    let contents = fs::read_to_string(&path).unwrap();
    assert_eq!(contents.lines().count(), 2);
    assert!(contents.starts_with("schema_version,sequence_id,frame_index,end_ts_ms,"));
    assert!(
        contents
            .lines()
            .next()
            .unwrap()
            .contains("cancel_to_execute_log_ratio")
    );
    assert!(
        contents
            .lines()
            .next()
            .unwrap()
            .contains("suspected_spoof_liquidity")
    );
    assert!(contents.lines().nth(1).unwrap().ends_with(",true,true"));
    fs::remove_file(path).unwrap();
}

#[test]
fn missing_or_future_depth_behavior_returns_not_ready() {
    let at_ms = 1_800_000_000_000;
    let mut missing_adapter = JointPathLiveAdapterV1::new("missing-depth").unwrap();
    let mut missing = snapshot(at_ms, 100_000.0);
    missing.snapshot.depth_behavior = None;
    let missing_status = missing_adapter
        .observe(&missing, &reservoir(at_ms, 100_000.0), at_ms, limits())
        .unwrap();
    assert!(matches!(
        missing_status,
        JointPathLiveFrameStatusV1::NotReady { .. }
    ));

    let mut future_adapter = JointPathLiveAdapterV1::new("future-depth").unwrap();
    let mut future = snapshot(at_ms, 100_000.0);
    future
        .snapshot
        .depth_behavior
        .as_mut()
        .unwrap()
        .observed_at_ms = at_ms + 1;
    let future_status = future_adapter
        .observe(&future, &reservoir(at_ms, 100_000.0), at_ms, limits())
        .unwrap();
    assert!(matches!(
        future_status,
        JointPathLiveFrameStatusV1::NotReady { .. }
    ));
}

#[test]
fn restart_gap_creates_a_new_sequence_id() {
    let at_ms = 1_800_000_000_000;
    let mut adapter = JointPathLiveAdapterV1::new("live-run").unwrap();
    let first = observe(&mut adapter, at_ms, 100_000.0);
    assert!(matches!(first, JointPathLiveFrameStatusV1::NotReady { .. }));
    let first_ready = observe(&mut adapter, at_ms + 5_000, 100_010.0);
    let JointPathLiveFrameStatusV1::Ready(first_frame) = first_ready else {
        panic!("first sequence should become ready");
    };

    let gap = observe(&mut adapter, at_ms + 20_000, 100_020.0);
    assert!(matches!(gap, JointPathLiveFrameStatusV1::NotReady { .. }));
    let restarted = observe(&mut adapter, at_ms + 25_000, 100_030.0);
    let JointPathLiveFrameStatusV1::Ready(restarted_frame) = restarted else {
        panic!("restarted sequence should become ready");
    };

    assert_ne!(first_frame.sequence_id, restarted_frame.sequence_id);
    assert_eq!(first_frame.frame_index, 1);
    assert_eq!(restarted_frame.frame_index, 1);
}

#[test]
fn crowd_entry_output_layout_owns_a_versioned_joint_frame_file() {
    let output = std::env::temp_dir().join(format!(
        "crowd-entry-joint-layout-{}-{}",
        std::process::id(),
        Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));

    let layout = CrowdEntryOutputLayout::resolve(&output, &Config::default()).unwrap();

    assert_eq!(
        layout.joint_market_frames_csv,
        output.join("joint_market_frames_v1.csv")
    );
}

fn observe(
    adapter: &mut JointPathLiveAdapterV1,
    at_ms: i64,
    price: f64,
) -> JointPathLiveFrameStatusV1 {
    adapter
        .observe(
            &snapshot(at_ms, price),
            &reservoir(at_ms, price),
            at_ms,
            limits(),
        )
        .unwrap()
}

fn ready_frame(at_ms: i64) -> trading_system::crowd_entry::joint_path::JointMarketFrameV1 {
    let mut adapter = JointPathLiveAdapterV1::new("recorder-run").unwrap();
    let _ = observe(&mut adapter, at_ms - 5_000, 99_990.0);
    let JointPathLiveFrameStatusV1::Ready(frame) = observe(&mut adapter, at_ms, 100_000.0) else {
        panic!("fixture frame should be ready");
    };
    frame
}

fn reservoir(at_ms: i64, current_price: f64) -> TradeReservoirSnapshotV1 {
    let trades = (0_u64..=12)
        .map(|index| MonteCarloTradeV1 {
            aggregate_trade_id: index + 1,
            ts_ms: at_ms - i64::try_from(12 - index).unwrap() * 5_000,
            price: current_price - (12 - index) as f64,
            quantity: 1.0 + index as f64 * 0.1,
            aggressive_buy: index % 3 != 0,
        })
        .collect::<Vec<_>>();
    TradeReservoirSnapshotV1 {
        observed_at_ms: at_ms,
        diagnostics: TradeReservoirDiagnosticsV1 {
            retained_trade_count: trades.len(),
            residual_count: 12,
            aggressive_buy_count: 8,
            aggressive_sell_count: 5,
            aggressive_buy_quantity: 12.0,
            aggressive_sell_quantity: 6.0,
            history_span_ms: 60_000,
            newest_trade_age_ms: Some(0),
            ..TradeReservoirDiagnosticsV1::default()
        },
        trades,
    }
}

fn snapshot(at_ms: i64, price: f64) -> LiquidityApiSnapshotV1 {
    let now = Utc.timestamp_millis_opt(at_ms).single().unwrap();
    let flow = TradeFlowSummary {
        price_change_10s_bps: Some(2.0),
        price_change_60s_bps: Some(6.0),
        realized_volatility_60s_bps: Some(4.0),
        realized_volatility_180s_bps: Some(8.0),
        realized_volatility_600s_bps: Some(16.0),
        realized_volatility: Default::default(),
        window_10s: TradeWindowFlow {
            aggressive_buy_qty: 8.0,
            aggressive_sell_qty: 4.0,
            net_qty: 4.0,
        },
        window_60s: TradeWindowFlow {
            aggressive_buy_qty: 30.0,
            aggressive_sell_qty: 20.0,
            net_qty: 10.0,
        },
        cvd_delta_10s: 4.0,
        cvd_delta_60s: 10.0,
        cvd_trend: CvdTrend::Up,
        price_volume_relation: PriceVolumeRelation::Consistent,
        flow_windows: Vec::new(),
        flow_decay_score: 0.4,
        multi_window_flow_state: MultiWindowFlowState::AbsorbedFlow,
    };
    let monitor = MonitorSnapshot {
        data_confidence: DataConfidence::High,
        orderbook_age_ms: Some(50),
        trade_flow: Some(flow),
        tick_volume_profile: None,
        volume_profiles: Vec::new(),
        liquidation_flow: None,
        estimated_liquidation_map: None,
        retail_crowding: None,
        depth_bands: vec![DepthBandTrend {
            band_bps: 5.0,
            bid_notional_usdt: 1_000_000.0,
            ask_notional_usdt: 900_000.0,
            bid_change_pct_30s: Some(2.0),
            ask_change_pct_30s: Some(-1.0),
        }],
        depth_pressure: DepthPressure::BuyStrengthening,
        wall_events: Vec::new(),
    };
    let map = LiquidityMap {
        status: LiquidityStatus::Ready,
        orderbook_status: OrderBookStatus::Ready,
        current_price: price,
        current_price_source: CurrentPriceSource::AggTradeLast,
        range_high: Some(price + 100.0),
        range_low: Some(price - 100.0),
        window_open: price - 20.0,
        window_high: Some(price + 50.0),
        window_low: Some(price - 50.0),
        orderbook_summary: Some(OrderBookSummary {
            last_update_id: 7,
            best_bid: Some(price - 0.5),
            best_ask: Some(price + 0.5),
            spread: Some(1.0),
            spread_bps: Some(0.1),
            visible_bid_notional_usdt: 1_000_000.0,
            visible_ask_notional_usdt: 900_000.0,
            visible_bid_quantity: 10.0,
            visible_ask_quantity: 9.0,
            visible_bid_levels: 10,
            visible_ask_levels: 10,
            top_bids: Vec::new(),
            top_asks: Vec::new(),
        }),
        above: Vec::new(),
        below: Vec::new(),
        structure_profiles: Vec::new(),
        monitor: Some(monitor.clone()),
    };
    LiquidityApiSnapshotV1 {
        agg_trade_transport: None,
        schema_version: "liquidity.v1".to_owned(),
        generated_at: now,
        symbol: "BTCUSDT".to_owned(),
        refresh_ms: 500,
        snapshot: LiquiditySnapshotPayloadV1 {
            liquidity_map: map,
            monitor: Some(monitor),
            high_signal: None,
            pinned_high_signal: None,
            high_signal_display_mode: HighSignalDisplayMode::None,
            orderbook_status: OrderBookStatus::Ready,
            data_confidence: DataConfidence::High,
            latency: LiquidityLatencySnapshot {
                depth: None,
                agg_trade: None,
                book_ticker: None,
                freshest: None,
                max_total_latency_ms: Some(50),
                max_orderbook_age_ms: Some(50),
                is_execution_grade: true,
            },
            market_clock: MarketClockSnapshot {
                latest_exchange_event_time: Some(now),
                latest_transaction_time: Some(now),
                latest_local_received_at: Some(now),
                engine_processed_at: now,
                emitted_at: now,
            },
            closed_kline_health: Default::default(),
            recent_agg_trades: Vec::new(),
            depth_behavior: Some(DepthBehaviorSnapshotV1 {
                observed_at_ms: at_ms,
                source_window_start_ms: at_ms - 1_000,
                source_window_secs: 1,
                row_count: 20,
                bid_pulling_count: 6,
                ask_pulling_count: 2,
                bid_refill_count: 3,
                ask_refill_count: 1,
                execute_count: 4,
                cancel_qty_est: 12.0,
                add_qty: 8.0,
                execute_qty_est: 4.0,
                max_churn_score: 0.6,
                max_vacuum_score: 0.4,
                bid_add_then_cancel_qty: 6.0,
                ask_add_then_cancel_qty: 2.0,
                bid_cancel_then_refill_qty: 1.0,
                ask_cancel_then_refill_qty: 4.0,
                bid_add_then_cancel_share: 0.30,
                ask_add_then_cancel_share: 0.10,
                bid_cancel_then_refill_share: 0.05,
                ask_cancel_then_refill_share: 0.20,
                rapid_execution: true,
                suspected_spoof_liquidity: true,
            }),
            depth_behavior_health: Default::default(),
            open_interest: Default::default(),
            ten_minute_pricing: None,
            signal_age_ms: Some(0),
            is_execution_grade: true,
        },
    }
}

fn temp_csv(label: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "crowd-entry-joint-frame-{label}-{}-{}.csv",
        std::process::id(),
        Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ))
}
