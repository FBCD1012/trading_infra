use chrono::{Duration, TimeZone, Utc};
use trading_core::{
    liquidity_service::AggTradeSnapshot,
    market_ingress::{
        CommittedMarketFrameEvidenceV1, MarketFeedKind, MarketFrameIdentityV1, MarketFrameSourceV1,
    },
};
use trading_research::{
    entry_wall_live::{EntryWallLiveCandidate, EntryWallLiveCollector, EntryWallLiveRecordV1},
    wall_process_collection::{PROJECTION_PROTOCOL_V2, ProcessFeatures},
};

const START: i64 = 600_000;

fn root(name: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "entry-wall-live-{name}-{}-{}",
        std::process::id(),
        Utc::now().timestamp_nanos_opt().unwrap()
    ))
}

fn process() -> ProcessFeatures {
    ProcessFeatures {
        source_run_id: "wall-run".into(),
        quality_epoch: Some(1),
        side_available: [true, false],
        episodes: vec![],
        exclusions: Default::default(),
        side_excluded_observations: [0, 0],
        names: vec![],
        values: vec![],
        projection_protocol: Some(PROJECTION_PROTOCOL_V2.into()),
        barrier_count: 0,
        barrier_duration_ms: 0,
        barrier_reasons: Default::default(),
    }
}

fn candidate() -> EntryWallLiveCandidate {
    EntryWallLiveCandidate {
        window_start_ms: START,
        process_evidence_sha256: "b".repeat(64),
        process: process(),
        fixed_window_probability_comparator: Some(0.61),
    }
}

fn trade(id: u64, at_ms: i64, price: f64, generation: u64) -> AggTradeSnapshot {
    let event_at = Utc.timestamp_millis_opt(at_ms).single().unwrap();
    let received_at = event_at + Duration::milliseconds(2);
    AggTradeSnapshot {
        aggregate_trade_id: Some(id),
        first_trade_id: Some(id),
        last_trade_id: Some(id),
        ts: event_at,
        price,
        quantity: 1.0,
        aggressive_buy: true,
        exchange_event_time: Some(event_at - Duration::milliseconds(1)),
        transaction_time: Some(event_at),
        local_received_at: received_at,
        committed_frame: Some(
            CommittedMarketFrameEvidenceV1::new(
                MarketFrameIdentityV1::new(
                    MarketFeedKind::AggTrade,
                    "BTCUSDT",
                    id,
                    generation,
                    received_at,
                )
                .unwrap(),
                received_at + Duration::milliseconds(3),
                MarketFrameSourceV1::WebSocket,
                format!("{id:064x}"),
            )
            .unwrap(),
        ),
    }
}

fn read_record(root: &std::path::Path) -> EntryWallLiveRecordV1 {
    serde_json::from_slice(
        &std::fs::read(root.join("windows").join(format!("{START}.json"))).unwrap(),
    )
    .unwrap()
}

#[test]
fn prospectively_pairs_first_committed_entry_and_entry_plus_ten_minute_target() {
    let root = root("pair");
    let decision = START + 181_000;
    let mut collector = EntryWallLiveCollector::open(&root, decision - 1_000).unwrap();
    collector
        .observe_trades(&[trade(10, decision - 100, 100.0, 1)], decision - 50)
        .unwrap();
    collector.register(candidate(), decision).unwrap();
    collector
        .observe_trades(&[trade(11, decision + 100, 101.0, 1)], decision + 200)
        .unwrap();
    // Repeated HTTP snapshots must not duplicate the market event.
    collector
        .observe_trades(&[trade(11, decision + 100, 101.0, 1)], decision + 300)
        .unwrap();
    collector
        .observe_trades(
            &[trade(12, decision + 600_100, 103.0, 1)],
            decision + 600_200,
        )
        .unwrap();

    let progress = collector.progress();
    assert_eq!(progress.settled, 1);
    assert_eq!(progress.pending, 0);
    assert_eq!(progress.rejected, 0);
    assert_eq!(progress.wall_eligible, 1);
    assert_eq!(progress.duplicate_trades, 1);
    assert_eq!(progress.latest.as_ref().unwrap().entry_price, 101.0);
    assert_eq!(progress.latest.as_ref().unwrap().target_price, 103.0);

    let record = read_record(&root);
    let pair = record.pair.unwrap();
    assert_eq!(pair.entry.reference.aggregate_trade_id, 11);
    assert_eq!(pair.target.reference.aggregate_trade_id, 12);
    assert_eq!(pair.target_ms, pair.entry.reference.event_time_ms + 600_000);
    assert_eq!(pair.actual_up, Some(true));
    assert!(!pair.actionable);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn missing_provenance_and_generation_change_reject_active_windows() {
    let decision = START + 181_000;
    for (name, mut broken, expected) in [
        (
            "missing",
            {
                let mut row = trade(11, decision + 100, 101.0, 1);
                row.committed_frame = None;
                row
            },
            "ENTRY_WALL_COMMITTED_PROVENANCE_MISSING",
        ),
        (
            "generation",
            trade(11, decision + 100, 101.0, 2),
            "ENTRY_WALL_GENERATION_CHANGED",
        ),
    ] {
        let root = root(name);
        let mut collector = EntryWallLiveCollector::open(&root, decision - 1_000).unwrap();
        collector
            .observe_trades(&[trade(10, decision - 100, 100.0, 1)], decision - 50)
            .unwrap();
        collector.register(candidate(), decision).unwrap();
        collector
            .observe_trades(std::slice::from_mut(&mut broken), decision + 200)
            .unwrap();
        assert_eq!(collector.progress().rejected, 1);
        assert!(read_record(&root).rejection.unwrap().contains(expected));
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn aggregate_or_ingress_gap_rejects_instead_of_synthesizing_continuity() {
    let root = root("gap");
    let decision = START + 181_000;
    let mut collector = EntryWallLiveCollector::open(&root, decision - 1_000).unwrap();
    collector
        .observe_trades(&[trade(10, decision - 100, 100.0, 1)], decision - 50)
        .unwrap();
    collector.register(candidate(), decision).unwrap();
    collector
        .observe_trades(&[trade(12, decision + 100, 101.0, 1)], decision + 200)
        .unwrap();
    let rejection = read_record(&root).rejection.unwrap();
    assert!(rejection.contains("ENTRY_WALL_TRADE_GAP"));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn restart_rejects_pending_hold_but_preserves_settled_records() {
    let root = root("restart");
    let decision = START + 181_000;
    {
        let mut collector = EntryWallLiveCollector::open(&root, decision - 1_000).unwrap();
        collector
            .observe_trades(&[trade(10, decision - 100, 100.0, 1)], decision - 50)
            .unwrap();
        collector.register(candidate(), decision).unwrap();
        collector
            .observe_trades(&[trade(11, decision + 100, 101.0, 1)], decision + 200)
            .unwrap();
    }

    let collector = EntryWallLiveCollector::open(&root, decision + 300).unwrap();
    assert_eq!(collector.progress().pending, 0);
    assert_eq!(collector.progress().rejected, 1);
    assert!(
        read_record(&root)
            .rejection
            .unwrap()
            .contains("ENTRY_WALL_COLLECTOR_RESTART_DURING_HOLD")
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn ordinary_trade_polling_does_not_fsync_progress_until_pairing_state_changes() {
    let root = root("quiet-report");
    let decision = START + 181_000;
    let mut collector = EntryWallLiveCollector::open(&root, decision - 1_000).unwrap();
    let report_path = root.join("report.json");
    let updated_at = |path: &std::path::Path| -> i64 {
        serde_json::from_slice::<serde_json::Value>(&std::fs::read(path).unwrap()).unwrap()
            ["updated_at_ms"]
            .as_i64()
            .unwrap()
    };

    collector
        .observe_trades(&[trade(10, decision - 100, 100.0, 1)], decision - 50)
        .unwrap();
    assert_eq!(updated_at(&report_path), decision - 1_000);

    collector.register(candidate(), decision).unwrap();
    assert_eq!(updated_at(&report_path), decision);
    collector
        .observe_trades(&[trade(11, decision + 100, 101.0, 1)], decision + 200)
        .unwrap();
    collector
        .observe_trades(&[trade(11, decision + 100, 101.0, 1)], decision + 300)
        .unwrap();
    assert_eq!(updated_at(&report_path), decision);

    collector
        .observe_trades(
            &[trade(12, decision + 600_100, 102.0, 1)],
            decision + 600_200,
        )
        .unwrap();
    assert_eq!(updated_at(&report_path), decision + 600_200);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn adjacent_windows_can_share_a_boundary_trade_without_sharing_identity() {
    let root = root("adjacent");
    let first_decision = START + 181_000;
    let second_start = START + 600_000;
    let second_decision = second_start + 181_000;
    let mut collector = EntryWallLiveCollector::open(&root, first_decision - 1_000).unwrap();
    collector
        .observe_trades(
            &[trade(10, first_decision - 100, 100.0, 1)],
            first_decision - 50,
        )
        .unwrap();
    collector.register(candidate(), first_decision).unwrap();
    collector
        .observe_trades(
            &[trade(11, first_decision + 100, 101.0, 1)],
            first_decision + 200,
        )
        .unwrap();
    collector
        .observe_trades(
            &[trade(12, second_decision - 100, 102.0, 1)],
            second_decision - 50,
        )
        .unwrap();
    let mut second = candidate();
    second.window_start_ms = second_start;
    collector.register(second, second_decision).unwrap();
    collector
        .observe_trades(
            &[trade(13, second_decision + 100, 103.0, 1)],
            second_decision + 200,
        )
        .unwrap();
    assert_eq!(collector.progress().settled, 1);
    assert_eq!(collector.progress().pending, 1);
    collector
        .observe_trades(
            &[trade(14, second_decision + 600_100, 104.0, 1)],
            second_decision + 600_200,
        )
        .unwrap();
    assert_eq!(collector.progress().settled, 2);
    assert_eq!(collector.progress().pending, 0);
    assert_eq!(
        read_record(&root)
            .pair
            .unwrap()
            .target
            .reference
            .aggregate_trade_id,
        13
    );
    let second_record: EntryWallLiveRecordV1 = serde_json::from_slice(
        &std::fs::read(root.join("windows").join(format!("{second_start}.json"))).unwrap(),
    )
    .unwrap();
    assert_eq!(
        second_record
            .pair
            .unwrap()
            .entry
            .reference
            .aggregate_trade_id,
        13
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn graceful_shutdown_seals_pending_hold_as_rejected() {
    let root = root("shutdown");
    let decision = START + 181_000;
    let mut collector = EntryWallLiveCollector::open(&root, decision - 1_000).unwrap();
    collector
        .observe_trades(&[trade(10, decision - 100, 100.0, 1)], decision - 50)
        .unwrap();
    collector.register(candidate(), decision).unwrap();
    collector
        .observe_trades(&[trade(11, decision + 100, 101.0, 1)], decision + 200)
        .unwrap();
    collector.shutdown(decision + 300).unwrap();

    assert_eq!(collector.progress().pending, 0);
    assert_eq!(collector.progress().rejected, 1);
    assert!(
        read_record(&root)
            .rejection
            .unwrap()
            .contains("ENTRY_WALL_COLLECTOR_SHUTDOWN_DURING_HOLD")
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn sealed_process_without_any_same_wall_is_rejected_not_counted_as_wall_eligible() {
    let root = root("no-wall");
    let decision = START + 181_000;
    let mut collector = EntryWallLiveCollector::open(&root, decision - 1_000).unwrap();
    collector
        .observe_trades(&[trade(10, decision - 100, 100.0, 1)], decision - 50)
        .unwrap();
    let mut no_wall = candidate();
    no_wall.process.side_available = [false, false];
    collector.register(no_wall, decision).unwrap();

    assert_eq!(collector.progress().pending, 0);
    assert_eq!(collector.progress().rejected, 1);
    assert_eq!(collector.progress().wall_eligible, 0);
    assert!(
        read_record(&root)
            .rejection
            .unwrap()
            .contains("ENTRY_WALL_SAME_WALL_MISSING")
    );
    std::fs::remove_dir_all(root).unwrap();
}
