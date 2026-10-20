use trading_core::{adaptive_depth::AdaptiveDepthV1, range_depth::SnapshotDepthCoverageV1};
use trading_research::adaptive_near_depth::{AdaptivePhase, feature_names, project};
use trading_research::{
    adaptive_near_depth::{ReceivedAdaptiveDepth, project_received},
    live_range_depth::ReceivedRangeDepth,
};

fn phase(t: i64, id: u64, mid: f64, bid: f64) -> AdaptivePhase {
    AdaptivePhase {
        cutoff_ms: t,
        available_by_ms: t,
        source_identity: "source:1".into(),
        continuous: true,
        depth: AdaptiveDepthV1::from_book(
            id,
            t - 2,
            t - 3,
            Some(SnapshotDepthCoverageV1 {
                snapshot_update_id: 1,
                bid_floor_price: 99.91,
                ask_ceiling_price: 100.09,
            }),
            [(mid - 0.001, bid), (mid - 0.04, 2.), (mid - 0.08, 4.)],
            [(mid + 0.001, 3.), (mid + 0.04, 5.), (mid + 0.08, 7.)],
        )
        .unwrap(),
    }
}
fn phases() -> [AdaptivePhase; 3] {
    [
        phase(600000, 2, 100., 1.),
        phase(720000, 3, 100., 2.),
        phase(780000, 4, 100., 3.),
    ]
}

#[test]
fn chooses_common_certified_radius_not_twenty_bps_and_uses_exact_counts() {
    let p = phases();
    let x = project(600000, [&p[0], &p[1], &p[2]]).unwrap();
    assert_eq!(x.len(), feature_names().len());
    assert_eq!(x[0], 8.);
    assert_eq!(x[1], (99.999_f64 + 99.96 * 2. + 99.92 * 4.).ln_1p());
    assert_eq!(x[4], 3_f64.ln_1p());
    assert_eq!(x[16], x[11] - x[6]);
    assert!(x[18] > 0.);
}

#[test]
fn all_phases_are_recomputed_at_one_radius_when_the_midpoint_moves() {
    let mut p = phases();
    p[2] = phase(780000, 4, 100.03, 3.);
    let x = project(600000, [&p[0], &p[1], &p[2]]).unwrap();
    assert_eq!(x[0], 5.);
    assert_eq!(x[1], (99.999_f64 + 99.96 * 2.).ln_1p());
    assert_eq!(x[4], 2_f64.ln_1p());
}

#[test]
fn timing_is_quality_only_and_outer_depth_is_not_a_predictor() {
    let mut p = phases();
    let x = project(600000, [&p[0], &p[1], &p[2]]).unwrap();
    for o in &mut p {
        o.depth.exchange_event_at_ms -= 100;
        for band in &mut o.depth.bands {
            if band.radius_bps > 8. {
                band.bid.notional_usdt *= 2.;
            }
        }
    }
    assert_eq!(x, project(600000, [&p[0], &p[1], &p[2]]).unwrap());
    assert!(feature_names().iter().all(|n| !n.contains("age")));
}

#[test]
fn gaps_corrupt_masks_and_missing_coverage_do_not_become_zero_pressure() {
    for case in 0..7 {
        let mut p = phases();
        match case {
            0 => p[2].continuous = false,
            1 => p[2].depth.snapshot_coverage = None,
            2 => p[2].available_by_ms = 780001,
            3 => p[2].source_identity = "new".into(),
            4 => p[2].depth.exchange_event_at_ms -= 3000,
            5 => p[2].depth.bands[10].bid.coverage_complete = true,
            _ => p[2].depth.bands[7].bid.notional_usdt = -1.,
        }
        assert!(
            project(600000, [&p[0], &p[1], &p[2]]).is_err(),
            "case {case}"
        );
    }
}

fn receipt(p: &AdaptivePhase) -> ReceivedAdaptiveDepth {
    ReceivedAdaptiveDepth {
        depth: Some(p.depth.clone()),
        receipt: ReceivedRangeDepth {
            received_at_ms: p.available_by_ms,
            generated_at_ms: p.available_by_ms - 1,
            source_schema: "liquidity_api_snapshot.v2".into(),
            symbol: "BTCUSDT".into(),
            source_run_id: Some("producer".into()),
            run_id: "engine".into(),
            config_hash: "config".into(),
            depth_sequence_continuous: true,
            depth_age_ms: Some(3),
            depth: None,
        },
    }
}

#[test]
fn live_and_replay_share_projection_and_intermediate_gaps_are_barriers() {
    let p = phases();
    let mut live = p.iter().map(receipt).collect::<Vec<_>>();
    assert_eq!(
        project(600000, [&p[0], &p[1], &p[2]]).unwrap(),
        project_received(&live, 600000, "BTCUSDT").unwrap()
    );
    let mut gap = receipt(&phase(660000, 2, 100., 1.));
    gap.receipt.depth_sequence_continuous = false;
    live.insert(1, gap);
    assert!(project_received(&live, 600000, "BTCUSDT").is_err());
}

#[test]
fn no_common_certified_band_or_empty_inner_book_is_unavailable() {
    let mut p = phases();
    for o in &mut p {
        let c = o.depth.snapshot_coverage.as_mut().unwrap();
        c.bid_floor_price = 99.99999;
        c.ask_ceiling_price = 100.00001;
        for b in &mut o.depth.bands {
            b.bid.coverage_complete = false;
            b.ask.coverage_complete = false;
        }
    }
    assert!(
        project(600000, [&p[0], &p[1], &p[2]])
            .unwrap_err()
            .to_string()
            .contains("NO_COMMON_RADIUS")
    );
}

#[test]
fn continuous_common_radius_is_exact_and_does_not_read_legacy_bands() {
    use trading_research::adaptive_near_depth::project_continuous;
    let mut p = phases();
    p[2] = phase(780000, 4, 100.03, 3.);
    let radius = (100.09_f64 - 100.03) / 100.03 * 10000.;
    for o in &mut p {
        o.depth.bands.clear();
    }
    let x = project_continuous(600000, [&p[0], &p[1], &p[2]]).unwrap();
    assert_eq!(x.len(), 19);
    assert_eq!(x[0], radius);
    assert!(x[0] > 5. && x[0] < 8.);
    assert_eq!(x[1], (99.999_f64 + 99.96 * 2.).ln_1p());
    assert_eq!(x[4], 2_f64.ln_1p());
    assert_eq!(x[14], 2_f64.ln_1p());
    assert_eq!(x[16], x[11] - x[6]);
}

#[test]
fn continuous_live_replay_match_and_missing_or_bad_evidence_fails_closed() {
    use trading_research::adaptive_near_depth::{project_continuous, project_received_continuous};
    let p = phases();
    let live = p.iter().map(receipt).collect::<Vec<_>>();
    assert_eq!(
        project_continuous(600000, [&p[0], &p[1], &p[2]]).unwrap(),
        project_received_continuous(&live, 600000, "BTCUSDT").unwrap()
    );
    for case in 0..8 {
        let mut p = phases();
        match case {
            0 => p[1].depth.continuous = None,
            1 => p[1].depth.continuous.as_mut().unwrap().max_radius_bps += 1.,
            2 => p[1].depth.continuous.as_mut().unwrap().bids[0][1] = -1.,
            3 => p[1].depth.quality_epoch += 1,
            4 => p[1].available_by_ms += 1,
            5 => p[1].continuous = false,
            6 => p[1].depth.exchange_event_at_ms -= 3000,
            _ => p[1].source_identity = "new".into(),
        }
        assert!(
            project_continuous(600000, [&p[0], &p[1], &p[2]]).is_err(),
            "case {case}"
        );
    }
    let mut live = live;
    let mut gap = receipt(&phase(660000, 2, 100., 1.));
    gap.depth = None;
    live.insert(1, gap);
    assert!(project_received_continuous(&live, 600000, "BTCUSDT").is_err());
}

#[test]
fn non_cut_payload_unavailability_is_not_a_market_gap_but_real_gaps_remain_barriers() {
    use trading_research::adaptive_near_depth::project_received_continuous;
    let p = phases();
    let clean = p.iter().map(receipt).collect::<Vec<_>>();
    let expected = project_received_continuous(&clean, 600000, "BTCUSDT").unwrap();
    let mut intermediate = receipt(&phase(660000, 2, 100., 1.));
    intermediate.depth.as_mut().unwrap().continuous = None;
    let mut history = clean.clone();
    history.insert(1, intermediate.clone());
    assert_eq!(
        project_received_continuous(&history, 600000, "BTCUSDT").unwrap(),
        expected
    );
    for case in 0..6 {
        let mut bad = intermediate.clone();
        match case {
            0 => bad.depth = None,
            1 => bad.depth.as_mut().unwrap().exchange_event_at_ms -= 3000,
            2 => bad.depth.as_mut().unwrap().quality_epoch += 1,
            3 => bad.receipt.source_run_id = Some("changed".into()),
            4 => {
                bad.depth
                    .as_mut()
                    .unwrap()
                    .snapshot_coverage
                    .as_mut()
                    .unwrap()
                    .bid_floor_price = 99.9
            }
            _ => bad.receipt.depth_sequence_continuous = false,
        }
        history[1] = bad;
        assert!(
            project_received_continuous(&history, 600000, "BTCUSDT").is_err(),
            "case {case}"
        );
    }
    for i in 0..3 {
        let mut bad = clean.clone();
        bad[i].depth.as_mut().unwrap().continuous = None;
        assert!(project_received_continuous(&bad, 600000, "BTCUSDT").is_err());
    }
}
