use chrono::{TimeZone, Utc};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};
use trading_core::{
    liquidity_service::{
        AggTradeIngestionV1, AggTradeSnapshot, AggTradeTransportV1, ClosedKlineHealthV1,
    },
    market_ingress::{
        CommittedMarketFrameEvidenceV1, MarketFeedKind, MarketFrameIdentityV1, MarketFrameSourceV1,
    },
    microstructure_evidence::{ComponentAvailabilityV1, EvidenceClockV1},
};
use trading_infra::path_structure_sources::PathStructureLiquidityFacts;
use trading_research::{
    adaptive_near_depth::continuous_feature_names,
    live_canonical_evidence::{
        CanonicalDepthInputV1, CanonicalWallInputV1, LiveCanonicalEvidenceProducer,
        LiveCanonicalPublicationInputV1, PublicationDispositionV1, REGIME_WARMUP_REASON,
    },
    wall_process_collection::{PROJECTION_PROTOCOL_V2, ProcessFeatures},
};

const START: i64 = 60_000;

fn temp_root(label: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    std::env::temp_dir().join(format!(
        "live-canonical-publication-{label}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ))
}

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new(label: &str) -> Self {
        let root = temp_root(label);
        fs::create_dir_all(&root).unwrap();
        Self { root }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn trade(id: u64, at_ms: i64) -> AggTradeSnapshot {
    let received_at_ms = at_ms + 10;
    let received_at = Utc.timestamp_millis_opt(received_at_ms).unwrap();
    AggTradeSnapshot {
        aggregate_trade_id: Some(id),
        first_trade_id: Some(id * 2),
        last_trade_id: Some(id * 2 + 1),
        ts: Utc.timestamp_millis_opt(at_ms).unwrap(),
        price: 84_000.0 + id as f64 * 0.1,
        quantity: 0.5 + (id % 3) as f64 * 0.1,
        aggressive_buy: id % 2 == 1,
        exchange_event_time: Some(Utc.timestamp_millis_opt(at_ms).unwrap()),
        transaction_time: Some(Utc.timestamp_millis_opt(at_ms).unwrap()),
        local_received_at: received_at,
        committed_frame: Some(
            CommittedMarketFrameEvidenceV1::new(
                MarketFrameIdentityV1::new(MarketFeedKind::AggTrade, "BTCUSDT", id, 1, received_at)
                    .unwrap(),
                Utc.timestamp_millis_opt(received_at_ms + 1).unwrap(),
                MarketFrameSourceV1::WebSocket,
                "a".repeat(64),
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
        source_session_id: Some("session-1".into()),
        source_run_id: Some("trade-run-1".into()),
        source_event_id: Some(format!("event-{now_ms}")),
    }
}

fn seed(producer: &mut LiveCanonicalEvidenceProducer, minutes: u64) -> i64 {
    for minute in 0..minutes {
        let event_ms = START + minute as i64 * 60_000 + 1_000;
        let now_ms = event_ms + 12;
        producer
            .observe(&facts(now_ms, trade(minute + 1, event_ms)), now_ms)
            .unwrap();
    }
    START + minutes as i64 * 60_000 + 1_001
}

fn source(
    id: &str,
    lineage: &str,
    epoch: u64,
    as_of_ms: i64,
) -> trading_research::microstructure_evidence::SourceEvidenceInputV1 {
    trading_research::microstructure_evidence::SourceEvidenceInputV1 {
        source_identity: id.into(),
        lineage_identity: lineage.into(),
        quality_epoch: epoch,
        clock: EvidenceClockV1 {
            exchange_event_at_ms: Some(as_of_ms - 100),
            received_at_ms: as_of_ms - 90,
            durable_at_ms: as_of_ms - 50,
            available_at_ms: as_of_ms - 40,
        },
    }
}

fn set(names: &[String], values: &mut [f64], name: &str, value: f64) {
    values[names
        .iter()
        .position(|candidate| candidate == name)
        .unwrap()] = value;
}

fn depth_features() -> (Vec<String>, Vec<f64>) {
    let names = continuous_feature_names();
    let mut values = vec![0.0; names.len()];
    set(
        &names,
        &mut values,
        "continuous_common_certified_radius_bps",
        4.8,
    );
    for (phase, bid, ask, imbalance, bid_levels, ask_levels) in [
        (
            "t0",
            1_900_000.0_f64,
            1_950_000.0_f64,
            -0.013,
            40.0_f64,
            41.0_f64,
        ),
        ("m2", 1_980_000.0, 1_910_000.0, 0.018, 41.0, 40.0),
        ("m3", 2_100_000.0, 1_830_000.0, 0.069, 42.0, 39.0),
    ] {
        set(
            &names,
            &mut values,
            &format!("{phase}_log_bid_common_radius"),
            bid.ln_1p(),
        );
        set(
            &names,
            &mut values,
            &format!("{phase}_log_ask_common_radius"),
            ask.ln_1p(),
        );
        set(
            &names,
            &mut values,
            &format!("{phase}_imbalance_common_radius"),
            imbalance,
        );
        set(
            &names,
            &mut values,
            &format!("{phase}_log_bid_levels_common_radius"),
            bid_levels.ln_1p(),
        );
        set(
            &names,
            &mut values,
            &format!("{phase}_log_ask_levels_common_radius"),
            ask_levels.ln_1p(),
        );
    }
    set(
        &names,
        &mut values,
        "m3_minus_m2_log_bid_common_radius",
        2_100_000.0_f64.ln_1p() - 1_980_000.0_f64.ln_1p(),
    );
    set(
        &names,
        &mut values,
        "m3_minus_m2_log_ask_common_radius",
        1_830_000.0_f64.ln_1p() - 1_910_000.0_f64.ln_1p(),
    );
    set(
        &names,
        &mut values,
        "m3_minus_m2_imbalance_common_radius",
        0.051,
    );
    (names, values)
}

fn wall_process(source_run_id: &str, epoch: u64) -> ProcessFeatures {
    let mut names = Vec::new();
    let mut values = Vec::new();
    for side in ["bid", "ask"] {
        for (field, value) in [
            ("available", 1.0),
            ("log_sampled_episodes", 2.0_f64.ln_1p()),
            ("observed_wall_seconds", 120.0),
            ("time_coverage_fraction", 0.72),
            ("excluded_wall_observations", 0.0),
            ("log_executed_qty", 30.0_f64.ln_1p()),
            ("log_cancelled_qty", 8.0_f64.ln_1p()),
            ("log_refilled_qty", 24.0_f64.ln_1p()),
            ("mean_executed_per_peak", 0.31),
            ("mean_cancelled_per_peak", 0.08),
            ("mean_refilled_per_peak", 0.24),
            ("mean_remaining_per_peak", 0.85),
            ("mean_distance_bps", 1.7),
            ("mean_distance_change_bps", -0.2),
            ("mean_pressure_aligned_response_bps", 0.4),
            ("sampled_refill_intervals", 3.0),
        ] {
            names.push(format!("{side}_{field}"));
            values.push(value);
        }
    }
    ProcessFeatures {
        source_run_id: source_run_id.into(),
        quality_epoch: Some(epoch),
        side_available: [true, true],
        episodes: Vec::new(),
        exclusions: BTreeMap::new(),
        side_excluded_observations: [0, 0],
        names,
        values,
        projection_protocol: Some(PROJECTION_PROTOCOL_V2.into()),
        barrier_count: 0,
        barrier_duration_ms: 0,
        barrier_reasons: BTreeMap::new(),
    }
}

fn available_input(as_of_ms: i64) -> LiveCanonicalPublicationInputV1 {
    let (depth_names, depth_values) = depth_features();
    LiveCanonicalPublicationInputV1 {
        symbol: "BTCUSDT".into(),
        as_of_ms,
        depth: CanonicalDepthInputV1 {
            source: source("book-run-1", "book-lineage-1", 7, as_of_ms),
            feature_names: depth_names,
            features: Some(depth_values),
            rejection: None,
        },
        wall: CanonicalWallInputV1 {
            source: source("book-run-1", "book-lineage-1", 7, as_of_ms),
            process: Some(wall_process("book-run-1", 7)),
            rejection: None,
        },
    }
}

fn read_evidence(path: &Path) -> trading_core::microstructure_evidence::MicrostructureEvidenceV1 {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

#[test]
fn warmup_window_publishes_typed_regime_unavailability() {
    let fixture = Fixture::new("warmup");
    let mut producer = LiveCanonicalEvidenceProducer::open(&fixture.root, START).unwrap();
    let as_of_ms = seed(&mut producer, 4);

    let published = producer.publish(available_input(as_of_ms)).unwrap();
    assert_eq!(published.disposition, PublicationDispositionV1::Published);
    assert!(matches!(
        published.evidence.regime.availability,
        ComponentAvailabilityV1::Unavailable { ref reason } if reason == REGIME_WARMUP_REASON
    ));
    assert!(published.evidence.regime.facts.is_none());
}

#[test]
fn ready_window_publishes_exact_trade_regime_depth_and_wall_facts() {
    let fixture = Fixture::new("ready");
    let mut producer = LiveCanonicalEvidenceProducer::open(&fixture.root, START).unwrap();
    let as_of_ms = seed(&mut producer, 20);

    let published = producer.publish(available_input(as_of_ms)).unwrap();
    assert_eq!(
        published
            .evidence
            .trade
            .facts
            .as_ref()
            .unwrap()
            .horizons
            .len(),
        6
    );
    assert_eq!(
        published
            .evidence
            .regime
            .facts
            .as_ref()
            .unwrap()
            .closed_candle_count,
        20
    );
    assert_eq!(
        published
            .evidence
            .depth
            .facts
            .as_ref()
            .unwrap()
            .common_certified_radius_bps,
        4.8
    );
    assert!(published.evidence.wall.facts.is_some());
    assert_eq!(
        read_evidence(&fixture.root.join(format!("{as_of_ms}.json"))),
        published.evidence
    );
}

#[test]
fn missing_depth_or_wall_is_typed_unavailable_not_zero_filled() {
    let fixture = Fixture::new("missing");
    let mut producer = LiveCanonicalEvidenceProducer::open(&fixture.root, START).unwrap();
    let as_of_ms = seed(&mut producer, 20);
    let mut input = available_input(as_of_ms);
    input.depth.features = None;
    input.depth.rejection = Some("CONTINUOUS_DEPTH_UNAVAILABLE".into());
    input.wall.process = None;
    input.wall.rejection = Some("WALL_PROCESS_UNAVAILABLE".into());

    let evidence = producer.publish(input).unwrap().evidence;
    assert!(
        matches!(evidence.depth.availability, ComponentAvailabilityV1::Unavailable { ref reason } if reason == "CONTINUOUS_DEPTH_UNAVAILABLE")
    );
    assert!(evidence.depth.facts.is_none());
    assert!(
        matches!(evidence.wall.availability, ComponentAvailabilityV1::Unavailable { ref reason } if reason == "WALL_PROCESS_UNAVAILABLE")
    );
    assert!(evidence.wall.facts.is_none());
}

#[test]
fn cross_lineage_wall_evidence_is_rejected() {
    let fixture = Fixture::new("lineage");
    let mut producer = LiveCanonicalEvidenceProducer::open(&fixture.root, START).unwrap();
    let as_of_ms = seed(&mut producer, 20);
    let mut input = available_input(as_of_ms);
    input.wall.source.lineage_identity = "other-book-lineage".into();

    let error = producer.publish(input).unwrap_err().to_string();
    assert!(error.contains("EVIDENCE_WALL_LINEAGE"));
    assert!(!fixture.root.join(format!("{as_of_ms}.json")).exists());
}

#[test]
fn repeated_publication_is_idempotent_and_conflicts_fail_closed() {
    let fixture = Fixture::new("idempotent");
    let mut producer = LiveCanonicalEvidenceProducer::open(&fixture.root, START).unwrap();
    let as_of_ms = seed(&mut producer, 20);
    let first = producer.publish(available_input(as_of_ms)).unwrap();
    let bytes = fs::read(&first.path).unwrap();
    let repeated = producer.publish(available_input(as_of_ms)).unwrap();
    assert_eq!(repeated.disposition, PublicationDispositionV1::Existing);
    assert_eq!(fs::read(&first.path).unwrap(), bytes);

    let mut conflict = available_input(as_of_ms);
    conflict.depth.features.as_mut().unwrap()[0] = 3.1;
    let error = producer.publish(conflict).unwrap_err().to_string();
    assert!(error.contains("LIVE_CANONICAL_EVIDENCE_CONFLICT"));
    assert_eq!(fs::read(&first.path).unwrap(), bytes);
}

#[test]
fn partial_json_is_never_visible_in_the_inbox() {
    let fixture = Fixture::new("atomic");
    let mut producer = LiveCanonicalEvidenceProducer::open(&fixture.root, START).unwrap();
    let as_of_ms = seed(&mut producer, 20);
    let mut invalid = available_input(as_of_ms);
    invalid.depth.rejection = Some("IMPOSSIBLE_BOTH_PRESENT".into());
    assert!(producer.publish(invalid).is_err());

    let entries = fs::read_dir(&fixture.root)
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert!(entries.is_empty());
}
