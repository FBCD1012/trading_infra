use trading_system::{
    backtest::{BacktestEntryMode, BacktestOutcome, BacktestReport, BacktestSignalResult},
    optimization::{OptimizationConfig, OptimizationRecommendation, optimize_report},
    types::{KlineStructureBias, KlineStructureSetup, MarketDirection, MarketGrade, WavePattern},
};

fn signal(
    grade: MarketGrade,
    direction: MarketDirection,
    scan_minute: u32,
    setup: KlineStructureSetup,
    terminal_bps: f64,
) -> BacktestSignalResult {
    signal_with_quality(
        grade,
        direction,
        scan_minute,
        setup,
        terminal_bps,
        0.15,
        0.3,
        Some(0.45),
    )
}

fn signal_with_quality(
    grade: MarketGrade,
    direction: MarketDirection,
    scan_minute: u32,
    setup: KlineStructureSetup,
    terminal_bps: f64,
    fakeout_rate: f64,
    wick_noise: f64,
    position_in_range: Option<f64>,
) -> BacktestSignalResult {
    BacktestSignalResult {
        ts: scan_minute as i64 * 60_000,
        scan_minute,
        grade,
        direction,
        score: 75,
        entry_price: 60_000.0,
        entry_open_time: scan_minute as i64 * 60_000,
        entry_mode: BacktestEntryMode::ScanClose,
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
        fakeout_rate,
        wick_noise,
        session_bucket: "asia".to_string(),
        atr_bps: Some(8.0),
        entry_distance_bps: Some(4.0),
        consecutive_direction_scans: 2,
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
        outcomes: vec![BacktestOutcome {
            horizon_minutes: 10,
            directional_win: terminal_bps > 0.0,
            terminal_return_bps: terminal_bps,
            max_favorable_bps: terminal_bps.max(0.0) + 5.0,
            max_adverse_bps: (-terminal_bps).max(0.0) + 3.0,
        }],
    }
}

fn report(signals: Vec<BacktestSignalResult>) -> BacktestReport {
    BacktestReport {
        total_signals: signals.len(),
        source_candles: 500,
        entry_mode: BacktestEntryMode::ScanClose,
        horizons_minutes: vec![10],
        notes: Vec::new(),
        signals,
        summaries: Vec::new(),
    }
}

#[test]
fn optimizer_keeps_groups_with_positive_payout_expectancy() {
    let good_b = (0..10).map(|idx| {
        signal(
            MarketGrade::B,
            MarketDirection::Long,
            3,
            KlineStructureSetup::LongSweepReclaim,
            if idx < 7 { 18.0 } else { -4.0 },
        )
    });
    let bad_a = (0..10).map(|idx| {
        signal(
            MarketGrade::A,
            MarketDirection::Short,
            8,
            KlineStructureSetup::ShortContinuation,
            if idx < 4 { 8.0 } else { -14.0 },
        )
    });
    let report = report(good_b.chain(bad_a).collect());

    let optimized = optimize_report(
        &report,
        OptimizationConfig {
            horizon_minutes: 10,
            payout_odds: 0.8,
            min_samples: 5,
            min_net_win_rate: 0.56,
            min_payout_expectancy: 0.0,
        },
    );

    let good_group = optimized
        .groups
        .iter()
        .find(|group| {
            group.kind == "grade+direction+setup" && group.key == "B|Long|LongSweepReclaim"
        })
        .expect("good B group should be summarized");
    assert_eq!(good_group.recommendation, OptimizationRecommendation::Keep);
    assert!(good_group.payout_expectancy > 0.0);
    assert!((good_group.payout_expectancy - 0.26).abs() < 1e-9);

    let bad_group = optimized
        .groups
        .iter()
        .find(|group| {
            group.kind == "grade+direction+setup" && group.key == "A|Short|ShortContinuation"
        })
        .expect("bad A group should be summarized");
    assert_eq!(
        bad_group.recommendation,
        OptimizationRecommendation::Downgrade
    );
    assert!(bad_group.payout_expectancy < 0.0);
}

#[test]
fn optimizer_reports_scan_minute_groups_for_timing_tuning() {
    let report = report(vec![
        signal(
            MarketGrade::AMinus,
            MarketDirection::Long,
            0,
            KlineStructureSetup::LongContinuation,
            12.0,
        ),
        signal(
            MarketGrade::AMinus,
            MarketDirection::Long,
            0,
            KlineStructureSetup::LongContinuation,
            -3.0,
        ),
        signal(
            MarketGrade::AMinus,
            MarketDirection::Long,
            8,
            KlineStructureSetup::LongContinuation,
            -15.0,
        ),
    ]);

    let optimized = optimize_report(
        &report,
        OptimizationConfig {
            horizon_minutes: 10,
            payout_odds: 0.8,
            min_samples: 1,
            min_net_win_rate: 0.56,
            min_payout_expectancy: 0.0,
        },
    );

    assert!(
        optimized
            .groups
            .iter()
            .any(|group| group.kind == "scan_minute" && group.key == "0")
    );
    assert!(
        optimized
            .groups
            .iter()
            .any(|group| group.kind == "scan_minute" && group.key == "8")
    );
}

#[test]
fn optimizer_reports_quality_buckets_and_alpha_candidate_groups() {
    let report = report(vec![
        signal_with_quality(
            MarketGrade::APlus,
            MarketDirection::Short,
            5,
            KlineStructureSetup::ShortContinuation,
            10.0,
            0.1,
            0.2,
            Some(0.9),
        ),
        signal_with_quality(
            MarketGrade::APlus,
            MarketDirection::Short,
            5,
            KlineStructureSetup::ShortContinuation,
            8.0,
            0.1,
            0.2,
            Some(0.9),
        ),
        signal_with_quality(
            MarketGrade::APlus,
            MarketDirection::Short,
            5,
            KlineStructureSetup::ShortContinuation,
            -4.0,
            0.1,
            0.2,
            Some(0.9),
        ),
    ]);

    let optimized = optimize_report(
        &report,
        OptimizationConfig {
            horizon_minutes: 10,
            payout_odds: 0.8,
            min_samples: 1,
            min_net_win_rate: 0.65,
            min_payout_expectancy: 0.0,
        },
    );

    assert!(
        optimized
            .groups
            .iter()
            .any(|group| group.kind == "fakeout_bucket" && group.key == "low")
    );
    assert!(
        optimized
            .groups
            .iter()
            .any(|group| group.kind == "wick_bucket" && group.key == "low")
    );
    assert!(optimized.groups.iter().any(|group| {
        group.kind == "alpha_candidate"
            && group.key.contains(
                "A+|Short|ShortContinuation|scan=5|pos=upper_quarter|fakeout=low|wick=low",
            )
            && group.recommendation == OptimizationRecommendation::Keep
    }));
}

#[test]
fn optimizer_reports_session_volatility_distance_and_confirmation_groups() {
    let report = report(vec![
        BacktestSignalResult {
            session_bucket: "us".to_string(),
            atr_bps: Some(18.0),
            entry_distance_bps: Some(2.5),
            consecutive_direction_scans: 3,
            ..signal_with_quality(
                MarketGrade::A,
                MarketDirection::Short,
                3,
                KlineStructureSetup::ShortSweepRejection,
                12.0,
                0.3,
                0.5,
                Some(0.82),
            )
        },
        BacktestSignalResult {
            session_bucket: "us".to_string(),
            atr_bps: Some(18.0),
            entry_distance_bps: Some(2.5),
            consecutive_direction_scans: 3,
            ..signal_with_quality(
                MarketGrade::A,
                MarketDirection::Short,
                3,
                KlineStructureSetup::ShortSweepRejection,
                10.0,
                0.3,
                0.5,
                Some(0.82),
            )
        },
    ]);

    let optimized = optimize_report(
        &report,
        OptimizationConfig {
            horizon_minutes: 10,
            payout_odds: 0.8,
            min_samples: 1,
            min_net_win_rate: 0.65,
            min_payout_expectancy: 0.0,
        },
    );

    assert!(
        optimized
            .groups
            .iter()
            .any(|group| group.kind == "session" && group.key == "us")
    );
    assert!(
        optimized
            .groups
            .iter()
            .any(|group| group.kind == "atr_bucket" && group.key == "high")
    );
    assert!(
        optimized
            .groups
            .iter()
            .any(|group| { group.kind == "entry_distance_bucket" && group.key == "near" })
    );
    assert!(
        optimized
            .groups
            .iter()
            .any(|group| { group.kind == "confirmation_bucket" && group.key == "confirmed_3plus" })
    );
    assert!(optimized.groups.iter().any(|group| {
        group.kind == "alpha_context"
            && group
                .key
                .contains("session=us|atr=high|dist=near|confirm=confirmed_3plus")
            && group.recommendation == OptimizationRecommendation::Keep
    }));
}
