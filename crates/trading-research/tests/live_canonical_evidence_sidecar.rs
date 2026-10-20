use chrono::{TimeZone, Utc};
use serde_json::Value;
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};
use trading_core::{
    liquidity_service::{
        AggTradeIngestionV1, AggTradeSnapshot, AggTradeTransportV1, ClosedKlineHealthV1,
    },
    market_ingress::{
        CommittedMarketFrameEvidenceV1, MarketFeedKind, MarketFrameIdentityV1, MarketFrameSourceV1,
    },
    microstructure_evidence::EvidenceClockV1,
};
use trading_infra::path_structure_sources::PathStructureLiquidityFacts;
use trading_research::{
    live_canonical_evidence::{
        CanonicalDepthInputV1, CanonicalWallInputV1, LiveCanonicalEvidenceProducer,
        LiveCanonicalPublicationInputV1,
    },
    microstructure_evidence::SourceEvidenceInputV1,
    microstructure_evidence_live::LiveEvidenceSidecar,
};

const START: i64 = 60_000;

fn temp_root() -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    std::env::temp_dir().join(format!(
        "live-canonical-sidecar-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ))
}

fn trade(id: u64, event_time_ms: i64) -> AggTradeSnapshot {
    let received_at_ms = event_time_ms + 10;
    let received_at = Utc.timestamp_millis_opt(received_at_ms).unwrap();
    AggTradeSnapshot {
        aggregate_trade_id: Some(id),
        first_trade_id: Some(id),
        last_trade_id: Some(id),
        ts: Utc.timestamp_millis_opt(event_time_ms).unwrap(),
        price: 84_000.0 + id as f64,
        quantity: 1.0,
        aggressive_buy: true,
        exchange_event_time: Some(Utc.timestamp_millis_opt(event_time_ms).unwrap()),
        transaction_time: Some(Utc.timestamp_millis_opt(event_time_ms).unwrap()),
        local_received_at: received_at,
        committed_frame: Some(
            CommittedMarketFrameEvidenceV1::new(
                MarketFrameIdentityV1::new(MarketFeedKind::AggTrade, "BTCUSDT", id, 1, received_at)
                    .unwrap(),
                Utc.timestamp_millis_opt(received_at_ms + 1).unwrap(),
                MarketFrameSourceV1::WebSocket,
                format!("{id:064x}"),
            )
            .unwrap(),
        ),
    }
}

fn facts(now_ms: i64, row: AggTradeSnapshot) -> PathStructureLiquidityFacts {
    let id = row.aggregate_trade_id.unwrap();
    PathStructureLiquidityFacts {
        closed_kline_health: ClosedKlineHealthV1::default(),
        ten_minute_pricing: None,
        generated_at_ms: now_ms,
        symbol: "BTCUSDT".into(),
        refresh_ms: 250,
        recent_agg_trades: vec![row],
        execution_grade: true,
        agg_trade_transport: Some(AggTradeTransportV1 {
            schema_version: "agg_trade_transport.v1".into(),
            observed_at_ms: now_ms,
            connected: true,
            connected_at_ms: Some(START),
            outage_started_ms: None,
            ingestion: Some(AggTradeIngestionV1 {
                schema_version: "agg_trade_ingestion.v1".into(),
                observed_at_ms: now_ms,
                received_sequence: id,
                durable_sequence: id,
                consumed_sequence: id,
                runtime_queue_frames: 0,
                applied_trade_id: Some(id),
                gap_count: 0,
                parse_rejections: 0,
                healthy: true,
            }),
        }),
        source_session_id: Some("session".into()),
        source_run_id: Some("run".into()),
        source_event_id: Some(format!("event-{now_ms}")),
    }
}

fn unavailable_input(as_of_ms: i64) -> LiveCanonicalPublicationInputV1 {
    let source = SourceEvidenceInputV1 {
        source_identity: "book".into(),
        lineage_identity: "book-lineage".into(),
        quality_epoch: 1,
        clock: EvidenceClockV1 {
            exchange_event_at_ms: None,
            received_at_ms: as_of_ms - 30,
            durable_at_ms: as_of_ms - 20,
            available_at_ms: as_of_ms - 10,
        },
    };
    LiveCanonicalPublicationInputV1 {
        symbol: "BTCUSDT".into(),
        as_of_ms,
        depth: CanonicalDepthInputV1 {
            source: source.clone(),
            feature_names: Vec::new(),
            features: None,
            rejection: Some("CONTINUOUS_DEPTH_UNAVAILABLE".into()),
        },
        wall: CanonicalWallInputV1 {
            source,
            process: None,
            rejection: Some("WALL_PROCESS_UNAVAILABLE".into()),
        },
    }
}

fn read(path: PathBuf) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

#[test]
fn existing_sidecar_consumes_warmup_and_ready_publications_without_adapter() {
    let root = temp_root();
    let inbox = root.join("inbox");
    let output = root.join("sidecar");
    let mut producer = LiveCanonicalEvidenceProducer::open(&inbox, START).unwrap();

    for minute in 0..20_u64 {
        let event_time_ms = START + minute as i64 * 60_000 + 1_000;
        let now_ms = event_time_ms + 12;
        producer
            .observe(&facts(now_ms, trade(minute + 1, event_time_ms)), now_ms)
            .unwrap();
        if minute == 3 {
            let as_of_ms = START + 4 * 60_000 + 1_001;
            producer.publish(unavailable_input(as_of_ms)).unwrap();
        }
    }
    let ready_as_of_ms = START + 20 * 60_000 + 1_001;
    producer.publish(unavailable_input(ready_as_of_ms)).unwrap();

    let mut sidecar = LiveEvidenceSidecar::open(&inbox, &output).unwrap();
    let first = sidecar.scan_once(ready_as_of_ms + 100).unwrap();
    assert_eq!((first.discovered, first.emitted, first.existing), (2, 2, 0));

    let warmup_as_of_ms = START + 4 * 60_000 + 1_001;
    let warmup_evidence = read(output.join(format!("records/{warmup_as_of_ms}/evidence.json")));
    let warmup_state = read(output.join(format!("records/{warmup_as_of_ms}/state.json")));
    assert_eq!(
        warmup_state["evidence_identity_sha256"],
        warmup_evidence["identity_sha256"]
    );
    assert_eq!(warmup_state["label"], "INSUFFICIENT_EVIDENCE");

    let ready_evidence = read(output.join(format!("records/{ready_as_of_ms}/evidence.json")));
    let ready_state = read(output.join(format!("records/{ready_as_of_ms}/state.json")));
    assert_eq!(
        ready_state["evidence_identity_sha256"],
        ready_evidence["identity_sha256"]
    );
    assert_ne!(ready_state["label"], "INSUFFICIENT_EVIDENCE");
    assert_ne!(ready_state["label"], "CONTINUOUS_DEPTH_UNAVAILABLE");

    let repeated = sidecar.scan_once(ready_as_of_ms + 200).unwrap();
    assert_eq!((repeated.emitted, repeated.existing), (0, 2));
    drop(sidecar);
    fs::remove_dir_all(root).unwrap();
}
