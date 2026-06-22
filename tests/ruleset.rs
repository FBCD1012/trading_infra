use trading_system::{
    backtest::{BacktestEntryMode, BacktestOutcome, BacktestReport, BacktestSignalResult},
    ruleset::{RulesetConfig, RulesetRecommendation, validate_rulesets},
    types::{KlineStructureBias, KlineStructureSetup, MarketDirection, MarketGrade, WavePattern},
};

fn signal(
    grade: MarketGrade,
    direction: MarketDirection,
    scan_minute: u32,
    setup: KlineStructureSetup,
    session: &str,
    position_in_range: Option<f64>,
    terminal_bps_by_horizon: &[(usize, f64)],
) -> BacktestSignalResult {
    BacktestSignalResult {
        ts: scan_minute as i64 * 60_000,
        scan_minute,
        grade,
        direction,
        score: 75,
        entry_price: 60_000.0,
        entry_open_time: scan_minute as i64 * 60_000,
        entry_mode: BacktestEntryMode::StructureEntry,
        entry_triggered: true,
        structure_setup_type: None,
        structure_entry_zone: None,
        reasons: Vec::new(),
        kline_bias: match direction {
            MarketDirection::Long => KlineStructureBias::Long,
            MarketDirection::Short => KlineStructureBias::Short,
            MarketDirection::Range => KlineStructureBias::Range,
        },
        kline_setup: setup,
        wave_pattern: WavePattern::None,
        wave_sentiment_score: 0,
        wave_impulse_bps: 0.0,
        wave_pullback_retrace: None,
        position_in_range,
        fakeout_rate: 0.3,
        wick_noise: 0.4,
        session_bucket: session.to_string(),
        atr_bps: Some(10.0),
        entry_distance_bps: Some(8.0),
        consecutive_direction_scans: 3,
        supertrend_1m_direction: direction,
        supertrend_5m_direction: direction,
        supertrend_1m_flip_age: Some(8),
        supertrend_5m_flip_age: Some(8),
        supertrend_1m_distance_bps: Some(12.0),
        supertrend_5m_distance_bps: Some(12.0),
        ema_stack_direction: direction,
        pullback_depth_bps: Some(20.0),
        pullback_touch_ema25: false,
        pullback_touch_supertrend_1m: false,
        pullback_reclaim_ema7: false,
        pullback_confirmation_bars: 0,
        outcomes: terminal_bps_by_horizon
            .iter()
            .map(|(horizon_minutes, terminal_bps)| BacktestOutcome {
                horizon_minutes: *horizon_minutes,
                directional_win: *terminal_bps > 0.0,
                terminal_return_bps: *terminal_bps,
                max_favorable_bps: terminal_bps.max(0.0) + 5.0,
                max_adverse_bps: (-terminal_bps).max(0.0) + 3.0,
            })
            .collect(),
    }
}

fn report(signals: Vec<BacktestSignalResult>) -> BacktestReport {
    BacktestReport {
        total_signals: signals.len(),
        source_candles: 500,
        entry_mode: BacktestEntryMode::StructureEntry,
        horizons_minutes: vec![5, 8, 10],
        notes: Vec::new(),
        signals,
        summaries: Vec::new(),
    }
}

#[test]
fn validates_named_candidate_rules_across_horizons() {
    let mut signals = Vec::new();
    for idx in 0..10 {
        signals.push(signal(
            MarketGrade::A,
            MarketDirection::Short,
            3,
            KlineStructureSetup::ShortSweepRejection,
            "asia",
            Some(0.82),
            &[(5, if idx < 7 { 12.0 } else { -5.0 }), (10, -4.0)],
        ));
    }
    for idx in 0..10 {
        signals.push(signal(
            MarketGrade::APlus,
            MarketDirection::Long,
            5,
            KlineStructureSetup::LongContinuation,
            "europe",
            Some(0.78),
            &[
                (8, if idx < 7 { 9.0 } else { -3.0 }),
                (10, if idx < 6 { 8.0 } else { -3.0 }),
            ],
        ));
    }
    for idx in 0..10 {
        let mut r2_short = signal(
            MarketGrade::APlus,
            MarketDirection::Short,
            5,
            KlineStructureSetup::ShortContinuation,
            "us",
            Some(0.76),
            &[(5, if idx < 7 { 9.0 } else { -3.0 })],
        );
        r2_short.fakeout_rate = 0.7;
        r2_short.wick_noise = 0.3;
        signals.push(r2_short);
    }
    for idx in 0..10 {
        signals.push(signal(
            MarketGrade::AMinus,
            MarketDirection::Long,
            8,
            KlineStructureSetup::LongSweepReclaim,
            "us",
            Some(0.18),
            &[(8, if idx < 7 { 10.0 } else { -6.0 })],
        ));
    }
    for idx in 0..10 {
        let mut r2_long = signal(
            MarketGrade::APlus,
            MarketDirection::Long,
            5,
            KlineStructureSetup::LongContinuation,
            "europe",
            Some(0.24),
            &[(5, if idx < 7 { 8.0 } else { -3.0 })],
        );
        r2_long.fakeout_rate = 0.7;
        r2_long.wick_noise = 0.3;
        signals.push(r2_long);
    }
    for idx in 0..10 {
        let mut st_far_long = signal(
            MarketGrade::APlus,
            MarketDirection::Long,
            5,
            KlineStructureSetup::LongContinuation,
            "us",
            Some(0.78),
            &[(5, if idx < 7 { 9.0 } else { -4.0 })],
        );
        st_far_long.supertrend_1m_direction = MarketDirection::Long;
        st_far_long.supertrend_5m_direction = MarketDirection::Long;
        st_far_long.supertrend_1m_distance_bps = Some(32.0);
        st_far_long.supertrend_5m_distance_bps = Some(38.0);
        signals.push(st_far_long);
    }
    for idx in 0..10 {
        let mut deep_pullback_long = signal(
            MarketGrade::APlus,
            MarketDirection::Long,
            5,
            KlineStructureSetup::LongContinuation,
            "us",
            Some(0.76),
            &[(5, if idx < 7 { 9.0 } else { -4.0 })],
        );
        deep_pullback_long.ema_stack_direction = MarketDirection::Long;
        deep_pullback_long.pullback_depth_bps = Some(48.0);
        deep_pullback_long.pullback_touch_ema25 = true;
        deep_pullback_long.pullback_touch_supertrend_1m = true;
        deep_pullback_long.pullback_reclaim_ema7 = true;
        signals.push(deep_pullback_long);
    }
    for idx in 0..10 {
        let mut hq_deep_pullback_long = signal(
            MarketGrade::APlus,
            MarketDirection::Long,
            5,
            KlineStructureSetup::LongContinuation,
            "us",
            Some(0.78),
            &[(5, if idx < 7 { 9.0 } else { -4.0 })],
        );
        hq_deep_pullback_long.fakeout_rate = 0.7;
        hq_deep_pullback_long.wick_noise = 0.3;
        hq_deep_pullback_long.ema_stack_direction = MarketDirection::Long;
        hq_deep_pullback_long.pullback_depth_bps = Some(48.0);
        hq_deep_pullback_long.pullback_touch_ema25 = true;
        hq_deep_pullback_long.pullback_touch_supertrend_1m = true;
        hq_deep_pullback_long.pullback_reclaim_ema7 = true;
        signals.push(hq_deep_pullback_long);
    }

    let report = report(signals);
    let rules = validate_rulesets(
        &report,
        RulesetConfig {
            horizons_minutes: vec![5, 8, 10],
            payout_odds: 0.8,
            min_samples: 5,
            min_win_rate: 0.65,
            min_payout_expectancy: 0.0,
        },
    );

    let r1_5m = rules
        .summaries
        .iter()
        .find(|summary| summary.rule_id == "R1" && summary.horizon_minutes == 5)
        .expect("R1 should summarize 5m upper sweep short samples");
    assert_eq!(r1_5m.samples, 10);
    assert_eq!(r1_5m.recommendation, RulesetRecommendation::Keep);
    assert!((r1_5m.win_rate - 0.7).abs() < 1e-9);

    let r2_8m = rules
        .summaries
        .iter()
        .find(|summary| summary.rule_id == "R2" && summary.horizon_minutes == 8)
        .expect("R2 should summarize A+ scan 5 samples");
    assert_eq!(r2_8m.recommendation, RulesetRecommendation::Keep);

    let r2s_5m = rules
        .summaries
        .iter()
        .find(|summary| summary.rule_id == "R2S" && summary.horizon_minutes == 5)
        .expect("R2S should summarize short A+ scan 5 samples");
    assert_eq!(r2s_5m.recommendation, RulesetRecommendation::Keep);

    let r2s_hq_5m = rules
        .summaries
        .iter()
        .find(|summary| summary.rule_id == "R2S-HQ" && summary.horizon_minutes == 5)
        .expect("R2S-HQ should summarize high-quality short A+ scan 5 samples");
    assert_eq!(r2s_hq_5m.recommendation, RulesetRecommendation::Keep);

    let r3_8m = rules
        .summaries
        .iter()
        .find(|summary| summary.rule_id == "R3" && summary.horizon_minutes == 8)
        .expect("R3 should summarize US lower reclaim samples");
    assert_eq!(r3_8m.recommendation, RulesetRecommendation::Keep);

    let r2l_hq_5m = rules
        .summaries
        .iter()
        .find(|summary| summary.rule_id == "R2L-HQ" && summary.horizon_minutes == 5)
        .expect("R2L-HQ should summarize high-quality long A+ scan 5 samples");
    assert_eq!(r2l_hq_5m.recommendation, RulesetRecommendation::Keep);

    let r2l_st_far_5m = rules
        .summaries
        .iter()
        .find(|summary| summary.rule_id == "R2L-ST-FAR" && summary.horizon_minutes == 5)
        .expect("R2L-ST-FAR should summarize supertrend-aligned far long samples");
    assert_eq!(r2l_st_far_5m.samples, 10);
    assert_eq!(r2l_st_far_5m.recommendation, RulesetRecommendation::Keep);

    let r2l_pb_deep_5m = rules
        .summaries
        .iter()
        .find(|summary| summary.rule_id == "R2L-PB-DEEP" && summary.horizon_minutes == 5)
        .expect("R2L-PB-DEEP should summarize deep pullback reclaim long samples");
    assert_eq!(r2l_pb_deep_5m.samples, 20);
    assert_eq!(r2l_pb_deep_5m.recommendation, RulesetRecommendation::Keep);

    let r2l_hq_pb_deep_5m = rules
        .summaries
        .iter()
        .find(|summary| summary.rule_id == "R2L-HQ-PB-DEEP" && summary.horizon_minutes == 5)
        .expect("R2L-HQ-PB-DEEP should summarize high-quality deep pullback samples");
    assert_eq!(r2l_hq_pb_deep_5m.samples, 10);
    assert_eq!(
        r2l_hq_pb_deep_5m.recommendation,
        RulesetRecommendation::Keep
    );

    let r3_hq_8m = rules
        .summaries
        .iter()
        .find(|summary| summary.rule_id == "R3-HQ" && summary.horizon_minutes == 8)
        .expect("R3-HQ should summarize high-quality lower reclaim samples");
    assert_eq!(r3_hq_8m.recommendation, RulesetRecommendation::Keep);
}
