use trading_system::{
    config::{Config, SettlementLane},
    settlement::{
        SettlementEvidence, SettlementId, SettlementState, SettlementTaskDraft, SettlementTrade,
        StoredSettlementResult, StoredSettlementTask,
    },
};

#[test]
fn settlement_defaults_are_kernel_owned() {
    let config = Config::default();

    assert_eq!(
        config.settlement.database_path,
        "logs/settlement_control_v1.sqlite3"
    );
    let lanes = serde_yaml::to_string(&config.settlement.lanes).unwrap();
    for lane in SettlementLane::ALL {
        assert!(lanes.contains(&format!("{}: kernel", lane.as_str())));
    }
}

#[test]
fn task_ids_are_namespaced_and_stable() {
    let id =
        SettlementId::new(SettlementLane::AlphaPaper, "signal-7").expect("valid settlement id");

    assert_eq!(id.as_str(), "alpha_paper:signal-7");
}

#[test]
fn task_draft_constructor_preserves_the_kernel_wire_shape() {
    let task = SettlementTaskDraft::new(
        SettlementLane::AlphaPaper,
        "signal-7",
        "alpha-paper:signal-7",
        "alpha-paper.v1",
        "alpha-paper-payload.v1",
        serde_json::json!({"signal_id": "signal-7"}),
        600_000,
        5_000,
        "first-post-boundary-agg-trade.v1",
        true,
    )
    .expect("valid task draft");

    assert_eq!(task.settlement_id.as_str(), "alpha_paper:signal-7");
    assert_eq!(task.trace_id, "alpha-paper:signal-7");
    assert_eq!(task.payload_json["signal_id"], "signal-7");
    assert!(task.validate().is_ok());
}

#[test]
fn evidence_identity_and_target_validation_is_kernel_owned() {
    let settlement_id = SettlementId::new(SettlementLane::AlphaPaper, "signal-9").unwrap();
    let evidence = SettlementEvidence {
        settlement_id: settlement_id.clone(),
        aggregate_trade_id: 7,
        source: "AggTradeLast".into(),
        target_ts_ms: 600_000,
        actual_ts_ms: 600_001,
        price: 100.0,
        lag_ms: 1,
        timely: true,
        aggressive_buy: None,
        high_price: None,
        high_ts_ms: None,
        low_price: None,
        low_ts_ms: None,
    };

    evidence
        .ensure_matches(&settlement_id, Some(600_000), "alpha paper")
        .expect("matching evidence should validate");
    let error = evidence
        .ensure_matches(&settlement_id, Some(600_001), "alpha paper")
        .expect_err("changed target must fail closed");
    assert!(
        error
            .to_string()
            .contains("alpha paper evidence target does not match payload")
    );
}

#[test]
fn acknowledged_tasks_cannot_transition_back_to_due() {
    assert!(
        !SettlementState::Acknowledged.can_transition_to(SettlementState::Due),
        "terminal acknowledgement must be monotonic"
    );
}

#[test]
fn invalid_tasks_and_trades_fail_closed() {
    let task = SettlementTaskDraft {
        settlement_id: SettlementId::new(SettlementLane::AlphaPaper, "signal-8").unwrap(),
        trace_id: String::new(),
        lane: SettlementLane::AlphaPaper,
        adapter_version: "alpha-paper.v1".into(),
        payload_version: "alpha-paper-payload.v1".into(),
        payload_json: serde_json::json!({}),
        target_ts_ms: 600_000,
        max_lag_ms: 5_000,
        price_protocol: "first-post-boundary-agg-trade.v1".into(),
        track_extrema: true,
    };
    assert!(task.validate().is_err(), "empty trace ids must be rejected");

    let trade = SettlementTrade {
        aggregate_trade_id: 1,
        event_ts_ms: 600_001,
        price: f64::NAN,
        source: "AggTradeLast".into(),
        aggressive_buy: None,
    };
    assert!(
        trade.validate().is_err(),
        "nonfinite prices must be rejected"
    );
}

#[test]
fn stored_json_decode_errors_identify_artifact_and_settlement() {
    let settlement_id = SettlementId::new(SettlementLane::AlphaPaper, "decode-1").unwrap();
    let task = StoredSettlementTask {
        settlement_id: settlement_id.clone(),
        trace_id: "trace-decode-1".into(),
        lane: SettlementLane::AlphaPaper,
        adapter_version: "alpha-paper.v1".into(),
        payload_version: "alpha-paper-payload.v1".into(),
        payload_json: serde_json::json!({"unexpected": true}),
        target_ts_ms: 600_000,
        max_lag_ms: 5_000,
        price_protocol: "first-post-boundary-agg-trade.v1".into(),
        track_extrema: true,
        state: SettlementState::Armed,
        retry_count: 0,
        next_retry_ts_ms: None,
        last_error: None,
        created_at_ms: 1,
        updated_at_ms: 1,
    };
    let result = StoredSettlementResult {
        settlement_id,
        result_version: "alpha-paper-result.v1".into(),
        result_json: serde_json::json!({"unexpected": true}),
        created_at_ms: 2,
        acknowledged_at_ms: None,
    };

    let payload_error = task
        .decode_payload::<Vec<String>>()
        .expect_err("invalid payload must fail");
    let result_error = result
        .decode_result::<Vec<String>>()
        .expect_err("invalid result must fail");

    for message in [payload_error.to_string(), result_error.to_string()] {
        assert!(message.contains("alpha-paper"));
        assert!(message.contains("alpha_paper:decode-1"));
    }
}
