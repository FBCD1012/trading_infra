use trading_system::{
    backtest::{BacktestEntryMode, BacktestOutcome, BacktestReport, BacktestSignalResult},
    trade_sim::{
        TradeExitKind, TradeSimConfig, TradeSimGridConfig, TradeSimRecommendation,
        TradeSimRulesetGridValidationConfig, TradeSimRulesetValidationConfig,
        format_trade_sim_grid_candidate_jsonl, format_trade_sim_grid_report,
        format_trade_sim_ruleset_grid_validation_report,
        format_trade_sim_ruleset_validation_report, mine_trade_contexts, simulate_trade_grid,
        simulate_trades, validate_trade_sim_ruleset_grid, validate_trade_sim_rulesets,
    },
    types::{Candle, KlineStructureBias, KlineStructureSetup, MarketDirection, MarketGrade},
};

fn candle(idx: usize, open: f64, high: f64, low: f64, close: f64) -> Candle {
    Candle {
        open_time: idx as i64 * 60_000,
        close_time: idx as i64 * 60_000 + 59_999,
        open,
        high,
        low,
        close,
        volume: 100.0,
        is_closed: true,
    }
}

#[test]
fn trade_grid_sorts_rule_results_by_expectancy() {
    let candles = vec![
        candle(0, 100.0, 100.0, 100.0, 100.0),
        candle(1, 100.0, 100.07, 99.98, 100.04),
        candle(2, 100.0, 100.0, 100.0, 100.0),
        candle(3, 100.0, 100.07, 99.98, 100.04),
    ];
    let report = report(vec![
        signal(MarketDirection::Long, 0, 100.0),
        signal(MarketDirection::Long, 2, 100.0),
    ]);

    let grid = simulate_trade_grid(
        &report,
        &candles,
        TradeSimGridConfig {
            risk_bps_values: vec![6.0, 10.0],
            max_hold_values: vec![1],
            payout_r: 0.8,
            min_samples: 1,
            min_win_rate: 0.65,
        },
    );

    assert_eq!(grid.results.len(), 2);
    assert_eq!(grid.results[0].risk_bps, 6.0);
    assert!(grid.results[0].overall.expectancy_r > grid.results[1].overall.expectancy_r);
}

#[test]
fn trade_context_mining_summarizes_r2_filters() {
    let candles = vec![
        candle(0, 100.0, 100.0, 100.0, 100.0),
        candle(1, 100.0, 100.09, 99.98, 100.08),
        candle(2, 100.0, 100.0, 100.0, 100.0),
        candle(3, 100.0, 100.09, 99.98, 100.08),
    ];
    let report = report(vec![
        signal(MarketDirection::Long, 0, 100.0),
        signal(MarketDirection::Long, 2, 100.0),
    ]);
    let config = TradeSimConfig {
        max_hold_minutes: 1,
        risk_bps: 10.0,
        payout_r: 0.8,
        min_samples: 1,
        min_win_rate: 0.65,
    };
    let sim = simulate_trades(&report, &candles, config);

    let contexts = mine_trade_contexts(&sim, &config);

    assert!(contexts.iter().any(|summary| {
        summary.label == "R2|session=asia"
            && summary.samples == 2
            && summary.recommendation == TradeSimRecommendation::Keep
    }));
    assert!(contexts.iter().any(|summary| {
        summary.label == "R2|dist=near|confirm=confirmed_3plus" && summary.samples == 2
    }));
}

#[test]
fn trade_sim_reports_r2_short_rules_independently() {
    let candles = vec![
        candle(0, 100.0, 100.0, 100.0, 100.0),
        candle(1, 100.0, 100.02, 99.91, 99.94),
    ];
    let mut r2_short = signal(MarketDirection::Short, 0, 100.0);
    r2_short.fakeout_rate = 0.7;
    r2_short.wick_noise = 0.3;
    let report = report(vec![r2_short]);
    let config = TradeSimConfig {
        max_hold_minutes: 1,
        risk_bps: 10.0,
        payout_r: 0.8,
        min_samples: 1,
        min_win_rate: 0.65,
    };

    let sim = simulate_trades(&report, &candles, config);

    assert!(
        sim.by_rule
            .iter()
            .any(|summary| summary.label == "R2" && summary.wins == 1)
    );
    assert!(
        sim.by_rule
            .iter()
            .any(|summary| summary.label == "R2S" && summary.wins == 1)
    );
    assert!(
        sim.by_rule
            .iter()
            .any(|summary| summary.label == "R2S-HQ" && summary.wins == 1)
    );
}

#[test]
fn trade_sim_reports_long_research_rules_independently() {
    let candles = vec![
        candle(0, 100.0, 100.0, 100.0, 100.0),
        candle(1, 100.0, 100.09, 99.98, 100.08),
    ];
    let mut r2_long = signal(MarketDirection::Long, 0, 100.0);
    r2_long.fakeout_rate = 0.7;
    r2_long.wick_noise = 0.3;
    r2_long.position_in_range = Some(0.82);
    r2_long.supertrend_1m_distance_bps = Some(32.0);
    r2_long.supertrend_5m_distance_bps = Some(38.0);
    r2_long.ema_stack_direction = MarketDirection::Long;
    r2_long.pullback_depth_bps = Some(48.0);
    r2_long.pullback_touch_ema25 = true;
    r2_long.pullback_touch_supertrend_1m = true;
    r2_long.pullback_reclaim_ema7 = true;
    let mut r3_long = signal(MarketDirection::Long, 0, 100.0);
    r3_long.grade = MarketGrade::AMinus;
    r3_long.scan_minute = 8;
    r3_long.kline_setup = KlineStructureSetup::LongSweepReclaim;
    r3_long.position_in_range = Some(0.18);
    r3_long.session_bucket = "us".to_string();
    r3_long.entry_distance_bps = Some(8.0);
    r3_long.consecutive_direction_scans = 2;
    let report = report(vec![r2_long, r3_long]);
    let config = TradeSimConfig {
        max_hold_minutes: 1,
        risk_bps: 10.0,
        payout_r: 0.8,
        min_samples: 1,
        min_win_rate: 0.65,
    };

    let sim = simulate_trades(&report, &candles, config);

    assert!(
        sim.by_rule
            .iter()
            .any(|summary| summary.label == "R2L" && summary.wins == 1)
    );
    assert!(
        sim.by_rule
            .iter()
            .any(|summary| summary.label == "R2L-HQ" && summary.wins == 1)
    );
    assert!(
        sim.by_rule
            .iter()
            .any(|summary| summary.label == "R2L-HQ-ST-UPPER" && summary.wins == 1)
    );
    assert!(
        sim.by_rule
            .iter()
            .any(|summary| summary.label == "R2L-ST-FAR" && summary.wins == 1)
    );
    assert!(
        sim.by_rule
            .iter()
            .any(|summary| summary.label == "R2L-PB-DEEP" && summary.wins == 1)
    );
    assert!(
        sim.by_rule
            .iter()
            .any(|summary| summary.label == "R2L-HQ-PB-DEEP" && summary.wins == 1)
    );
    assert!(
        sim.by_rule
            .iter()
            .any(|summary| summary.label == "R3" && summary.wins == 1)
    );
    assert!(
        sim.by_rule
            .iter()
            .any(|summary| summary.label == "R3-HQ" && summary.wins == 1)
    );
}

#[test]
fn trade_sim_ruleset_validation_splits_named_long_rules_by_time_halves() {
    let candles = vec![
        candle(0, 100.0, 100.0, 100.0, 100.0),
        candle(1, 100.0, 100.09, 99.99, 100.08),
        candle(2, 100.0, 100.0, 100.0, 100.0),
        candle(3, 100.0, 100.09, 99.99, 100.08),
        candle(4, 100.0, 100.0, 100.0, 100.0),
        candle(5, 100.0, 100.09, 99.99, 100.08),
        candle(6, 100.0, 100.0, 100.0, 100.0),
        candle(7, 100.0, 100.01, 99.89, 99.92),
    ];
    let signals = [0, 2, 4, 6]
        .into_iter()
        .map(|idx| {
            let mut long = signal(MarketDirection::Long, idx, 100.0);
            long.fakeout_rate = 0.7;
            long.wick_noise = 0.3;
            long.ema_stack_direction = MarketDirection::Long;
            long.pullback_depth_bps = Some(48.0);
            long.pullback_touch_ema25 = true;
            long.pullback_touch_supertrend_1m = true;
            long.pullback_reclaim_ema7 = true;
            long
        })
        .collect::<Vec<_>>();
    let trade_config = TradeSimConfig {
        max_hold_minutes: 1,
        risk_bps: 10.0,
        payout_r: 0.8,
        min_samples: 2,
        min_win_rate: 0.65,
    };
    let sim = simulate_trades(&report(signals), &candles, trade_config);

    let validation = validate_trade_sim_rulesets(
        &sim,
        TradeSimRulesetValidationConfig {
            rule_ids: vec!["R2L-HQ-PB-DEEP".to_string()],
            split_halves: true,
            min_samples: 2,
            min_win_rate: 0.65,
        },
    );

    let all = validation
        .summaries
        .iter()
        .find(|summary| summary.rule_id == "R2L-HQ-PB-DEEP" && summary.split == "all")
        .expect("all split should be present");
    assert_eq!(all.samples, 4);
    assert_eq!(all.wins, 3);
    assert!((all.win_rate - 0.75).abs() < 1e-9);

    let first_half = validation
        .summaries
        .iter()
        .find(|summary| summary.rule_id == "R2L-HQ-PB-DEEP" && summary.split == "first_half")
        .expect("first half should be present");
    assert_eq!(first_half.samples, 2);
    assert_eq!(first_half.wins, 2);

    let second_half = validation
        .summaries
        .iter()
        .find(|summary| summary.rule_id == "R2L-HQ-PB-DEEP" && summary.split == "second_half")
        .expect("second half should be present");
    assert_eq!(second_half.samples, 2);
    assert_eq!(second_half.wins, 1);

    let output = format_trade_sim_ruleset_validation_report(&validation);
    assert!(output.contains("R2L-HQ-PB-DEEP"));
    assert!(output.contains("first_half"));
    assert!(output.contains("second_half"));
}

#[test]
fn trade_sim_ruleset_grid_validation_reports_risk_hold_split_rows() {
    let candles = vec![
        candle(0, 100.0, 100.0, 100.0, 100.0),
        candle(1, 100.0, 100.09, 99.99, 100.08),
        candle(2, 100.0, 100.0, 100.0, 100.0),
        candle(3, 100.0, 100.09, 99.99, 100.08),
        candle(4, 100.0, 100.0, 100.0, 100.0),
        candle(5, 100.0, 100.11, 99.99, 100.10),
        candle(6, 100.0, 100.0, 100.0, 100.0),
        candle(7, 100.0, 100.01, 99.89, 99.92),
    ];
    let signals = [0, 2, 4, 6]
        .into_iter()
        .map(|idx| {
            let mut long = signal(MarketDirection::Long, idx, 100.0);
            long.fakeout_rate = 0.7;
            long.wick_noise = 0.3;
            long.ema_stack_direction = MarketDirection::Long;
            long.pullback_depth_bps = Some(48.0);
            long.pullback_touch_ema25 = true;
            long.pullback_touch_supertrend_1m = true;
            long.pullback_reclaim_ema7 = true;
            long
        })
        .collect::<Vec<_>>();

    let report = validate_trade_sim_ruleset_grid(
        &report(signals),
        &candles,
        TradeSimRulesetGridValidationConfig {
            risk_bps_values: vec![10.0, 13.0],
            max_hold_values: vec![1],
            payout_r: 0.8,
            rule_ids: vec!["R2L-HQ-PB-DEEP".to_string()],
            split_halves: true,
            min_samples: 2,
            min_win_rate: 0.65,
        },
    );

    assert_eq!(report.results.len(), 2);
    assert!(report.results.iter().any(|result| {
        result.risk_bps == 10.0
            && result
                .summaries
                .iter()
                .any(|summary| summary.rule_id == "R2L-HQ-PB-DEEP" && summary.split == "first_half")
    }));

    let output = format_trade_sim_ruleset_grid_validation_report(&report);
    assert!(output.contains("命名规则TP/SL网格验证"));
    assert!(output.contains("risk=10.0bps"));
    assert!(output.contains("risk=13.0bps"));
    assert!(output.contains("second_half"));
}

#[test]
fn trade_context_mining_includes_long_rule_filters() {
    let candles = (0..22)
        .map(|idx| candle(idx, 100.0, 100.09, 99.99, 100.04))
        .collect::<Vec<_>>();
    let signals = (0..20)
        .map(|idx| {
            let mut long = signal(MarketDirection::Long, idx, 100.0);
            long.grade = MarketGrade::AMinus;
            long.kline_setup = KlineStructureSetup::LongSweepReclaim;
            long.position_in_range = Some(0.18);
            long.session_bucket = "us".to_string();
            long.entry_distance_bps = Some(8.0);
            long.consecutive_direction_scans = 2;
            long
        })
        .collect::<Vec<_>>();
    let config = TradeSimConfig {
        max_hold_minutes: 1,
        risk_bps: 10.0,
        payout_r: 0.8,
        min_samples: 1,
        min_win_rate: 0.65,
    };
    let sim = simulate_trades(&report(signals), &candles, config);

    let contexts = mine_trade_contexts(&sim, &config);

    assert!(contexts.iter().any(|summary| {
        summary.label == "R3-HQ|session=us|atr=mid|dist=mid|confirm=confirmed_2"
            && summary.samples == 20
    }));
}

#[test]
fn trade_grid_report_displays_formal_sub_rules() {
    let candles = vec![
        candle(0, 100.0, 100.0, 100.0, 100.0),
        candle(1, 100.0, 100.02, 99.91, 99.94),
    ];
    let mut r2_short = signal(MarketDirection::Short, 0, 100.0);
    r2_short.fakeout_rate = 0.7;
    r2_short.wick_noise = 0.3;
    let grid = simulate_trade_grid(
        &report(vec![r2_short]),
        &candles,
        TradeSimGridConfig {
            risk_bps_values: vec![10.0],
            max_hold_values: vec![1],
            payout_r: 0.8,
            min_samples: 1,
            min_win_rate: 0.65,
        },
    );

    let output = format_trade_sim_grid_report(&grid);

    assert!(output.contains("R2S-HQ"));
}

#[test]
fn trade_grid_report_displays_long_context_filters() {
    let candles = (0..22)
        .map(|idx| candle(idx, 100.0, 100.09, 99.99, 100.04))
        .collect::<Vec<_>>();
    let signals = (0..20)
        .map(|idx| {
            let mut long = signal(MarketDirection::Long, idx, 100.0);
            long.fakeout_rate = 0.7;
            long.wick_noise = 0.3;
            long.consecutive_direction_scans = 2;
            long
        })
        .collect::<Vec<_>>();
    let config = TradeSimConfig {
        max_hold_minutes: 1,
        risk_bps: 10.0,
        payout_r: 0.8,
        min_samples: 1,
        min_win_rate: 0.65,
    };
    let sim = simulate_trades(&report(signals), &candles, config);

    let contexts = mine_trade_contexts(&sim, &config);

    assert!(
        contexts
            .iter()
            .any(|summary| summary.label == "R2L-HQ|confirm=confirmed_2")
    );
}

#[test]
fn trade_grid_report_displays_supertrend_long_filters() {
    let candles = (0..22)
        .map(|idx| candle(idx, 100.0, 100.09, 99.99, 100.04))
        .collect::<Vec<_>>();
    let signals = (0..20)
        .map(|idx| {
            let mut long = signal(MarketDirection::Long, idx, 100.0);
            long.fakeout_rate = 0.7;
            long.wick_noise = 0.3;
            long.consecutive_direction_scans = 2;
            long.supertrend_1m_direction = MarketDirection::Long;
            long.supertrend_5m_direction = MarketDirection::Long;
            long.supertrend_1m_flip_age = Some(3);
            long.supertrend_5m_flip_age = Some(2);
            long.supertrend_1m_distance_bps = Some(8.0);
            long.supertrend_5m_distance_bps = Some(12.0);
            long
        })
        .collect::<Vec<_>>();
    let config = TradeSimConfig {
        max_hold_minutes: 1,
        risk_bps: 10.0,
        payout_r: 0.8,
        min_samples: 1,
        min_win_rate: 0.65,
    };
    let sim = simulate_trades(&report(signals), &candles, config);

    let contexts = mine_trade_contexts(&sim, &config);

    assert!(
        contexts
            .iter()
            .any(|summary| summary.label == "R2L-HQ|st=1m_long|5m_long")
    );
}

#[test]
fn trade_grid_report_displays_pullback_retest_long_filters() {
    let candles = (0..22)
        .map(|idx| candle(idx, 100.0, 100.09, 99.99, 100.04))
        .collect::<Vec<_>>();
    let signals = (0..20)
        .map(|idx| {
            let mut long = signal(MarketDirection::Long, idx, 100.0);
            long.fakeout_rate = 0.7;
            long.wick_noise = 0.3;
            long.ema_stack_direction = MarketDirection::Long;
            long.pullback_depth_bps = Some(22.0);
            long.pullback_touch_ema25 = true;
            long.pullback_touch_supertrend_1m = true;
            long.pullback_reclaim_ema7 = true;
            long.pullback_confirmation_bars = 2;
            long
        })
        .collect::<Vec<_>>();
    let config = TradeSimConfig {
        max_hold_minutes: 1,
        risk_bps: 10.0,
        payout_r: 0.8,
        min_samples: 1,
        min_win_rate: 0.65,
    };
    let sim = simulate_trades(&report(signals), &candles, config);

    let contexts = mine_trade_contexts(&sim, &config);

    assert!(contexts.iter().any(|summary| {
        summary.label == "R2L-HQ|pb=ema_long|depth=mid|touch=ema25+st|reclaim=yes"
    }));
    assert!(contexts.iter().any(|summary| {
        summary.label
            == "R2L-HQ|pb=ema_long|depth=mid|touch=ema25+st|reclaim=yes|confirm=confirmed_3plus"
    }));
    assert!(
        contexts
            .iter()
            .any(|summary| summary.label == "R2L-HQ|pb_confirm=second")
    );
}

#[test]
fn trade_context_mining_includes_supertrend_position_session_compounds() {
    let candles = (0..22)
        .map(|idx| candle(idx, 100.0, 100.09, 99.99, 100.04))
        .collect::<Vec<_>>();
    let signals = (0..20)
        .map(|idx| {
            let mut long = signal(MarketDirection::Long, idx, 100.0);
            long.fakeout_rate = 0.7;
            long.wick_noise = 0.3;
            long.session_bucket = "us".to_string();
            long.position_in_range = Some(0.82);
            long.supertrend_1m_direction = MarketDirection::Long;
            long.supertrend_5m_direction = MarketDirection::Long;
            long.pullback_confirmation_bars = 1;
            long
        })
        .collect::<Vec<_>>();
    let config = TradeSimConfig {
        max_hold_minutes: 1,
        risk_bps: 10.0,
        payout_r: 0.8,
        min_samples: 1,
        min_win_rate: 0.65,
    };
    let sim = simulate_trades(&report(signals), &candles, config);

    let contexts = mine_trade_contexts(&sim, &config);

    assert!(contexts.iter().any(|summary| {
        summary.label == "R2L-HQ|st=1m_long|5m_long|pos=upper_quarter" && summary.samples == 20
    }));
    assert!(contexts.iter().any(|summary| {
        summary.label == "R2L-HQ|st=1m_long|5m_long|session=us" && summary.samples == 20
    }));
    assert!(contexts.iter().any(|summary| {
        summary.label == "R2L-HQ|st=1m_long|5m_long|pb_confirm=first" && summary.samples == 20
    }));
}

#[test]
fn trade_grid_filter_display_respects_requested_min_samples() {
    let candles = (0..22)
        .map(|idx| candle(idx, 100.0, 100.09, 99.99, 100.04))
        .collect::<Vec<_>>();
    let signals = (0..20)
        .map(|idx| signal(MarketDirection::Long, idx, 100.0))
        .collect::<Vec<_>>();
    let grid = simulate_trade_grid(
        &report(signals),
        &candles,
        TradeSimGridConfig {
            risk_bps_values: vec![10.0],
            max_hold_values: vec![1],
            payout_r: 0.8,
            min_samples: 30,
            min_win_rate: 0.65,
        },
    );

    let output = format_trade_sim_grid_report(&grid);

    assert!(output.contains("InsufficientSamples"));
    assert!(!output.contains("Keep"));
}

#[test]
fn trade_grid_report_displays_context_discovery_layers() {
    let candles = (0..62)
        .map(|idx| candle(idx, 100.0, 100.09, 99.91, 100.04))
        .collect::<Vec<_>>();
    let long_signals = (0..20).map(|idx| {
        let mut long = signal(MarketDirection::Long, idx, 100.0);
        long.fakeout_rate = 0.7;
        long.wick_noise = 0.3;
        long.ema_stack_direction = MarketDirection::Long;
        long.pullback_depth_bps = Some(22.0);
        long.pullback_touch_ema25 = true;
        long.pullback_touch_supertrend_1m = true;
        long.pullback_reclaim_ema7 = true;
        long.pullback_confirmation_bars = 1;
        long
    });
    let short_signals = (20..40).map(|idx| {
        let mut short = signal(MarketDirection::Short, idx, 100.0);
        short.fakeout_rate = 0.7;
        short.wick_noise = 0.3;
        short.pullback_confirmation_bars = 1;
        short
    });
    let grid = simulate_trade_grid(
        &report(long_signals.chain(short_signals).collect()),
        &candles,
        TradeSimGridConfig {
            risk_bps_values: vec![10.0],
            max_hold_values: vec![1],
            payout_r: 0.8,
            min_samples: 100,
            min_win_rate: 0.65,
        },
    );

    let output = format_trade_sim_grid_report(&grid);

    assert!(output.contains("候选组合分层"));
    assert!(output.contains("多头探索 n=20-49"));
    assert!(output.contains("空头探索 n=20-49"));
    assert!(output.contains("long-candidate risk=10.0bps hold=1m R2L-HQ|pb_confirm=first"));
    assert!(output.contains("short-candidate risk=10.0bps hold=1m R2S-HQ"));
}

#[test]
fn trade_grid_candidate_jsonl_exports_layered_candidates() {
    let candles = (0..62)
        .map(|idx| candle(idx, 100.0, 100.09, 99.91, 100.04))
        .collect::<Vec<_>>();
    let long_signals = (0..20).map(|idx| {
        let mut long = signal(MarketDirection::Long, idx, 100.0);
        long.fakeout_rate = 0.7;
        long.wick_noise = 0.3;
        long.ema_stack_direction = MarketDirection::Long;
        long.pullback_depth_bps = Some(22.0);
        long.pullback_touch_ema25 = true;
        long.pullback_touch_supertrend_1m = true;
        long.pullback_reclaim_ema7 = true;
        long.pullback_confirmation_bars = 1;
        long
    });
    let short_signals = (20..40).map(|idx| {
        let mut short = signal(MarketDirection::Short, idx, 100.0);
        short.fakeout_rate = 0.7;
        short.wick_noise = 0.3;
        short
    });
    let grid = simulate_trade_grid(
        &report(long_signals.chain(short_signals).collect()),
        &candles,
        TradeSimGridConfig {
            risk_bps_values: vec![10.0],
            max_hold_values: vec![1],
            payout_r: 0.8,
            min_samples: 100,
            min_win_rate: 0.65,
        },
    );

    let jsonl = format_trade_sim_grid_candidate_jsonl(&grid);
    let lines = jsonl.lines().collect::<Vec<_>>();

    assert!(!lines.is_empty());
    assert!(
        lines
            .iter()
            .any(|line| line.contains("\"candidate_side\":\"long\""))
    );
    assert!(
        lines
            .iter()
            .any(|line| line.contains("\"candidate_side\":\"short\""))
    );
    assert!(
        lines
            .iter()
            .any(|line| line.contains("\"sample_band\":\"20-49\""))
    );
    assert!(
        lines
            .iter()
            .any(|line| line.contains("\"label\":\"R2L-HQ|pb_confirm=first\""))
    );
    assert!(lines.iter().any(|line| line.contains("\"label\":\"R2S-HQ")));
}

fn signal(direction: MarketDirection, entry_idx: usize, entry_price: f64) -> BacktestSignalResult {
    BacktestSignalResult {
        ts: entry_idx as i64 * 60_000,
        scan_minute: 5,
        grade: MarketGrade::APlus,
        direction,
        score: 90,
        entry_price,
        entry_open_time: entry_idx as i64 * 60_000,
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
        kline_setup: KlineStructureSetup::LongContinuation,
        wave_pattern: trading_system::types::WavePattern::None,
        wave_sentiment_score: 0,
        wave_impulse_bps: 0.0,
        wave_pullback_retrace: None,
        position_in_range: Some(0.8),
        fakeout_rate: 0.2,
        wick_noise: 0.3,
        session_bucket: "asia".to_string(),
        atr_bps: Some(8.0),
        entry_distance_bps: Some(2.0),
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
        outcomes: vec![BacktestOutcome {
            horizon_minutes: 5,
            directional_win: true,
            terminal_return_bps: 1.0,
            max_favorable_bps: 1.0,
            max_adverse_bps: 1.0,
        }],
    }
}

fn report(signals: Vec<BacktestSignalResult>) -> BacktestReport {
    BacktestReport {
        total_signals: signals.len(),
        source_candles: 20,
        entry_mode: BacktestEntryMode::StructureEntry,
        horizons_minutes: vec![5],
        notes: Vec::new(),
        signals,
        summaries: Vec::new(),
    }
}

#[test]
fn trade_sim_marks_first_tp_or_sl_hit_with_conservative_ties() {
    let candles = vec![
        candle(0, 100.0, 100.0, 100.0, 100.0),
        candle(1, 100.0, 100.09, 99.96, 100.08),
        candle(2, 100.0, 100.0, 100.0, 100.0),
        candle(3, 100.0, 100.11, 99.95, 100.05),
        candle(4, 100.0, 100.0, 100.0, 100.0),
        candle(5, 100.0, 100.09, 99.90, 100.0),
    ];
    let report = report(vec![
        signal(MarketDirection::Long, 0, 100.0),
        signal(MarketDirection::Short, 2, 100.0),
        signal(MarketDirection::Long, 4, 100.0),
    ]);

    let sim = simulate_trades(
        &report,
        &candles,
        TradeSimConfig {
            max_hold_minutes: 1,
            risk_bps: 10.0,
            payout_r: 0.8,
            min_samples: 1,
            min_win_rate: 0.65,
        },
    );

    assert_eq!(sim.trades.len(), 3);
    assert_eq!(sim.trades[0].exit_kind, TradeExitKind::TakeProfit);
    assert_eq!(sim.trades[1].exit_kind, TradeExitKind::StopLoss);
    assert_eq!(sim.trades[2].exit_kind, TradeExitKind::StopLoss);
    assert_eq!(sim.overall.samples, 3);
    assert_eq!(sim.overall.wins, 1);
    assert_eq!(sim.overall.losses, 2);
    assert!((sim.overall.expectancy_r - (-0.4)).abs() < 1e-9);
}
