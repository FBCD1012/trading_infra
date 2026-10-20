use chrono::{Duration, TimeZone, Utc};
use serde_json::Value;
use std::{fs, path::PathBuf};
use trading_core::{
    adaptive_depth::AdaptiveDepthV1,
    liquidity_service::{AggTradeIngestionV1, AggTradeSnapshot, AggTradeTransportV1},
    market_ingress::{
        CommittedMarketFrameEvidenceV1, MarketFeedKind, MarketFrameIdentityV1, MarketFrameSourceV1,
    },
    range_depth::SnapshotDepthCoverageV1,
};
use trading_research::{
    adaptive_near_depth::{ReceivedAdaptiveDepth, project_received_continuous},
    continuous_depth_collection::ContinuousCollection,
    entry_wall_live::EntryWallLiveCandidate,
    live_range_depth::ReceivedRangeDepth,
    wall_process_collection::{PROJECTION_PROTOCOL_V2, ProcessFeatures},
};

fn dir() -> PathBuf {
    static ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let p = std::env::temp_dir().join(format!(
        "continuous-collection-{}-{}-{}",
        std::process::id(),
        ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&p).unwrap();
    p
}
fn point(t: i64, mid: f64) -> ReceivedAdaptiveDepth {
    ReceivedAdaptiveDepth {
        receipt: ReceivedRangeDepth {
            received_at_ms: t,
            generated_at_ms: t - 1,
            source_schema: "liquidity_api_snapshot.v2".into(),
            symbol: "BTCUSDT".into(),
            source_run_id: Some("producer".into()),
            run_id: "engine".into(),
            config_hash: "config".into(),
            depth_sequence_continuous: true,
            depth_age_ms: Some(3),
            depth: None,
        },
        depth: AdaptiveDepthV1::from_book(
            t as u64,
            t - 2,
            t - 3,
            Some(SnapshotDepthCoverageV1 {
                snapshot_update_id: 1,
                bid_floor_price: 99.91,
                ask_ceiling_price: 100.09,
            }),
            [(mid - 0.001, 1.), (mid - 0.04, 2.), (mid - 0.08, 4.)],
            [(mid + 0.001, 3.), (mid + 0.04, 5.), (mid + 0.08, 7.)],
        ),
    }
}
fn read(p: &PathBuf, name: &str) -> Value {
    serde_json::from_slice(&fs::read(p.join("windows/600000").join(name)).unwrap()).unwrap()
}
fn collect(c: &mut ContinuousCollection) {
    for (t, mid) in [(600000, 100.), (720000, 100.), (780000, 100.03)] {
        c.ingest(vec![point(t, mid)], false, false, t + 1).unwrap();
    }
}

fn committed_trade(id: u64, at_ms: i64, price: f64) -> AggTradeSnapshot {
    let at = Utc.timestamp_millis_opt(at_ms).single().unwrap();
    let received = at + Duration::milliseconds(2);
    AggTradeSnapshot {
        aggregate_trade_id: Some(id),
        first_trade_id: Some(id),
        last_trade_id: Some(id),
        ts: at,
        price,
        quantity: 1.0,
        aggressive_buy: true,
        exchange_event_time: Some(at),
        transaction_time: Some(at),
        local_received_at: received,
        committed_frame: Some(
            CommittedMarketFrameEvidenceV1::new(
                MarketFrameIdentityV1::new(MarketFeedKind::AggTrade, "BTCUSDT", id, 1, received)
                    .unwrap(),
                received + Duration::milliseconds(3),
                MarketFrameSourceV1::WebSocket,
                format!("{id:064x}"),
            )
            .unwrap(),
        ),
    }
}

fn healthy_transport(now: i64, id: u64) -> AggTradeTransportV1 {
    AggTradeTransportV1 {
        ingestion: Some(AggTradeIngestionV1 {
            schema_version: "agg_trade_ingestion.v1".into(),
            observed_at_ms: now,
            received_sequence: id,
            durable_sequence: id,
            consumed_sequence: id,
            runtime_queue_frames: 0,
            applied_trade_id: Some(id),
            gap_count: 0,
            parse_rejections: 0,
            healthy: true,
        }),
        schema_version: "agg_trade_transport.v1".into(),
        observed_at_ms: now,
        connected: true,
        connected_at_ms: Some(now - 10_000),
        outage_started_ms: None,
    }
}

fn entry_candidate() -> EntryWallLiveCandidate {
    EntryWallLiveCandidate {
        window_start_ms: 600_000,
        process_evidence_sha256: "b".repeat(64),
        process: ProcessFeatures {
            source_run_id: "source".into(),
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
        },
        fixed_window_probability_comparator: Some(0.61),
    }
}

#[test]
fn continuous_collection_projects_committed_entry_plus_ten_minute_progress() {
    let p = dir();
    let decision = 600_000 + 181_000;
    let mut collection = ContinuousCollection::open_local_clock(&p, 599_000, 0).unwrap();
    collection
        .observe_committed_trades(
            &[committed_trade(10, decision - 100, 100.0)],
            Some(&healthy_transport(decision - 50, 10)),
            decision - 50,
        )
        .unwrap();
    collection
        .register_entry_wall_candidate(entry_candidate(), decision)
        .unwrap();
    collection
        .observe_committed_trades(
            &[committed_trade(11, decision + 100, 101.0)],
            Some(&healthy_transport(decision + 200, 11)),
            decision + 200,
        )
        .unwrap();
    collection
        .observe_committed_trades(
            &[committed_trade(12, decision + 600_100, 102.0)],
            Some(&healthy_transport(decision + 600_200, 12)),
            decision + 600_200,
        )
        .unwrap();

    assert_eq!(collection.entry_wall_progress().settled, 1);
    assert_eq!(collection.entry_wall_progress().pending, 0);
    assert!(collection.panel(decision + 600_200, "COLLECTING", "*")[5].contains("已结算1"));
    let report = collection.report(decision + 600_200).unwrap();
    assert_eq!(report["entry_wall_progress"]["settled"], 1);
    assert_eq!(report["entry_wall_progress"]["latest"]["actual_up"], true);
    drop(collection);
    std::fs::remove_dir_all(p).unwrap();
}

#[test]
fn repeated_unhealthy_transport_is_recorded_once_until_recovery() {
    let p = dir();
    let decision = 600_000 + 181_000;
    let mut collection = ContinuousCollection::open_local_clock(&p, 599_000, 0).unwrap();
    collection
        .observe_committed_trades(
            &[committed_trade(10, decision - 100, 100.0)],
            Some(&healthy_transport(decision - 50, 10)),
            decision - 50,
        )
        .unwrap();
    collection
        .register_entry_wall_candidate(entry_candidate(), decision)
        .unwrap();

    let mut unhealthy = healthy_transport(decision + 50, 10);
    unhealthy.connected = false;
    collection
        .observe_committed_trades(&[], Some(&unhealthy), decision + 50)
        .unwrap();
    let report_path = p.join("entry_wall_v1/report.json");
    let first: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&report_path).unwrap()).unwrap();
    assert_eq!(first["updated_at_ms"], decision + 50);
    assert_eq!(first["progress"]["rejected"], 1);

    collection
        .observe_committed_trades(&[], Some(&unhealthy), decision + 100)
        .unwrap();
    let repeated: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&report_path).unwrap()).unwrap();
    assert_eq!(repeated["updated_at_ms"], decision + 50);
    assert_eq!(repeated["progress"]["rejected"], 1);

    collection
        .observe_committed_trades(
            &[committed_trade(11, decision + 150, 101.0)],
            Some(&healthy_transport(decision + 200, 11)),
            decision + 200,
        )
        .unwrap();
    collection
        .observe_committed_trades(&[], Some(&unhealthy), decision + 250)
        .unwrap();
    let after_recovery: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&report_path).unwrap()).unwrap();
    assert_eq!(after_recovery["updated_at_ms"], decision + 250);

    drop(collection);
    std::fs::remove_dir_all(p).unwrap();
}

// JSON injection deliberately exercises backwards-compatible deserialization:
// old producers do not acquire new clock evidence just by being read.
fn local_point(t: i64) -> ReceivedAdaptiveDepth {
    let mut v = serde_json::to_value(point(t, 100.)).unwrap();
    v["depth"]["local_clock"] = serde_json::json!({
        "schema_version":"depth_local_availability_clock.v1", "quality_epoch":0,
        "ahead_count":0, "last_ahead":null
    });
    serde_json::from_value(v).unwrap()
}

#[test]
fn local_clock_real_intermediate_skew_does_not_reject_whole_window() {
    let p = dir();
    let start = 1791370800000; // 2026-10-07 19:00 Shanghai
    let mut c = ContinuousCollection::open_local_clock(&p, start - 1000, 0).unwrap();
    c.ingest(vec![local_point(start)], false, false, start + 1)
        .unwrap();
    let mut skew = local_point(1791370965950);
    skew.receipt.generated_at_ms = 1791370965795;
    skew.receipt.depth_age_ms = Some(177);
    let d = skew.depth.as_mut().unwrap();
    d.received_at_ms = 1791370965772;
    d.exchange_event_at_ms = 1791370965773;
    d.quality_epoch = 30; // old producer epoch still rejects this ordering
    // Select M2 before the intermediate frame.
    c.ingest(
        vec![local_point(start + 120000)],
        false,
        false,
        start + 120001,
    )
    .unwrap();
    c.ingest(vec![skew], false, false, 1791370965951).unwrap();
    let mut m3 = local_point(start + 180000);
    m3.depth.as_mut().unwrap().quality_epoch = 30;
    c.ingest(vec![m3], false, false, start + 180001).unwrap();
    assert_eq!(
        c.stats().depth_eligible,
        1,
        "locally received, published and polled before cutoff"
    );
    let path = p.join(format!("windows/{start}/depth.json"));
    let saved = fs::read(&path).unwrap();
    let row: Value = serde_json::from_slice(&saved).unwrap();
    assert_eq!(row["schema_version"], "continuous_depth_collection.v2");
    assert_eq!(row["barrier_count"], 0);
    assert_eq!(
        row["latest_clock_observation"]["exchange_event_at_ms"],
        1791370965773_i64
    );
    assert_eq!(
        row["latest_clock_observation"]["depth_received_at_ms"],
        1791370965772_i64
    );
    drop(c);
    let recovered = ContinuousCollection::open_local_clock(&p, start + 190000, 0).unwrap();
    assert_eq!(recovered.stats().depth_eligible, 1);
    assert_eq!(fs::read(&path).unwrap(), saved);
}

#[test]
fn local_clock_skew_at_phase_is_not_a_fixed_millisecond_allowance() {
    for ahead in [1, 2, 17] {
        let p = dir();
        let mut c = ContinuousCollection::open_local_clock(&p, 599000, 0).unwrap();
        for t in [600000, 720000, 780000] {
            let mut row = local_point(t);
            row.depth.as_mut().unwrap().received_at_ms = t - 50;
            row.depth.as_mut().unwrap().exchange_event_at_ms = t - 50 + ahead;
            c.ingest(vec![row], false, false, t + 1).unwrap();
        }
        assert_eq!(c.stats().depth_eligible, 1, "ahead={ahead}");
    }
}

#[test]
fn local_clock_requires_new_producer_evidence() {
    let p = dir();
    let mut c = ContinuousCollection::open_local_clock(&p, 599000, 0).unwrap();
    c.ingest(vec![point(600000, 100.)], false, false, 600001)
        .unwrap();
    assert_eq!(
        c.depth_health(600001).unwrap_err().to_string(),
        "ADAPTIVE_LOCAL_CLOCK_EVIDENCE_MISSING"
    );
}

#[test]
fn local_clock_keeps_causality_freshness_and_continuity_checks() {
    for case in [
        "future_event",
        "late_publication",
        "future_receipt",
        "stale_local",
        "stale_event",
        "gap",
        "invalid_clock",
    ] {
        let p = dir();
        let mut c = ContinuousCollection::open_local_clock(&p, 599000, 0).unwrap();
        let mut row = local_point(600000);
        match case {
            "future_event" => row.depth.as_mut().unwrap().exchange_event_at_ms = 600002,
            "late_publication" => row.receipt.generated_at_ms = 600001,
            "future_receipt" => row.depth.as_mut().unwrap().received_at_ms = 600001,
            "stale_local" => row.depth.as_mut().unwrap().received_at_ms = 597999,
            "stale_event" => row.depth.as_mut().unwrap().exchange_event_at_ms = 597999,
            "gap" => row.receipt.depth_sequence_continuous = false,
            _ => row.depth.as_mut().unwrap().received_at_ms = 0,
        }
        c.ingest(vec![row], false, false, 600001).unwrap();
        assert!(c.depth_health(600001).is_err(), "{case}");
        c.ingest(
            vec![local_point(720000), local_point(780000)],
            false,
            false,
            780001,
        )
        .unwrap();
        assert_eq!(c.stats().depth_eligible, 0, "{case}");
    }
}

#[test]
fn local_clock_intermediate_producer_barrier_cannot_be_hidden_by_polling() {
    let p = dir();
    let mut c = ContinuousCollection::open_local_clock(&p, 599000, 0).unwrap();
    c.ingest(vec![local_point(600000)], false, false, 600001)
        .unwrap();
    for t in [720000, 780000] {
        let mut row = serde_json::to_value(local_point(t)).unwrap();
        row["depth"]["local_clock"]["quality_epoch"] = 1.into();
        c.ingest(
            vec![serde_json::from_value(row).unwrap()],
            false,
            false,
            t + 1,
        )
        .unwrap();
    }
    assert_eq!(c.stats().depth_eligible, 0);
}

#[test]
fn local_clock_identity_cannot_mix_with_legacy_collection() {
    let p = dir();
    drop(ContinuousCollection::open(&p, 599000, 0).unwrap());
    assert!(ContinuousCollection::open_local_clock(&p, 599000, 0).is_err());
    let p = dir();
    drop(ContinuousCollection::open_local_clock(&p, 599000, 0).unwrap());
    assert!(ContinuousCollection::open(&p, 599000, 0).is_err());
}

#[test]
fn local_clock_missed_skew_is_audited_but_old_skew_is_not_counted_in_new_window() {
    use trading_core::adaptive_depth::DepthClockPair;
    for skew_at in [599000, 600050] {
        let p = dir();
        let mut c = ContinuousCollection::open_local_clock(&p, 599000, 0).unwrap();
        for t in [600000, 600100, 720000, 780000] {
            let mut r = local_point(t);
            if t > skew_at {
                let clock = r.depth.as_mut().unwrap().local_clock.as_mut().unwrap();
                clock.ahead_count = 1;
                clock.last_ahead = Some(DepthClockPair {
                    depth_update_id: skew_at as u64,
                    received_at_ms: skew_at,
                    exchange_event_at_ms: skew_at + 1,
                });
            }
            c.ingest(vec![r], false, false, t + 1).unwrap();
        }
        let row = read(&p, "depth.json");
        assert_eq!(c.stats().depth_eligible, 1);
        assert_eq!(
            row["clock_observation_count"],
            usize::from(skew_at > 600000)
        );
        if skew_at > 600000 {
            assert_eq!(
                row["latest_clock_observation"]["local_clock"]["last_ahead"]["exchange_event_at_ms"],
                skew_at + 1
            );
        }
    }
}

#[test]
fn local_clock_source_certificate_and_receipt_regressions_still_reject() {
    for case in [
        "source",
        "certificate",
        "local_regression",
        "event_regression",
        "id_regression",
        "unknown_protocol",
    ] {
        let p = dir();
        let mut c = ContinuousCollection::open_local_clock(&p, 599000, 0).unwrap();
        c.ingest(vec![local_point(600000)], false, false, 600001)
            .unwrap();
        let mut r = local_point(600100);
        match case {
            "source" => r.receipt.source_run_id = Some("other".into()),
            "certificate" => {
                r.depth
                    .as_mut()
                    .unwrap()
                    .snapshot_coverage
                    .as_mut()
                    .unwrap()
                    .snapshot_update_id = 2
            }
            "local_regression" => r.depth.as_mut().unwrap().received_at_ms = 599997,
            "event_regression" => r.depth.as_mut().unwrap().exchange_event_at_ms = 599996,
            "id_regression" => r.depth.as_mut().unwrap().depth_update_id = 599999,
            _ => {
                r.depth
                    .as_mut()
                    .unwrap()
                    .local_clock
                    .as_mut()
                    .unwrap()
                    .schema_version = "unknown".into()
            }
        }
        c.ingest(vec![r], false, false, 600101).unwrap();
        c.ingest(
            vec![local_point(720000), local_point(780000)],
            false,
            false,
            780001,
        )
        .unwrap();
        assert_eq!(c.stats().depth_eligible, 0, "{case}");
    }
}

#[test]
fn clock_barrier_persists_original_clocks_without_relaxing_admission() {
    let p = dir();
    let mut c = ContinuousCollection::open(&p, 599000, 0).unwrap();
    c.ingest(vec![point(600000, 100.)], false, false, 600001)
        .unwrap();
    let mut bad = point(600100, 100.);
    bad.depth.as_mut().unwrap().exchange_event_at_ms = 600100; // 2ms ahead of local receipt
    c.ingest(vec![bad], false, false, 600101).unwrap();
    let report = c.report(600101).unwrap();
    assert_eq!(
        report["latest_barrier"]["diagnostic"]["current"]["exchange_minus_receive_ms"],
        2
    );
    c.ingest(
        vec![point(720000, 100.), point(780000, 100.)],
        false,
        false,
        780001,
    )
    .unwrap();
    let row = read(&p, "depth.json");
    assert_eq!(row["rejection"], "CONTINUOUS_OBSERVED_BARRIER");
    assert_eq!(c.stats().depth_eligible, 0);
    let b = &row["barriers"][0];
    assert_eq!(b["reason"], "ADAPTIVE_CLOCK_OR_STALE");
    assert_eq!(b["diagnostic"]["current"]["exchange_event_at_ms"], 600100);
    assert_eq!(b["diagnostic"]["current"]["depth_received_at_ms"], 600098);
    assert_eq!(
        b["diagnostic"]["current"]["flags"][0],
        "EXCHANGE_AHEAD_OF_LOCAL_RECEIPT"
    );
    assert_eq!(b["diagnostic"]["previous"]["depth_update_id"], 600000);
    assert_eq!(
        row["barrier_reason_counts"]["ADAPTIVE_CLOCK_OR_STALE"],
        row["barrier_count"]
    );
    let saved = fs::read(p.join("windows/600000/depth.json")).unwrap();
    drop(c);
    let _recovered = ContinuousCollection::open(&p, 790000, 0).unwrap();
    assert_eq!(
        saved,
        fs::read(p.join("windows/600000/depth.json")).unwrap()
    );
}

#[test]
fn barrier_totals_survive_detail_truncation_and_keep_latest_diagnostic() {
    let p = dir();
    let mut c = ContinuousCollection::open(&p, 599000, 0).unwrap();
    c.ingest(vec![point(600000, 100.)], false, false, 600001)
        .unwrap();
    for t in 600010..600110 {
        let mut row = point(t, 100.);
        row.receipt.depth_age_ms = Some(3000);
        c.ingest(vec![row], false, false, t + 1).unwrap();
    }
    assert_eq!(
        c.report(600111).unwrap()["latest_barrier"]["diagnostic"]["current"]["reported_depth_age_ms"],
        3000
    );
    c.ingest(
        vec![point(720000, 100.), point(780000, 100.)],
        false,
        false,
        780001,
    )
    .unwrap();
    let row = read(&p, "depth.json");
    assert_eq!(row["barriers"].as_array().unwrap().len(), 64);
    assert_eq!(row["barriers_truncated"], true);
    assert_eq!(
        row["barrier_reason_counts"]["ADAPTIVE_RECEIPT_CLOCK_OR_STALE"],
        row["barrier_count"]
    );
    assert!(row["barrier_count"].as_u64().unwrap() > 64);
    assert_eq!(
        row["barrier_diagnostic_counts"]["REPORTED_DEPTH_STALE"],
        row["barrier_count"]
    );
}

#[test]
fn depth_health_rejects_zero_radius_without_discarding_raw_evidence() {
    let p = dir();
    let mut c = ContinuousCollection::open(&p, 599000, 0).unwrap();
    // Like the live failure: mid has crossed below the snapshot's bid floor.
    c.ingest(vec![point(600000, 99.90)], false, false, 600001)
        .unwrap();
    let saved = fs::read(p.join("windows/600000/phase_0.json")).unwrap();
    let phase = read(&p, "phase_0.json");
    assert_eq!(
        phase["observation"]["depth"]["continuous"]["max_radius_bps"],
        0.
    );
    assert_eq!(
        c.depth_health(600001).unwrap_err().to_string(),
        "CONTINUOUS_NO_COMMON_RADIUS"
    );
    assert_eq!(
        c.report(600001).unwrap()["depth_health_rejection"],
        "CONTINUOUS_NO_COMMON_RADIUS"
    );
    let panel = c.panel(600001, "COLLECTING", "*");
    assert_eq!(panel.len(), 6);
    assert!(panel[0].contains("深度不可用：可确认半径为0"));
    assert!(panel[0].contains("快照接收"));
    assert!(!panel[0].contains("就绪"));
    assert!(panel[5].contains("入场后10m"));

    // Current health may recover; the bad historical phase must never change.
    c.ingest(vec![point(600100, 100.)], false, false, 600101)
        .unwrap();
    assert!(c.depth_health(600101).is_ok());
    assert!(c.report(600101).unwrap()["depth_health_rejection"].is_null());
    assert!(c.panel(600101, "COLLECTING", "*")[0].contains("盘口 就绪"));
    assert_eq!(
        saved,
        fs::read(p.join("windows/600000/phase_0.json")).unwrap()
    );
    c.ingest(
        vec![point(720000, 100.), point(780000, 100.)],
        false,
        false,
        780001,
    )
    .unwrap();
    assert_eq!(
        read(&p, "depth.json")["rejection"],
        "CONTINUOUS_NO_COMMON_RADIUS"
    );
    assert_eq!(c.stats().depth_eligible, 0);
}

#[test]
fn depth_health_rejects_positive_radius_with_either_side_empty() {
    for empty_bid in [true, false] {
        let p = dir();
        let mut c = ContinuousCollection::open(&p, 599000, 0).unwrap();
        let mut row = point(600000, 100.);
        let book = row.depth.as_mut().unwrap().continuous.as_mut().unwrap();
        assert!(book.max_radius_bps > 0.);
        if empty_bid {
            book.bids.clear();
        } else {
            book.asks.clear();
        }
        c.ingest(vec![row], false, false, 600001).unwrap();
        assert_eq!(
            c.depth_health(600001).unwrap_err().to_string(),
            "ADAPTIVE_EMPTY_COMMON_BAND"
        );
        assert_eq!(
            c.report(600001).unwrap()["depth_health_rejection"],
            "ADAPTIVE_EMPTY_COMMON_BAND"
        );
        assert!(c.panel(600001, "COLLECTING", "*")[0].contains("深度不可用：共同范围缺少双侧档位"));
        assert!(read(&p, "phase_0.json")["observation"].is_object());
    }
}

#[test]
fn depth_health_keeps_missing_and_stale_checks_and_accepts_sub_grid_radius() {
    let p = dir();
    let mut c = ContinuousCollection::open(&p, 599000, 0).unwrap();
    assert_eq!(
        c.depth_health(599000).unwrap_err().to_string(),
        "WAITING_DEPTH_RECEIPT"
    );
    let mut row = point(600000, 100.);
    let d = row.depth.as_mut().unwrap();
    let mut coverage = d.snapshot_coverage.unwrap();
    coverage.bid_floor_price = 99.9999;
    coverage.ask_ceiling_price = 100.0001;
    *d = AdaptiveDepthV1::from_book(
        600000,
        599998,
        599997,
        Some(coverage),
        [(99.99999, 1.)],
        [(100.00001, 1.)],
    )
    .unwrap();
    assert!(d.continuous.as_ref().unwrap().max_radius_bps < 0.1);
    c.ingest(vec![row], false, false, 600001).unwrap();
    assert!(c.depth_health(600001).is_ok());
    assert_eq!(
        c.depth_health(603000).unwrap_err().to_string(),
        "ADAPTIVE_CLOCK_OR_STALE"
    );
}

#[test]
fn persists_exact_phase_books_and_reproduces_a_non_grid_radius() {
    let p = dir();
    let mut c = ContinuousCollection::open(&p, 599000, 0).unwrap();
    collect(&mut c);
    let saved: Vec<ReceivedAdaptiveDepth> = [0, 120000, 180000]
        .map(|off| {
            serde_json::from_value(read(&p, &format!("phase_{off}.json"))["observation"].clone())
                .unwrap()
        })
        .into();
    let x = project_received_continuous(&saved, 600000, "BTCUSDT").unwrap();
    let result = read(&p, "depth.json");
    assert_eq!(result["features"], serde_json::json!(x));
    assert!(x[0] > 0. && x[0] < 20. && x[0] != 5.);
    assert_eq!(
        saved[0]
            .depth
            .as_ref()
            .unwrap()
            .continuous
            .as_ref()
            .unwrap()
            .bids
            .len(),
        3
    );
    assert_eq!(c.stats().depth_eligible, 1);
    drop(c);
    assert_eq!(
        ContinuousCollection::open(&p, 790000, 0)
            .unwrap()
            .stats()
            .depth_eligible,
        1
    );
}

#[test]
fn later_receipt_cannot_backfill_a_missed_phase() {
    let p = dir();
    let mut c = ContinuousCollection::open(&p, 599000, 0).unwrap();
    c.ingest(vec![point(600001, 100.)], false, false, 600001)
        .unwrap();
    c.ingest(
        vec![point(720000, 100.), point(780000, 100.)],
        false,
        false,
        780001,
    )
    .unwrap();
    assert!(read(&p, "phase_0.json")["observation"].is_null());
    assert!(read(&p, "depth.json")["features"].is_null());
}

#[test]
fn intermediate_bad_epoch_is_not_hidden_by_healthy_endpoint_samples() {
    let p = dir();
    let mut c = ContinuousCollection::open(&p, 599000, 0).unwrap();
    c.ingest(vec![point(600000, 100.)], false, false, 600001)
        .unwrap();
    let mut bad = point(650000, 100.);
    bad.depth.as_mut().unwrap().quality_epoch = 1;
    c.ingest(vec![bad, point(660000, 100.)], false, false, 660000)
        .unwrap();
    c.ingest(
        vec![point(720000, 100.), point(780000, 100.)],
        false,
        false,
        780001,
    )
    .unwrap();
    let r = read(&p, "depth.json");
    assert!(r["features"].is_null());
    assert!(
        r["barriers"]
            .to_string()
            .contains("ADAPTIVE_QUALITY_BARRIER")
    );
    assert_eq!(r["barrier_diagnostic_counts"]["QUALITY_EPOCH_CHANGED"], 2);
    assert_eq!(
        r["barriers"][0]["diagnostic"]["previous"]["quality_epoch"],
        0
    );
    assert_eq!(
        r["barriers"][0]["diagnostic"]["current"]["quality_epoch"],
        1
    );
}

#[test]
fn failed_poll_and_overflow_are_explicit_and_no_zero_filled_features() {
    for overflow in [false, true] {
        let p = dir();
        let mut c = ContinuousCollection::open(&p, 599000, 0).unwrap();
        c.ingest(vec![point(600000, 100.)], false, false, 600000)
            .unwrap();
        c.ingest(vec![], true, overflow, 630000).unwrap();
        c.ingest(
            vec![point(720000, 100.), point(780000, 100.)],
            false,
            false,
            780001,
        )
        .unwrap();
        let r = read(&p, "depth.json");
        assert!(r["features"].is_null());
        assert!(r["barriers"].to_string().contains(if overflow {
            "POLL_OVERFLOW"
        } else {
            "POLL_FAILED"
        }));
    }
}

#[test]
fn interrupted_window_is_retained_and_explicitly_rejected_after_restart() {
    let p = dir();
    let mut c = ContinuousCollection::open(&p, 599000, 0).unwrap();
    c.ingest(vec![point(600000, 100.)], false, false, 600001)
        .unwrap();
    let before = fs::read(p.join("windows/600000/phase_0.json")).unwrap();
    drop(c);
    let c = ContinuousCollection::open(&p, 650000, 0).unwrap();
    assert_eq!(
        before,
        fs::read(p.join("windows/600000/phase_0.json")).unwrap()
    );
    assert!(
        read(&p, "depth.json")["barriers"]
            .to_string()
            .contains("COLLECTOR_RESTART")
    );
    assert_eq!(c.stats().depth_eligible, 0);
}

#[test]
fn poll_failure_before_next_window_does_not_poison_a_future_complete_window() {
    let p = dir();
    let mut c = ContinuousCollection::open(&p, 598000, 0).unwrap();
    c.ingest(vec![], true, false, 599000).unwrap();
    collect(&mut c);
    assert_eq!(c.stats().depth_eligible, 1);
}

#[test]
fn delayed_queue_delivery_never_rewrites_a_frozen_phase() {
    let p = dir();
    let mut c = ContinuousCollection::open(&p, 599000, 0).unwrap();
    c.ingest(vec![point(599990, 100.)], false, false, 600001)
        .unwrap();
    let original = fs::read(p.join("windows/600000/phase_0.json")).unwrap();
    assert!(
        c.ingest(vec![point(600000, 100.02)], false, false, 600100)
            .is_err()
    );
    assert_eq!(
        original,
        fs::read(p.join("windows/600000/phase_0.json")).unwrap()
    );
}

#[test]
fn final_cut_waits_for_exclusive_watermark_and_sees_same_millisecond_gap() {
    let p = dir();
    let mut c = ContinuousCollection::open(&p, 599000, 0).unwrap();
    c.ingest(vec![point(600000, 100.)], false, false, 600001)
        .unwrap();
    c.ingest(
        vec![point(720000, 100.), point(779999, 100.)],
        false,
        false,
        780000,
    )
    .unwrap();
    assert!(!p.join("windows/600000/depth.json").exists());
    let mut bad = point(780000, 100.);
    bad.receipt.depth_sequence_continuous = false;
    c.ingest(vec![bad], false, false, 780001).unwrap();
    assert!(read(&p, "depth.json")["features"].is_null());
    assert_eq!(c.stats().depth_eligible, 0);
}

#[test]
fn lock_disk_reserve_and_corruption_fail_closed_without_removing_evidence() {
    let p = dir();
    let mut c = ContinuousCollection::open(&p, 599000, 0).unwrap();
    assert!(ContinuousCollection::open(&p, 599000, 0).is_err());
    collect(&mut c);
    drop(c);
    assert!(ContinuousCollection::open(&p, 790000, u64::MAX).is_err());
    let phase = p.join("windows/600000/phase_0.json");
    let mut v: Value = serde_json::from_slice(&fs::read(&phase).unwrap()).unwrap();
    v["observation"]["depth"]["continuous"]["bids"][0][1] = serde_json::json!(999.);
    fs::write(&phase, serde_json::to_vec(&v).unwrap()).unwrap();
    assert!(ContinuousCollection::open(&p, 790000, 0).is_err());
    assert!(phase.exists());
}
