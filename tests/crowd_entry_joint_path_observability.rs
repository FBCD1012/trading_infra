use std::fs;

use chrono::{Local, TimeZone, Utc};
use trading_system::{
    config::{Config, SettlementLane},
    crowd_entry::{
        advice::EventContractDirection,
        display::{format_joint_path_freeze_card, format_joint_path_settlement_line},
        forecast::{ForecastDirection, ZoneBand},
        joint_path::JOINT_PATH_PROTOCOL_VERSION,
        joint_path_model::JointPathCalibrationStateV1,
        joint_path_recorder::JointPathRecorder,
        journal::JointPathRuntimeStateStore,
        path_monte_carlo::{CrowdPathCounts, CrowdPathOutcome},
        runtime_probability::JointPathFrozenSignalV1,
        settlement::{
            CrowdEntryJointPathSettlementPayloadV1, CrowdEntryMonteCarloSettlementRuntime,
            JOINT_PATH_ADAPTER_VERSION, JOINT_PATH_PAYLOAD_VERSION, JOINT_PATH_RESULT_VERSION,
            joint_path_task_draft, resolve_crowd_entry_joint_path_payload,
        },
    },
    event_contract::SETTLEMENT_PRICE_PROTOCOL,
    settlement::{SettlementEvidence, SettlementId, SettlementTrade},
};

#[test]
fn v6_freeze_and_settlement_use_isolated_versioned_files_with_audit_fields() {
    let output = temp_dir("records");
    fs::create_dir_all(&output).unwrap();
    let estimates = output.join("joint_path_estimates_v1.csv");
    let settlements = output.join("joint_path_settlements_v1.csv");
    let signal = frozen_signal();
    let result = settlement_result(&signal, 101.0);
    let mut recorder = JointPathRecorder::open(&estimates, &settlements).unwrap();

    assert!(recorder.append_frozen(&signal).unwrap());
    assert!(recorder.append_settlement(&result).unwrap());
    assert!(!recorder.append_frozen(&signal).unwrap());
    assert!(!recorder.append_settlement(&result).unwrap());

    let estimate_text = fs::read_to_string(&estimates).unwrap();
    let settlement_text = fs::read_to_string(&settlements).unwrap();
    for required in [
        "raw_p_up",
        "calibrated_p_up",
        "oos_validation_state",
        "artifact_id",
        "artifact_cutoff_ms",
        "effective_neighbor_count",
        "valid_paths",
        "evaluation_latency_ms",
        "signal_ts_ms",
        "target_ts_ms",
        "seed",
        "crowd_path_json",
    ] {
        assert!(estimate_text.lines().next().unwrap().contains(required));
        assert!(settlement_text.lines().next().unwrap().contains(required));
    }
    assert!(estimate_text.contains("crowd_entry_joint_path_estimate.v2"));
    assert!(settlement_text.contains("crowd_entry_joint_path_settlement.v2"));
    assert!(estimate_text.contains("p_opposite_sweep_reclaim"));
    assert!(settlement_text.contains("p_opposite_sweep_reclaim"));
    assert!(estimate_text.contains("accepted"));
    fs::remove_dir_all(output).unwrap();
}

#[test]
fn v6_settlement_wording_names_prediction_actual_verdict_and_brier_meaning() {
    let signal = frozen_signal();
    let result = settlement_result(&signal, 101.0);

    let text = format_joint_path_settlement_line(&result);

    assert_eq!(
        text,
        "[结算] 17:55:23–18:05:23 · 预测 UP 58.0% · 实际 UP · 预测正确\n\
概率评分 Brier 0.1764（越低越好；单次结果不是“误差百分比”）"
    );
    assert!(!text.contains("概率误差"));
}

#[test]
fn v6_freeze_card_explains_probability_provenance_and_exact_clock() {
    let signal = frozen_signal();

    let text = format_joint_path_freeze_card("BTCUSDT", &signal);

    assert!(text.contains("[首次冻结 v6] BTCUSDT · 17:55:23–18:05:23"));
    assert!(text.contains("模型方向       UP"));
    assert!(text.contains("校准结算概率   UP 58.0% / DOWN 42.0%"));
    assert!(text.contains("原始结算概率   UP 60.0% / DOWN 40.0%"));
    assert!(text.contains("疑似散户方向   LONG · 仅作路径参照"));
    assert!(text.contains("完整路径终局   顺势60.0% · 反向40.0% · 未决0.0%"));
    assert!(text.contains("反向扫后收回   总体0.0% · 占反向路径0.0%"));
    assert!(text.contains("T0=17:55:23 · T0+600秒=18:05:23"));
    assert!(text.contains("OOS验收        accepted"));
    assert!(text.contains("有效路径 20000/20000"));
    assert!(text.contains("不可变seed     13407952121738808836"));
}

#[test]
fn v6_runtime_state_round_trip_keeps_the_frozen_identity_and_clock() {
    let output = temp_dir("state");
    fs::create_dir_all(&output).unwrap();
    let store =
        JointPathRuntimeStateStore::new(&output.join("joint_path_runtime_state_v1.json")).unwrap();
    let signal = frozen_signal();

    store.save(Some(&signal)).unwrap();
    let restored = store.load().unwrap().unwrap();

    assert_eq!(restored.artifact_id, signal.artifact_id);
    assert_eq!(restored.calibrated_p_up, signal.calibrated_p_up);
    assert_eq!(restored.seed, signal.seed);
    assert_eq!(restored.signal_ts_ms, signal.signal_ts_ms);
    assert_eq!(restored.target_ts_ms, signal.target_ts_ms);
    fs::remove_dir_all(output).unwrap();
}

#[test]
fn v6_resolution_scores_the_frozen_probability_at_exact_t_plus_600() {
    let signal = frozen_signal();
    let payload = CrowdEntryJointPathSettlementPayloadV1 {
        signal: signal.clone(),
    };
    let evidence = SettlementEvidence {
        settlement_id: SettlementId::new(SettlementLane::CrowdEntryForecast, &signal.signal_id)
            .unwrap(),
        aggregate_trade_id: 42,
        source: "binance_agg_trade".to_owned(),
        target_ts_ms: signal.target_ts_ms,
        actual_ts_ms: signal.target_ts_ms,
        price: 101.0,
        lag_ms: 0,
        timely: true,
        aggressive_buy: Some(true),
        high_price: Some(101.0),
        high_ts_ms: Some(signal.target_ts_ms),
        low_price: Some(100.0),
        low_ts_ms: Some(signal.signal_ts_ms),
    };

    let result = resolve_crowd_entry_joint_path_payload(&payload, &evidence).unwrap();

    assert_eq!(result.signal.target_ts_ms, signal.signal_ts_ms + 600_000);
    assert_eq!(result.actual_direction, Some(EventContractDirection::Up));
    assert_eq!(result.prediction_correct, Some(true));
    assert!((result.brier_score.unwrap() - 0.1764).abs() < 1e-12);
    assert_eq!(result.price_protocol, SETTLEMENT_PRICE_PROTOCOL);
}

#[test]
fn v6_settlement_task_keeps_the_frozen_identity_and_exact_target() {
    let signal = frozen_signal();

    let task = joint_path_task_draft(&signal, 5_000).unwrap();

    assert_eq!(task.adapter_version, JOINT_PATH_ADAPTER_VERSION);
    assert_eq!(task.payload_version, JOINT_PATH_PAYLOAD_VERSION);
    assert_eq!(task.target_ts_ms, signal.signal_ts_ms + 600_000);
    assert_eq!(
        task.settlement_id,
        SettlementId::new(SettlementLane::CrowdEntryForecast, &signal.signal_id).unwrap()
    );
    let restored: CrowdEntryJointPathSettlementPayloadV1 =
        serde_json::from_value(task.payload_json).unwrap();
    assert_eq!(restored.signal, signal);
}

#[test]
fn v6_kernel_adapter_delivers_one_idempotent_versioned_settlement() {
    let output = temp_dir("kernel");
    fs::create_dir_all(&output).unwrap();
    let database = output.join("settlement.sqlite3");
    let legacy = output.join("legacy.csv");
    let legacy_path = output.join("legacy-path.csv");
    let estimates = output.join("joint_path_estimates_v1.csv");
    let settlements = output.join("joint_path_settlements_v1.csv");
    let mut runtime = CrowdEntryMonteCarloSettlementRuntime::open_with_joint_path(
        &database,
        &legacy,
        &legacy_path,
        &estimates,
        &settlements,
        &Config::default(),
    )
    .unwrap();
    let signal = frozen_signal();

    assert!(
        runtime
            .register_joint_path(&signal, signal.signal_ts_ms, 5_000)
            .unwrap()
            .inserted
    );
    assert!(
        !runtime
            .register_joint_path(&signal, signal.signal_ts_ms + 1, 5_000)
            .unwrap()
            .inserted
    );
    runtime
        .observe_trades([SettlementTrade {
            aggregate_trade_id: 88,
            event_ts_ms: signal.target_ts_ms,
            price: 101.0,
            source: "binance_agg_trade".to_owned(),
            aggressive_buy: Some(true),
        }])
        .unwrap();
    let report = runtime.dispatch_due(signal.target_ts_ms).unwrap();

    assert_eq!(report.acknowledged_results.len(), 1);
    assert_eq!(
        report.acknowledged_results[0].result_version,
        JOINT_PATH_RESULT_VERSION
    );
    assert_eq!(fs::read_to_string(&settlements).unwrap().lines().count(), 2);
    assert!(runtime.pending_joint_path_signals().unwrap().is_empty());
    fs::remove_dir_all(output).unwrap();
}

fn frozen_signal() -> JointPathFrozenSignalV1 {
    let signal_ts_ms = Local
        .with_ymd_and_hms(2026, 8, 9, 17, 55, 23)
        .single()
        .unwrap()
        .timestamp_millis();
    JointPathFrozenSignalV1 {
        protocol_version: JOINT_PATH_PROTOCOL_VERSION.to_owned(),
        signal_id: format!(
            "crowd-entry-joint-path-formal:v6:{signal_ts_ms}:{}",
            signal_ts_ms + 600_000
        ),
        candidate_id: "live:sequence:0:1".to_owned(),
        recommended_direction: EventContractDirection::Up,
        signal_ts_ms,
        target_ts_ms: signal_ts_ms + 600_000,
        entry_price: 100.0,
        artifact_id: "joint-path-artifact-accepted".to_owned(),
        artifact_cutoff_ms: signal_ts_ms - 86_400_000,
        oos_validation_state: JointPathCalibrationStateV1::Accepted,
        raw_p_up: 0.60,
        raw_p_down: 0.40,
        calibrated_p_up: 0.58,
        calibrated_p_down: 0.42,
        seed: 13407952121738808836,
        requested_paths: 20_000,
        valid_paths: 20_000,
        effective_neighbor_count: 22.5,
        evaluation_latency_ms: 31,
        crowd_path: Some(sample_crowd_path()),
    }
}

fn sample_crowd_path() -> trading_system::crowd_entry::path_monte_carlo::CrowdPathEstimateV1 {
    let mut counts = CrowdPathCounts::default();
    for _ in 0..60 {
        counts.record(CrowdPathOutcome::Follow, true, true, false);
    }
    for _ in 0..40 {
        counts.record(CrowdPathOutcome::DirectOpposite, true, true, false);
    }
    counts
        .into_estimate(
            ForecastDirection::Long,
            ZoneBand::normalized(100.0, 5.0).unwrap(),
            ZoneBand::normalized(99.0, 5.0).unwrap(),
        )
        .unwrap()
}

fn settlement_result(
    signal: &JointPathFrozenSignalV1,
    settlement_price: f64,
) -> trading_system::crowd_entry::settlement::CrowdEntryJointPathSettlementResultV1 {
    let payload = CrowdEntryJointPathSettlementPayloadV1 {
        signal: signal.clone(),
    };
    resolve_crowd_entry_joint_path_payload(
        &payload,
        &SettlementEvidence {
            settlement_id: SettlementId::new(SettlementLane::CrowdEntryForecast, &signal.signal_id)
                .unwrap(),
            aggregate_trade_id: 7,
            source: "binance_agg_trade".to_owned(),
            target_ts_ms: signal.target_ts_ms,
            actual_ts_ms: signal.target_ts_ms,
            price: settlement_price,
            lag_ms: 0,
            timely: true,
            aggressive_buy: Some(true),
            high_price: Some(settlement_price),
            high_ts_ms: Some(signal.target_ts_ms),
            low_price: Some(signal.entry_price),
            low_ts_ms: Some(signal.signal_ts_ms),
        },
    )
    .unwrap()
}

fn temp_dir(label: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "crowd-entry-joint-path-observability-{label}-{}-{}",
        std::process::id(),
        Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ))
}
