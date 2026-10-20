use chrono::{TimeZone, Utc};
use trading_core::market_ingress::{MarketFeedKind, MarketFrameIdentityV1, MarketFrameSourceV1};
use trading_infra::market_tape::{
    CommittedMarketRawFrame, MarketRawRecordKindV1, RawMarketPayload,
};
use trading_research::wall_candidate_replay::DepthCandidateReplay;

fn frame(
    seq: u64,
    generation: u64,
    received: i64,
    snapshot: bool,
    value: serde_json::Value,
) -> CommittedMarketRawFrame {
    CommittedMarketRawFrame {
        kind: MarketRawRecordKindV1::Data,
        feed: MarketFeedKind::Depth,
        symbol: "BTCUSDT".into(),
        connection_generation: generation,
        identity: Some(
            MarketFrameIdentityV1::new(
                MarketFeedKind::Depth,
                "BTCUSDT",
                seq,
                generation,
                Utc.timestamp_millis_opt(received).unwrap(),
            )
            .unwrap(),
        ),
        durable_at: Utc.timestamp_millis_opt(received).unwrap(),
        source: Some(if snapshot {
            MarketFrameSourceV1::RestStateRecovery
        } else {
            MarketFrameSourceV1::WebSocket
        }),
        payload: RawMarketPayload::Text(serde_json::to_vec(&value).unwrap()),
        payload_sha256: "fixture".into(),
        reason: None,
    }
}
fn snapshot(seq: u64, generation: u64, at: i64) -> CommittedMarketRawFrame {
    frame(
        seq,
        generation,
        at,
        true,
        serde_json::json!({"last_update_id":100,"bids":[{"price":999.9,"quantity":1000.}],"asks":[{"price":1000.1,"quantity":1000.}]}),
    )
}
fn delta(
    seq: u64,
    generation: u64,
    at: i64,
    first: u64,
    last: u64,
    previous: u64,
    quantity: f64,
) -> CommittedMarketRawFrame {
    frame(
        seq,
        generation,
        at,
        false,
        serde_json::json!({"stream":"btcusdt@depth@100ms","data":{"e":"depthUpdate","s":"BTCUSDT","E":at,"T":at,"U":first,"u":last,"pu":previous,"b":[["999.9",quantity.to_string()]],"a":[]}}),
    )
}

#[test]
fn snapshot_delta_bridge_produces_versioned_candidates_without_one_percent_veto() {
    let mut r = DepthCandidateReplay::default();
    r.accept(snapshot(1, 1, 119700)).unwrap();
    r.accept(delta(2, 1, 119900, 99, 101, 98, 2000.)).unwrap();
    let p = r.phase_at(120000).unwrap();
    assert_eq!(p.depth_update_id, 101);
    assert_eq!(p.ingress_sequence, 2);
    assert_eq!(p.snapshot_ingress_sequence, 1);
    assert_eq!(p.candidates.bid.unwrap().total_single_levels, 1);
}

#[test]
fn adaptive_replay_bands_come_from_bridged_price_levels() {
    let mut r = DepthCandidateReplay::default();
    r.accept(snapshot(1, 1, 119700)).unwrap();
    r.accept(delta(2, 1, 119900, 99, 101, 98, 2000.)).unwrap();
    let p = serde_json::to_value(r.range_at(120000).unwrap()).unwrap();
    assert_eq!(p["adaptive"]["schema_version"], "adaptive_depth.v1");
    assert_eq!(p["adaptive"]["bands"].as_array().unwrap().len(), 11);
    assert_eq!(
        p["adaptive"]["continuous"]["schema_version"],
        "continuous_certified_depth.v1"
    );
    assert!(
        !p["adaptive"]["continuous"]["bids"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn adaptive_replay_does_not_hide_intermediate_clock_faults() {
    use trading_research::adaptive_near_depth::{AdaptivePhase, project};
    let mut r = DepthCandidateReplay::default();
    r.accept(snapshot(1, 1, 599700)).unwrap();
    r.accept(delta(2, 1, 599900, 99, 101, 98, 2000.)).unwrap();
    let first = AdaptivePhase::from_replay(&r.range_at(600000).unwrap(), "fixture").unwrap();
    let mut bad = delta(3, 1, 660000, 102, 102, 101, 2000.);
    if let RawMarketPayload::Text(bytes) = &mut bad.payload {
        let mut v: serde_json::Value = serde_json::from_slice(bytes).unwrap();
        v["data"]["E"] = serde_json::json!(660010);
        *bytes = serde_json::to_vec(&v).unwrap();
    }
    r.accept(bad).unwrap();
    r.accept(delta(4, 1, 719900, 103, 103, 102, 2000.)).unwrap();
    let second = AdaptivePhase::from_replay(&r.range_at(720000).unwrap(), "fixture").unwrap();
    r.accept(delta(5, 1, 779900, 104, 104, 103, 2000.)).unwrap();
    let third = AdaptivePhase::from_replay(&r.range_at(780000).unwrap(), "fixture").unwrap();
    assert!(
        project(600000, [&first, &second, &third]).is_err(),
        "an intermediate invalid clock must break adaptive lineage"
    );
}

#[test]
fn adaptive_replay_does_not_hide_a_transient_crossed_book() {
    use trading_research::adaptive_near_depth::{AdaptivePhase, project};
    let mut r = DepthCandidateReplay::default();
    r.accept(snapshot(1, 1, 599700)).unwrap();
    r.accept(delta(2, 1, 599900, 99, 101, 98, 2000.)).unwrap();
    let first = AdaptivePhase::from_replay(&r.range_at(600000).unwrap(), "fixture").unwrap();
    for (seq, at, id, qty) in [(3, 660000, 102, "10"), (4, 719900, 103, "0")] {
        let mut update = delta(seq, 1, at, id, id, id - 1, 2000.);
        if let RawMarketPayload::Text(bytes) = &mut update.payload {
            let mut v: serde_json::Value = serde_json::from_slice(bytes).unwrap();
            v["data"]["b"] = serde_json::json!([["1000.2", qty]]);
            *bytes = serde_json::to_vec(&v).unwrap();
        }
        r.accept(update).unwrap();
    }
    let second = AdaptivePhase::from_replay(&r.range_at(720000).unwrap(), "fixture").unwrap();
    r.accept(delta(5, 1, 779900, 104, 104, 103, 2000.)).unwrap();
    let third = AdaptivePhase::from_replay(&r.range_at(780000).unwrap(), "fixture").unwrap();
    assert!(
        project(600000, [&first, &second, &third]).is_err(),
        "a crossed book between sample points must remain a quality barrier"
    );
}

#[test]
fn missing_control_only_partition_breaks_continuity_even_when_ids_are_contiguous() {
    let mut r = DepthCandidateReplay::default();
    r.accept(snapshot(1, 1, 599700)).unwrap();
    r.accept(delta(2, 1, 599900, 99, 101, 98, 2000.)).unwrap();
    assert!(r.range_at(600000).is_ok());
    r.note_missing_partition();
    // The unavailable archive could contain only ExternalGap; it need not
    // consume any data ingress sequence. A contiguous ID is not proof here.
    r.accept(delta(3, 1, 719900, 102, 102, 101, 2000.)).unwrap();
    assert!(r.range_at(720000).is_err());
}

#[test]
fn buffered_delta_is_only_exposed_after_snapshot_arrives() {
    let mut r = DepthCandidateReplay::default();
    r.accept(delta(1, 1, 119800, 99, 101, 98, 2000.)).unwrap();
    assert!(r.phase_at(119900).is_err());
    r.accept(snapshot(2, 1, 120100)).unwrap();
    assert!(r.phase_at(120000).is_err());
    assert_eq!(r.phase_at(120200).unwrap().snapshot_ingress_sequence, 2);
    assert!(
        r.phases
            .iter()
            .any(|p| p.cutoff_ms == 120000 && p.evidence.is_none())
    );
}

#[test]
fn delayed_recovery_snapshot_replays_already_received_contiguous_deltas() {
    let mut r = DepthCandidateReplay::default();
    r.accept(snapshot(1, 1, 119000)).unwrap();
    r.accept(delta(2, 1, 119100, 99, 101, 98, 2000.)).unwrap();
    r.accept(delta(3, 1, 119200, 102, 102, 101, 3000.)).unwrap();
    // REST sampled ID 100 before these deltas but its response reached the
    // Tape afterwards. Both deltas were received before the decision cutoff.
    r.accept(snapshot(4, 1, 119300)).unwrap();
    let p = r
        .phase_at(119350)
        .expect("known contiguous bridge must survive REST latency");
    assert_eq!(p.depth_update_id, 102);
    assert_eq!(p.snapshot_ingress_sequence, 4);
    assert_eq!(p.prerequisite_receipt_bound_ms, 119300);
    assert!(r.phase_at(119299).is_err());
    r.accept(delta(5, 1, 119400, 103, 103, 102, 4000.)).unwrap();
    assert_eq!(r.phase_at(119450).unwrap().depth_update_id, 103);
}

#[test]
fn range_evidence_reports_actual_snapshot_and_bridge_clocks_not_first_sample_age() {
    let mut r = DepthCandidateReplay::default();
    r.accept(snapshot(1, 1, 119000)).unwrap();
    r.accept(delta(2, 1, 119100, 99, 101, 98, 2000.)).unwrap();
    r.accept(delta(3, 1, 119200, 102, 102, 101, 3000.)).unwrap();
    let v = serde_json::to_value(r.range_at(120000).unwrap()).unwrap();
    assert_eq!(v["recovery"]["snapshot_received_at_ms"], 119000);
    assert_eq!(v["recovery"]["snapshot_prerequisite_at_ms"], 119000);
    assert_eq!(v["recovery"]["bridge_prerequisite_at_ms"], 119100);
}

#[test]
fn delayed_snapshot_bridge_cannot_cross_generation_or_explicit_gap() {
    for new_generation in [false, true] {
        let mut r = DepthCandidateReplay::default();
        r.accept(snapshot(1, 1, 119000)).unwrap();
        r.accept(delta(2, 1, 119100, 99, 101, 98, 2000.)).unwrap();
        r.accept(delta(3, 1, 119200, 102, 102, 101, 3000.)).unwrap();
        let generation = if new_generation { 2 } else { 1 };
        if !new_generation {
            let mut gap = snapshot(4, 1, 119250);
            gap.identity = None;
            gap.payload = RawMarketPayload::None;
            gap.kind = MarketRawRecordKindV1::ExternalGap;
            r.accept(gap).unwrap();
        }
        r.accept(snapshot(4, generation, 119300)).unwrap();
        assert!(r.phase_at(119350).is_err());
        r.accept(delta(5, generation, 119400, 103, 103, 102, 4000.))
            .unwrap();
        assert!(r.phase_at(119450).is_err());
    }
}

#[test]
fn evicted_delayed_snapshot_bridge_fails_closed() {
    let mut r = DepthCandidateReplay::default();
    r.accept(snapshot(1, 1, 100000)).unwrap();
    r.accept(delta(2, 1, 100001, 99, 101, 98, 2000.)).unwrap();
    for id in 102..=1127 {
        r.accept(delta(id - 99, 1, 100000 + id as i64, id, id, id - 1, 2000.))
            .unwrap();
    }
    r.accept(snapshot(1029, 1, 102000)).unwrap();
    assert!(r.phase_at(102001).is_err());
    r.accept(delta(1030, 1, 102010, 1128, 1128, 1127, 2000.))
        .unwrap();
    assert!(r.phase_at(102020).is_err());
}

#[test]
fn restoring_snapshot_does_not_copy_unupdated_far_levels_from_previous_book() {
    let mut r = DepthCandidateReplay::default();
    r.accept(frame(
        1,
        1,
        119000,
        true,
        serde_json::json!({
            "last_update_id":100,
            "bids":[{"price":999.9,"quantity":1000.},{"price":980.,"quantity":100.}],
            "asks":[{"price":1000.1,"quantity":1000.}]
        }),
    ))
    .unwrap();
    r.accept(delta(2, 1, 119100, 99, 101, 98, 2000.)).unwrap();
    assert_eq!(
        r.range_at(119150).unwrap().depth.bands[2].bid.quantity,
        2100.
    );
    r.accept(snapshot(3, 1, 119200)).unwrap();
    let e = r
        .range_at(119250)
        .expect("bridge retained, old far state not retained");
    assert_eq!(e.depth.bands[2].bid.quantity, 2000.);
    assert!(!e.depth.bands[2].bid.coverage_complete);
}

#[test]
fn generation_and_local_sequence_gaps_clear_old_book() {
    for (sequence, generation) in [(3, 2), (4, 1)] {
        let mut r = DepthCandidateReplay::default();
        r.accept(snapshot(1, 1, 119700)).unwrap();
        r.accept(delta(2, 1, 119800, 99, 101, 98, 2000.)).unwrap();
        r.accept(delta(sequence, generation, 119900, 102, 102, 101, 3000.))
            .unwrap();
        assert!(r.phase_at(120000).is_err());
    }
}

#[test]
fn missing_local_frame_cannot_be_hidden_by_sealing_intervening_phase_first() {
    let mut r = DepthCandidateReplay::default();
    r.accept(snapshot(1, 1, 119700)).unwrap();
    r.accept(delta(2, 1, 119900, 99, 101, 98, 2000.)).unwrap();
    r.accept(delta(4, 1, 120100, 102, 102, 101, 3000.)).unwrap();
    let phase = r.phases.iter().find(|p| p.cutoff_ms == 120000).unwrap();
    assert!(phase.evidence.is_none());
    assert_eq!(phase.rejection.as_deref(), Some("ARCHIVE_SEQUENCE_GAP"));
}

#[test]
fn control_marker_does_not_hide_a_gap_detected_at_the_next_data_record() {
    let mut r = DepthCandidateReplay::default();
    r.accept(snapshot(1, 1, 119700)).unwrap();
    r.accept(delta(2, 1, 119900, 99, 101, 98, 2000.)).unwrap();
    let mut marker = snapshot(3, 1, 120100);
    marker.identity = None;
    marker.payload = RawMarketPayload::None;
    marker.kind = MarketRawRecordKindV1::Recovery;
    r.accept(marker).unwrap();
    r.accept(delta(4, 1, 120200, 102, 102, 101, 3000.)).unwrap();
    assert!(r.phases[0].evidence.is_none());
    assert_eq!(
        r.phases[0].rejection.as_deref(),
        Some("ARCHIVE_SEQUENCE_GAP")
    );
}

#[test]
fn legitimate_control_only_archive_endpoints_share_sequence_and_sort_by_time() {
    use trading_research::wall_candidate_replay::archive_order_key;
    let early = std::path::Path::new(
        "segment-000099-20260927T120000.000Z-00000000000000000007.market-tape-v1.gz",
    );
    let later = std::path::Path::new(
        "segment-000001-20260927T120100.000Z-00000000000000000007.market-tape-v1.gz",
    );
    assert!(archive_order_key(early).unwrap() < archive_order_key(later).unwrap());
    assert_eq!(archive_order_key(later).unwrap().0, 7);
    assert!(archive_order_key(std::path::Path::new("invalid.gz")).is_err());
}

#[test]
fn exchange_gap_and_crossed_book_cannot_be_candidates() {
    let mut r = DepthCandidateReplay::default();
    r.accept(snapshot(1, 1, 119700)).unwrap();
    r.accept(delta(2, 1, 119800, 99, 101, 98, 2000.)).unwrap();
    r.accept(delta(3, 1, 119900, 104, 104, 103, 3000.)).unwrap();
    assert!(r.phase_at(120000).is_err());
    let mut r = DepthCandidateReplay::default();
    r.accept(frame(1,1,119700,true,serde_json::json!({"last_update_id":100,"bids":[{"price":1001.,"quantity":1000.}],"asks":[{"price":1000.1,"quantity":1000.}]}))).unwrap();
    r.accept(delta(2, 1, 119900, 99, 101, 98, 2000.)).unwrap();
    assert!(r.phase_at(120000).is_err());
}

#[test]
fn future_and_stale_frames_are_rejected_and_trailing_phase_not_invented() {
    let mut r = DepthCandidateReplay::default();
    r.accept(snapshot(1, 1, 119700)).unwrap();
    r.accept(delta(2, 1, 119900, 99, 101, 98, 2000.)).unwrap();
    assert!(r.phase_at(119899).is_err());
    assert!(r.phase_at(122001).is_err());
    assert!(r.phases.is_empty());
    r.accept(delta(3, 1, 120100, 102, 102, 101, 3000.)).unwrap();
    let p = r.phases.iter().find(|p| p.cutoff_ms == 120000).unwrap();
    assert_eq!(p.evidence.as_ref().unwrap().depth_update_id, 101);
}

#[test]
fn ignored_old_delta_cannot_refresh_book_age() {
    let mut r = DepthCandidateReplay::default();
    r.accept(snapshot(1, 1, 117700)).unwrap();
    r.accept(delta(2, 1, 117800, 99, 101, 98, 2000.)).unwrap();
    r.accept(delta(3, 1, 119900, 99, 100, 98, 3000.)).unwrap();
    assert!(r.phase_at(120000).is_err());
}

#[test]
fn duplicate_local_identity_is_not_silently_consumed() {
    let mut r = DepthCandidateReplay::default();
    r.accept(snapshot(1, 1, 119700)).unwrap();
    assert!(r.accept(snapshot(1, 1, 119800)).is_err());
}

#[test]
fn explicit_gap_is_not_repaired_by_an_unrelated_recovery_marker() {
    let mut r = DepthCandidateReplay::default();
    r.accept(snapshot(1, 1, 119700)).unwrap();
    r.accept(delta(2, 1, 119800, 99, 101, 98, 2000.)).unwrap();
    let mut gap = snapshot(3, 1, 119900);
    gap.identity = None;
    gap.payload = RawMarketPayload::None;
    gap.kind = MarketRawRecordKindV1::ExternalGap;
    r.accept(gap.clone()).unwrap();
    gap.kind = MarketRawRecordKindV1::Recovery;
    r.accept(gap).unwrap();
    assert!(r.phase_at(120000).is_err());
}

#[test]
fn buffer_overflow_requires_a_fresh_snapshot_instead_of_partial_bridge() {
    let mut r = DepthCandidateReplay::default();
    for i in 1..=1025 {
        r.accept(delta(i, 1, 100000 + i as i64, 99, 101, 98, 2000.))
            .unwrap();
    }
    r.accept(snapshot(1026, 1, 102000)).unwrap();
    assert!(r.phase_at(102001).is_err());
    r.accept(snapshot(1027, 1, 102100)).unwrap();
    r.accept(delta(1028, 1, 102200, 99, 101, 98, 2000.))
        .unwrap();
    assert!(r.phase_at(102300).is_ok());
}

#[test]
fn stored_metadata_after_cutoff_is_not_treated_as_received_before_it() {
    let mut r = DepthCandidateReplay::default();
    r.accept(snapshot(1, 1, 119700)).unwrap();
    let mut d = delta(2, 1, 119900, 99, 101, 98, 2000.);
    d.durable_at = Utc.timestamp_millis_opt(120100).unwrap();
    r.accept(d).unwrap();
    assert!(r.phase_at(120000).is_err());
}

#[test]
fn range_replay_reuses_bridge_and_includes_equal_cutoff_but_not_future_updates() {
    let mut r = DepthCandidateReplay::for_range_cuts(vec![120000]).unwrap();
    r.accept(snapshot(1, 1, 119700)).unwrap();
    r.accept(delta(2, 1, 120000, 99, 101, 98, 2000.)).unwrap();
    r.accept(delta(3, 1, 120100, 102, 102, 101, 3000.)).unwrap();
    let e = r.range_phases[0].evidence.as_ref().unwrap();
    assert_eq!(e.depth.depth_update_id, 101);
    assert_eq!(e.depth.bands[0].bid.quantity, 2000.);
    assert_eq!(e.snapshot_ingress_sequence, 1);
    assert!(!e.depth.bands[0].bid.coverage_complete);
    assert!(r.phases.is_empty());
}

#[test]
fn far_delta_increases_observed_extent_without_certifying_missing_levels() {
    let mut r = DepthCandidateReplay::for_range_cuts(vec![120000]).unwrap();
    r.accept(snapshot(1, 1, 119700)).unwrap();
    let mut d = delta(2, 1, 119900, 99, 101, 98, 2000.);
    let RawMarketPayload::Text(bytes) = &mut d.payload else {
        panic!()
    };
    let mut v: serde_json::Value = serde_json::from_slice(bytes).unwrap();
    v["data"]["b"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!(["980", "12"]));
    *bytes = serde_json::to_vec(&v).unwrap();
    r.accept(d).unwrap();
    let e = r.range_at(120000).unwrap();
    assert!((e.bid_observed_extent_bps - 200.).abs() < 1e-9);
    assert_eq!(e.depth.bands[2].bid.quantity, 2012.);
    assert!(!e.depth.bands[2].bid.coverage_complete);
    assert_eq!(e.depth.snapshot_coverage.unwrap().bid_floor_price, 999.9);
}

#[test]
fn range_phase_is_revoked_when_later_data_reveals_archive_gap() {
    let mut r = DepthCandidateReplay::for_range_cuts(vec![120000]).unwrap();
    r.accept(snapshot(1, 1, 119700)).unwrap();
    r.accept(delta(2, 1, 119900, 99, 101, 98, 2000.)).unwrap();
    let mut marker = snapshot(3, 1, 120100);
    marker.identity = None;
    marker.payload = RawMarketPayload::None;
    marker.kind = MarketRawRecordKindV1::Recovery;
    r.accept(marker).unwrap();
    assert!(r.range_phases[0].evidence.is_some());
    r.accept(delta(4, 1, 120200, 102, 102, 101, 3000.)).unwrap();
    assert!(r.range_phases[0].evidence.is_none());
    assert_eq!(
        r.range_phases[0].rejection.as_deref(),
        Some("ARCHIVE_SEQUENCE_GAP")
    );
}

#[test]
fn range_replay_rejects_invalid_schedule_late_snapshot_and_stale_book() {
    assert!(DepthCandidateReplay::for_range_cuts(vec![120000, 120000]).is_err());
    let mut r = DepthCandidateReplay::for_range_cuts(vec![120000]).unwrap();
    r.accept(delta(1, 1, 119800, 99, 101, 98, 2000.)).unwrap();
    r.accept(snapshot(2, 1, 120100)).unwrap();
    assert!(r.range_phases[0].evidence.is_none());
    assert!(r.range_at(120000).is_err());
    assert!(r.range_at(122000).is_err());
}

#[test]
fn archive_output_is_immutable_and_empty_sources_do_not_publish_success() {
    use trading_research::wall_candidate_replay::build_depth_candidates;
    let root = std::env::temp_dir().join(format!(
        "wall-replay-test-{}-{}",
        std::process::id(),
        Utc::now().timestamp_nanos_opt().unwrap()
    ));
    std::fs::create_dir(&root).unwrap();
    let closed = root.join("closed");
    std::fs::create_dir(&closed).unwrap();
    let output = root.join("output");
    std::fs::create_dir(&output).unwrap();
    std::fs::write(output.join("keep"), b"user data").unwrap();
    assert!(
        build_depth_candidates(&closed, &output)
            .unwrap_err()
            .to_string()
            .contains("IMMUTABLE_OUTPUT_EXISTS")
    );
    assert_eq!(std::fs::read(output.join("keep")).unwrap(), b"user data");
    assert!(build_depth_candidates(&closed, &root.join("empty")).is_err());
    assert!(!root.join("empty/report.json").exists());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn replay_matches_full_sort_reference_preparation_and_retains_truncation() {
    use trading_core::{
        liquidity_candidates_v3::{
            CandidateLevelV3, CandidatePolicyV3, detect_liquidity_candidates_v3,
        },
        liquidity_domain::LiquiditySide,
    };
    let bids = (1..=700)
        .map(|i| serde_json::json!({"price":1000.-i as f64*0.01,"quantity":2000.}))
        .collect::<Vec<_>>();
    let asks = (1..=700)
        .map(|i| serde_json::json!({"price":1000.+i as f64*0.01,"quantity":2000.}))
        .collect::<Vec<_>>();
    let mut r = DepthCandidateReplay::default();
    r.accept(frame(
        1,
        1,
        119700,
        true,
        serde_json::json!({"last_update_id":100,"bids":bids,"asks":asks}),
    ))
    .unwrap();
    r.accept(delta(2, 1, 119900, 99, 101, 98, 2000.)).unwrap();
    let actual = r.phase_at(120000).unwrap().candidates.bid.unwrap();
    let levels = (1..=700)
        .map(|i| {
            // Match the existing OrderBook integer-cent price representation.
            let price = ((1000. - i as f64 * 0.01) * 100.).round() / 100.;
            (price, 10000. * (price - 1000.).abs() / 1000., price * 2000.)
        })
        .collect::<Vec<_>>();
    let input = levels
        .iter()
        .enumerate()
        .take_while(|(_, l)| l.1 <= 50.)
        .map(|(i, l)| {
            let mut peers = levels
                .iter()
                .enumerate()
                .filter(|(j, _)| *j != i)
                .map(|(_, p)| ((p.1 - l.1).abs(), p.2))
                .collect::<Vec<_>>();
            peers.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut values = peers.iter().take(50).map(|p| p.1).collect::<Vec<_>>();
            values.sort_by(f64::total_cmp);
            CandidateLevelV3 {
                price: l.0,
                quantity: 2000.,
                peer_median_notional: Some(values[24] * 0.5 + values[25] * 0.5),
            }
        })
        .collect::<Vec<_>>();
    let expected = detect_liquidity_candidates_v3(
        LiquiditySide::Below,
        1000.,
        levels.iter().map(|l| l.2).sum(),
        &input,
        &CandidatePolicyV3::default(),
    )
    .unwrap();
    assert_eq!(actual, expected);
    assert!(actual.single_levels_truncated);
    assert_eq!(actual.single_levels.len(), 64);
    assert_eq!(actual.total_single_levels, 500);
}

fn archive_fixture(
    closed: &std::path::Path,
    stem: &str,
    sequence: u64,
    frames: &[CommittedMarketRawFrame],
) -> std::path::PathBuf {
    use sha2::{Digest, Sha256};
    use std::io::Write;
    let mut raw = Vec::new();
    for f in frames {
        let payload = match &f.payload {
            RawMarketPayload::None => &[][..],
            RawMarketPayload::Text(b) | RawMarketPayload::Binary(b) => b,
        };
        let metadata=serde_json::to_vec(&serde_json::json!({
            "schema_version":"market_raw_frame.v1","kind":f.kind,"feed":f.feed,"symbol":f.symbol,
            "ingress_sequence":f.identity.as_ref().map(|i|i.ingress_sequence),"connection_generation":f.connection_generation,
            "received_at":f.identity.as_ref().map(|i|i.received_at),"durable_at":f.durable_at,"source":f.source,
            "payload_kind":if payload.is_empty(){"none"}else{"text"},"payload_len":payload.len(),"payload_sha256":format!("{:x}",Sha256::digest(payload)),
            "reason":f.reason,"service":"fixture","session_id":"fixture","run_id":"fixture"
        })).unwrap();
        let mut checksum = Sha256::new();
        checksum.update(&metadata);
        checksum.update(payload);
        raw.extend_from_slice(b"MKTAPE01");
        raw.extend_from_slice(&(metadata.len() as u32).to_be_bytes());
        raw.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        raw.extend_from_slice(&checksum.finalize());
        raw.extend_from_slice(&metadata);
        raw.extend_from_slice(payload);
    }
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(&raw).unwrap();
    let gzip = encoder.finish().unwrap();
    let path = closed.join(format!("{stem}.market-tape-v1.gz"));
    std::fs::write(&path, &gzip).unwrap();
    let manifest = serde_json::json!({"schema_version":"market_tape_segment_manifest.v1","feed":"depth","symbol":"BTCUSDT","raw_bytes":raw.len(),"raw_sha256":format!("{:x}",Sha256::digest(&raw)),"gzip_bytes":gzip.len(),"gzip_sha256":format!("{:x}",Sha256::digest(&gzip)),"closed_at":frames.last().unwrap().durable_at,"last_sequence":sequence,"last_generation":1,"last_data_generation":1,"last_received_at_ms":frames.last().unwrap().durable_at.timestamp_millis(),"segment_epoch":1});
    std::fs::write(
        closed.join(format!("{stem}.manifest.json")),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    path
}

#[test]
fn range_comparison_file_pipeline_is_immutable_and_keeps_unmatched_tail() {
    use trading_infra::archive::hash_file;
    use trading_research::range_depth_parity::audit;
    let root = std::env::temp_dir().join(format!(
        "range-comparison-{}-{}",
        std::process::id(),
        Utc::now().timestamp_nanos_opt().unwrap()
    ));
    let closed = root.join("closed");
    let reference = root.join("reference");
    std::fs::create_dir_all(&closed).unwrap();
    std::fs::create_dir(&reference).unwrap();
    let tape = archive_fixture(
        &closed,
        "segment-000001-19700101T000201.000Z-00000000000000000003",
        3,
        &[
            snapshot(1, 1, 119700),
            delta(2, 1, 119900, 99, 101, 98, 2000.),
            delta(3, 1, 120100, 102, 102, 101, 2000.),
        ],
    );
    let mut csv = "timestamp,percentage,depth,notional\n".to_string();
    for time in ["00:02:00", "00:03:00"] {
        for band in [-2., -1., -0.2, 0.2, 1., 2.] {
            csv.push_str(&format!("1970-01-01 {time},{band},2000,2000000\n"));
        }
    }
    let csvname = "BTCUSDT-bookDepth-1970-01-01.csv";
    std::fs::write(reference.join(csvname), csv).unwrap();
    let zipname = "BTCUSDT-bookDepth-1970-01-01.zip";
    assert!(
        std::process::Command::new("zip")
            .current_dir(&reference)
            .args(["-q", zipname, csvname])
            .status()
            .unwrap()
            .success()
    );
    std::fs::write(
        reference.join(format!("{zipname}.CHECKSUM")),
        hash_file(&reference.join(zipname)).unwrap(),
    )
    .unwrap();
    let output = root.join("output");
    let start = "1970-01-01".parse().unwrap();
    let end = "1970-01-02".parse().unwrap();
    audit(&closed, &reference, &output, start, end, 4).unwrap();
    let report: serde_json::Value =
        serde_json::from_slice(&std::fs::read(output.join("report.json")).unwrap()).unwrap();
    assert_eq!(report["reference_valid_points"], 2);
    assert_eq!(report["matched_receipt_points"], 1);
    assert_eq!(report["unmatched_receipt_points"], 1);
    assert_eq!(
        report["both_certified_by_band"],
        serde_json::json!([0, 0, 0])
    );
    assert_eq!(report["source_parity_accepted"], false);
    assert!(
        audit(&closed, &reference, &output, start, end, 4)
            .unwrap_err()
            .to_string()
            .contains("IMMUTABLE_OUTPUT_EXISTS")
    );
    let mut bytes = std::fs::read(&tape).unwrap();
    bytes[10] ^= 1;
    std::fs::write(&tape, bytes).unwrap();
    let bad = root.join("bad");
    assert!(audit(&closed, &reference, &bad, start, end, 4).is_err());
    assert!(!bad.join("report.json").exists());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn published_archive_builder_accepts_control_only_partitions_and_checks_corruption() {
    use trading_research::wall_candidate_replay::build_depth_candidates;
    let root = std::env::temp_dir().join(format!(
        "wall-archives-{}-{}",
        std::process::id(),
        Utc::now().timestamp_nanos_opt().unwrap()
    ));
    let closed = root.join("closed");
    std::fs::create_dir_all(&closed).unwrap();
    archive_fixture(
        &closed,
        "segment-000099-19700101T000200.000Z-00000000000000000002",
        2,
        &[
            snapshot(1, 1, 119700),
            delta(2, 1, 119900, 99, 101, 98, 2000.),
        ],
    );
    let mut marker = snapshot(3, 1, 120050);
    marker.identity = None;
    marker.kind = MarketRawRecordKindV1::Recovery;
    marker.payload = RawMarketPayload::None;
    marker.source = None;
    archive_fixture(
        &closed,
        "segment-000001-19700101T000200.050Z-00000000000000000002",
        2,
        &[marker],
    );
    let last = archive_fixture(
        &closed,
        "segment-000002-19700101T000201.000Z-00000000000000000003",
        3,
        &[delta(3, 1, 120200, 102, 102, 101, 2000.)],
    );
    let output = root.join("result");
    build_depth_candidates(&closed, &output).unwrap();
    let report: serde_json::Value =
        serde_json::from_slice(&std::fs::read(output.join("report.json")).unwrap()).unwrap();
    assert_eq!(report["partitions"], 3);
    assert_eq!(report["accepted_phases"], 1);
    assert_eq!(report["online_availability_verified"], false);
    let sources: serde_json::Value =
        serde_json::from_slice(&std::fs::read(output.join("sources.json")).unwrap()).unwrap();
    assert!(sources[0]["path"].as_str().unwrap().contains("000099"));
    assert!(sources[1]["path"].as_str().unwrap().contains("000001"));
    // An absent data partition may only be discoverable from a trailing
    // control-only manifest. There need not be another data record.
    let mut marker = snapshot(5, 1, 180100);
    marker.identity = None;
    marker.kind = MarketRawRecordKindV1::Recovery;
    marker.payload = RawMarketPayload::None;
    marker.source = None;
    archive_fixture(
        &closed,
        "segment-000003-19700101T000301.000Z-00000000000000000004",
        4,
        &[marker],
    );
    let tail_gap = root.join("tail_gap");
    let error = build_depth_candidates(&closed, &tail_gap).unwrap_err();
    assert!(error.to_string().contains("ARCHIVE_ENDPOINT_MISMATCH"));
    assert!(!tail_gap.join("report.json").exists());
    let mut broken = std::fs::read(&last).unwrap();
    broken[10] ^= 1;
    std::fs::write(&last, broken).unwrap();
    let bad = root.join("bad");
    assert!(build_depth_candidates(&closed, &bad).is_err());
    assert!(!bad.join("report.json").exists());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn archive_progress_uses_registered_research_trace_identity() {
    let root = std::env::temp_dir().join(format!(
        "wall-trace-{}-{}",
        std::process::id(),
        Utc::now().timestamp_nanos_opt().unwrap()
    ));
    let closed = root.join("closed");
    std::fs::create_dir_all(&closed).unwrap();
    archive_fixture(
        &closed,
        "segment-000001-19700101T000201.000Z-00000000000000000003",
        3,
        &[
            snapshot(1, 1, 119700),
            delta(2, 1, 119900, 99, 101, 98, 2000.),
            delta(3, 1, 120100, 102, 102, 101, 2000.),
        ],
    );
    let logs = root.join("trace");
    let status = std::process::Command::new(env!("CARGO_BIN_EXE_replay_wall_candidates"))
        .args(["--depth-closed"])
        .arg(&closed)
        .arg("--output")
        .arg(root.join("result"))
        .env("TRADING_OBSERVABILITY_DIR", &logs)
        .env("TRADING_OBSERVABILITY_TERMINAL", "0")
        .env("RUST_LOG", "info")
        .status()
        .unwrap();
    assert!(status.success());
    let mut progress = None;
    for file in std::fs::read_dir(&logs).unwrap() {
        let path = file.unwrap().path();
        let contents = if path.extension().and_then(|x| x.to_str()) == Some("gz") {
            let mut contents = String::new();
            std::io::Read::read_to_string(
                &mut flate2::read::GzDecoder::new(std::fs::File::open(path).unwrap()),
                &mut contents,
            )
            .unwrap();
            contents
        } else if path.extension().and_then(|x| x.to_str()) == Some("jsonl") {
            std::fs::read_to_string(path).unwrap()
        } else {
            continue;
        };
        for line in contents.lines() {
            let event: serde_json::Value = serde_json::from_str(line).unwrap();
            if event["event_code"] == "research.wall_v3.archive_replayed" {
                progress = Some(event);
            }
        }
    }
    let event = progress.expect("missing archive progress");
    assert_eq!(event["layer"], "research");
    assert_eq!(
        event["module_version"],
        trading_research::wall_candidate_replay::REPLAY_PROTOCOL
    );
    std::fs::remove_dir_all(root).unwrap();
}
