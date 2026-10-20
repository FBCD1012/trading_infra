use chrono::Utc;
use trading_core::liquidity_wall_v2::{
    LiquidityApiSnapshotV2, WallEvidenceReasonV2, WallInterpretationV2, WallLifecycleStateV2,
    WallObservationV2,
};
use trading_system::{
    config::Config,
    liquidity::{
        domain::types::{
            AbsorptionSignal, CurrentPriceSource, DataConfidence, DepthPressure, LiquidityMap,
            LiquiditySide, LiquidityStatus, MonitorSnapshot, OrderBookStatus, WallEventSummary,
            WallQuality,
        },
        service::contracts::{
            LiquidityApiSnapshotV1, LiquidityLatencySnapshot, LiquiditySnapshotPayloadV1,
            MarketClockSnapshot,
        },
    },
    market_structure::{
        MarketStructurePhase, SafetyBufferGrade, SetupType, evaluate_market_structure,
        evaluate_market_structure_with_wall_v2,
    },
    types::{DataHealth, FeatureSnapshot, LiveWindowState, MarketDirection},
};

fn live_window(minute: u32, current_price: f64) -> LiveWindowState {
    let now = Utc::now();
    LiveWindowState {
        window_open: 100_000.0,
        current_price,
        window_ret: current_price / 100_000.0 - 1.0,
        window_cross_count: 4,
        minute_in_window: minute,
        last_update: now,
        price_last_update: now,
        price_source: Default::default(),
        liquidity_last_update: None,
    }
}

fn feature_snapshot(minute: u32) -> FeatureSnapshot {
    FeatureSnapshot {
        ts: 1_000,
        minute_in_window: minute,
        ema20: 100_000.0,
        ema60: 100_000.0,
        fakeout_rate: 0.6,
        wick_noise: 0.8,
        window_cross_count: 4,
        ..FeatureSnapshot::default()
    }
}

fn liquidity_snapshot(map: LiquidityMap, is_execution_grade: bool) -> LiquidityApiSnapshotV1 {
    let now = Utc::now();
    LiquidityApiSnapshotV1 {
        agg_trade_transport: None,
        schema_version: "v1".to_string(),
        generated_at: now,
        symbol: "BTCUSDT".to_string(),
        refresh_ms: 500,
        snapshot: LiquiditySnapshotPayloadV1 {
            monitor: map.monitor.clone(),
            high_signal: None,
            pinned_high_signal: None,
            high_signal_display_mode:
                trading_system::liquidity::service::contracts::HighSignalDisplayMode::None,
            orderbook_status: map.orderbook_status,
            data_confidence: map
                .monitor
                .as_ref()
                .map(|monitor| monitor.data_confidence)
                .unwrap_or(DataConfidence::Low),
            liquidity_map: map,
            latency: LiquidityLatencySnapshot {
                depth: None,
                agg_trade: None,
                book_ticker: None,
                freshest: None,
                max_total_latency_ms: Some(80),
                max_orderbook_age_ms: Some(120),
                is_execution_grade,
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
            depth_behavior: None,
            depth_behavior_health: Default::default(),
            open_interest: trading_system::open_interest::OpenInterestSnapshotV1::default(),
            ten_minute_pricing: None,
            signal_age_ms: Some(0),
            is_execution_grade,
        },
    }
}

fn base_map(current_price: f64) -> LiquidityMap {
    LiquidityMap {
        status: LiquidityStatus::Ready,
        orderbook_status: OrderBookStatus::Ready,
        current_price,
        current_price_source: CurrentPriceSource::AggTradeLast,
        range_high: Some(101_000.0),
        range_low: Some(99_000.0),
        window_open: 100_000.0,
        window_high: Some(100_400.0),
        window_low: Some(99_600.0),
        orderbook_summary: None,
        above: Vec::new(),
        below: Vec::new(),
        structure_profiles: Vec::new(),
        monitor: Some(MonitorSnapshot {
            data_confidence: DataConfidence::High,
            orderbook_age_ms: Some(100),
            trade_flow: None,
            tick_volume_profile: None,
            volume_profiles: Vec::new(),
            liquidation_flow: None,
            estimated_liquidation_map: None,
            retail_crowding: None,
            depth_bands: Vec::new(),
            depth_pressure: DepthPressure::Mixed,
            wall_events: Vec::new(),
        }),
    }
}

fn wall_event(price: f64, side: LiquiditySide, quality: WallQuality) -> WallEventSummary {
    WallEventSummary {
        price,
        side,
        notional_usdt: 12_000_000.0,
        persistence_secs: 35,
        reliable: !matches!(quality, WallQuality::SuspectSpoof | WallQuality::Weak),
        quality,
        spoof_risk: trading_system::liquidity::domain::types::SpoofRisk::Low,
        absorption_signal: if quality == WallQuality::Absorbing {
            AbsorptionSignal::Strong
        } else {
            AbsorptionSignal::None
        },
        spoof_score: 0,
        absorption_score: 80,
        trade_confirmation_qty: 24.0,
        refill_ratio: 0.8,
        reasons: vec!["test wall".to_string()],
    }
}

fn wall_v2_snapshot(
    price: f64,
    side: LiquiditySide,
    interpretation: WallInterpretationV2,
) -> LiquidityApiSnapshotV2 {
    let now = Utc::now();
    LiquidityApiSnapshotV2 {
        trade_input: None,
        aggregate_depth: None,
        adaptive_depth: None,
        near_book: None,
        schema_version: "liquidity_api_snapshot.v2".into(),
        generated_at: now,
        symbol: "BTCUSDT".into(),
        run_id: "market-structure-test".into(),
        config_hash: "test".into(),
        warmed_up: true,
        trustworthy_bid_coverage_bps: 50.0,
        trustworthy_ask_coverage_bps: 50.0,
        topology_observed_at: Some(now),
        depth_sequence_continuous: true,
        depth_age_ms: Some(10),
        book_ticker_age_ms: Some(10),
        agg_trade_age_ms: Some(10),
        pending_attributions: 0,
        persistence_paused_low_disk: false,
        persistence_worker_running: true,
        persistence_topology_rows_rejected: 0,
        persistence_available_bytes: None,
        persistence_last_error: None,
        persistence_topology_logical_bytes: 0,
        persistence_topology_compressed_bytes: 0,
        persistence_topology_compression_ratio: None,
        persistence_topology_projected_bytes_per_day: None,
        bid_segments: vec![],
        ask_segments: vec![],
        vacuum_regions: vec![],
        walls: vec![WallObservationV2 {
            book_presence: None,
            wall_id: format!("{side:?}:{price:.2}"),
            observed_at: now,
            side,
            inner_price: price,
            outer_price: price,
            current_quantity: 120.0,
            min_quantity: 96.0,
            max_quantity: 120.0,
            peak_quantity: 120.0,
            current_notional_usdt: 12_000_000.0,
            min_notional_usdt: 9_600_000.0,
            max_notional_usdt: 12_000_000.0,
            peak_notional_usdt: 12_000_000.0,
            side_notional_share: 0.12,
            segment_notional_share: 0.4,
            local_median_multiple: 5.0,
            side_notional_rank: 1,
            side_notional_percentile: 0.99,
            notional_before_wall: 1_000_000.0,
            notional_after_wall: 8_000_000.0,
            opposite_cumulative_notional_ratio: Some(2.0),
            initial_distance_bps: 8.0,
            current_distance_bps: 2.0,
            minimum_distance_bps: 2.0,
            added_quantity: 0.0,
            estimated_cancelled_quantity: 0.0,
            matched_trade_quantity: 24.0,
            refilled_quantity: 18.0,
            appeared_count: 1,
            disappeared_count: 0,
            reappeared_count: 0,
            moved_count: 0,
            consecutive_updates: 4,
            first_depth_update_id: 1,
            last_depth_update_id: 4,
            first_aggregate_trade_id: Some(10),
            last_aggregate_trade_id: Some(11),
            state: WallLifecycleStateV2::Standing,
            interpretation,
            evidence: vec![WallEvidenceReasonV2::AttributionComplete],
            attribution_pending: false,
            sources_fresh: true,
            depth_sequence_continuous: true,
            config_hash: "test".into(),
        }],
    }
}

#[test]
fn middle_range_is_no_trade_even_when_snapshot_is_fresh() {
    let config = Config::default();
    let map = base_map(100_000.0);
    let context = evaluate_market_structure(
        &config,
        &feature_snapshot(5),
        &liquidity_snapshot(map, true),
        &live_window(5, 100_000.0),
        DataHealth::Ready,
        MarketDirection::Range,
    );

    assert_eq!(context.phase, MarketStructurePhase::NoTradeMiddle);
    assert!(!context.execution_allowed);
    assert_eq!(context.safety_buffer_grade, SafetyBufferGrade::C);
    assert!(context.trigger_level.is_some());
    assert!(context.confirmation_level.is_some());
    assert!(context.entry_zone.is_some());
    assert!(context.invalidation_level.is_some());
    assert!(context.first_target.is_some());
    assert!(context.liquidity_reason.contains("候选位置"));
}

#[test]
fn unconfirmed_nearby_trigger_forms_candidate_plan_without_execution() {
    let config = Config::default();
    let mut map = base_map(100_850.0);
    map.range_high = Some(101_000.0);
    map.range_low = Some(99_000.0);
    map.window_high = Some(100_900.0);
    map.window_low = Some(99_900.0);

    let context = evaluate_market_structure(
        &config,
        &FeatureSnapshot {
            window_cross_count: 1,
            fakeout_rate: 0.1,
            wick_noise: 0.3,
            ..feature_snapshot(5)
        },
        &liquidity_snapshot(map, true),
        &live_window(5, 100_850.0),
        DataHealth::Ready,
        MarketDirection::Range,
    );

    assert_eq!(context.phase, MarketStructurePhase::ObserveTrigger);
    assert_eq!(context.setup_type, SetupType::UpperSweepFailureShort);
    assert!(!context.execution_allowed);
    assert!(context.trigger_level.is_some());
    assert!(context.confirmation_level.is_some());
    assert!(context.entry_zone.is_some());
    assert!(context.invalidation_level.is_some());
    assert!(context.first_target.is_some());
    assert!(context.liquidity_reason.contains("候选位置"));
}

#[test]
fn suspect_spoof_wall_never_allows_execution() {
    let config = Config::default();
    let mut map = base_map(100_800.0);
    map.monitor.as_mut().expect("monitor").wall_events = vec![wall_event(
        101_000.0,
        LiquiditySide::Above,
        WallQuality::SuspectSpoof,
    )];

    let wall_v2 = wall_v2_snapshot(
        101_000.0,
        LiquiditySide::Above,
        WallInterpretationV2::SuspectedSpoof,
    );
    let context = evaluate_market_structure_with_wall_v2(
        &config,
        &feature_snapshot(5),
        &liquidity_snapshot(map, true),
        Some(&wall_v2),
        &live_window(5, 100_800.0),
        DataHealth::Ready,
        MarketDirection::Range,
    );

    assert!(!context.execution_allowed);
    assert_ne!(context.phase, MarketStructurePhase::EntryWindowOpen);
    assert!(context.liquidity_reason.contains("SuspectedSpoof"));
}

#[test]
fn confirmed_lower_absorption_can_open_long_entry_window() {
    let config = Config::default();
    let mut map = base_map(99_030.0);
    map.range_low = Some(99_000.0);
    map.range_high = Some(99_700.0);
    map.monitor.as_mut().expect("monitor").wall_events = vec![wall_event(
        99_000.0,
        LiquiditySide::Below,
        WallQuality::Absorbing,
    )];

    let wall_v2 = wall_v2_snapshot(
        99_000.0,
        LiquiditySide::Below,
        WallInterpretationV2::AbsorbingLiquidity,
    );
    let context = evaluate_market_structure_with_wall_v2(
        &config,
        &FeatureSnapshot {
            ema20: 99_200.0,
            ema60: 99_000.0,
            ema20_slope: 1.0,
            ema60_slope: 0.5,
            window_cross_count: 1,
            fakeout_rate: 0.1,
            wick_noise: 0.3,
            ..feature_snapshot(5)
        },
        &liquidity_snapshot(map, true),
        Some(&wall_v2),
        &live_window(5, 99_030.0),
        DataHealth::Ready,
        MarketDirection::Long,
    );

    assert_eq!(context.setup_type, SetupType::LowerSweepFailureLong);
    assert_eq!(context.phase, MarketStructurePhase::EntryWindowOpen);
    assert!(context.execution_allowed);
    assert_ne!(context.safety_buffer_grade, SafetyBufferGrade::C);
}

#[test]
fn short_entry_upper_half_can_open_with_b_safety() {
    let config = Config::default();
    let mut map = base_map(63_830.0);
    map.range_high = Some(63_857.50);
    map.range_low = Some(63_730.00);
    map.window_high = Some(63_857.50);
    map.window_low = Some(63_730.00);
    map.monitor.as_mut().expect("monitor").wall_events = vec![wall_event(
        63_857.50,
        LiquiditySide::Above,
        WallQuality::Absorbing,
    )];

    let wall_v2 = wall_v2_snapshot(
        63_857.50,
        LiquiditySide::Above,
        WallInterpretationV2::AbsorbingLiquidity,
    );
    let context = evaluate_market_structure_with_wall_v2(
        &config,
        &FeatureSnapshot {
            window_cross_count: 1,
            fakeout_rate: 0.1,
            wick_noise: 0.3,
            ..feature_snapshot(5)
        },
        &liquidity_snapshot(map, true),
        Some(&wall_v2),
        &live_window(5, 63_830.0),
        DataHealth::Ready,
        MarketDirection::Short,
    );

    assert_eq!(context.setup_type, SetupType::UpperSweepFailureShort);
    assert_eq!(context.phase, MarketStructurePhase::EntryWindowOpen);
    assert!(context.execution_allowed);
    assert_eq!(context.safety_buffer_grade, SafetyBufferGrade::B);
}

#[test]
fn short_entry_lower_edge_is_late_chase_and_does_not_execute() {
    let config = Config::default();
    let mut map = base_map(63_775.0);
    map.range_high = Some(63_857.50);
    map.range_low = Some(63_730.00);
    map.window_high = Some(63_857.50);
    map.window_low = Some(63_730.00);
    map.monitor.as_mut().expect("monitor").wall_events = vec![wall_event(
        63_857.50,
        LiquiditySide::Above,
        WallQuality::Absorbing,
    )];

    let wall_v2 = wall_v2_snapshot(
        63_857.50,
        LiquiditySide::Above,
        WallInterpretationV2::AbsorbingLiquidity,
    );
    let context = evaluate_market_structure_with_wall_v2(
        &config,
        &FeatureSnapshot {
            window_cross_count: 1,
            fakeout_rate: 0.1,
            wick_noise: 0.3,
            ..feature_snapshot(5)
        },
        &liquidity_snapshot(map, true),
        Some(&wall_v2),
        &live_window(5, 63_775.0),
        DataHealth::Ready,
        MarketDirection::Short,
    );

    assert_eq!(context.setup_type, SetupType::UpperSweepFailureShort);
    assert_eq!(context.phase, MarketStructurePhase::EntryExpired);
    assert!(!context.execution_allowed);
    assert_eq!(context.safety_buffer_grade, SafetyBufferGrade::C);
    assert!(context.liquidity_reason.contains("追价"));
}

#[test]
fn short_entry_near_first_target_is_missed_and_not_chased() {
    let config = Config::default();
    let mut map = base_map(63_735.0);
    map.range_high = Some(63_857.50);
    map.range_low = Some(63_730.00);
    map.window_high = Some(63_857.50);
    map.window_low = Some(63_730.00);
    map.monitor.as_mut().expect("monitor").wall_events = vec![wall_event(
        63_857.50,
        LiquiditySide::Above,
        WallQuality::Absorbing,
    )];

    let wall_v2 = wall_v2_snapshot(
        63_857.50,
        LiquiditySide::Above,
        WallInterpretationV2::AbsorbingLiquidity,
    );
    let context = evaluate_market_structure_with_wall_v2(
        &config,
        &FeatureSnapshot {
            window_cross_count: 1,
            fakeout_rate: 0.1,
            wick_noise: 0.3,
            ..feature_snapshot(5)
        },
        &liquidity_snapshot(map, true),
        Some(&wall_v2),
        &live_window(5, 63_735.0),
        DataHealth::Ready,
        MarketDirection::Short,
    );

    assert_eq!(context.setup_type, SetupType::UpperSweepFailureShort);
    assert_eq!(context.phase, MarketStructurePhase::EntryExpired);
    assert!(!context.execution_allowed);
    assert_eq!(context.safety_buffer_grade, SafetyBufferGrade::C);
    assert!(context.liquidity_reason.contains("错过入场，不追"));
}

#[test]
fn confirmed_structure_expires_when_price_has_run_too_far() {
    let config = Config::default();
    let mut map = base_map(99_690.0);
    map.range_low = Some(99_000.0);
    map.range_high = Some(99_700.0);
    map.monitor.as_mut().expect("monitor").wall_events = vec![wall_event(
        99_000.0,
        LiquiditySide::Below,
        WallQuality::Absorbing,
    )];

    let wall_v2 = wall_v2_snapshot(
        99_000.0,
        LiquiditySide::Below,
        WallInterpretationV2::AbsorbingLiquidity,
    );
    let context = evaluate_market_structure_with_wall_v2(
        &config,
        &feature_snapshot(5),
        &liquidity_snapshot(map, true),
        Some(&wall_v2),
        &live_window(5, 99_690.0),
        DataHealth::Ready,
        MarketDirection::Long,
    );

    assert_eq!(context.phase, MarketStructurePhase::EntryExpired);
    assert!(!context.execution_allowed);
    assert_eq!(context.safety_buffer_grade, SafetyBufferGrade::C);
}

#[test]
fn candidate_long_target_uses_nearest_overhead_liquidity() {
    let config = Config::default();
    let mut map = base_map(100_000.0);
    map.range_high = Some(101_500.0);
    map.window_high = Some(100_800.0);
    map.range_low = Some(99_200.0);
    map.window_low = Some(99_600.0);

    let context = evaluate_market_structure(
        &config,
        &FeatureSnapshot {
            window_cross_count: 1,
            fakeout_rate: 0.1,
            wick_noise: 0.2,
            ..feature_snapshot(5)
        },
        &liquidity_snapshot(map, false),
        &live_window(5, 100_000.0),
        DataHealth::Ready,
        MarketDirection::Long,
    );

    assert_eq!(context.setup_type, SetupType::LowerSweepFailureLong);
    assert_eq!(context.first_target, Some(100_800.0));
}

#[test]
fn candidate_short_target_uses_nearest_below_liquidity() {
    let config = Config::default();
    let mut map = base_map(100_000.0);
    map.range_high = Some(100_800.0);
    map.window_high = Some(100_400.0);
    map.range_low = Some(98_500.0);
    map.window_low = Some(99_200.0);

    let context = evaluate_market_structure(
        &config,
        &FeatureSnapshot {
            window_cross_count: 1,
            fakeout_rate: 0.1,
            wick_noise: 0.2,
            ..feature_snapshot(5)
        },
        &liquidity_snapshot(map, false),
        &live_window(5, 100_000.0),
        DataHealth::Ready,
        MarketDirection::Short,
    );

    assert_eq!(context.setup_type, SetupType::UpperSweepFailureShort);
    assert_eq!(context.first_target, Some(99_200.0));
}
