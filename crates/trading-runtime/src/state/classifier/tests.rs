use chrono::{Duration, Utc};

use super::{
    HealthStatus, HysteresisState, data_health, data_health_blockers, evaluate_market,
    event_window_direction, five_minute_flow_direction, oi_health_notes,
    realtime_alpha_data_health, realtime_alpha_data_health_blockers,
};
use crate::{
    config::Config,
    types::{
        AlertSeverity, DataHealth, FeatureSnapshot, KlineStructureBias, KlineStructureSetup,
        KlineStructureSnapshot, LiveWindowState, MarketAdvice, MarketDirection, MarketGrade,
    },
};

fn live(minute: u32) -> LiveWindowState {
    let now = Utc::now();
    LiveWindowState {
        window_open: 100.0,
        current_price: 101.0,
        window_ret: 0.01,
        window_cross_count: 1,
        minute_in_window: minute,
        last_update: now,
        price_last_update: now,
        price_source: Default::default(),
        liquidity_last_update: None,
    }
}

#[test]
fn current_event_window_outvotes_opposite_35k_bias_when_one_minute_confirms() {
    let short_window = FeatureSnapshot {
        window_ret: -0.001,
        ema20: 99.0,
        ema60: 100.0,
        ema20_slope: -1.0,
        ema60_slope: -0.5,
        kline_structure: kline_structure(
            KlineStructureBias::Long,
            KlineStructureSetup::LongSweepReclaim,
            80,
        ),
        ..FeatureSnapshot::default()
    };
    let long_window = FeatureSnapshot {
        window_ret: 0.001,
        ema20: 101.0,
        ema60: 100.0,
        ema20_slope: 1.0,
        ema60_slope: 0.5,
        kline_structure: kline_structure(
            KlineStructureBias::Short,
            KlineStructureSetup::ShortSweepRejection,
            80,
        ),
        ..FeatureSnapshot::default()
    };

    assert_eq!(
        event_window_direction(&short_window),
        MarketDirection::Short
    );
    assert_eq!(event_window_direction(&long_window), MarketDirection::Long);
}

fn kline_structure(
    bias: KlineStructureBias,
    setup: KlineStructureSetup,
    quality_score: u32,
) -> KlineStructureSnapshot {
    KlineStructureSnapshot {
        ready: true,
        bias,
        setup,
        range_high_35: Some(101.0),
        range_low_35: Some(99.0),
        mid_35: Some(100.0),
        position_in_range: Some(match bias {
            KlineStructureBias::Long => 0.82,
            KlineStructureBias::Short => 0.18,
            KlineStructureBias::Range => 0.5,
        }),
        quality_score,
        sweep_reclaim: matches!(
            setup,
            KlineStructureSetup::LongSweepReclaim | KlineStructureSetup::ShortSweepRejection
        ),
    }
}

#[test]
fn marks_stale_when_oi_feed_is_old() {
    let config = Config::default();
    let now = Utc::now();
    let health = HealthStatus {
        futures_last_update: now,
        spot_last_update: now,
        oi_last_update: Some(now - Duration::seconds(500)),
        warming_up: false,
        ws_reconnecting: false,
    };
    assert_eq!(data_health(&config, &health, now), DataHealth::Stale);
}

#[test]
fn data_health_blockers_identify_stale_oi_without_blaming_klines() {
    let config = Config::default();
    let now = Utc::now();
    let health = HealthStatus {
        futures_last_update: now,
        spot_last_update: now,
        oi_last_update: Some(now - Duration::seconds(500)),
        warming_up: false,
        ws_reconnecting: false,
    };

    let blockers = data_health_blockers(&config, &health, now);

    assert_eq!(blockers, vec!["OI age=500s>120s".to_string()]);
}

#[test]
fn realtime_alpha_health_treats_stale_oi_as_soft_note() {
    let config = Config::default();
    let now = Utc::now();
    let health = HealthStatus {
        futures_last_update: now,
        spot_last_update: now,
        oi_last_update: Some(now - Duration::seconds(500)),
        warming_up: false,
        ws_reconnecting: false,
    };

    assert_eq!(data_health(&config, &health, now), DataHealth::Stale);
    assert_eq!(
        realtime_alpha_data_health(&config, &health, now),
        DataHealth::Ready
    );
    assert!(realtime_alpha_data_health_blockers(&config, &health, now).is_empty());
    assert_eq!(
        oi_health_notes(&config, &health, now),
        vec!["OI辅助数据过期：age=500s>120s，不参与Alpha硬确认".to_string()]
    );
}

#[test]
fn realtime_alpha_health_still_blocks_stale_klines() {
    let config = Config::default();
    let now = Utc::now();
    let health = HealthStatus {
        futures_last_update: now - Duration::seconds(500),
        spot_last_update: now,
        oi_last_update: Some(now),
        warming_up: false,
        ws_reconnecting: false,
    };

    assert_eq!(
        realtime_alpha_data_health(&config, &health, now),
        DataHealth::Stale
    );
    assert_eq!(
        realtime_alpha_data_health_blockers(&config, &health, now),
        vec!["合约K线age=500s>90s".to_string()]
    );
}

#[test]
fn warming_up_does_not_block_realtime_alpha_health() {
    let config = Config::default();
    let now = Utc::now();
    let health = HealthStatus {
        futures_last_update: now,
        spot_last_update: now,
        oi_last_update: Some(now),
        warming_up: true,
        ws_reconnecting: false,
    };

    assert_eq!(data_health(&config, &health, now), DataHealth::Ready);
}

#[test]
fn hard_risk_override_sets_no_trade_for_extreme_atr() {
    let config = Config::default();
    let snapshot = FeatureSnapshot {
        ts: 1_000,
        atr_spike: 2.2,
        ..FeatureSnapshot::default()
    };
    let decision = evaluate_market(&config, snapshot, DataHealth::Ready, &live(5));
    assert_eq!(decision.grade, MarketGrade::D);
    assert_eq!(decision.advice, MarketAdvice::NoTrade);
    assert_eq!(decision.severity, AlertSeverity::Danger);
}

#[test]
fn hard_risk_override_blocks_new_positions_near_settlement() {
    let config = Config::default();
    let snapshot = FeatureSnapshot {
        ts: 1_000,
        body_ratio_avg: 0.7,
        ..FeatureSnapshot::default()
    };
    let decision = evaluate_market(&config, snapshot, DataHealth::Ready, &live(9));
    assert_eq!(decision.grade, MarketGrade::D);
}

#[test]
fn hysteresis_requires_two_upgrade_scans() {
    let config = Config::default();
    let live = live(5);
    let mut hysteresis = HysteresisState::new();

    let danger = evaluate_market(
        &config,
        FeatureSnapshot {
            ts: 1_000,
            atr_spike: 2.5,
            ..FeatureSnapshot::default()
        },
        DataHealth::Ready,
        &live,
    );
    let first = hysteresis.apply(danger);
    assert_eq!(first.grade, MarketGrade::D);

    let upgrade = evaluate_market(
        &config,
        FeatureSnapshot {
            ts: 2_000,
            body_ratio_avg: 0.8,
            wick_noise: 0.2,
            fakeout_rate: 0.1,
            ema20: 101.0,
            ema60: 100.0,
            ema20_slope: 1.0,
            ema60_slope: 0.5,
            ema20_5m: 101.0,
            ema60_5m: 100.0,
            ema20_slope_5m: 1.0,
            ema60_slope_5m: 0.5,
            window_ret: 0.01,
            spot_volume_ratio: 1.1,
            ..FeatureSnapshot::default()
        },
        DataHealth::Ready,
        &live,
    );
    let second = hysteresis.apply(upgrade.clone());
    assert_eq!(second.grade, MarketGrade::APlus);
    assert_eq!(second.score, upgrade.score);
    assert_eq!(second.advice, MarketAdvice::NoTrade);
    assert!(
        second
            .reasons
            .contains(&"等级升级确认中，等待下一次扫描确认".to_string())
    );
    let third = hysteresis.apply(upgrade);
    assert_eq!(third.grade, MarketGrade::APlus);
    assert_eq!(third.advice, MarketAdvice::AllowTrade);
    assert!(
        !third
            .reasons
            .contains(&"等级升级确认中，等待下一次扫描确认".to_string())
    );
}

#[test]
fn trend_conflict_caps_grade_at_b() {
    let config = Config::default();
    let decision = evaluate_market(
        &config,
        FeatureSnapshot {
            ts: 2_000,
            body_ratio_avg: 0.8,
            wick_noise: 0.2,
            fakeout_rate: 0.1,
            ema20: 101.0,
            ema60: 100.0,
            ema20_slope: 1.0,
            ema60_slope: 0.5,
            ema20_5m: 99.0,
            ema60_5m: 100.0,
            ema20_slope_5m: -1.0,
            ema60_slope_5m: -0.5,
            window_ret: 0.01,
            spot_volume_ratio: 1.2,
            ..FeatureSnapshot::default()
        },
        DataHealth::Ready,
        &live(5),
    );
    assert_eq!(decision.grade, MarketGrade::B);
}

#[test]
fn raw_return_without_indicator_confirmation_stays_c_range() {
    let config = Config::default();
    let decision = evaluate_market(
        &config,
        FeatureSnapshot {
            ts: 2_000,
            body_ratio_avg: 0.65,
            wick_noise: 0.25,
            fakeout_rate: 0.3,
            ema20: 100.0,
            ema60: 101.0,
            ema20_slope: 0.9,
            ema60_slope: 0.1,
            ema20_5m: 99.0,
            ema60_5m: 100.0,
            ema20_slope_5m: -0.3,
            ema60_slope_5m: -0.2,
            futures_ret_5m: 0.0025,
            spot_ret_5m: 0.0023,
            futures_spot_spread: 0.0002,
            window_ret: 0.0025,
            ..FeatureSnapshot::default()
        },
        DataHealth::Ready,
        &live(5),
    );

    assert_eq!(decision.direction, crate::types::MarketDirection::Range);
    assert_eq!(decision.state, crate::types::MarketState::Chop);
    assert_eq!(decision.grade, MarketGrade::C);
    assert!(
        !decision
            .reasons
            .contains(&"1m indicator impulse up; 5m confirmation pending".to_string())
    );
}

#[test]
fn window_up_with_one_minute_momentum_retracing_explains_range_decision() {
    let config = Config::default();
    let decision = evaluate_market(
        &config,
        FeatureSnapshot {
            ts: 2_000,
            body_ratio_avg: 0.65,
            wick_noise: 0.25,
            fakeout_rate: 0.3,
            ema20: 100.0,
            ema60: 100.0,
            ema20_slope: 0.0,
            ema60_slope: 0.0,
            ema20_5m: 100.2,
            ema60_5m: 100.0,
            ema20_slope_5m: 0.1,
            ema60_slope_5m: 0.0,
            ema7: 101.0,
            ema25: 100.8,
            ema99: 100.0,
            ema7_slope: -0.3,
            ema25_slope: 0.1,
            rsi6: 41.0,
            williams_r14: -82.0,
            futures_volume_ratio: 0.8,
            futures_ret_5m: 0.0004,
            spot_ret_5m: 0.0002,
            futures_spot_spread: 0.0002,
            window_ret: 0.0018,
            spot_volume_ratio: 0.8,
            ..FeatureSnapshot::default()
        },
        DataHealth::Ready,
        &live(3),
    );

    assert_eq!(decision.direction, MarketDirection::Range);
    assert_eq!(decision.grade, MarketGrade::C);
    assert!(
        decision
            .reasons
            .contains(&"10m window up but 1m momentum is retracing".to_string())
    );
}

#[test]
fn five_minute_flow_requires_futures_spot_confirmation() {
    assert_eq!(
        five_minute_flow_direction(&FeatureSnapshot {
            futures_ret_5m: 0.002,
            spot_ret_5m: 0.0015,
            futures_spot_spread: 0.0005,
            ..FeatureSnapshot::default()
        }),
        crate::types::MarketDirection::Long
    );
    assert_eq!(
        five_minute_flow_direction(&FeatureSnapshot {
            futures_ret_5m: 0.002,
            spot_ret_5m: 0.0,
            futures_spot_spread: 0.002,
            ..FeatureSnapshot::default()
        }),
        crate::types::MarketDirection::Range
    );
    assert_eq!(
        five_minute_flow_direction(&FeatureSnapshot {
            futures_ret_5m: -0.002,
            spot_ret_5m: -0.0015,
            futures_spot_spread: -0.0005,
            ..FeatureSnapshot::default()
        }),
        crate::types::MarketDirection::Short
    );
}

#[test]
fn long_35k_structure_with_non_opposing_5m_reaches_b() {
    let config = Config::default();
    let decision = evaluate_market(
        &config,
        FeatureSnapshot {
            ts: 2_000,
            body_ratio_avg: 0.5,
            wick_noise: 0.4,
            fakeout_rate: 0.3,
            ema20: 101.0,
            ema60: 100.0,
            ema20_slope: 0.2,
            ema60_slope: 0.1,
            ema20_5m: 100.0,
            ema60_5m: 100.0,
            ema20_slope_5m: 0.0,
            ema60_slope_5m: 0.0,
            futures_ret_5m: 0.0004,
            spot_ret_5m: 0.0003,
            futures_spot_spread: 0.0001,
            window_ret: 0.0010,
            kline_structure: kline_structure(
                KlineStructureBias::Long,
                KlineStructureSetup::LongSweepReclaim,
                75,
            ),
            ..FeatureSnapshot::default()
        },
        DataHealth::Ready,
        &live(5),
    );

    assert_eq!(decision.direction, MarketDirection::Long);
    assert!(decision.grade <= MarketGrade::B);
    assert!(decision.score >= config.kline_structure.min_quality_for_b);
    assert!(
        decision
            .reasons
            .contains(&"35K structure bias long".to_string())
    );
    assert!(
        decision
            .reasons
            .contains(&"35K lower sweep reclaimed".to_string())
    );
    assert!(decision.alpha_candidates.is_empty());
}

#[test]
fn short_35k_structure_with_non_opposing_5m_reaches_b() {
    let config = Config::default();
    let decision = evaluate_market(
        &config,
        FeatureSnapshot {
            ts: 2_000,
            body_ratio_avg: 0.5,
            wick_noise: 0.4,
            fakeout_rate: 0.3,
            ema20: 99.0,
            ema60: 100.0,
            ema20_slope: -0.2,
            ema60_slope: -0.1,
            ema20_5m: 100.0,
            ema60_5m: 100.0,
            ema20_slope_5m: 0.0,
            ema60_slope_5m: 0.0,
            futures_ret_5m: -0.0004,
            spot_ret_5m: -0.0003,
            futures_spot_spread: -0.0001,
            window_ret: -0.0010,
            kline_structure: kline_structure(
                KlineStructureBias::Short,
                KlineStructureSetup::ShortSweepRejection,
                75,
            ),
            ..FeatureSnapshot::default()
        },
        DataHealth::Ready,
        &live(5),
    );

    assert_eq!(decision.direction, MarketDirection::Short);
    assert!(decision.grade <= MarketGrade::B);
    assert!(decision.score >= config.kline_structure.min_quality_for_b);
    assert!(
        decision
            .reasons
            .contains(&"35K structure bias short".to_string())
    );
    assert!(
        decision
            .reasons
            .contains(&"35K upper sweep rejected".to_string())
    );
}

#[test]
fn kline_35_structure_conflict_caps_grade_below_a() {
    let config = Config::default();
    let decision = evaluate_market(
        &config,
        FeatureSnapshot {
            ts: 2_000,
            body_ratio_avg: 0.8,
            wick_noise: 0.2,
            fakeout_rate: 0.1,
            ema20: 101.0,
            ema60: 100.0,
            ema20_slope: 1.0,
            ema60_slope: 0.5,
            ema20_5m: 99.0,
            ema60_5m: 100.0,
            ema20_slope_5m: -1.0,
            ema60_slope_5m: -0.5,
            window_ret: 0.01,
            spot_volume_ratio: 1.2,
            kline_structure: kline_structure(
                KlineStructureBias::Long,
                KlineStructureSetup::LongContinuation,
                82,
            ),
            ..FeatureSnapshot::default()
        },
        DataHealth::Ready,
        &live(5),
    );

    assert!(decision.grade >= MarketGrade::B);
    assert!(
        decision
            .reasons
            .contains(&"35K structure conflicts with 5m flow".to_string())
    );
}

#[test]
fn high_fakeout_and_wick_noise_blocks_a_tier() {
    let config = Config::default();
    let decision = evaluate_market(
        &config,
        FeatureSnapshot {
            ts: 2_000,
            body_ratio_avg: 0.8,
            wick_noise: 0.8,
            fakeout_rate: 0.6,
            ema20: 101.0,
            ema60: 100.0,
            ema20_slope: 1.0,
            ema60_slope: 0.5,
            ema20_5m: 101.0,
            ema60_5m: 100.0,
            ema20_slope_5m: 1.0,
            ema60_slope_5m: 0.5,
            window_ret: 0.01,
            spot_volume_ratio: 1.2,
            kline_structure: kline_structure(
                KlineStructureBias::Long,
                KlineStructureSetup::LongSweepReclaim,
                88,
            ),
            ..FeatureSnapshot::default()
        },
        DataHealth::Ready,
        &live(5),
    );

    assert!(decision.grade >= MarketGrade::B);
    assert_eq!(decision.advice, MarketAdvice::NoTrade);
    assert!(
        decision
            .reasons
            .contains(&"breakout quality is poor".to_string())
    );
}

#[test]
fn indicator_confirmed_one_minute_impulse_sets_ten_minute_final_bias() {
    let config = Config::default();
    let decision = evaluate_market(
        &config,
        FeatureSnapshot {
            ts: 2_000,
            body_ratio_avg: 0.65,
            wick_noise: 0.25,
            fakeout_rate: 0.3,
            ema20: 100.0,
            ema60: 101.0,
            ema20_slope: 0.9,
            ema60_slope: 0.1,
            ema20_5m: 99.0,
            ema60_5m: 100.0,
            ema20_slope_5m: -0.3,
            ema60_slope_5m: -0.2,
            ema7: 101.2,
            ema25: 100.7,
            ema99: 100.0,
            ema7_slope: 1.1,
            ema25_slope: 0.4,
            rsi6: 76.0,
            williams_r14: -8.0,
            futures_volume_ratio: 1.8,
            futures_ret_5m: 0.0025,
            spot_ret_5m: 0.0023,
            futures_spot_spread: 0.0002,
            window_ret: 0.0025,
            ..FeatureSnapshot::default()
        },
        DataHealth::Ready,
        &live(5),
    );

    assert_eq!(decision.direction, crate::types::MarketDirection::Long);
    assert_eq!(decision.state, crate::types::MarketState::TrendUp);
    assert_eq!(decision.grade, MarketGrade::B);
    assert!(
        decision
            .reasons
            .contains(&"10m window up with 5m confirmation".to_string())
    );
}

fn strong_snapshot_with_score_inputs(spot_volume_ratio: f64) -> FeatureSnapshot {
    FeatureSnapshot {
        ts: 2_000,
        body_ratio_avg: 0.8,
        wick_noise: 0.2,
        fakeout_rate: 0.1,
        ema20: 101.0,
        ema60: 100.0,
        ema20_slope: 1.0,
        ema60_slope: 0.5,
        ema20_5m: 101.0,
        ema60_5m: 100.0,
        ema20_slope_5m: 1.0,
        ema60_slope_5m: 0.5,
        window_ret: 0.01,
        spot_volume_ratio,
        ..FeatureSnapshot::default()
    }
}

fn b_score_snapshot() -> FeatureSnapshot {
    let mut snapshot = strong_snapshot_with_score_inputs(0.0);
    snapshot.window_ret = 0.0;
    snapshot.fakeout_rate = 0.3;
    snapshot
}

fn c_score_snapshot() -> FeatureSnapshot {
    let mut snapshot = b_score_snapshot();
    snapshot.ema20_5m = 99.0;
    snapshot.ema60_5m = 100.0;
    snapshot.ema20_slope_5m = -1.0;
    snapshot.ema60_slope_5m = -0.5;
    snapshot
}

#[test]
fn hysteresis_downgrades_from_b_to_c_immediately() {
    let config = Config::default();
    let live = live(5);
    let mut hysteresis = HysteresisState::new();

    let b_decision = evaluate_market(&config, b_score_snapshot(), DataHealth::Ready, &live);
    assert_eq!(b_decision.score, 60);
    assert_eq!(hysteresis.apply(b_decision).grade, MarketGrade::B);

    let c_decision = evaluate_market(&config, c_score_snapshot(), DataHealth::Ready, &live);
    assert_eq!(c_decision.score, 45);

    let displayed = hysteresis.apply(c_decision);

    assert_eq!(displayed.grade, MarketGrade::C);
}

#[test]
fn hysteresis_downgrades_from_b_to_stale_d_immediately() {
    let config = Config::default();
    let live = live(5);
    let mut hysteresis = HysteresisState::new();

    let b_decision = evaluate_market(&config, b_score_snapshot(), DataHealth::Ready, &live);
    assert_eq!(hysteresis.apply(b_decision).grade, MarketGrade::B);

    let stale = evaluate_market(&config, c_score_snapshot(), DataHealth::Stale, &live);
    assert_eq!(stale.grade, MarketGrade::D);

    let displayed = hysteresis.apply(stale);

    assert_eq!(displayed.grade, MarketGrade::D);
    assert_eq!(displayed.advice, MarketAdvice::NoTrade);
}

#[test]
fn score_seventy_to_seventy_nine_is_a_minus_small_size() {
    let config = Config::default();
    let mut snapshot = strong_snapshot_with_score_inputs(0.0);
    snapshot.fakeout_rate = 0.3;

    let decision = evaluate_market(&config, snapshot, DataHealth::Ready, &live(5));

    assert_eq!(decision.score, 70);
    assert_eq!(decision.grade, MarketGrade::AMinus);
    assert_eq!(decision.advice, MarketAdvice::SmallSize);
}

#[test]
fn score_eighty_to_eighty_nine_is_a_normal_execution_tier() {
    let config = Config::default();
    let decision = evaluate_market(
        &config,
        strong_snapshot_with_score_inputs(0.0),
        DataHealth::Ready,
        &live(5),
    );

    assert_eq!(decision.score, 85);
    assert_eq!(decision.grade, MarketGrade::A);
    assert_eq!(decision.advice, MarketAdvice::AllowTrade);
}

#[test]
fn score_ninety_and_above_is_a_plus() {
    let config = Config::default();
    let decision = evaluate_market(
        &config,
        strong_snapshot_with_score_inputs(1.1),
        DataHealth::Ready,
        &live(5),
    );

    assert_eq!(decision.score, 95);
    assert_eq!(decision.grade, MarketGrade::APlus);
    assert_eq!(decision.advice, MarketAdvice::AllowTrade);
}
