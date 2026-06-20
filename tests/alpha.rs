use chrono::Utc;
use std::collections::BTreeMap;
use trading_system::{
    alpha::{
        AlphaCandidate, AlphaExpectancyGrade, AlphaRegistry, AlphaRuleId, confirm_alpha_liquidity,
        evaluate_alpha_candidates, evaluate_alpha_candidates_with_config, evaluate_alpha_signal,
        select_best_alpha_decision,
    },
    config::{AlphaConfig, AlphaRuleOverrideConfig, Config},
    liquidity::domain::types::{
        AbsorptionSignal, CurrentPriceSource, CvdTrend, DataConfidence, DepthPressure,
        LiquidityMap, LiquiditySide, LiquidityStatus, MonitorSnapshot, NeighborhoodBandProfile,
        OrderBookStatus, SpoofRisk, StructureLiquidityProfile, TradeFlowSummary, TradeWindowFlow,
        WallEventSummary, WallPersistenceState, WallQuality,
    },
    liquidity::service::contracts::{
        HighSignalDisplayMode, LiquidityApiSnapshotV1, LiquidityLatencySnapshot,
        LiquiditySnapshotPayloadV1, MarketClockSnapshot,
    },
    types::{
        FeatureSnapshot, KlineStructureBias, KlineStructureSetup, KlineStructureSnapshot,
        MarketDirection, PullbackSnapshot, SupertrendSnapshot,
    },
};

fn base_features() -> FeatureSnapshot {
    FeatureSnapshot {
        minute_in_window: 5,
        fakeout_rate: 0.7,
        wick_noise: 0.3,
        kline_structure: KlineStructureSnapshot {
            ready: true,
            bias: KlineStructureBias::Long,
            setup: KlineStructureSetup::LongContinuation,
            quality_score: 80,
            ..KlineStructureSnapshot::default()
        },
        supertrend_1m: SupertrendSnapshot {
            ready: true,
            direction: MarketDirection::Long,
            distance_bps: Some(32.0),
            ..SupertrendSnapshot::default()
        },
        supertrend_5m: SupertrendSnapshot {
            ready: true,
            direction: MarketDirection::Long,
            distance_bps: Some(38.0),
            ..SupertrendSnapshot::default()
        },
        pullback: PullbackSnapshot {
            ready: true,
            ema_stack_direction: MarketDirection::Long,
            depth_bps: Some(48.0),
            touched_ema25: true,
            touched_supertrend: true,
            reclaimed_ema7: true,
            ..PullbackSnapshot::default()
        },
        ..FeatureSnapshot::default()
    }
}

fn research_alpha_registry() -> AlphaRegistry {
    let mut config = Config::default();
    config.alpha.live = vec![
        AlphaRuleId::R2lHqPbDeep.label().to_string(),
        AlphaRuleId::R2lHqPbDeepConfirm.label().to_string(),
        AlphaRuleId::R2lHqStUpper.label().to_string(),
        AlphaRuleId::R2lPbDeep.label().to_string(),
        AlphaRuleId::R2lStFar.label().to_string(),
        AlphaRuleId::R2sHq.label().to_string(),
        AlphaRuleId::R2sStFar.label().to_string(),
    ];
    AlphaRegistry::from_config(&config)
}

#[test]
fn evaluates_all_alpha_rules_instead_of_short_circuiting_on_first_match() {
    let candidates = research_alpha_registry().evaluate_candidates(&base_features());

    assert_eq!(candidates.len(), 7);
    assert_eq!(
        candidates
            .iter()
            .map(|candidate| candidate.rule_id)
            .collect::<Vec<_>>(),
        vec![
            AlphaRuleId::R2lHqPbDeep,
            AlphaRuleId::R2lHqPbDeepConfirm,
            AlphaRuleId::R2lHqStUpper,
            AlphaRuleId::R2lPbDeep,
            AlphaRuleId::R2lStFar,
            AlphaRuleId::R2sHq,
            AlphaRuleId::R2sStFar,
        ]
    );
    assert!(
        candidates
            .iter()
            .any(|candidate| candidate.rule_id == AlphaRuleId::R2lHqPbDeep && candidate.matched)
    );
    assert!(candidates.iter().any(|candidate| candidate.rule_id
        == AlphaRuleId::R2lHqPbDeepConfirm
        && !candidate.matched));
    assert!(
        candidates
            .iter()
            .any(|candidate| candidate.rule_id == AlphaRuleId::R2lPbDeep && candidate.matched)
    );
    assert!(
        candidates
            .iter()
            .any(|candidate| candidate.rule_id == AlphaRuleId::R2sHq && !candidate.matched)
    );
}

#[test]
fn researched_long_deep_pullback_confirm_rule_accepts_first_confirmation_bar() {
    let mut features = base_features();
    features.pullback.confirmation_bars_after_touch = 1;

    let candidates = research_alpha_registry().evaluate_candidates(&features);

    assert!(candidates.iter().any(|candidate| candidate.rule_id
        == AlphaRuleId::R2lHqPbDeepConfirm
        && candidate.matched));
}

#[test]
fn researched_short_supertrend_far_rule_matches_short_continuation_distance() {
    let mut features = base_features();
    features.kline_structure.bias = KlineStructureBias::Short;
    features.kline_structure.setup = KlineStructureSetup::ShortContinuation;
    features.kline_structure.position_in_range = Some(0.2);
    features.supertrend_1m.direction = MarketDirection::Short;
    features.supertrend_1m.distance_bps = Some(34.0);
    features.supertrend_5m.direction = MarketDirection::Short;
    features.supertrend_5m.distance_bps = Some(42.0);
    features.pullback = PullbackSnapshot {
        ready: true,
        ema_stack_direction: MarketDirection::Short,
        ..PullbackSnapshot::default()
    };

    let candidates = research_alpha_registry().evaluate_candidates(&features);

    assert!(
        candidates
            .iter()
            .any(|candidate| candidate.rule_id == AlphaRuleId::R2sStFar && candidate.matched)
    );
}

#[test]
fn default_alpha_registry_registers_live_short_rule_only() {
    let registry = AlphaRegistry::default();

    assert_eq!(registry.rule_ids(), vec![AlphaRuleId::R2sHq]);
}

#[test]
fn config_can_enable_single_alpha_rule_and_override_parameters() {
    let mut config = Config::default();
    config.alpha.live = vec!["R2S-HQ".to_string()];
    config.alpha.rules = BTreeMap::from([(
        "R2S-HQ".to_string(),
        AlphaRuleOverrideConfig {
            risk_bps: Some(9.0),
            max_hold_minutes: Some(7),
            min_liquidity_score: Some(72),
        },
    )]);
    let mut features = base_features();
    features.kline_structure.bias = KlineStructureBias::Short;
    features.kline_structure.setup = KlineStructureSetup::ShortContinuation;
    features.supertrend_1m.direction = MarketDirection::Short;
    features.supertrend_5m.direction = MarketDirection::Short;
    features.pullback = PullbackSnapshot {
        ready: true,
        ema_stack_direction: MarketDirection::Short,
        confirmation_bars_after_touch: 1,
        ..PullbackSnapshot::default()
    };

    let candidates = evaluate_alpha_candidates_with_config(&config, &features);

    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].rule_id, AlphaRuleId::R2sHq);
    assert!(candidates[0].matched);
    assert_eq!(candidates[0].risk_bps, 9.0);
    assert_eq!(candidates[0].max_hold_minutes, 7);
    assert_eq!(candidates[0].min_liquidity_score, 72);
}

#[test]
fn unknown_configured_alpha_rule_is_skipped_without_panicking() {
    let mut config = Config::default();
    config.alpha = AlphaConfig {
        enabled: vec!["NO-SUCH-RULE".to_string(), "R2L-PB-DEEP".to_string()],
        live: Vec::new(),
        paper: Vec::new(),
        research: Vec::new(),
        rules: BTreeMap::new(),
    };

    let candidates = evaluate_alpha_candidates_with_config(&config, &base_features());

    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].rule_id, AlphaRuleId::R2lPbDeep);
}

#[test]
fn selected_alpha_signal_uses_highest_ranked_matched_candidate() {
    let signal = research_alpha_registry()
        .evaluate_signal(&base_features())
        .expect("alpha should match");

    assert_eq!(signal.rule_id, AlphaRuleId::R2lHqPbDeep);
}

#[test]
fn unmatched_alpha_candidates_do_not_report_positive_realtime_expectancy() {
    let mut features = base_features();
    features.kline_structure.bias = KlineStructureBias::Short;
    features.kline_structure.setup = KlineStructureSetup::ShortContinuation;
    features.supertrend_1m.direction = MarketDirection::Short;
    features.supertrend_5m.direction = MarketDirection::Long;
    features.pullback = PullbackSnapshot::default();

    let candidates = research_alpha_registry().evaluate_candidates(&features);

    assert!(candidates.iter().all(|candidate| !candidate.matched));
    assert!(candidates.iter().all(|candidate| candidate.score == 0));
    assert!(
        candidates
            .iter()
            .all(|candidate| candidate.expectancy_grade == AlphaExpectancyGrade::D)
    );
    assert!(
        candidates
            .iter()
            .all(|candidate| candidate.expectancy_r == 0.0)
    );
    assert!(candidates.iter().all(|candidate| candidate.win_rate == 0.0));
}

#[test]
fn final_alpha_selection_prefers_liquidity_confirmed_candidate_over_higher_raw_score() {
    let candidates = vec![
        AlphaCandidate {
            rule_id: AlphaRuleId::R2lHqPbDeep,
            rule_label: AlphaRuleId::R2lHqPbDeep.label().to_string(),
            direction: MarketDirection::Long,
            matched: true,
            score: 92,
            expectancy_grade: AlphaExpectancyGrade::S,
            win_rate: 0.714,
            expectancy_r: 0.297,
            risk_bps: 13.0,
            payout_r: 0.8,
            max_hold_minutes: 10,
            min_liquidity_score: 60,
            reasons: vec!["long candidate".to_string()],
            blockers: Vec::new(),
        },
        AlphaCandidate {
            rule_id: AlphaRuleId::R2sHq,
            rule_label: AlphaRuleId::R2sHq.label().to_string(),
            direction: MarketDirection::Short,
            matched: true,
            score: 95,
            expectancy_grade: AlphaExpectancyGrade::S,
            win_rate: 0.760,
            expectancy_r: 0.408,
            risk_bps: 12.0,
            payout_r: 0.8,
            max_hold_minutes: 10,
            min_liquidity_score: 60,
            reasons: vec!["short candidate".to_string()],
            blockers: Vec::new(),
        },
    ];
    let mut snapshot = liquidity_snapshot(
        DataConfidence::High,
        true,
        DepthPressure::SellStrengthening,
        CvdTrend::Down,
        WallQuality::Absorbing,
    );
    snapshot
        .snapshot
        .liquidity_map
        .monitor
        .as_mut()
        .expect("monitor")
        .wall_events[0]
        .side = LiquiditySide::Above;

    let decision = select_best_alpha_decision(&candidates, &snapshot, 100.0, true)
        .expect("best alpha should be selected");

    assert_eq!(decision.signal.rule_id, AlphaRuleId::R2sHq);
    assert!(decision.liquidity.as_ref().expect("liquidity").confirmed);
    assert!(decision.plan.is_some());
}

#[test]
fn matches_primary_long_alpha_from_feature_snapshot() {
    let signal = research_alpha_registry()
        .evaluate_signal(&base_features())
        .expect("primary long alpha should match");

    assert_eq!(signal.rule_id, AlphaRuleId::R2lHqPbDeep);
    assert_eq!(signal.direction, MarketDirection::Long);
    assert_eq!(signal.risk_bps, 13.0);
    assert_eq!(signal.max_hold_minutes, 10);
    assert!(signal.matched);
}

#[test]
fn matches_alpha_without_fixed_scan_minute_gate() {
    let mut features = base_features();
    features.minute_in_window = 2;

    let signal = research_alpha_registry()
        .evaluate_signal(&features)
        .expect("realtime alpha should match");

    assert_eq!(signal.rule_id, AlphaRuleId::R2lHqPbDeep);
    assert!(
        signal
            .reasons
            .iter()
            .any(|reason| reason.contains("realtime"))
    );
}

#[test]
fn falls_back_to_secondary_pullback_alpha_without_high_quality_filter() {
    let mut features = base_features();
    features.fakeout_rate = 0.3;

    let signal = research_alpha_registry()
        .evaluate_signal(&features)
        .expect("secondary pullback alpha should match");

    assert_eq!(signal.rule_id, AlphaRuleId::R2lPbDeep);
    assert_eq!(signal.risk_bps, 12.0);
}

#[test]
fn matches_supertrend_far_alpha_when_pullback_is_absent() {
    let mut features = base_features();
    features.pullback = PullbackSnapshot::default();

    let signal = research_alpha_registry()
        .evaluate_signal(&features)
        .expect("supertrend alpha should match");

    assert_eq!(signal.rule_id, AlphaRuleId::R2lStFar);
    assert_eq!(signal.direction, MarketDirection::Long);
}

#[test]
fn matches_researched_long_supertrend_upper_alpha() {
    let mut features = base_features();
    features.kline_structure.position_in_range = Some(0.82);

    let candidates = research_alpha_registry().evaluate_candidates(&features);
    let candidate = candidates
        .iter()
        .find(|candidate| candidate.rule_id == AlphaRuleId::R2lHqStUpper)
        .expect("new long research candidate should be present");

    assert!(candidate.matched);
    assert_eq!(candidate.direction, MarketDirection::Long);
    assert_eq!(candidate.risk_bps, 13.0);
    assert_eq!(candidate.max_hold_minutes, 15);
}

#[test]
fn matches_short_high_quality_alpha() {
    let mut features = base_features();
    features.kline_structure.bias = KlineStructureBias::Short;
    features.kline_structure.setup = KlineStructureSetup::ShortContinuation;
    features.supertrend_1m.direction = MarketDirection::Short;
    features.supertrend_5m.direction = MarketDirection::Short;
    features.pullback = PullbackSnapshot {
        ready: true,
        ema_stack_direction: MarketDirection::Short,
        confirmation_bars_after_touch: 1,
        ..PullbackSnapshot::default()
    };

    let signal = evaluate_alpha_signal(&features).expect("short alpha should match");

    assert_eq!(signal.rule_id, AlphaRuleId::R2sHq);
    assert_eq!(signal.direction, MarketDirection::Short);
    assert_eq!(signal.risk_bps, 12.0);
    assert_eq!(signal.max_hold_minutes, 10);
}

#[test]
fn blocks_short_hq_alpha_without_first_pullback_confirmation() {
    let mut features = base_features();
    features.kline_structure.bias = KlineStructureBias::Short;
    features.kline_structure.setup = KlineStructureSetup::ShortContinuation;
    features.supertrend_1m.direction = MarketDirection::Short;
    features.supertrend_5m.direction = MarketDirection::Short;
    features.pullback = PullbackSnapshot {
        ready: true,
        ema_stack_direction: MarketDirection::Short,
        confirmation_bars_after_touch: 3,
        ..PullbackSnapshot::default()
    };

    let candidates = evaluate_alpha_candidates(&features);
    let short_candidate = candidates
        .iter()
        .find(|candidate| candidate.rule_id == AlphaRuleId::R2sHq)
        .expect("short candidate");

    assert!(!short_candidate.matched);
    assert!(
        short_candidate
            .blockers
            .iter()
            .any(|blocker| blocker.contains("short pullback confirmation first"))
    );
}

fn liquidity_snapshot(
    data_confidence: DataConfidence,
    execution_grade: bool,
    depth_pressure: DepthPressure,
    cvd_trend: CvdTrend,
    wall_quality: WallQuality,
) -> LiquidityApiSnapshotV1 {
    let now = Utc::now();
    LiquidityApiSnapshotV1 {
        schema_version: "1".to_string(),
        generated_at: now,
        symbol: "BTCUSDT".to_string(),
        refresh_ms: 500,
        snapshot: LiquiditySnapshotPayloadV1 {
            liquidity_map: LiquidityMap {
                status: LiquidityStatus::Ready,
                orderbook_status: OrderBookStatus::Ready,
                current_price: 100.0,
                current_price_source: CurrentPriceSource::AggTradeLast,
                range_high: Some(101.0),
                range_low: Some(99.0),
                window_open: 100.0,
                window_high: Some(101.0),
                window_low: Some(99.0),
                orderbook_summary: None,
                above: Vec::new(),
                below: Vec::new(),
                structure_profiles: Vec::new(),
                monitor: Some(MonitorSnapshot {
                    data_confidence,
                    orderbook_age_ms: Some(50),
                    trade_flow: Some(TradeFlowSummary {
                        price_change_10s_bps: Some(1.0),
                        price_change_60s_bps: Some(3.0),
                        window_10s: TradeWindowFlow {
                            aggressive_buy_qty: 10.0,
                            aggressive_sell_qty: 6.0,
                            net_qty: 4.0,
                        },
                        window_60s: TradeWindowFlow {
                            aggressive_buy_qty: 20.0,
                            aggressive_sell_qty: 12.0,
                            net_qty: 8.0,
                        },
                        cvd_delta_10s: 4.0,
                        cvd_delta_60s: 8.0,
                        cvd_trend,
                        price_volume_relation: trading_system::liquidity::domain::types::PriceVolumeRelation::Consistent,
                    }),
                    depth_bands: Vec::new(),
                    depth_pressure,
                    wall_events: vec![WallEventSummary {
                        price: 99.8,
                        side: LiquiditySide::Below,
                        notional_usdt: 2_000_000.0,
                        persistence_secs: 120,
                        reliable: true,
                        quality: wall_quality,
                        spoof_risk: SpoofRisk::Low,
                        absorption_signal: AbsorptionSignal::Strong,
                        spoof_score: 0,
                        absorption_score: 5,
                        trade_confirmation_qty: 20.0,
                        refill_ratio: 1.2,
                        reasons: Vec::new(),
                    }],
                }),
            },
            monitor: None,
            high_signal: None,
            pinned_high_signal: None,
            high_signal_display_mode: HighSignalDisplayMode::None,
            orderbook_status: OrderBookStatus::Ready,
            data_confidence,
            latency: LiquidityLatencySnapshot {
                depth: None,
                agg_trade: None,
                book_ticker: None,
                freshest: None,
                max_total_latency_ms: Some(100),
                max_orderbook_age_ms: Some(50),
                is_execution_grade: execution_grade,
            },
            market_clock: MarketClockSnapshot {
                latest_exchange_event_time: Some(now),
                latest_transaction_time: Some(now),
                latest_local_received_at: Some(now),
                engine_processed_at: now,
                emitted_at: now,
            },
            signal_age_ms: Some(100),
            is_execution_grade: execution_grade,
        },
    }
}

fn short_features() -> FeatureSnapshot {
    let mut features = base_features();
    features.kline_structure.bias = KlineStructureBias::Short;
    features.kline_structure.setup = KlineStructureSetup::ShortContinuation;
    features.supertrend_1m.direction = MarketDirection::Short;
    features.supertrend_5m.direction = MarketDirection::Short;
    features.pullback = PullbackSnapshot {
        ready: true,
        ema_stack_direction: MarketDirection::Short,
        confirmation_bars_after_touch: 1,
        ..PullbackSnapshot::default()
    };
    features
}

fn clear_wall_events(snapshot: &mut LiquidityApiSnapshotV1) {
    let monitor = snapshot
        .snapshot
        .liquidity_map
        .monitor
        .as_mut()
        .expect("monitor");
    monitor.wall_events.clear();
}

fn set_regional_liquidity(
    snapshot: &mut LiquidityApiSnapshotV1,
    side: LiquiditySide,
    bid_notional: f64,
    ask_notional: f64,
) {
    snapshot.snapshot.liquidity_map.structure_profiles = vec![StructureLiquidityProfile {
        level_price: if side == LiquiditySide::Above {
            101.0
        } else {
            99.0
        },
        level_side: side,
        level_sources: Vec::new(),
        level_strength: 80,
        level_distance_bps: 5.0,
        bands: vec![NeighborhoodBandProfile {
            band_bps: 5.0,
            visible_bid_qty: bid_notional / 100.0,
            visible_ask_qty: ask_notional / 100.0,
            visible_bid_notional_usdt: bid_notional,
            visible_ask_notional_usdt: ask_notional,
            largest_bid_wall: None,
            largest_ask_wall: None,
        }],
        wall_persistence_secs: 0,
        wall_persistence_state: WallPersistenceState::Absent,
        sweep_risk: trading_system::liquidity::domain::types::SweepRisk::Medium,
        sweep_risk_reasons: Vec::new(),
        wall_disappear_count: 0,
        wall_reappear_count: 0,
        wall_current_notional_usdt: 0.0,
        wall_min_notional_usdt: 0.0,
        wall_max_notional_usdt: 0.0,
        wall_refill_ratio: 0.0,
        wall_recently_disappeared_after_short_life: false,
    }];
}

#[test]
fn confirms_short_alpha_from_regional_liquidity_without_visible_wall() {
    let signal = evaluate_alpha_signal(&short_features()).expect("short alpha should match");
    let mut snapshot = liquidity_snapshot(
        DataConfidence::High,
        true,
        DepthPressure::SellStrengthening,
        CvdTrend::Down,
        WallQuality::Weak,
    );
    clear_wall_events(&mut snapshot);
    set_regional_liquidity(
        &mut snapshot,
        LiquiditySide::Above,
        2_000_000.0,
        16_000_000.0,
    );

    let confirmation = confirm_alpha_liquidity(&signal, &snapshot);

    assert!(confirmation.confirmed);
    assert!(confirmation.score >= 70);
    assert!(
        confirmation
            .notes
            .iter()
            .any(|note| note.contains("supportive wall missing"))
    );
    assert!(
        !confirmation
            .blockers
            .iter()
            .any(|blocker| blocker.contains("supportive wall confirmation missing"))
    );
}

#[test]
fn keeps_execution_grade_as_hard_liquidity_requirement() {
    let signal = evaluate_alpha_signal(&short_features()).expect("short alpha should match");
    let mut snapshot = liquidity_snapshot(
        DataConfidence::High,
        false,
        DepthPressure::SellStrengthening,
        CvdTrend::Down,
        WallQuality::Weak,
    );
    clear_wall_events(&mut snapshot);
    set_regional_liquidity(
        &mut snapshot,
        LiquiditySide::Above,
        2_000_000.0,
        16_000_000.0,
    );

    let confirmation = confirm_alpha_liquidity(&signal, &snapshot);

    assert!(!confirmation.confirmed);
    assert!(
        confirmation
            .blockers
            .iter()
            .any(|blocker| blocker.contains("execution grade"))
    );
}

#[test]
fn confirms_long_alpha_when_liquidity_is_high_quality_and_not_counterflow() {
    let signal = research_alpha_registry()
        .evaluate_signal(&base_features())
        .expect("alpha should match");
    let snapshot = liquidity_snapshot(
        DataConfidence::High,
        true,
        DepthPressure::BuyStrengthening,
        CvdTrend::Up,
        WallQuality::Absorbing,
    );

    let confirmation = confirm_alpha_liquidity(&signal, &snapshot);

    assert!(confirmation.confirmed);
    assert!(confirmation.blockers.is_empty());
}

#[test]
fn blocks_long_alpha_when_liquidity_counterflow_or_spoofed() {
    let signal = research_alpha_registry()
        .evaluate_signal(&base_features())
        .expect("alpha should match");
    let snapshot = liquidity_snapshot(
        DataConfidence::High,
        true,
        DepthPressure::SellStrengthening,
        CvdTrend::Down,
        WallQuality::SuspectSpoof,
    );

    let confirmation = confirm_alpha_liquidity(&signal, &snapshot);

    assert!(!confirmation.confirmed);
    assert!(
        confirmation
            .blockers
            .iter()
            .any(|blocker| blocker.contains("CVD"))
    );
    assert!(
        confirmation
            .blockers
            .iter()
            .any(|blocker| blocker.contains("depth pressure"))
    );
    assert!(
        confirmation
            .blockers
            .iter()
            .any(|blocker| blocker.contains("spoof"))
    );
}

#[test]
fn blocks_alpha_when_required_liquidity_metrics_are_missing() {
    let signal = research_alpha_registry()
        .evaluate_signal(&base_features())
        .expect("alpha should match");
    let mut snapshot = liquidity_snapshot(
        DataConfidence::High,
        true,
        DepthPressure::Unavailable,
        CvdTrend::Up,
        WallQuality::Absorbing,
    );
    let monitor = snapshot
        .snapshot
        .liquidity_map
        .monitor
        .as_mut()
        .expect("monitor");
    monitor.trade_flow = None;

    let confirmation = confirm_alpha_liquidity(&signal, &snapshot);

    assert!(!confirmation.confirmed);
    assert!(
        confirmation
            .blockers
            .iter()
            .any(|blocker| blocker.contains("CVD trade flow unavailable"))
    );
    assert!(
        confirmation
            .blockers
            .iter()
            .any(|blocker| blocker.contains("depth pressure unavailable"))
    );
}
