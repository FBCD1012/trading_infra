use chrono::{TimeZone, Utc};
use std::collections::BTreeMap;
use trading_system::{
    alpha::{
        AlphaCandidate, AlphaExpectancyGrade, AlphaRegistry, AlphaRuleId, confirm_alpha_liquidity,
        evaluate_all_alpha_candidates_with_config, evaluate_alpha_candidates,
        evaluate_alpha_candidates_with_config, evaluate_alpha_signal, select_best_alpha_decision,
        select_best_alpha_decision_for_stage,
    },
    config::{AlphaConfig, AlphaRuleOverrideConfig, AlphaRuleStage, Config},
    liquidity::domain::types::{
        AbsorptionSignal, CurrentPriceSource, CvdTrend, DataConfidence, DepthPressure,
        LiquidationFlowSummary, LiquidationWindowFlow, LiquidityMap, LiquiditySide,
        LiquidityStatus, MonitorSnapshot, MultiWindowFlowState, NeighborhoodBandProfile,
        OrderBookStatus, SpoofRisk, StructureLiquidityProfile, TickVolumeProfileSnapshot,
        TradeFlowSummary, TradeWindowFlow, VolumeProfileNode, VolumeProfilePosition,
        WallEventSummary, WallPersistenceState, WallQuality,
    },
    liquidity::service::contracts::{
        HighSignalDisplayMode, LiquidityApiSnapshotV1, LiquidityLatencySnapshot,
        LiquiditySnapshotPayloadV1, MarketClockSnapshot,
    },
    types::{
        DynamicStructureSnapshot, DynamicStructureState, FeatureSnapshot, KlineStructureBias,
        KlineStructureSetup, KlineStructureSnapshot, MarketDirection, PullbackSnapshot,
        RealtimeMicrostructureSnapshot, StaircasePhase, StaircaseSnapshot, SupertrendSnapshot,
        WavePattern, WaveStructureSnapshot,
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
        AlphaRuleId::E3rLong.label().to_string(),
        AlphaRuleId::E3rLongPbConfirm.label().to_string(),
        AlphaRuleId::E3rShort.label().to_string(),
        AlphaRuleId::E3rShortPbConfirm.label().to_string(),
        AlphaRuleId::R2lHqPbDeep.label().to_string(),
        AlphaRuleId::R2lHqPbDeepConfirm.label().to_string(),
        AlphaRuleId::R2lHqStUpper.label().to_string(),
        AlphaRuleId::R2lPbDeep.label().to_string(),
        AlphaRuleId::R2lStFar.label().to_string(),
        AlphaRuleId::R2sHq.label().to_string(),
        AlphaRuleId::R2sStFar.label().to_string(),
        AlphaRuleId::S2cShortOiDepthCvd.label().to_string(),
    ];
    AlphaRegistry::from_config(&config)
}

#[test]
fn evaluates_all_alpha_rules_instead_of_short_circuiting_on_first_match() {
    let candidates = research_alpha_registry().evaluate_candidates(&base_features());

    assert_eq!(candidates.len(), 12);
    assert_eq!(
        candidates
            .iter()
            .map(|candidate| candidate.rule_id)
            .collect::<Vec<_>>(),
        vec![
            AlphaRuleId::E3rLong,
            AlphaRuleId::E3rLongPbConfirm,
            AlphaRuleId::E3rShort,
            AlphaRuleId::E3rShortPbConfirm,
            AlphaRuleId::R2lHqPbDeep,
            AlphaRuleId::R2lHqPbDeepConfirm,
            AlphaRuleId::R2lHqStUpper,
            AlphaRuleId::R2lPbDeep,
            AlphaRuleId::R2lStFar,
            AlphaRuleId::R2sHq,
            AlphaRuleId::R2sStFar,
            AlphaRuleId::S2cShortOiDepthCvd,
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
fn alpha_candidate_json_omits_tp_sl_and_variable_horizon_fields() {
    let candidate = research_alpha_registry()
        .evaluate_candidates(&base_features())
        .into_iter()
        .next()
        .expect("alpha candidate");
    let json = serde_json::to_value(candidate).expect("serialize alpha candidate");

    for removed in ["risk_bps", "payout_r", "max_hold_minutes"] {
        assert!(
            json.get(removed).is_none(),
            "legacy field remained: {removed}"
        );
    }
}

#[test]
fn paper_config_includes_second_confirmation_short_divergence_rule() {
    let config = Config::load("config.yaml").expect("config should load");

    assert_eq!(
        config
            .alpha
            .stage_for_rule_id(AlphaRuleId::S2cShortOiDepthCvd),
        Some(AlphaRuleStage::Paper)
    );
    assert!(
        config
            .alpha
            .active_rule_labels()
            .contains(&AlphaRuleId::S2cShortOiDepthCvd.label().to_string())
    );
}

#[test]
fn paper_config_includes_msr_reversal_without_promoting_it_live() {
    let config = Config::load("config.yaml").expect("config should load");

    assert_eq!(
        config.alpha.stage_for_rule_id(AlphaRuleId::MsrRevLong),
        Some(AlphaRuleStage::Paper)
    );
    assert!(!config.alpha.live.contains(&"MSR-REV-LONG".to_string()));
}

#[test]
fn msr_reversal_matches_extracted_realtime_orderbook_state() {
    let mut config = Config::default();
    config.alpha.paper = vec![AlphaRuleId::MsrRevLong.label().to_string()];

    let candidate = evaluate_alpha_candidates_with_config(&config, &msr_rev_long_features())
        .into_iter()
        .next()
        .expect("MSR reversal candidate");

    assert_eq!(candidate.rule_id, AlphaRuleId::MsrRevLong);
    assert_eq!(candidate.direction, MarketDirection::Long);
    assert!(candidate.matched, "blockers={:?}", candidate.blockers);
    assert!((candidate.win_rate - 0.635).abs() < 1e-9);
    assert!((candidate.expectancy_r - 0.143).abs() < 1e-9);
}

#[test]
fn realtime_microstructure_keeps_legacy_feature_json_readable() {
    let legacy = serde_json::json!({
        "ready": true,
        "cvd_trend": "Down",
        "cvd_delta_60s": -12.0,
        "depth_pressure": "Mixed",
        "liquidation_net_10m_usdt": null,
        "liquidation_long_10m_usdt": null,
        "liquidation_short_10m_usdt": null,
        "volume_profile_delta_10m": null,
        "price_cvd_divergence": null,
        "depth_support_per_min": null,
        "oi_change_bps_per_min": null,
        "generated_at_ms": null
    });

    let snapshot: RealtimeMicrostructureSnapshot =
        serde_json::from_value(legacy).expect("legacy microstructure snapshot");

    assert_eq!(snapshot.flow_state, None);
    assert!(!snapshot.execution_grade);
    assert_eq!(snapshot.max_latency_ms, None);
}

#[test]
fn msr_reversal_rejects_non_high_volatility_or_slow_context() {
    let mut config = Config::default();
    config.alpha.paper = vec![AlphaRuleId::MsrRevLong.label().to_string()];
    let mut features = msr_rev_long_features();
    features.microstructure.price_change_60s_bps = Some(-4.9);
    features.microstructure.max_latency_ms = Some(501);

    let candidate = evaluate_alpha_candidates_with_config(&config, &features)
        .into_iter()
        .next()
        .expect("MSR reversal candidate");

    assert!(!candidate.matched);
    assert!(
        candidate
            .blockers
            .iter()
            .any(|blocker| blocker.contains("60s high volatility"))
    );
    assert!(
        candidate
            .blockers
            .iter()
            .any(|blocker| blocker.contains("fast liquidity latency"))
    );
}

#[test]
fn msr_reversal_rejects_wrong_flow_depth_or_value_area() {
    let mut config = Config::default();
    config.alpha.paper = vec![AlphaRuleId::MsrRevLong.label().to_string()];
    let mut features = msr_rev_long_features();
    features.microstructure.flow_state = Some(MultiWindowFlowState::LateChaseRisk);
    features.microstructure.depth_pressure = Some(DepthPressure::BuyStrengthening);
    features.microstructure.vp_10m_position = Some(VolumeProfilePosition::InsideValueArea);

    let candidate = evaluate_alpha_candidates_with_config(&config, &features)
        .into_iter()
        .next()
        .expect("MSR reversal candidate");

    assert!(!candidate.matched);
    assert!(
        candidate
            .blockers
            .iter()
            .any(|blocker| blocker.contains("EffectiveImpulse"))
    );
    assert!(
        candidate
            .blockers
            .iter()
            .any(|blocker| blocker.contains("mixed depth pressure"))
    );
    assert!(
        candidate
            .blockers
            .iter()
            .any(|blocker| blocker.contains("below 10m value area"))
    );
}

#[test]
fn msr_reversal_liquidity_confirmation_treats_down_cvd_as_the_reversal_premise() {
    let mut config = Config::default();
    config.alpha.paper = vec![AlphaRuleId::MsrRevLong.label().to_string()];
    let signal = evaluate_alpha_candidates_with_config(&config, &msr_rev_long_features())
        .into_iter()
        .next()
        .and_then(AlphaCandidate::into_signal)
        .expect("matched MSR reversal signal");
    let mut snapshot = liquidity_snapshot(
        DataConfidence::High,
        true,
        DepthPressure::Mixed,
        CvdTrend::Down,
        WallQuality::Confirmed,
    );
    set_trade_flow(
        &mut snapshot,
        CvdTrend::Down,
        -42.0,
        Some(-2.0),
        Some(-6.0),
        40.0,
        82.0,
    );
    snapshot
        .snapshot
        .liquidity_map
        .monitor
        .as_mut()
        .expect("monitor")
        .trade_flow
        .as_mut()
        .expect("trade flow")
        .multi_window_flow_state = MultiWindowFlowState::EffectiveImpulse;
    set_volume_profiles(
        &mut snapshot,
        vec![volume_profile(
            600,
            VolumeProfilePosition::BelowValueArea,
            -100.0,
            None,
            Some(101.0),
        )],
    );

    let confirmation = confirm_alpha_liquidity(&signal, &snapshot);

    assert!(
        confirmation.confirmed,
        "blockers={:?}",
        confirmation.blockers
    );
    assert!(
        !confirmation
            .blockers
            .iter()
            .any(|blocker| blocker.contains("counter to long"))
    );
}

#[test]
fn second_confirmation_short_divergence_rule_matches_paper_candidate() {
    let mut config = Config::default();
    config.alpha.paper = vec![AlphaRuleId::S2cShortOiDepthCvd.label().to_string()];
    let mut features = short_features();
    features.minute_in_window = 3;
    features.oi_change_5m = 0.0;
    features.futures_ret_5m = -0.0012;
    features.spot_ret_5m = -0.0010;
    features.window_ret = -0.0008;
    features.kline_structure.position_in_range = Some(0.42);
    features.pullback.confirmation_bars_after_touch = 2;
    features.dynamic_structure.stall_bars_3 = 1;
    features.microstructure = RealtimeMicrostructureSnapshot {
        ready: true,
        cvd_trend: Some(CvdTrend::Down),
        cvd_delta_60s: Some(-18.0),
        depth_pressure: Some(DepthPressure::SellStrengthening),
        liquidation_net_10m_usdt: Some(0.0),
        liquidation_long_10m_usdt: Some(0.0),
        liquidation_short_10m_usdt: Some(0.0),
        volume_profile_delta_10m: Some(-120.0),
        price_cvd_divergence: Some(1.0),
        depth_support_per_min: Some(-1.0),
        oi_change_bps_per_min: Some(0.35),
        generated_at_ms: Some(features.ts),
        ..RealtimeMicrostructureSnapshot::default()
    };

    let candidate = evaluate_alpha_candidates_with_config(&config, &features).remove(0);

    assert_eq!(candidate.rule_id, AlphaRuleId::S2cShortOiDepthCvd);
    assert!(candidate.matched);
    assert!(candidate.win_rate >= 0.80);
}

#[test]
fn second_confirmation_short_divergence_rule_requires_realtime_microstructure() {
    let mut config = Config::default();
    config.alpha.paper = vec![AlphaRuleId::S2cShortOiDepthCvd.label().to_string()];
    let mut features = short_features();
    features.minute_in_window = 3;
    features.oi_change_5m = 0.35;
    features.futures_ret_5m = -0.0012;
    features.spot_ret_5m = -0.0010;
    features.window_ret = -0.0008;
    features.kline_structure.position_in_range = Some(0.42);
    features.pullback.confirmation_bars_after_touch = 2;
    features.dynamic_structure.stall_bars_3 = 1;

    let candidate = evaluate_alpha_candidates_with_config(&config, &features).remove(0);

    assert!(!candidate.matched);
    assert!(
        candidate
            .blockers
            .iter()
            .any(|blocker| { blocker.contains("realtime microstructure ready") })
    );
}

#[test]
fn second_confirmation_short_divergence_rule_blocks_released_lower_edge_chase() {
    let mut config = Config::default();
    config.alpha.paper = vec![AlphaRuleId::S2cShortOiDepthCvd.label().to_string()];
    let mut features = short_features();
    features.oi_change_5m = 0.35;
    features.futures_ret_5m = -0.0060;
    features.spot_ret_5m = -0.0055;
    features.kline_structure.position_in_range = Some(0.04);
    features.supertrend_1m.distance_bps = Some(90.0);

    let candidate = evaluate_alpha_candidates_with_config(&config, &features).remove(0);

    assert!(!candidate.matched);
    assert!(
        candidate
            .blockers
            .iter()
            .any(|blocker| { blocker.contains("price not fully released from 35K lower edge") })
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
    features.dynamic_structure = DynamicStructureSnapshot {
        ready: true,
        direction: MarketDirection::Short,
        state: DynamicStructureState::ShortAcceleration,
        price_push_3m_bps: -12.0,
        price_push_5m_bps: -24.0,
        supertrend_distance_bps: Some(34.0),
        supertrend_distance_delta_3m_bps: Some(4.0),
        lower_low_count_5: 3,
        higher_high_count_5: 0,
        stall_bars_3: 0,
    };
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
fn researched_e3r_long_rule_matches_three_push_pullback_sentiment() {
    let mut features = base_features();
    features.wave_structure = WaveStructureSnapshot {
        ready: true,
        pattern: WavePattern::ThreePushPullbackLong,
        direction: MarketDirection::Long,
        impulse_bps: 90.0,
        pullback_bps: 25.0,
        pullback_retrace: Some(0.28),
        sentiment_score: 70,
    };

    let candidates = research_alpha_registry().evaluate_candidates(&features);

    assert!(
        candidates
            .iter()
            .any(|candidate| candidate.rule_id == AlphaRuleId::E3rLong && candidate.matched)
    );
}

#[test]
fn researched_e3r_long_pullback_confirm_matches_strong_subfilter() {
    let mut features = base_features();
    features.ts = Utc
        .with_ymd_and_hms(2026, 6, 22, 2, 0, 0)
        .unwrap()
        .timestamp_millis();
    features.ema7 = 100.0;
    features.atr = 0.10;
    features.wave_structure = WaveStructureSnapshot {
        ready: true,
        pattern: WavePattern::ThreePushPullbackLong,
        direction: MarketDirection::Long,
        impulse_bps: 90.0,
        pullback_bps: 25.0,
        pullback_retrace: Some(0.28),
        sentiment_score: 70,
    };
    features.pullback = PullbackSnapshot {
        ready: true,
        ema_stack_direction: MarketDirection::Long,
        depth_bps: Some(24.0),
        touched_ema25: true,
        touched_supertrend: false,
        reclaimed_ema7: true,
        confirmation_bars_after_touch: 3,
    };

    let candidates = research_alpha_registry().evaluate_candidates(&features);

    assert!(
        candidates.iter().any(
            |candidate| candidate.rule_id == AlphaRuleId::E3rLongPbConfirm && candidate.matched
        )
    );
}

#[test]
fn researched_e3r_short_rule_matches_three_push_pullback_sentiment() {
    let mut features = short_features();
    features.wave_structure = WaveStructureSnapshot {
        ready: true,
        pattern: WavePattern::ThreePushPullbackShort,
        direction: MarketDirection::Short,
        impulse_bps: 90.0,
        pullback_bps: 25.0,
        pullback_retrace: Some(0.28),
        sentiment_score: 70,
    };

    let candidates = research_alpha_registry().evaluate_candidates(&features);

    assert!(
        candidates
            .iter()
            .any(|candidate| candidate.rule_id == AlphaRuleId::E3rShort && candidate.matched)
    );
}

#[test]
fn researched_e3r_short_pullback_confirm_matches_strong_subfilter() {
    let mut features = short_features();
    features.ts = Utc
        .with_ymd_and_hms(2026, 6, 22, 15, 0, 0)
        .unwrap()
        .timestamp_millis();
    features.ema7 = 100.0;
    features.atr = 0.10;
    features.wave_structure = WaveStructureSnapshot {
        ready: true,
        pattern: WavePattern::ThreePushPullbackShort,
        direction: MarketDirection::Short,
        impulse_bps: 90.0,
        pullback_bps: 25.0,
        pullback_retrace: Some(0.28),
        sentiment_score: 70,
    };
    features.pullback = PullbackSnapshot {
        ready: true,
        ema_stack_direction: MarketDirection::Short,
        depth_bps: Some(24.0),
        touched_ema25: true,
        touched_supertrend: false,
        reclaimed_ema7: true,
        confirmation_bars_after_touch: 3,
    };

    let candidates = research_alpha_registry().evaluate_candidates(&features);

    assert!(
        candidates.iter().any(
            |candidate| candidate.rule_id == AlphaRuleId::E3rShortPbConfirm && candidate.matched
        )
    );
}

#[test]
fn default_alpha_registry_registers_live_short_rule_only() {
    let registry = AlphaRegistry::default();

    assert_eq!(registry.rule_ids(), vec![AlphaRuleId::R2sHq]);
}

#[test]
fn default_config_registry_evaluates_all_live_and_paper_rules() {
    let config = Config::load("config.yaml").expect("config.yaml should load");
    let registry = AlphaRegistry::from_config(&config);

    assert_eq!(
        registry.rule_ids(),
        vec![
            AlphaRuleId::R2sHq,
            AlphaRuleId::R2sStFar,
            AlphaRuleId::S2cShortOiDepthCvd,
            AlphaRuleId::MsrRevLong,
        ]
    );
}

#[test]
fn all_stage_realtime_registry_evaluates_every_configured_rule_once() {
    let config = Config::load("config.yaml").expect("config.yaml should load");

    let candidates =
        evaluate_all_alpha_candidates_with_config(&config, &FeatureSnapshot::default());
    let ids = candidates
        .iter()
        .map(|candidate| candidate.rule_id)
        .collect::<Vec<_>>();
    let unique = ids
        .iter()
        .copied()
        .collect::<std::collections::HashSet<_>>();

    assert_eq!(ids.len(), AlphaRuleId::default_order().len());
    assert_eq!(unique.len(), ids.len());
    assert!(ids.contains(&AlphaRuleId::R2sHq));
    assert!(ids.contains(&AlphaRuleId::MsrRevLong));
    assert!(ids.contains(&AlphaRuleId::SseShortBreak));
}

#[test]
fn staircase_rule_ids_parse_and_remain_research_only() {
    assert_eq!(
        "SSE-LONG-CONT".parse::<AlphaRuleId>().unwrap(),
        AlphaRuleId::SseLongCont
    );
    assert_eq!(
        "SSE-SHORT-BREAK".parse::<AlphaRuleId>().unwrap(),
        AlphaRuleId::SseShortBreak
    );
    let config = Config::load("config.yaml").expect("config.yaml should load");

    assert_eq!(
        config.alpha.stage_for_rule_id(AlphaRuleId::SseLongCont),
        Some(AlphaRuleStage::Research)
    );
    assert_eq!(
        config.alpha.stage_for_rule_id(AlphaRuleId::SseShortBreak),
        Some(AlphaRuleStage::Research)
    );
    assert!(
        !AlphaRegistry::from_config(&config)
            .rule_ids()
            .contains(&AlphaRuleId::SseLongCont)
    );
    assert_eq!(
        AlphaRegistry::research_from_config(&config).rule_ids(),
        vec![
            AlphaRuleId::E3rLong,
            AlphaRuleId::E3rShort,
            AlphaRuleId::E3rLongPbConfirm,
            AlphaRuleId::E3rShortPbConfirm,
            AlphaRuleId::R2lHqPbDeep,
            AlphaRuleId::R2lHqPbDeepConfirm,
            AlphaRuleId::R2lStFar,
            AlphaRuleId::R2lPbDeep,
            AlphaRuleId::R2lHqStUpper,
            AlphaRuleId::SseLongCont,
            AlphaRuleId::SseShortBreak,
        ]
    );
}

#[test]
fn staircase_long_rule_matches_continuation_only() {
    let mut config = Config::default();
    config.alpha.research = vec![AlphaRuleId::SseLongCont.label().to_string()];
    let registry = AlphaRegistry::research_from_config(&config);
    let mut features = base_features();
    features.staircase = StaircaseSnapshot {
        ready: true,
        phase: StaircasePhase::Continuation,
        push_count: 3,
        rising_low_count: 2,
        pullback_retrace: Some(0.12),
        base_bars: 3,
        quality_score: 80,
        ..StaircaseSnapshot::default()
    };

    let candidate = registry.evaluate_candidates(&features).remove(0);

    assert!(candidate.matched);
    assert_eq!(candidate.rule_id, AlphaRuleId::SseLongCont);
    assert_eq!(candidate.direction, MarketDirection::Long);
}

#[test]
fn staircase_short_rule_requires_confirmed_breakdown() {
    let mut config = Config::default();
    config.alpha.research = vec![AlphaRuleId::SseShortBreak.label().to_string()];
    let registry = AlphaRegistry::research_from_config(&config);
    let mut features = base_features();
    features.ts = Utc
        .with_ymd_and_hms(2026, 6, 29, 15, 0, 0)
        .unwrap()
        .timestamp_millis();
    features.staircase = StaircaseSnapshot {
        ready: true,
        phase: StaircasePhase::Breakdown,
        phase_started: true,
        push_count: 4,
        rising_low_count: 3,
        peak_supertrend_distance_bps: Some(55.0),
        impulse_bps: 80.0,
        base_bars: 8,
        trigger_volume_ratio_20: 1.2,
        trigger_bar_return_bps: -8.0,
        breakdown_age_bars: Some(0),
        breakdown_confirmed: true,
        quality_score: 85,
        ..StaircaseSnapshot::default()
    };

    let matched = registry.evaluate_candidates(&features).remove(0);
    assert!(matched.matched);
    assert_eq!(matched.direction, MarketDirection::Short);

    features.staircase.breakdown_confirmed = false;
    let blocked = registry.evaluate_candidates(&features).remove(0);
    assert!(!blocked.matched);
    assert!(
        blocked
            .blockers
            .iter()
            .any(|blocker| blocker.contains("confirmed last-base breakdown"))
    );
}

#[test]
fn staircase_short_rule_rejects_breakdown_after_two_confirmation_bars() {
    let mut config = Config::default();
    config.alpha.research = vec![AlphaRuleId::SseShortBreak.label().to_string()];
    let registry = AlphaRegistry::research_from_config(&config);
    let mut features = base_features();
    features.ts = Utc
        .with_ymd_and_hms(2026, 6, 29, 15, 0, 0)
        .unwrap()
        .timestamp_millis();
    features.staircase = StaircaseSnapshot {
        ready: true,
        phase: StaircasePhase::Breakdown,
        phase_started: true,
        push_count: 3,
        rising_low_count: 2,
        peak_supertrend_distance_bps: Some(50.0),
        impulse_bps: 60.0,
        base_bars: 8,
        trigger_volume_ratio_20: 1.2,
        trigger_bar_return_bps: -5.0,
        breakdown_age_bars: Some(3),
        breakdown_confirmed: true,
        quality_score: 80,
        ..StaircaseSnapshot::default()
    };

    let candidate = registry.evaluate_candidates(&features).remove(0);

    assert!(!candidate.matched);
    assert!(
        candidate
            .blockers
            .iter()
            .any(|blocker| blocker.contains("breakdown age <=2 bars"))
    );
}

#[test]
fn staircase_short_rule_blocks_outside_us_session_or_without_volume() {
    let mut config = Config::default();
    config.alpha.research = vec![AlphaRuleId::SseShortBreak.label().to_string()];
    let registry = AlphaRegistry::research_from_config(&config);
    let mut features = base_features();
    features.ts = Utc
        .with_ymd_and_hms(2026, 6, 29, 4, 0, 0)
        .unwrap()
        .timestamp_millis();
    features.staircase = StaircaseSnapshot {
        ready: true,
        phase: StaircasePhase::Breakdown,
        phase_started: true,
        push_count: 3,
        rising_low_count: 2,
        peak_supertrend_distance_bps: Some(50.0),
        impulse_bps: 60.0,
        base_bars: 8,
        trigger_volume_ratio_20: 0.8,
        trigger_bar_return_bps: -5.0,
        breakdown_confirmed: true,
        quality_score: 80,
        ..StaircaseSnapshot::default()
    };

    let candidate = registry.evaluate_candidates(&features).remove(0);

    assert!(!candidate.matched);
    assert!(
        candidate
            .blockers
            .iter()
            .any(|blocker| blocker.contains("US session"))
    );
    assert!(
        candidate
            .blockers
            .iter()
            .any(|blocker| blocker.contains("20-bar volume ratio >=1"))
    );
}

#[test]
fn config_can_enable_single_alpha_rule_and_override_parameters() {
    let mut config = Config::default();
    config.alpha.enabled = vec!["R2S-HQ".to_string()];
    config.alpha.rules = BTreeMap::from([(
        "R2S-HQ".to_string(),
        AlphaRuleOverrideConfig {
            min_liquidity_score: Some(72),
        },
    )]);
    let mut features = base_features();
    features.kline_structure.bias = KlineStructureBias::Short;
    features.kline_structure.setup = KlineStructureSetup::ShortContinuation;
    features.kline_structure.position_in_range = Some(0.2);
    features.supertrend_1m.direction = MarketDirection::Short;
    features.supertrend_1m.distance_bps = Some(35.0);
    features.supertrend_5m.direction = MarketDirection::Short;
    features.supertrend_5m.distance_bps = Some(42.0);
    features.dynamic_structure = DynamicStructureSnapshot {
        ready: true,
        direction: MarketDirection::Short,
        state: DynamicStructureState::ShortAcceleration,
        price_push_3m_bps: -12.0,
        price_push_5m_bps: -24.0,
        supertrend_distance_bps: Some(35.0),
        supertrend_distance_delta_3m_bps: Some(4.0),
        lower_low_count_5: 3,
        higher_high_count_5: 0,
        stall_bars_3: 0,
    };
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
    assert_eq!(candidates[0].min_liquidity_score, 72);
}

#[test]
fn unknown_configured_alpha_rule_is_skipped_without_panicking() {
    let mut config = Config::default();
    config.alpha = AlphaConfig {
        enabled: vec!["NO-SUCH-RULE".to_string(), "R2L-PB-DEEP".to_string()],
        ..AlphaConfig::default()
    };

    let candidates = evaluate_alpha_candidates_with_config(&config, &base_features());

    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].rule_id, AlphaRuleId::R2lPbDeep);
}

#[test]
fn live_and_paper_candidates_are_selected_independently() {
    let config = Config::load("config.yaml").expect("config should load");
    let candidates = evaluate_alpha_candidates_with_config(&config, &short_features());
    let snapshot = liquidity_snapshot(
        DataConfidence::High,
        true,
        DepthPressure::SellStrengthening,
        CvdTrend::Down,
        WallQuality::Absorbing,
    );

    let live = select_best_alpha_decision_for_stage(
        &config,
        AlphaRuleStage::Live,
        &candidates,
        &snapshot,
        100.0,
        true,
        &[],
    )
    .expect("live alpha should be selected");
    let paper = select_best_alpha_decision_for_stage(
        &config,
        AlphaRuleStage::Paper,
        &candidates,
        &snapshot,
        100.0,
        true,
        &[],
    )
    .expect("paper alpha should be selected");

    assert_eq!(live.signal.rule_id, AlphaRuleId::R2sHq);
    assert_eq!(paper.signal.rule_id, AlphaRuleId::R2sStFar);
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

    let decision = select_best_alpha_decision(&candidates, &snapshot, 100.0, true, &[])
        .expect("best alpha should be selected");

    assert_eq!(decision.signal.rule_id, AlphaRuleId::R2sHq);
    assert!(decision.liquidity.as_ref().expect("liquidity").confirmed);
    assert!(decision.plan.is_some());
}

#[test]
fn final_alpha_selection_surfaces_strategy_health_blockers() {
    let candidates = vec![AlphaCandidate {
        rule_id: AlphaRuleId::R2sHq,
        rule_label: AlphaRuleId::R2sHq.label().to_string(),
        direction: MarketDirection::Short,
        matched: true,
        score: 88,
        expectancy_grade: AlphaExpectancyGrade::A,
        win_rate: 0.702,
        expectancy_r: 0.277,
        min_liquidity_score: 60,
        reasons: vec!["short candidate".to_string()],
        blockers: Vec::new(),
    }];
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

    let decision = select_best_alpha_decision(
        &candidates,
        &snapshot,
        100.0,
        false,
        &["OI age=500s>120s".to_string()],
    )
    .expect("best alpha should be selected");

    assert!(
        decision
            .blockers
            .contains(&"策略数据未就绪：OI age=500s>120s".to_string())
    );
}

#[test]
fn matches_primary_long_alpha_from_feature_snapshot() {
    let signal = research_alpha_registry()
        .evaluate_signal(&base_features())
        .expect("primary long alpha should match");

    assert_eq!(signal.rule_id, AlphaRuleId::R2lHqPbDeep);
    assert_eq!(signal.direction, MarketDirection::Long);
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
fn blocks_short_supertrend_far_when_dynamic_structure_is_exhausted() {
    let mut features = short_features();
    features.pullback = PullbackSnapshot::default();
    features.dynamic_structure.state = DynamicStructureState::ShortExhaustion;
    features.dynamic_structure.price_push_3m_bps = 2.0;
    features.dynamic_structure.stall_bars_3 = 3;

    let candidate = research_alpha_registry()
        .evaluate_candidates(&features)
        .into_iter()
        .find(|candidate| candidate.rule_id == AlphaRuleId::R2sStFar)
        .expect("R2S-ST-FAR candidate should exist");

    assert!(!candidate.matched);
    assert!(
        candidate
            .blockers
            .iter()
            .any(|blocker| blocker.contains("dynamic short continuation"))
    );
}

#[test]
fn blocks_short_supertrend_far_near_event_window_end() {
    let mut features = short_features();
    features.minute_in_window = 9;

    let candidate = research_alpha_registry()
        .evaluate_candidates(&features)
        .into_iter()
        .find(|candidate| candidate.rule_id == AlphaRuleId::R2sStFar)
        .expect("R2S-ST-FAR candidate should exist");

    assert!(!candidate.matched);
    assert!(
        candidate
            .blockers
            .iter()
            .any(|blocker| blocker.contains("not late-window chase"))
    );
}

#[test]
fn blocks_short_supertrend_far_after_price_is_too_deep_in_35k_range() {
    let mut features = short_features();
    features.minute_in_window = 5;
    features.kline_structure.position_in_range = Some(0.04);
    features.supertrend_1m.distance_bps = Some(64.0);

    let candidate = research_alpha_registry()
        .evaluate_candidates(&features)
        .into_iter()
        .find(|candidate| candidate.rule_id == AlphaRuleId::R2sStFar)
        .expect("R2S-ST-FAR candidate should exist");

    assert!(!candidate.matched);
    assert!(
        candidate
            .blockers
            .iter()
            .any(|blocker| blocker.contains("not deep 35K lower-edge chase"))
    );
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
}

#[test]
fn blocks_short_high_quality_alpha_when_five_minute_flow_is_long() {
    let mut features = short_features();
    features.futures_ret_5m = 0.0012;
    features.spot_ret_5m = 0.0008;
    features.futures_spot_spread = 0.0002;

    let candidate = research_alpha_registry()
        .evaluate_candidates(&features)
        .into_iter()
        .find(|candidate| candidate.rule_id == AlphaRuleId::R2sHq)
        .expect("R2S-HQ candidate should exist");

    assert!(!candidate.matched);
    assert!(
        candidate
            .blockers
            .iter()
            .any(|blocker| blocker.contains("5m flow not long"))
    );
}

#[test]
fn blocks_short_high_quality_alpha_when_lower_edge_is_already_extended() {
    let mut features = short_features();
    features.kline_structure.position_in_range = Some(0.06);
    features.supertrend_1m.distance_bps = Some(22.0);

    let candidate = research_alpha_registry()
        .evaluate_candidates(&features)
        .into_iter()
        .find(|candidate| candidate.rule_id == AlphaRuleId::R2sHq)
        .expect("R2S-HQ candidate should exist");

    assert!(!candidate.matched);
    assert!(
        candidate
            .blockers
            .iter()
            .any(|blocker| blocker.contains("not extended 35K lower-edge chase"))
    );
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
                        realized_volatility_60s_bps: None,
                        realized_volatility_180s_bps: None,
                        realized_volatility_600s_bps: None,
                        realized_volatility: Default::default(),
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
                        flow_windows: Vec::new(),
                        flow_decay_score: 0.0,
                        multi_window_flow_state: trading_system::liquidity::domain::types::MultiWindowFlowState::Unavailable,
                    }),
                    tick_volume_profile: None,
                    volume_profiles: Vec::new(),
                    liquidation_flow: None,
                    estimated_liquidation_map: None,
                    retail_crowding: None,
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
            closed_kline_health: Default::default(),
            recent_agg_trades: Vec::new(),
            depth_behavior: None,
            open_interest: trading_system::open_interest::OpenInterestSnapshotV1::default(),
            signal_age_ms: Some(100),
            is_execution_grade: execution_grade,
        },
    }
}

fn short_features() -> FeatureSnapshot {
    let mut features = base_features();
    features.kline_structure.bias = KlineStructureBias::Short;
    features.kline_structure.setup = KlineStructureSetup::ShortContinuation;
    features.kline_structure.position_in_range = Some(0.2);
    features.supertrend_1m.direction = MarketDirection::Short;
    features.supertrend_1m.distance_bps = Some(35.0);
    features.supertrend_5m.direction = MarketDirection::Short;
    features.supertrend_5m.distance_bps = Some(42.0);
    features.dynamic_structure = DynamicStructureSnapshot {
        ready: true,
        direction: MarketDirection::Short,
        state: DynamicStructureState::ShortAcceleration,
        price_push_3m_bps: -12.0,
        price_push_5m_bps: -24.0,
        supertrend_distance_bps: Some(35.0),
        supertrend_distance_delta_3m_bps: Some(4.0),
        lower_low_count_5: 3,
        higher_high_count_5: 0,
        stall_bars_3: 0,
    };
    features.pullback = PullbackSnapshot {
        ready: true,
        ema_stack_direction: MarketDirection::Short,
        confirmation_bars_after_touch: 1,
        ..PullbackSnapshot::default()
    };
    features
}

fn msr_rev_long_features() -> FeatureSnapshot {
    FeatureSnapshot {
        microstructure: RealtimeMicrostructureSnapshot {
            ready: true,
            cvd_trend: Some(CvdTrend::Down),
            cvd_delta_60s: Some(-42.0),
            depth_pressure: Some(DepthPressure::Mixed),
            flow_state: Some(MultiWindowFlowState::EffectiveImpulse),
            vp_10m_position: Some(VolumeProfilePosition::BelowValueArea),
            price_change_60s_bps: Some(-6.0),
            data_confidence: Some(DataConfidence::High),
            execution_grade: true,
            max_latency_ms: Some(120),
            orderbook_age_ms: Some(90),
            ..RealtimeMicrostructureSnapshot::default()
        },
        ..FeatureSnapshot::default()
    }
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

fn set_liquidation_flow(
    snapshot: &mut LiquidityApiSnapshotV1,
    long_1m: f64,
    short_1m: f64,
    long_5m: f64,
    short_5m: f64,
    last_side: &str,
) {
    let monitor = snapshot
        .snapshot
        .liquidity_map
        .monitor
        .as_mut()
        .expect("monitor");
    monitor.liquidation_flow = Some(LiquidationFlowSummary {
        window_1m: LiquidationWindowFlow {
            long_liq_usdt: long_1m,
            short_liq_usdt: short_1m,
            net_long_minus_short_usdt: long_1m - short_1m,
            event_count: 2,
        },
        window_5m: LiquidationWindowFlow {
            long_liq_usdt: long_5m,
            short_liq_usdt: short_5m,
            net_long_minus_short_usdt: long_5m - short_5m,
            event_count: 4,
        },
        window_10m: LiquidationWindowFlow {
            long_liq_usdt: long_5m,
            short_liq_usdt: short_5m,
            net_long_minus_short_usdt: long_5m - short_5m,
            event_count: 4,
        },
        largest_liq_usdt_5m: long_5m.max(short_5m),
        largest_liq_usdt_10m: long_5m.max(short_5m),
        last_side: Some(last_side.to_string()),
        last_notional_usdt: Some(long_1m.max(short_1m)),
        last_age_ms: Some(1_000),
    });
}

fn set_trade_flow(
    snapshot: &mut LiquidityApiSnapshotV1,
    cvd_trend: CvdTrend,
    cvd_delta_60s: f64,
    price_change_10s_bps: Option<f64>,
    price_change_60s_bps: Option<f64>,
    aggressive_buy_qty_60s: f64,
    aggressive_sell_qty_60s: f64,
) {
    let monitor = snapshot
        .snapshot
        .liquidity_map
        .monitor
        .as_mut()
        .expect("monitor");
    monitor.trade_flow = Some(TradeFlowSummary {
        price_change_10s_bps,
        price_change_60s_bps,
        realized_volatility_60s_bps: None,
        realized_volatility_180s_bps: None,
        realized_volatility_600s_bps: None,
        realized_volatility: Default::default(),
        window_10s: TradeWindowFlow {
            aggressive_buy_qty: aggressive_buy_qty_60s / 6.0,
            aggressive_sell_qty: aggressive_sell_qty_60s / 6.0,
            net_qty: (aggressive_buy_qty_60s - aggressive_sell_qty_60s) / 6.0,
        },
        window_60s: TradeWindowFlow {
            aggressive_buy_qty: aggressive_buy_qty_60s,
            aggressive_sell_qty: aggressive_sell_qty_60s,
            net_qty: aggressive_buy_qty_60s - aggressive_sell_qty_60s,
        },
        cvd_delta_10s: cvd_delta_60s / 6.0,
        cvd_delta_60s,
        cvd_trend,
        price_volume_relation:
            trading_system::liquidity::domain::types::PriceVolumeRelation::Divergent,
        flow_windows: Vec::new(),
        flow_decay_score: 0.0,
        multi_window_flow_state:
            trading_system::liquidity::domain::types::MultiWindowFlowState::Unavailable,
    });
}

fn set_tick_volume_profile_delta(snapshot: &mut LiquidityApiSnapshotV1, delta_volume: f64) {
    let monitor = snapshot
        .snapshot
        .liquidity_map
        .monitor
        .as_mut()
        .expect("monitor");
    let profile = TickVolumeProfileSnapshot {
        ready: true,
        window_secs: 600,
        coverage_secs: 600,
        bucket_size: 32.0,
        trade_count: 1_000,
        total_volume: 1_000.0,
        buy_volume: if delta_volume > 0.0 { 600.0 } else { 400.0 },
        sell_volume: if delta_volume > 0.0 { 400.0 } else { 600.0 },
        delta_volume,
        poc_price: Some(64_000.0),
        value_area_high: Some(64_100.0),
        value_area_low: Some(63_900.0),
        nearest_upper_hvn: None,
        nearest_lower_hvn: None,
        nearest_upper_lvn: None,
        nearest_lower_lvn: None,
        buy_poc_price: Some(64_000.0),
        sell_poc_price: Some(64_000.0),
        delta_poc_price: Some(64_000.0),
        current_position: VolumeProfilePosition::InsideValueArea,
    };
    monitor.tick_volume_profile = Some(profile.clone());
    monitor.volume_profiles = vec![profile];
}

fn volume_profile_node(price: f64) -> VolumeProfileNode {
    VolumeProfileNode {
        price,
        volume: 10.0,
        buy_volume: 5.0,
        sell_volume: 5.0,
        delta_volume: 0.0,
        distance_bps: ((price - 100.0_f64).abs() / 100.0) * 10_000.0,
    }
}

fn volume_profile(
    window_secs: u64,
    current_position: VolumeProfilePosition,
    delta_volume: f64,
    nearest_lower_lvn: Option<f64>,
    nearest_upper_lvn: Option<f64>,
) -> TickVolumeProfileSnapshot {
    TickVolumeProfileSnapshot {
        ready: true,
        window_secs,
        coverage_secs: window_secs,
        bucket_size: 5.0,
        trade_count: 1_000,
        total_volume: 1_000.0,
        buy_volume: if delta_volume > 0.0 { 600.0 } else { 400.0 },
        sell_volume: if delta_volume > 0.0 { 400.0 } else { 600.0 },
        delta_volume,
        poc_price: Some(100.0),
        value_area_high: Some(101.0),
        value_area_low: Some(99.0),
        nearest_upper_hvn: None,
        nearest_lower_hvn: None,
        nearest_upper_lvn: nearest_upper_lvn.map(volume_profile_node),
        nearest_lower_lvn: nearest_lower_lvn.map(volume_profile_node),
        buy_poc_price: Some(100.0),
        sell_poc_price: Some(100.0),
        delta_poc_price: Some(100.0),
        current_position,
    }
}

fn set_volume_profiles(
    snapshot: &mut LiquidityApiSnapshotV1,
    profiles: Vec<TickVolumeProfileSnapshot>,
) {
    let monitor = snapshot
        .snapshot
        .liquidity_map
        .monitor
        .as_mut()
        .expect("monitor");
    monitor.tick_volume_profile = profiles.first().cloned();
    monitor.volume_profiles = profiles;
}

#[test]
fn confirms_short_alpha_from_regional_liquidity_when_v2_wall_is_unavailable() {
    let signal = evaluate_alpha_signal(&short_features()).expect("short alpha should match");
    let mut snapshot = liquidity_snapshot(
        DataConfidence::High,
        true,
        DepthPressure::Mixed,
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
            .any(|note| note.contains("V2 supportive wall unavailable or neutral"))
    );
    assert!(
        !confirmation
            .blockers
            .iter()
            .any(|blocker| blocker.contains("supportive wall confirmation missing"))
    );
}

#[test]
fn long_liquidation_flow_boosts_short_alpha_liquidity_score() {
    let signal = evaluate_alpha_signal(&short_features()).expect("short alpha should match");
    let mut baseline = liquidity_snapshot(
        DataConfidence::High,
        true,
        DepthPressure::Mixed,
        CvdTrend::Down,
        WallQuality::Weak,
    );
    clear_wall_events(&mut baseline);
    set_regional_liquidity(
        &mut baseline,
        LiquiditySide::Above,
        2_000_000.0,
        2_000_000.0,
    );
    let mut with_liquidations = baseline.clone();
    set_liquidation_flow(
        &mut with_liquidations,
        160_000.0,
        5_000.0,
        780_000.0,
        30_000.0,
        "SELL",
    );

    let baseline_confirmation = confirm_alpha_liquidity(&signal, &baseline);
    let confirmation = confirm_alpha_liquidity(&signal, &with_liquidations);

    assert!(confirmation.confirmed);
    assert!(confirmation.score > baseline_confirmation.score);
    assert!(
        confirmation
            .notes
            .iter()
            .any(|note| note.contains("long liquidation supports short alpha"))
    );
}

#[test]
fn short_liquidation_flow_blocks_chasing_short_alpha() {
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
    set_liquidation_flow(
        &mut snapshot,
        5_000.0,
        180_000.0,
        20_000.0,
        650_000.0,
        "BUY",
    );

    let confirmation = confirm_alpha_liquidity(&signal, &snapshot);

    assert!(!confirmation.confirmed);
    assert!(
        confirmation
            .blockers
            .iter()
            .any(|blocker| blocker.contains("short liquidation flow counters short alpha"))
    );
}

#[test]
fn blocks_short_alpha_when_sell_pressure_has_weak_price_impact() {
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
    set_trade_flow(
        &mut snapshot,
        CvdTrend::Down,
        -140.0,
        Some(-0.2),
        Some(-0.4),
        80.0,
        220.0,
    );

    let confirmation = confirm_alpha_liquidity(&signal, &snapshot);

    assert!(!confirmation.confirmed);
    assert!(
        confirmation
            .blockers
            .iter()
            .any(|blocker| blocker.contains("sell pressure absorbed"))
    );
}

#[test]
fn volume_profiles_boost_short_alpha_when_value_area_and_lvn_space_support() {
    let signal = research_alpha_registry()
        .evaluate_candidates(&short_features())
        .into_iter()
        .find(|candidate| candidate.rule_id == AlphaRuleId::R2sStFar)
        .and_then(AlphaCandidate::into_signal)
        .expect("R2S-ST-FAR should match short features");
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
    set_volume_profiles(
        &mut snapshot,
        vec![
            volume_profile(
                600,
                VolumeProfilePosition::AboveValueArea,
                -140.0,
                Some(98.0),
                None,
            ),
            volume_profile(
                3_600,
                VolumeProfilePosition::InsideValueArea,
                -90.0,
                Some(97.5),
                None,
            ),
        ],
    );

    let confirmation = confirm_alpha_liquidity(&signal, &snapshot);

    assert!(confirmation.confirmed);
    assert!(
        confirmation
            .notes
            .iter()
            .any(|note| note.contains("volume profile supports short alpha"))
    );
    assert!(
        confirmation
            .notes
            .iter()
            .any(|note| note.contains("R2S-ST-FAR secondary short flow confirmations"))
    );
}

#[test]
fn r2s_st_far_blocks_mixed_depth_even_with_volume_profile_support() {
    let signal = research_alpha_registry()
        .evaluate_candidates(&short_features())
        .into_iter()
        .find(|candidate| candidate.rule_id == AlphaRuleId::R2sStFar)
        .and_then(AlphaCandidate::into_signal)
        .expect("R2S-ST-FAR should match short features");
    let mut snapshot = liquidity_snapshot(
        DataConfidence::High,
        true,
        DepthPressure::Mixed,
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
    set_volume_profiles(
        &mut snapshot,
        vec![volume_profile(
            600,
            VolumeProfilePosition::InsideValueArea,
            -140.0,
            Some(98.0),
            None,
        )],
    );

    let confirmation = confirm_alpha_liquidity(&signal, &snapshot);

    assert!(!confirmation.confirmed);
    assert!(confirmation.blockers.iter().any(|blocker| {
        blocker.contains("R2S-ST-FAR requires sell strengthening depth pressure")
    }));
}

#[test]
fn volume_profiles_block_short_alpha_when_price_is_below_value_with_buy_delta() {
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
    set_volume_profiles(
        &mut snapshot,
        vec![
            volume_profile(
                600,
                VolumeProfilePosition::BelowValueArea,
                180.0,
                Some(98.0),
                None,
            ),
            volume_profile(
                3_600,
                VolumeProfilePosition::BelowValueArea,
                120.0,
                Some(97.5),
                None,
            ),
        ],
    );

    let confirmation = confirm_alpha_liquidity(&signal, &snapshot);

    assert!(!confirmation.confirmed);
    assert!(
        confirmation
            .blockers
            .iter()
            .any(|blocker| blocker.contains("volume profile counters short alpha"))
    );
}

#[test]
fn volume_profiles_boost_long_alpha_when_value_area_and_lvn_space_support() {
    let signal = research_alpha_registry()
        .evaluate_signal(&base_features())
        .expect("long alpha should match");
    let mut snapshot = liquidity_snapshot(
        DataConfidence::High,
        true,
        DepthPressure::Mixed,
        CvdTrend::Up,
        WallQuality::Weak,
    );
    clear_wall_events(&mut snapshot);
    set_regional_liquidity(
        &mut snapshot,
        LiquiditySide::Below,
        16_000_000.0,
        2_000_000.0,
    );
    set_volume_profiles(
        &mut snapshot,
        vec![
            volume_profile(
                600,
                VolumeProfilePosition::BelowValueArea,
                140.0,
                None,
                Some(102.0),
            ),
            volume_profile(
                3_600,
                VolumeProfilePosition::InsideValueArea,
                90.0,
                None,
                Some(102.5),
            ),
        ],
    );

    let confirmation = confirm_alpha_liquidity(&signal, &snapshot);

    assert!(confirmation.confirmed);
    assert!(
        confirmation
            .notes
            .iter()
            .any(|note| note.contains("volume profile supports long alpha"))
    );
}

#[test]
fn r2s_st_far_requires_secondary_short_flow_confirmation() {
    let signal = research_alpha_registry()
        .evaluate_candidates(&short_features())
        .into_iter()
        .find(|candidate| candidate.rule_id == AlphaRuleId::R2sStFar)
        .and_then(AlphaCandidate::into_signal)
        .expect("R2S-ST-FAR should match short features");
    let mut snapshot = liquidity_snapshot(
        DataConfidence::High,
        true,
        DepthPressure::Mixed,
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
    set_tick_volume_profile_delta(&mut snapshot, 300.0);

    let confirmation = confirm_alpha_liquidity(&signal, &snapshot);

    assert!(!confirmation.confirmed);
    assert!(
        confirmation.blockers.iter().any(
            |blocker| blocker.contains("R2S-ST-FAR requires sell strengthening depth pressure")
        )
    );
    assert!(confirmation.blockers.iter().any(|blocker| {
        blocker.contains("R2S-ST-FAR needs liquidation or volume profile short confirmation")
    }));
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
fn v1_spoof_label_is_neutral_while_counterflow_still_blocks_long_alpha() {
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
        !confirmation
            .blockers
            .iter()
            .any(|blocker| blocker.contains("spoof"))
    );
    assert!(
        confirmation
            .notes
            .iter()
            .any(|note| note.contains("V2 supportive wall unavailable or neutral"))
    );
}

#[test]
fn confirms_high_score_regional_liquidity_without_treating_v1_spoof_as_v2_evidence() {
    let signal = research_alpha_registry()
        .evaluate_signal(&base_features())
        .expect("alpha should match");
    let mut snapshot = liquidity_snapshot(
        DataConfidence::High,
        true,
        DepthPressure::Mixed,
        CvdTrend::Up,
        WallQuality::SuspectSpoof,
    );
    set_regional_liquidity(
        &mut snapshot,
        LiquiditySide::Below,
        16_000_000.0,
        2_000_000.0,
    );

    let confirmation = confirm_alpha_liquidity(&signal, &snapshot);

    assert!(confirmation.confirmed);
    assert!(confirmation.score >= signal.min_liquidity_score);
    assert!(
        confirmation
            .notes
            .iter()
            .any(|note| note.contains("regional liquidity supports alpha"))
    );
    assert!(
        confirmation
            .notes
            .iter()
            .any(|note| note.contains("V2 supportive wall unavailable or neutral"))
    );
    assert!(
        !confirmation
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
