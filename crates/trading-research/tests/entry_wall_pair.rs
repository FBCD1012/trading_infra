use trading_research::{
    dynamic_wall_lifecycle::LifecyclePoint,
    entry_wall_pair::{CommittedTradeEvidence, build_entry_wall_pair},
    rolling_entry::contracts::TradeReference,
    wall_process_collection::{ProcessFrame, project_process_v2},
};

const START: i64 = 600_000;

fn process() -> trading_research::wall_process_collection::ProcessFeatures {
    let rows = (0..=90)
        .map(|i| {
            let received = START + i * 2_000;
            ProcessFrame {
                received_at_ms: received,
                generated_at_ms: received - 1,
                source_run_id: "source".into(),
                run_id: "wall-run".into(),
                config_hash: "config".into(),
                quality_epoch: Some(7),
                rejection: None,
                source_evidence: None,
                walls: vec![LifecyclePoint {
                    run_id: "wall-run".into(),
                    config_hash: "config".into(),
                    wall_id: "bid-1".into(),
                    observed_at_ms: received - 1,
                    available_at_ms: Some(received),
                    sequence: i as u64 + 1,
                    bid: true,
                    inner_price: 99.,
                    outer_price: 99.,
                    mid_price: 100.,
                    quantity: 10.,
                    peak_quantity: 10.,
                    executed: i as f64,
                    cancelled: 0.,
                    refilled: 0.,
                    distance_bps: 10.,
                    healthy: true,
                    attribution_complete: true,
                    visible: true,
                }],
            }
        })
        .collect::<Vec<_>>();
    project_process_v2(&rows, START, START + 180_000).unwrap()
}

fn trade(id: i64, time: i64, price: f64) -> CommittedTradeEvidence {
    CommittedTradeEvidence {
        reference: TradeReference {
            aggregate_trade_id: id,
            event_time_ms: time,
            received_at_ms: time + 2,
            price,
            quantity: 1.,
            buyer_is_maker: false,
        },
        connection_generation: 3,
        ingress_sequence: id as u64,
        durable_sequence: id as u64,
        durable_at_ms: time + 3,
        payload_sha256: "a".repeat(64),
        source: "WEBSOCKET".into(),
    }
}

#[test]
fn pair_uses_actual_entry_event_plus_ten_minutes_not_fixed_window_end() {
    let decision = START + 181_000;
    let rows = vec![
        trade(10, decision - 1, 100.),
        trade(11, decision + 137, 101.),
        trade(12, decision + 600_000, 102.),
        trade(13, decision + 600_137, 103.),
    ];
    let pair = build_entry_wall_pair(START, &"b".repeat(64), process(), Some(0.61), &rows).unwrap();
    assert_eq!(pair.protocol, "entry_wall_pair.v1");
    assert_eq!(pair.entry.reference.aggregate_trade_id, 11);
    assert_eq!(pair.target.reference.aggregate_trade_id, 13);
    assert_eq!(pair.target_ms, pair.entry.reference.event_time_ms + 600_000);
    assert_ne!(pair.target_ms, START + 600_000);
    assert_eq!(pair.actual_up, Some(true));
    assert_eq!(pair.fixed_window_probability_comparator, Some(0.61));
    assert_eq!(
        pair.fixed_window_probability_role.as_deref(),
        Some("DESCRIPTIVE_DIFFERENT_TARGET")
    );
    assert!(!pair.actionable);
}

#[test]
fn pair_rejects_late_references_trade_gaps_and_non_v2_process_evidence() {
    let decision = START + 181_000;
    let mut late = vec![
        trade(10, decision - 1, 100.),
        trade(11, decision + 2_001, 101.),
        trade(12, decision + 602_001, 102.),
    ];
    assert!(
        build_entry_wall_pair(START, &"b".repeat(64), process(), None, &late)
            .unwrap_err()
            .to_string()
            .contains("ROLLING_REFERENCE_LATE")
    );

    late[1] = trade(12, decision + 100, 101.);
    late[2] = trade(14, decision + 600_100, 102.);
    assert!(
        build_entry_wall_pair(START, &"b".repeat(64), process(), None, &late)
            .unwrap_err()
            .to_string()
            .contains("ENTRY_WALL_TRADE_GAP")
    );

    let mut legacy = process();
    legacy.projection_protocol = None;
    let rows = vec![
        trade(10, decision - 1, 100.),
        trade(11, decision + 100, 101.),
        trade(12, decision + 600_100, 102.),
    ];
    assert!(
        build_entry_wall_pair(START, &"b".repeat(64), legacy, None, &rows)
            .unwrap_err()
            .to_string()
            .contains("ENTRY_WALL_PROCESS_PROTOCOL")
    );
}
