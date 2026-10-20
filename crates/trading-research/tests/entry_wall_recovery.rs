use chrono::{TimeZone, Utc};
use trading_core::market_ingress::{MarketFeedKind, MarketFrameIdentityV1, MarketFrameSourceV1};
use trading_infra::market_tape::{
    CommittedMarketRawFrame, MarketRawRecordKindV1, RawMarketPayload,
};
use trading_research::{
    dynamic_wall_lifecycle::LifecyclePoint,
    entry_wall_pair::CommittedTradeEvidence,
    entry_wall_recovery::{EntryWallRecovery, RecoveryCandidate},
    rolling_entry::contracts::TradeReference,
    wall_process_collection::{ProcessFrame, project_process_v2},
};

const START: i64 = 600_000;

fn process() -> trading_research::wall_process_collection::ProcessFeatures {
    let rows = (0..=90)
        .map(|i| {
            let t = START + i * 2_000;
            ProcessFrame {
                received_at_ms: t,
                generated_at_ms: t - 1,
                source_run_id: "source".into(),
                run_id: "run".into(),
                config_hash: "config".into(),
                quality_epoch: Some(1),
                rejection: None,
                source_evidence: None,
                walls: vec![LifecyclePoint {
                    run_id: "run".into(),
                    config_hash: "config".into(),
                    wall_id: "wall".into(),
                    observed_at_ms: t - 1,
                    available_at_ms: Some(t),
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
                    distance_bps: 5.,
                    healthy: true,
                    attribution_complete: true,
                    visible: true,
                }],
            }
        })
        .collect::<Vec<_>>();
    project_process_v2(&rows, START, START + 180_000).unwrap()
}

fn candidate() -> RecoveryCandidate {
    RecoveryCandidate {
        window_start_ms: START,
        process_evidence_sha256: "b".repeat(64),
        process: process(),
        fixed_window_probability_comparator: Some(0.6),
        original_rejection: Some("PROCESS_EVIDENCE_LIMIT".into()),
    }
}

fn trade(id: i64, t: i64, p: f64) -> CommittedTradeEvidence {
    CommittedTradeEvidence {
        reference: TradeReference {
            aggregate_trade_id: id,
            event_time_ms: t,
            received_at_ms: t + 1,
            price: p,
            quantity: 1.,
            buyer_is_maker: false,
        },
        connection_generation: 1,
        ingress_sequence: id as u64,
        durable_sequence: id as u64,
        durable_at_ms: t + 2,
        payload_sha256: "a".repeat(64),
        source: "WEBSOCKET".into(),
    }
}

fn raw_trade(
    id: i64,
    event_time_ms: i64,
    received_at_ms: i64,
    durable_at_ms: i64,
) -> CommittedMarketRawFrame {
    let payload = serde_json::to_vec(&serde_json::json!({
        "e":"aggTrade", "s":"BTCUSDT", "a":id, "T":event_time_ms,
        "p":"101.0", "q":"1.0", "m":false
    }))
    .unwrap();
    CommittedMarketRawFrame {
        kind: MarketRawRecordKindV1::Data,
        feed: MarketFeedKind::AggTrade,
        symbol: "BTCUSDT".into(),
        connection_generation: 1,
        identity: Some(
            MarketFrameIdentityV1::new(
                MarketFeedKind::AggTrade,
                "BTCUSDT",
                id as u64,
                1,
                Utc.timestamp_millis_opt(received_at_ms).single().unwrap(),
            )
            .unwrap(),
        ),
        durable_at: Utc.timestamp_millis_opt(durable_at_ms).single().unwrap(),
        source: Some(MarketFrameSourceV1::WebSocket),
        payload: RawMarketPayload::Text(payload),
        payload_sha256: "a".repeat(64),
        reason: None,
    }
}

#[test]
fn streaming_recovery_pairs_without_holding_the_full_archive() {
    let decision = START + 181_000;
    let mut replay = EntryWallRecovery::new(vec![candidate()]).unwrap();
    replay.accept_trade(trade(10, decision - 1, 100.)).unwrap();
    replay
        .accept_trade(trade(11, decision + 100, 101.))
        .unwrap();
    replay
        .accept_trade(trade(12, decision + 600_100, 103.))
        .unwrap();
    let result = replay.finish();
    assert_eq!(result.pairs.len(), 1);
    assert!(result.rejections.is_empty());
    assert_eq!(result.pairs[0].entry.reference.aggregate_trade_id, 11);
    assert_eq!(result.pairs[0].target.reference.aggregate_trade_id, 12);
}

#[test]
fn trade_gap_or_external_gap_rejects_only_the_affected_window() {
    let decision = START + 181_000;
    let mut replay = EntryWallRecovery::new(vec![candidate()]).unwrap();
    replay
        .accept_trade(trade(11, decision + 100, 101.))
        .unwrap();
    replay
        .accept_trade(trade(13, decision + 600_100, 103.))
        .unwrap();
    let result = replay.finish();
    assert!(result.pairs.is_empty());
    assert!(result.rejections[&START].contains("ENTRY_WALL_TRADE_GAP"));
    assert_eq!(result.gap_reasons["ENTRY_WALL_TRADE_GAP"], 1);

    let mut replay = EntryWallRecovery::new(vec![candidate()]).unwrap();
    replay
        .accept_trade(trade(11, decision + 100, 101.))
        .unwrap();
    replay.observe_external_gap(decision + 300_000, "EXTERNAL_GAP");
    replay
        .accept_trade(trade(12, decision + 600_100, 103.))
        .unwrap();
    let result = replay.finish();
    assert!(result.pairs.is_empty());
    assert!(result.rejections[&START].contains("ENTRY_WALL_EXTERNAL_GAP"));
    assert_eq!(result.gap_reasons["EXTERNAL_GAP"], 1);
}

#[test]
fn archived_frame_preserves_receive_and_durable_clocks_separately() {
    let decision = START + 181_000;
    let mut replay = EntryWallRecovery::new(vec![candidate()]).unwrap();
    replay
        .accept_frame(raw_trade(
            11,
            decision + 100,
            decision + 103,
            decision + 150,
        ))
        .unwrap();
    replay
        .accept_frame(raw_trade(
            12,
            decision + 600_100,
            decision + 600_104,
            decision + 600_170,
        ))
        .unwrap();
    let result = replay.finish();
    assert_eq!(result.pairs.len(), 1);
    let pair = &result.pairs[0];
    assert_eq!(pair.entry.reference.received_at_ms, decision + 103);
    assert_eq!(pair.entry.durable_at_ms, decision + 150);
    assert_eq!(pair.target.reference.received_at_ms, decision + 600_104);
    assert_eq!(pair.target.durable_at_ms, decision + 600_170);
}
