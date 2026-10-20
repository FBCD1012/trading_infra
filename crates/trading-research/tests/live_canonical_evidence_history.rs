use chrono::{TimeZone, Utc};
use trading_core::liquidity_service::{
    AggTradeIngestionV1, AggTradeSnapshot, AggTradeTransportV1, ClosedKlineHealthV1,
};
use trading_core::market_ingress::{
    CommittedMarketFrameEvidenceV1, MarketFeedKind, MarketFrameIdentityV1, MarketFrameSourceV1,
};
use trading_infra::path_structure_sources::PathStructureLiquidityFacts;
use trading_research::{
    live_canonical_evidence::{
        LiveCanonicalTradeHistory, REGIME_WARMUP_REASON, TRADE_HISTORY_WARMUP_REASON,
        WAITING_FIRST_DURABLE_TRADE_REASON,
    },
    rolling_entry::{
        contracts::TradeReference,
        dataset::{project_candle_features, project_timeline_features},
    },
};

const START: i64 = 60_000;

fn trade(id: u64, event_time_ms: i64, received_at_ms: i64) -> AggTradeSnapshot {
    trade_in_generation(id, event_time_ms, received_at_ms, 1)
}

fn trade_in_generation(
    id: u64,
    event_time_ms: i64,
    received_at_ms: i64,
    connection_generation: u64,
) -> AggTradeSnapshot {
    let received_at = Utc.timestamp_millis_opt(received_at_ms).unwrap();
    AggTradeSnapshot {
        aggregate_trade_id: Some(id),
        first_trade_id: Some(id * 2),
        last_trade_id: Some(id * 2 + 1),
        ts: Utc.timestamp_millis_opt(event_time_ms).unwrap(),
        price: 84_000.0 + id as f64 * 0.01,
        quantity: 0.5 + (id % 4) as f64 * 0.1,
        aggressive_buy: id % 2 == 1,
        exchange_event_time: Some(Utc.timestamp_millis_opt(event_time_ms).unwrap()),
        transaction_time: Some(Utc.timestamp_millis_opt(event_time_ms).unwrap()),
        local_received_at: received_at,
        committed_frame: Some(
            CommittedMarketFrameEvidenceV1::new(
                MarketFrameIdentityV1::new(
                    MarketFeedKind::AggTrade,
                    "BTCUSDT",
                    id,
                    connection_generation,
                    received_at,
                )
                .unwrap(),
                Utc.timestamp_millis_opt(received_at_ms + 1).unwrap(),
                MarketFrameSourceV1::WebSocket,
                "a".repeat(64),
            )
            .unwrap(),
        ),
    }
}

fn facts(
    now: i64,
    run: &str,
    connected_at_ms: i64,
    gap_count: u64,
    rows: Vec<AggTradeSnapshot>,
) -> PathStructureLiquidityFacts {
    let last_id = rows.last().and_then(|row| row.aggregate_trade_id);
    PathStructureLiquidityFacts {
        closed_kline_health: ClosedKlineHealthV1::default(),
        ten_minute_pricing: None,
        generated_at_ms: now,
        symbol: "BTCUSDT".into(),
        refresh_ms: 250,
        recent_agg_trades: rows,
        execution_grade: true,
        agg_trade_transport: Some(AggTradeTransportV1 {
            schema_version: "agg_trade_transport.v1".into(),
            observed_at_ms: now,
            connected: true,
            connected_at_ms: Some(connected_at_ms),
            outage_started_ms: None,
            ingestion: Some(AggTradeIngestionV1 {
                schema_version: "agg_trade_ingestion.v1".into(),
                observed_at_ms: now,
                received_sequence: last_id.unwrap_or(1),
                durable_sequence: last_id.unwrap_or(1),
                consumed_sequence: last_id.unwrap_or(1),
                runtime_queue_frames: 0,
                applied_trade_id: last_id,
                gap_count,
                parse_rejections: 0,
                healthy: true,
            }),
        }),
        source_session_id: Some("session-1".into()),
        source_run_id: Some(run.into()),
        source_event_id: Some(format!("event-{now}")),
    }
}

fn seed_twenty_minutes(history: &mut LiveCanonicalTradeHistory) -> Vec<TradeReference> {
    let mut expected = Vec::new();
    for minute in 0..20_i64 {
        let event = START + minute * 60_000 + 1_000;
        let received = event + 10;
        let id = minute as u64 + 1;
        let row = trade(id, event, received);
        history
            .observe(
                &facts(received + 1, "run-1", START, 0, vec![row.clone()]),
                received + 1,
            )
            .unwrap();
        expected.push(TradeReference {
            aggregate_trade_id: id as i64,
            event_time_ms: event,
            received_at_ms: received,
            price: row.price,
            quantity: row.quantity,
            buyer_is_maker: !row.aggressive_buy,
        });
    }
    expected
}

#[test]
fn warmup_requires_twenty_continuous_minutes_not_process_age() {
    let mut history = LiveCanonicalTradeHistory::new(START).unwrap();
    seed_twenty_minutes(&mut history);

    let before = START + 20 * 60_000 - 1;
    let partial = history.freeze(before).unwrap();
    assert_eq!(
        partial.regime_rejection.as_deref(),
        Some(REGIME_WARMUP_REASON)
    );
    assert!(partial.candle_features.is_none());

    let ready_at = START + 20 * 60_000 + 1;
    let ready = history.freeze(ready_at).unwrap();
    assert!(ready.regime_rejection.is_none());
    assert!(ready.candle_features.is_some());
}

#[test]
fn duplicate_poll_rows_are_deduplicated_by_trade_identity() {
    let mut history = LiveCanonicalTradeHistory::new(START).unwrap();
    let row = trade(1, START + 1_000, START + 1_010);
    let snapshot = facts(START + 1_020, "run-1", START, 0, vec![row]);
    history.observe(&snapshot, START + 1_020).unwrap();
    history.observe(&snapshot, START + 1_030).unwrap();
    assert_eq!(history.trade_count(), 1);
}

#[test]
fn reconnect_without_a_committed_trade_waits_instead_of_failing() {
    let mut history = LiveCanonicalTradeHistory::new(START).unwrap();
    history
        .observe(
            &facts(
                START + 1_020,
                "run-1",
                START,
                0,
                vec![trade(1, START + 1_000, START + 1_010)],
            ),
            START + 1_020,
        )
        .unwrap();

    let mut disconnected = facts(START + 2_020, "run-1", START, 0, Vec::new());
    let transport = disconnected.agg_trade_transport.as_mut().unwrap();
    transport.connected = false;
    transport.outage_started_ms = Some(START + 2_000);
    history.observe(&disconnected, START + 2_020).unwrap();

    history
        .observe(
            &facts(START + 3_020, "run-2", START + 3_000, 0, Vec::new()),
            START + 3_020,
        )
        .unwrap();

    assert_eq!(history.trade_count(), 0);
    assert_eq!(history.source_identity(), None);
    assert_eq!(history.warmup_reason(), WAITING_FIRST_DURABLE_TRADE_REASON);

    history
        .observe(
            &facts(
                START + 4_020,
                "run-2",
                START + 3_000,
                0,
                vec![trade_in_generation(10, START + 4_000, START + 4_010, 2)],
            ),
            START + 4_020,
        )
        .unwrap();
    assert_eq!(history.source_identity(), Some("run-2"));
    assert_eq!(history.trade_count(), 1);
    assert_eq!(history.warmup_reason(), TRADE_HISTORY_WARMUP_REASON);
}

#[test]
fn transient_durable_backlog_does_not_invalidate_committed_history() {
    let mut history = LiveCanonicalTradeHistory::new(START).unwrap();
    let first = trade(1, START + 1_000, START + 1_010);
    history
        .observe(
            &facts(START + 1_020, "run-1", START, 0, vec![first.clone()]),
            START + 1_020,
        )
        .unwrap();
    let epoch = history.quality_epoch();

    let mut backlog = facts(START + 1_030, "run-1", START, 0, vec![first]);
    let ingestion = backlog
        .agg_trade_transport
        .as_mut()
        .unwrap()
        .ingestion
        .as_mut()
        .unwrap();
    ingestion.received_sequence = 2;
    ingestion.durable_sequence = 1;
    ingestion.consumed_sequence = 1;
    ingestion.runtime_queue_frames = 1;
    history.observe(&backlog, START + 1_030).unwrap();

    assert_eq!(history.trade_count(), 1);
    assert_eq!(history.quality_epoch(), epoch);

    history
        .observe(
            &facts(
                START + 2_020,
                "run-1",
                START,
                0,
                vec![
                    trade(1, START + 1_000, START + 1_010),
                    trade(2, START + 2_000, START + 2_010),
                ],
            ),
            START + 2_020,
        )
        .unwrap();
    assert_eq!(history.trade_count(), 2);
    assert_eq!(history.quality_epoch(), epoch);
}

#[test]
fn repeated_unavailable_observations_advance_the_quality_epoch_once() {
    let mut history = LiveCanonicalTradeHistory::new(START).unwrap();
    history
        .observe(
            &facts(
                START + 1_020,
                "run-1",
                START,
                0,
                vec![trade(1, START + 1_000, START + 1_010)],
            ),
            START + 1_020,
        )
        .unwrap();

    let mut disconnected = facts(START + 2_020, "run-1", START, 0, Vec::new());
    let transport = disconnected.agg_trade_transport.as_mut().unwrap();
    transport.connected = false;
    transport.outage_started_ms = Some(START + 2_000);
    history.observe(&disconnected, START + 2_020).unwrap();
    let degraded_epoch = history.quality_epoch();

    disconnected.generated_at_ms = START + 2_030;
    let transport = disconnected.agg_trade_transport.as_mut().unwrap();
    transport.observed_at_ms = START + 2_030;
    history.observe(&disconnected, START + 2_030).unwrap();

    assert_eq!(history.trade_count(), 0);
    assert_eq!(history.quality_epoch(), degraded_epoch);
    assert_eq!(history.warmup_reason(), "AGG_TRADE_TRANSPORT_UNAVAILABLE");
}

#[test]
fn aggregate_trade_gap_resets_the_lineage_and_warmup() {
    let mut history = LiveCanonicalTradeHistory::new(START).unwrap();
    history
        .observe(
            &facts(
                START + 1_020,
                "run-1",
                START,
                0,
                vec![trade(1, START + 1_000, START + 1_010)],
            ),
            START + 1_020,
        )
        .unwrap();
    history
        .observe(
            &facts(
                START + 2_020,
                "run-1",
                START,
                1,
                vec![trade(3, START + 2_000, START + 2_010)],
            ),
            START + 2_020,
        )
        .unwrap();

    assert_eq!(history.trade_count(), 0);
    assert_eq!(history.warmup_reason(), "AGG_TRADE_INGESTION_EPOCH_CHANGED");
    assert!(history.quality_epoch() > 1);
}

#[test]
fn source_run_or_ingestion_epoch_change_resets_the_lineage() {
    let mut history = LiveCanonicalTradeHistory::new(START).unwrap();
    history
        .observe(
            &facts(
                START + 1_020,
                "run-1",
                START,
                0,
                vec![trade(1, START + 1_000, START + 1_010)],
            ),
            START + 1_020,
        )
        .unwrap();
    history
        .observe(
            &facts(
                START + 2_020,
                "run-2",
                START + 2_000,
                0,
                vec![trade(10, START + 2_000, START + 2_010)],
            ),
            START + 2_020,
        )
        .unwrap();

    assert_eq!(history.source_identity(), Some("run-2"));
    assert_eq!(history.trade_count(), 1);
    assert_eq!(history.warmup_reason(), TRADE_HISTORY_WARMUP_REASON);
}

#[test]
fn future_available_trade_is_never_selected() {
    let mut history = LiveCanonicalTradeHistory::new(START).unwrap();
    let expected = seed_twenty_minutes(&mut history);
    let cutoff = START + 20 * 60_000 + 1;
    let late = trade(21, cutoff - 500, cutoff + 500);
    history
        .observe(
            &facts(cutoff + 600, "run-1", START, 0, vec![late]),
            cutoff + 600,
        )
        .unwrap();

    let frozen = history.freeze(cutoff).unwrap();
    assert_eq!(
        frozen.timeline_features,
        project_timeline_features(&expected, cutoff).unwrap()
    );
}

#[test]
fn live_projection_matches_historical_projection_for_same_tape() {
    let mut history = LiveCanonicalTradeHistory::new(START).unwrap();
    let expected = seed_twenty_minutes(&mut history);
    let cutoff = START + 20 * 60_000 + 1;
    let frozen = history.freeze(cutoff).unwrap();

    assert_eq!(
        frozen.timeline_features,
        project_timeline_features(&expected, cutoff).unwrap()
    );
    assert_eq!(
        frozen.candle_features.unwrap(),
        project_candle_features(&expected, cutoff).unwrap()
    );
}
