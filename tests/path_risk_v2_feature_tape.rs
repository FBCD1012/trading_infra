use std::{fs, path::PathBuf, time::SystemTime};

use chrono::{TimeZone, Utc};
use trading_core::market_data::Candle;
use trading_core::path_risk_v2_features::{PathRiskV2PhaseV1, PathRiskV2TradeV1};
use trading_runtime::liquidity_monitor::AggTradeSample;
use trading_runtime::path_risk_v2_feature_tape::{
    PathRiskV2FeatureTapeConfig, PathRiskV2FeatureTapeRecorder,
};

#[test]
fn feature_tape_writes_m2_immediately_and_is_idempotent_across_restart() {
    let root = temp_root("idempotent");
    let config = config(&root);
    let window_start_ms = 1_000_000;
    let trades = complete_trades(window_start_ms + 120_000);

    let mut recorder = PathRiskV2FeatureTapeRecorder::open(config.clone()).expect("open recorder");
    let first = recorder
        .record_phase(window_start_ms, PathRiskV2PhaseV1::M2, 25.0, &trades)
        .expect("record M2");
    assert!(first.appended);
    assert_eq!(first.row.quality_status, "accepted");
    assert!(first.row.features.is_some());
    assert!(!first.row.actionable);
    drop(recorder);

    let mut restarted = PathRiskV2FeatureTapeRecorder::open(config).expect("restart recorder");
    let duplicate = restarted
        .record_phase(window_start_ms, PathRiskV2PhaseV1::M2, 25.0, &trades)
        .expect("repeat M2");
    assert!(!duplicate.appended);
    assert_eq!(
        fs::read_to_string(root.join("features.csv"))
            .unwrap()
            .lines()
            .count(),
        2
    );
    let state = fs::read_to_string(root.join("state.json")).unwrap();
    assert!(state.contains("path-v2:1000000:m2"));
}

#[test]
fn feature_tape_records_rejection_without_fabricating_features() {
    let root = temp_root("rejected");
    let mut recorder = PathRiskV2FeatureTapeRecorder::open(config(&root)).expect("open recorder");
    let scheduled = 1_120_000;
    let incomplete = vec![
        trade(2, scheduled - 10_000, 100.0),
        trade(3, scheduled, 101.0),
    ];

    let result = recorder
        .record_phase(1_000_000, PathRiskV2PhaseV1::M2, 25.0, &incomplete)
        .expect("record rejected M2");
    assert!(result.appended);
    assert_eq!(result.row.quality_status, "rejected");
    assert_eq!(result.row.blockers, vec!["insufficient_trade_coverage"]);
    assert!(result.row.features.is_none());
}

#[test]
fn feature_tape_names_aggregate_trade_gap_rejection() {
    let root = temp_root("aggregate-trade-gap");
    let mut recorder = PathRiskV2FeatureTapeRecorder::open(config(&root)).expect("open recorder");
    let scheduled = 1_120_000;
    let mut trades = complete_trades(scheduled);
    trades[2].aggregate_trade_id += 1;
    trades[3].aggregate_trade_id += 1;

    let result = recorder
        .record_phase(1_000_000, PathRiskV2PhaseV1::M2, 25.0, &trades)
        .expect("record rejected M2");

    assert_eq!(result.row.quality_status, "rejected");
    assert_eq!(result.row.blockers, vec!["aggregate_trade_gap"]);
    assert!(result.row.features.is_none());
}

#[test]
fn due_phase_lifecycle_freezes_m0_and_recovers_it_after_restart() {
    let root = temp_root("lifecycle");
    let config = config(&root);
    let window_start_ms = 1_200_000;
    let m2_trades = complete_trades(window_start_ms + 120_000);

    let mut recorder = PathRiskV2FeatureTapeRecorder::open(config.clone()).expect("open recorder");
    let m2 = recorder
        .record_due_phases(
            window_start_ms,
            window_start_ms + 120_000,
            Some(25.0),
            &m2_trades,
        )
        .expect("record due M2");
    assert_eq!(m2.len(), 1);
    assert_eq!(m2[0].row.phase, PathRiskV2PhaseV1::M2);
    assert_eq!(m2[0].row.m0_remaining_volatility_bps, 25.0);
    drop(recorder);

    let m3_trades = complete_trades(window_start_ms + 180_000);
    let mut restarted = PathRiskV2FeatureTapeRecorder::open(config).expect("restart recorder");
    let m3 = restarted
        .record_due_phases(
            window_start_ms,
            window_start_ms + 180_000,
            Some(99.0),
            &m3_trades,
        )
        .expect("record due M3");
    assert_eq!(m3.len(), 1);
    assert_eq!(m3[0].row.phase, PathRiskV2PhaseV1::M3);
    assert_eq!(m3[0].row.m0_remaining_volatility_bps, 25.0);
}

#[test]
fn due_phase_lifecycle_persists_an_explicit_missing_m0_rejection() {
    let root = temp_root("missing-m0");
    let window_start_ms = 1_200_000;
    let mut recorder = PathRiskV2FeatureTapeRecorder::open(config(&root)).expect("open recorder");

    let result = recorder
        .record_due_phases(
            window_start_ms,
            window_start_ms + 120_000,
            None,
            &complete_trades(window_start_ms + 120_000),
        )
        .expect("record missing M0");

    assert_eq!(result.len(), 1);
    assert_eq!(
        result[0].row.blockers,
        vec!["missing_m0_remaining_volatility"]
    );
    assert!(result[0].row.features.is_none());
}

#[test]
fn runtime_tick_builds_causal_m0_and_trade_features_at_m2() {
    let root = temp_root("runtime-tick");
    let window_start_ms = 1_200_000;
    let mut recorder = PathRiskV2FeatureTapeRecorder::open(config(&root)).expect("open recorder");
    let candles = vec![
        candle(window_start_ms - 600_000, 100.0),
        candle(window_start_ms - 300_000, 101.0),
        candle(window_start_ms, 99.0),
        candle(window_start_ms + 60_000, 200.0),
    ];
    let scheduled = window_start_ms + 120_000;
    let trades = complete_trades(scheduled)
        .into_iter()
        .map(runtime_trade)
        .collect::<Vec<_>>();

    let rows = recorder
        .record_runtime_tick(scheduled, &candles, &trades)
        .expect("runtime M2 tick");

    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].row.phase, PathRiskV2PhaseV1::M2);
    assert_eq!(rows[0].row.quality_status, "accepted");
    assert!(rows[0].row.m0_remaining_volatility_bps > 0.01);
}

#[test]
fn settlement_tape_accumulates_extrema_and_uses_first_post_boundary_trade_once() {
    let root = temp_root("settlement");
    let window_start_ms = 1_200_000;
    let target_ms = window_start_ms + 600_000;
    let mut recorder = PathRiskV2FeatureTapeRecorder::open(config(&root)).expect("open recorder");
    let feature = recorder
        .record_phase(
            window_start_ms,
            PathRiskV2PhaseV1::M2,
            25.0,
            &complete_trades(window_start_ms + 120_000),
        )
        .expect("record feature");
    let observation_price = feature.row.features.as_ref().unwrap().current_price;
    assert_eq!(
        fs::read_to_string(root.join("features.csv"))
            .unwrap()
            .lines()
            .count(),
        2
    );
    assert!(
        !root.join("settlements.csv").exists()
            || fs::read_to_string(root.join("settlements.csv"))
                .unwrap()
                .lines()
                .count()
                == 1
    );

    assert!(
        recorder
            .observe_path_trade(&trade(10, target_ms - 2_000, observation_price * 1.02))
            .expect("upper path")
            .is_empty()
    );
    assert!(
        recorder
            .observe_path_trade(&trade(11, target_ms - 1_000, observation_price * 0.97))
            .expect("lower path")
            .is_empty()
    );
    let settled = recorder
        .observe_path_trade(&trade(12, target_ms, observation_price * 1.01))
        .expect("settlement trade");

    assert_eq!(settled.len(), 1);
    let row = &settled[0].row;
    assert!(row.settlement_timely);
    assert_eq!(row.settlement_lag_ms, Some(0));
    assert!((row.max_up_bps - 200.0).abs() < 1e-9);
    assert!((row.max_down_bps - 300.0).abs() < 1e-9);
    assert_eq!(
        row.max_up_offset_ms,
        target_ms - 2_000 - row.observation_time_ms
    );
    assert_eq!(
        row.max_down_offset_ms,
        target_ms - 1_000 - row.observation_time_ms
    );
    let variation = row.future_path_variation.as_ref().unwrap();
    assert_eq!(variation.trade_count, 3);
    let returns = [
        1.02_f64.ln(),
        (0.97_f64 / 1.02).ln(),
        (1.01_f64 / 0.97).ln(),
    ];
    let expected_rv = returns.iter().map(|value| value * value).sum::<f64>();
    assert!((variation.realized_variance - expected_rv).abs() < 1e-15);
    assert!((variation.high_low_range_bps - (1.02 / 0.97 - 1.0) * 10_000.0).abs() < 1e-9);
    assert!(!row.actionable);
    drop(recorder);
    let mut restarted = PathRiskV2FeatureTapeRecorder::open(config(&root)).unwrap();
    assert!(
        restarted
            .observe_path_trade(&trade(13, target_ms + 1_000, observation_price * 2.0))
            .expect("duplicate settlement")
            .is_empty()
    );
    assert_eq!(
        fs::read_to_string(root.join("settlements.csv"))
            .unwrap()
            .lines()
            .count(),
        2
    );
}

#[test]
fn settlement_pending_extrema_survive_restart() {
    let root = temp_root("settlement-restart");
    let config = config(&root);
    let window_start_ms = 1_200_000;
    let target_ms = window_start_ms + 600_000;
    let mut recorder = PathRiskV2FeatureTapeRecorder::open(config.clone()).expect("open recorder");
    let feature = recorder
        .record_phase(
            window_start_ms,
            PathRiskV2PhaseV1::M3,
            25.0,
            &complete_trades(window_start_ms + 180_000),
        )
        .unwrap();
    let observation_price = feature.row.features.unwrap().current_price;
    recorder
        .observe_path_trade(&trade(20, target_ms - 1_000, observation_price * 1.04))
        .unwrap();
    recorder.checkpoint().unwrap();
    drop(recorder);

    let mut restarted = PathRiskV2FeatureTapeRecorder::open(config).expect("restart recorder");
    let settled = restarted
        .observe_path_trade(&trade(21, target_ms + 1_000, observation_price))
        .expect("settle after restart");
    assert_eq!(settled.len(), 1);
    assert!((settled[0].row.max_up_bps - 400.0).abs() < 1e-9);
    assert!(settled[0].row.settlement_timely);
}

#[test]
fn settlement_tape_records_late_and_missing_boundary_trades_as_rejected() {
    let late_root = temp_root("late-settlement");
    let window_start_ms = 1_200_000;
    let target_ms = window_start_ms + 600_000;
    let mut late = PathRiskV2FeatureTapeRecorder::open(config(&late_root)).unwrap();
    late.record_phase(
        window_start_ms,
        PathRiskV2PhaseV1::M2,
        25.0,
        &complete_trades(window_start_ms + 120_000),
    )
    .unwrap();
    let late_rows = late
        .observe_path_trade(&trade(30, target_ms + 5_001, 100.0))
        .unwrap();
    assert_eq!(late_rows[0].row.quality_status, "rejected");
    assert_eq!(late_rows[0].row.blockers, vec!["settlement_trade_gap"]);
    assert!(!late_rows[0].row.settlement_timely);

    let missing_root = temp_root("missing-settlement");
    let mut missing = PathRiskV2FeatureTapeRecorder::open(config(&missing_root)).unwrap();
    missing
        .record_phase(
            window_start_ms,
            PathRiskV2PhaseV1::M2,
            25.0,
            &complete_trades(window_start_ms + 120_000),
        )
        .unwrap();
    let missing_rows = missing.expire_settlements(target_ms + 5_001).unwrap();
    assert_eq!(missing_rows.len(), 1);
    assert_eq!(missing_rows[0].row.blockers, vec!["settlement_trade_gap"]);
    assert_eq!(missing_rows[0].row.settlement_price, None);
}

fn config(root: &std::path::Path) -> PathRiskV2FeatureTapeConfig {
    PathRiskV2FeatureTapeConfig {
        feature_path: root.join("features.csv"),
        state_path: root.join("state.json"),
        settlement_path: root.join("settlements.csv"),
        max_observation_age_ms: 2_000,
        settlement_grace_ms: 5_000,
    }
}

fn complete_trades(scheduled: i64) -> Vec<PathRiskV2TradeV1> {
    vec![
        trade(1, scheduled - 180_000, 100.0),
        trade(2, scheduled - 60_000, 101.0),
        trade(3, scheduled - 10_000, 102.0),
        trade(4, scheduled, 103.0),
    ]
}

fn trade(id: u64, timestamp_ms: i64, price: f64) -> PathRiskV2TradeV1 {
    PathRiskV2TradeV1 {
        aggregate_trade_id: id,
        timestamp_ms,
        price,
        quantity: 1.0,
        aggressive_buy: id % 2 == 0,
    }
}

fn runtime_trade(trade: PathRiskV2TradeV1) -> AggTradeSample {
    let ts = Utc
        .timestamp_millis_opt(trade.timestamp_ms)
        .single()
        .unwrap();
    AggTradeSample {
        aggregate_trade_id: Some(trade.aggregate_trade_id),
        first_trade_id: None,
        last_trade_id: None,
        ts,
        price: trade.price,
        quantity: trade.quantity,
        aggressive_buy: trade.aggressive_buy,
        exchange_event_time: Some(ts),
        transaction_time: Some(ts),
        local_received_at: ts,
        committed_frame: None,
    }
}

fn candle(close_time: i64, close: f64) -> Candle {
    Candle {
        open_time: close_time - 59_999,
        close_time,
        open: close,
        high: close,
        low: close,
        close,
        volume: 1.0,
        is_closed: true,
    }
}

fn temp_root(label: &str) -> PathBuf {
    let nonce = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!(
        "path-risk-v2-tape-{label}-{}-{nonce}",
        std::process::id()
    ))
}
