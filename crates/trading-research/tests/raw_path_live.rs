use chrono::{TimeZone, Utc};
use trading_core::liquidity_service::{AggTradeSnapshot, AggTradeTransportV1, ClosedKlineHealthV1};
use trading_infra::path_structure_sources::PathStructureLiquidityFacts;
use trading_research::fixed_joint_model::{FrozenPath, PathHead};
use trading_research::raw_path_live::{PathLive, PredictionSink, load_model, predict_phase};
use trading_research::raw_path_live_display::prediction_card;
use trading_research::raw_path_model::{FEATURE_NAMES, phase_row};

const T0: i64 = 1_789_700_400_000;

fn model() -> FrozenPath {
    FrozenPath {
        schema_version: "raw_path_quantile_model.v1".into(),
        feature_names: FEATURE_NAMES.iter().map(|s| s.to_string()).collect(),
        quantiles: [0.5, 0.8, 0.95],
        trained_through_ms: T0 - 2000000,
        selected_through_ms: T0 - 1000000,
        heads: [120, 180]
            .into_iter()
            .flat_map(|phase| {
                ["up", "down"].into_iter().map(move |side| PathHead {
                    phase,
                    side: side.into(),
                    constants: [-1., 20., 10.],
                    models: Vec::new(),
                })
            })
            .collect(),
        actionable: false,
    }
}
fn facts(second: i64, connected: i64) -> PathStructureLiquidityFacts {
    let ts = T0 + second * 1000;
    PathStructureLiquidityFacts {
        closed_kline_health: ClosedKlineHealthV1::default(),
        ten_minute_pricing: None,
        generated_at_ms: ts + 1000,
        symbol: "BTCUSDT".into(),
        refresh_ms: 500,
        recent_agg_trades: vec![AggTradeSnapshot {
            aggregate_trade_id: Some((second + 100) as u64),
            first_trade_id: None,
            last_trade_id: None,
            exchange_event_time: None,
            transaction_time: None,
            ts: Utc.timestamp_millis_opt(ts).unwrap(),
            local_received_at: Utc.timestamp_millis_opt(ts + 10).unwrap(),
            price: 100. + second as f64 / 10000.,
            quantity: 1.,
            aggressive_buy: second % 2 == 0,
            committed_frame: None,
        }],
        execution_grade: false,
        agg_trade_transport: Some(AggTradeTransportV1 {
            ingestion: None,
            schema_version: "agg_trade_transport.v1".into(),
            observed_at_ms: ts + 1000,
            connected: true,
            connected_at_ms: Some(connected),
            outage_started_ms: None,
        }),
        source_session_id: Some("source-session".into()),
        source_run_id: Some("source-run".into()),
        source_event_id: Some(format!("source:{second}")),
    }
}
fn engine() -> PathLive {
    PathLive::new(
        model(),
        "a".repeat(64),
        T0 - 2000,
        "session".into(),
        "run".into(),
    )
    .unwrap()
}
fn feed(e: &mut PathLive, end: i64) -> Vec<trading_research::raw_path_live::PathPrediction> {
    let mut out = Vec::new();
    for second in -1..=end {
        out.extend(
            e.tick(&facts(second, T0 - 5000), T0 + second * 1000 + 1000)
                .unwrap(),
        );
    }
    out
}
#[test]
fn frozen_model_emits_two_path_phases_without_m2_m3_or_depth() {
    let mut e = engine();
    let out = feed(&mut e, 180);
    assert_eq!(
        out.iter().map(|p| p.phase_seconds).collect::<Vec<_>>(),
        [120, 180]
    );
    for p in &out {
        assert_eq!(p.target_settlement_ms, T0 + 600000);
        assert_eq!(p.features.len(), 20);
        assert!(!p.actionable);
        assert_eq!(p.label_reference, "phase_price");
        assert_eq!(p.source_run_id.as_deref(), Some("source-run"));
        assert!(p.up_bps.windows(2).all(|w| w[0] <= w[1]));
        assert!(p.down_bps.windows(2).all(|w| w[0] <= w[1]));
        let text = prediction_card(p);
        assert!(text.contains("上冲") && text.contains("下探") && text.contains("P95"));
        assert!(!text.contains("冻结") && !text.contains("方向概率"));
    }
    assert!(
        e.tick(&facts(180, T0 - 5000), T0 + 181000)
            .unwrap()
            .is_empty()
    );
}
#[test]
fn disconnect_after_120_preserves_earlier_prediction_and_rejects_180() {
    let mut e = engine();
    let out = feed(&mut e, 120);
    assert_eq!(out.len(), 1);
    e.disconnected(T0 + 121500);
    for s in 121..=180 {
        assert!(
            e.tick(&facts(s, T0 + 121000), T0 + s * 1000 + 1000)
                .unwrap()
                .is_empty()
        );
    }
    assert_eq!(out[0].phase_seconds, 120);
}
#[test]
fn restart_midwindow_never_backfills_a_prediction() {
    let mut e = PathLive::new(
        model(),
        "a".repeat(64),
        T0 + 30000,
        "session".into(),
        "run".into(),
    )
    .unwrap();
    for s in 30..=180 {
        assert!(
            e.tick(&facts(s, T0 - 5000), T0 + s * 1000 + 1000)
                .unwrap()
                .is_empty()
        );
    }
}
#[test]
fn online_features_equal_offline_training_and_frozen_predictions() {
    use trading_core::path_structure_raw_v2::{
        PathStructureRawObservationV2 as Observation, PathStructureRawTrajectoryPointV2 as Point,
    };
    let o = Observation {
        schema_version: "ten_minute_path_structure_raw.v2".into(),
        event_id: format!("raw-path-live:BTCUSDT:{T0}"),
        symbol: "BTCUSDT".into(),
        window_start_ms: T0,
        target_settlement_ms: T0 + 600000,
        observation_time_ms: T0,
        strike_price: 100.,
        source_as_of_ms: T0,
        source_age_ms: 0,
        source_sequence_continuous: true,
        config_hash: "test".into(),
        collector_protocol: "legacy-unversioned".into(),
        collector_build_sha: "legacy-unversioned".into(),
        actionable: false,
    };
    let points = (0..=600)
        .map(|s| Point {
            schema_version: o.schema_version.clone(),
            event_id: o.event_id.clone(),
            window_start_ms: T0,
            target_settlement_ms: T0 + 600000,
            second_ms: T0 + s * 1000,
            as_of_ms: T0 + s * 1000,
            reference_price: 100. + s as f64 / 10000.,
            signed_distance_to_strike_bps: (s as f64 / 10000. / 100.) * 10000.,
            aggressive_buy_notional: if s % 2 == 0 {
                100. + s as f64 / 10000.
            } else {
                0.
            },
            aggressive_sell_notional: if s % 2 != 0 {
                100. + s as f64 / 10000.
            } else {
                0.
            },
            trade_count: 1,
            max_trade_notional: 100. + s as f64 / 10000.,
            source_age_ms: 0,
            sequence_continuous: true,
            valid: true,
            collector_protocol: o.collector_protocol.clone(),
            collector_build_sha: o.collector_build_sha.clone(),
            actionable: false,
        })
        .collect::<Vec<_>>();
    for p in feed(&mut engine(), 180) {
        assert_eq!(
            p.features,
            phase_row(&o, &points, p.phase_seconds).unwrap().features
        );
        let q = predict_phase(&model(), p.phase_seconds, &p.features).unwrap();
        assert_eq!((p.up_bps, p.down_bps), q);
        assert_eq!(q, ([0., 10., 20.], [0., 10., 20.]));
    }
}
#[test]
fn new_trade_revising_frozen_second_is_rejected() {
    let mut e = engine();
    feed(&mut e, 10);
    let mut f = facts(11, T0 - 5000);
    f.recent_agg_trades[0].ts = Utc.timestamp_millis_opt(T0 + 10000).unwrap();
    assert!(e.tick(&f, T0 + 12000).unwrap().is_empty());
    assert_eq!(e.status, "DEGRADED:LATE_TRADE_AFTER_SECOND_FREEZE");
}
#[test]
fn transport_reconnect_and_run_change_invalidate_prefix() {
    for change_run in [false, true] {
        let mut e = engine();
        feed(&mut e, 10);
        let mut f = facts(11, if change_run { T0 - 5000 } else { T0 + 10500 });
        if change_run {
            f.source_run_id = Some("new-source-run".into());
        }
        assert!(e.tick(&f, T0 + 12000).unwrap().is_empty());
        assert_eq!(e.status, "DEGRADED:AGGTRADE_CONNECTION_CHANGED");
    }
}
#[test]
fn actual_compute_completion_past_deadline_prevents_prediction() {
    let mut e = engine();
    feed(&mut e, 119);
    e.set_clock(|| T0 + 122001);
    assert!(
        e.tick(&facts(120, T0 - 5000), T0 + 121000)
            .unwrap()
            .is_empty()
    );
    assert_eq!(e.status, "DEGRADED:COMPUTE_DEADLINE_MISSED");
}
fn temp_dir() -> std::path::PathBuf {
    let p = std::env::temp_dir().join(format!(
        "raw-path-live-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&p).unwrap();
    p
}
#[test]
fn persistence_survives_restart_and_rejects_duplicates_or_model_swap() {
    let dir = temp_dir();
    let p = feed(&mut engine(), 120).pop().unwrap();
    let mut sink = PredictionSink::open(&dir, &p.model_sha256).unwrap();
    sink.persist(&p).unwrap();
    drop(sink);
    assert_eq!(
        std::fs::read_to_string(dir.join("predictions.jsonl"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    let latest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("latest.json")).unwrap()).unwrap();
    assert_eq!(latest["event_id"], p.event_id);
    assert!(PredictionSink::open(&dir, "b").is_err());
    assert!(
        PredictionSink::open(&dir, &p.model_sha256)
            .unwrap()
            .persist(&p)
            .is_err()
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore = "requires immutable local September 17 training artifacts; run explicitly"]
fn local_latest_artifact_matches_every_saved_test_quantile() {
    use std::io::{BufRead, BufReader};
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../artifacts/research_runs/raw_path_rust_v1_20260917_02");
    let (model, hash) =
        trading_research::raw_path_live::load_model_bound(&dir.join("model.json")).unwrap();
    assert_eq!(
        hash,
        "517c992d547a58b7ed97082244b180e4a1bc440c5f247302abe512abb5a607bb"
    );
    let mut phases = std::collections::BTreeMap::new();
    for line in BufReader::new(std::fs::File::open(dir.join("dataset.jsonl")).unwrap()).lines() {
        let v: serde_json::Value = serde_json::from_str(&line.unwrap()).unwrap();
        if v["split"] != "test" {
            continue;
        }
        for key in ["m2", "m3"] {
            let row: trading_research::raw_path_model::PhaseRow =
                serde_json::from_value(v[key].clone()).unwrap();
            phases.insert((row.event_id, row.elapsed_seconds), row.features);
        }
    }
    let mut checked = 0;
    for line in
        BufReader::new(std::fs::File::open(dir.join("test_predictions.jsonl")).unwrap()).lines()
    {
        let v: serde_json::Value = serde_json::from_str(&line.unwrap()).unwrap();
        let phase = v["elapsed_seconds"].as_i64().unwrap();
        let id = v["event_id"].as_str().unwrap().to_string();
        let (up, down) = predict_phase(&model, phase, &phases[&(id, phase)]).unwrap();
        let predicted = if v["side"] == "up" { up } else { down };
        for (i, value) in predicted.iter().enumerate() {
            assert!(
                (value - v["quantiles_bps"][i].as_f64().unwrap()).abs() < 1e-10,
                "quantile drift: {v}"
            );
        }
        checked += 1;
    }
    assert_eq!(checked, 684); // 171 independent test windows × two phases × two sides.
}
#[test]
fn loader_rejects_wrong_label_and_old_artifact_contracts() {
    let dir = temp_dir();
    let file = dir.join("model.json");
    let mut v = serde_json::to_value(model()).unwrap();
    v["label_reference"] = "phase_price".into();
    v["projection"] = "clip_nonnegative_then_sort".into();
    std::fs::write(&file, serde_json::to_vec(&v).unwrap()).unwrap();
    assert!(load_model(&file).is_ok());
    v["label_reference"] = "strike_price".into();
    std::fs::write(&file, serde_json::to_vec(&v).unwrap()).unwrap();
    assert!(load_model(&file).is_err());
    v["label_reference"] = "phase_price".into();
    v["schema_version"] = "ten_minute_path_risk_v2".into();
    std::fs::write(&file, serde_json::to_vec(&v).unwrap()).unwrap();
    assert!(load_model(&file).is_err());
    std::fs::remove_dir_all(dir).unwrap();
}
#[test]
fn missed_second_and_sequence_gap_reject_current_prefix() {
    let mut e = engine();
    assert!(feed(&mut e, 10).is_empty());
    assert!(
        e.tick(&facts(12, T0 - 5000), T0 + 13000)
            .unwrap()
            .is_empty()
    );
    assert!(e.status.starts_with("DEGRADED:"));
    for s in 13..=180 {
        assert!(
            e.tick(&facts(s, T0 - 5000), T0 + s * 1000 + 1000)
                .unwrap()
                .is_empty()
        );
    }
}
#[test]
fn future_or_stale_snapshot_is_rejected_not_used() {
    for generated in [T0 + 2001, T0 - 2001] {
        let mut e = engine();
        let mut f = facts(0, T0 - 5000);
        f.generated_at_ms = generated;
        assert!(e.tick(&f, T0 + 1000).unwrap().is_empty());
        assert!(e.status.starts_with("DEGRADED:"));
    }
}

#[test]
fn empty_or_quiet_stale_trade_source_never_reports_ready() {
    let mut e = engine();
    let mut f = facts(0, T0 - 5000);
    f.recent_agg_trades.clear();
    assert!(e.tick(&f, T0 + 1000).unwrap().is_empty());
    assert_eq!(e.status, "DEGRADED:SOURCE_TRADE_MISSING");
    let mut e = engine();
    feed(&mut e, 180);
    let mut f = facts(185, T0 - 5000);
    f.recent_agg_trades.clear();
    assert!(e.tick(&f, T0 + 186000).unwrap().is_empty());
    assert_eq!(e.status, "DEGRADED:SOURCE_TRADE_STALE");
}

#[test]
fn quiet_connected_stream_uses_training_point_age_not_poll_age() {
    let mut e = engine();
    feed(&mut e, 1);
    for s in 2..=4 {
        let mut f = facts(s, T0 - 5000);
        f.recent_agg_trades.clear();
        assert!(e.tick(&f, T0 + s * 1000 + 1000).unwrap().is_empty());
        assert_eq!(e.status, "OBSERVING_PREFIX");
    }
}
