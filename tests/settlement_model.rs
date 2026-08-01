use trading_system::{
    config::{Config, SettlementLane, SettlementLaneMode},
    settlement::{SettlementId, SettlementState, SettlementTaskDraft, SettlementTrade},
};

#[test]
fn settlement_defaults_are_compatibility_safe() {
    let config = Config::default();

    assert_eq!(
        config.settlement.database_path,
        "logs/settlement_control_v1.sqlite3"
    );
    for lane in SettlementLane::ALL {
        assert_eq!(
            config.settlement.mode(lane),
            SettlementLaneMode::Legacy,
            "{lane:?} must remain on the legacy writer until shadow comparison passes"
        );
    }
}

#[test]
fn task_ids_are_namespaced_and_stable() {
    let id =
        SettlementId::new(SettlementLane::AlphaPaper, "signal-7").expect("valid settlement id");

    assert_eq!(id.as_str(), "alpha_paper:signal-7");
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
