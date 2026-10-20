use trading_core::range_depth::{ObservableDepthV1, RangeDepthV1, SnapshotDepthCoverageV1};
use trading_research::{
    live_range_depth::ReceivedRangeDepth,
    near_depth::{NearDepthPhase, feature_names, project, project_received},
    observable_depth::ObservablePhase,
};

fn evidence(t: i64, id: u64, bid: f64) -> (ObservablePhase, ReceivedRangeDepth) {
    let c = Some(SnapshotDepthCoverageV1 {
        snapshot_update_id: 1,
        bid_floor_price: 99.9,
        ask_ceiling_price: 100.1,
    });
    let bids = [(99.99, bid), (99.9, 2.), (98., 4.)];
    let asks = [(100.01, 1.), (100.1, 2.), (102., 4.)];
    (
        ObservablePhase {
            cutoff_ms: t,
            available_by_ms: t,
            source_identity: "replay:producer".into(),
            generation: 1,
            snapshot_sequence: 1,
            snapshot_at_ms: 500000,
            bridge_at_ms: 500100,
            continuous: true,
            depth: ObservableDepthV1::from_book(id, t - 2, t - 3, c, bids, asks).unwrap(),
        },
        ReceivedRangeDepth {
            received_at_ms: t,
            generated_at_ms: t - 1,
            source_schema: "liquidity_api_snapshot.v2".into(),
            symbol: "BTCUSDT".into(),
            source_run_id: Some("producer".into()),
            run_id: "engine".into(),
            config_hash: "config".into(),
            depth_sequence_continuous: true,
            depth_age_ms: Some(3),
            depth: Some(RangeDepthV1::from_book(id, t - 2, t - 3, c, bids, asks).unwrap()),
        },
    )
}

fn rows() -> (Vec<ObservablePhase>, Vec<ReceivedRangeDepth>) {
    [600000, 720000, 780000]
        .into_iter()
        .enumerate()
        .map(|(i, t)| evidence(t, i as u64 + 2, i as f64 + 1.))
        .unzip()
}

#[test]
fn partial_twenty_bps_is_explicit_and_replay_matches_live_projection() {
    let (replay, live) = rows();
    let phases = replay
        .iter()
        .map(NearDepthPhase::from_replay)
        .collect::<anyhow::Result<Vec<_>>>()
        .unwrap();
    let expected = project(600000, [&phases[0], &phases[1], &phases[2]]).unwrap();
    assert_eq!(
        expected,
        project_received(&live, 600000, "BTCUSDT").unwrap()
    );
    let names = feature_names();
    assert_eq!(names.len(), 24);
    assert!(
        names
            .iter()
            .all(|n| !n.contains("100bps") && !n.contains("200bps") && !n.contains("age"))
    );
    assert_eq!(
        expected[names
            .iter()
            .position(|n| n == "m3_bid_complete_20bps")
            .unwrap()],
        0.
    );
    assert!(expected[23] > 0.);
}

#[test]
fn outer_depth_and_healthy_timing_changes_do_not_change_near_features() {
    let (_, mut live) = rows();
    let expected = project_received(&live, 600000, "BTCUSDT").unwrap();
    for o in &mut live {
        let d = o.depth.as_mut().unwrap();
        d.bands[2].bid.notional_usdt *= 100.;
        d.bands[1].ask.notional_usdt *= 100.;
        d.exchange_event_at_ms -= 100;
        o.depth_age_ms = Some(103);
    }
    assert_eq!(
        expected,
        project_received(&live, 600000, "BTCUSDT").unwrap()
    );
}

#[test]
fn missing_stale_corrupt_or_changed_source_never_becomes_zero_depth() {
    for case in 0..12 {
        let (_, mut live) = rows();
        match case {
            0 => live[2].depth = None,
            1 => live[2].depth_sequence_continuous = false,
            2 => live[2].source_run_id = Some("other".into()),
            3 => live[2].depth.as_mut().unwrap().exchange_event_at_ms -= 3000,
            4 => live[2].depth.as_mut().unwrap().exchange_event_at_ms = 780001,
            5 => {
                live[2].depth.as_mut().unwrap().bands[0]
                    .bid
                    .coverage_complete = true
            }
            6 => live[2].depth.as_mut().unwrap().bands[0].bid.notional_usdt = -1.,
            7 => live[2].source_run_id = None,
            8 => {
                live[2]
                    .depth
                    .as_mut()
                    .unwrap()
                    .snapshot_coverage
                    .as_mut()
                    .unwrap()
                    .snapshot_update_id = 2
            }
            9 => live[2].received_at_ms = 780001,
            10 => live[2].depth_age_ms = None,
            _ => live[2].depth.as_mut().unwrap().bands[0].radius_bps = 10,
        }
        assert!(
            project_received(&live, 600000, "BTCUSDT").is_err(),
            "case {case}"
        );
    }
}

#[test]
fn an_intervening_gap_cannot_be_hidden_by_three_good_phase_snapshots() {
    let (_, mut live) = rows();
    let mut gap = evidence(660000, 2, 1.).1;
    gap.depth_sequence_continuous = false;
    live.insert(1, gap);
    assert!(project_received(&live, 600000, "BTCUSDT").is_err());
}

#[test]
fn a_new_snapshot_between_phases_does_not_fabricate_depth_change() {
    let (_, mut live) = rows();
    let mut changed = evidence(660000, 2, 1.).1;
    changed
        .depth
        .as_mut()
        .unwrap()
        .snapshot_coverage
        .as_mut()
        .unwrap()
        .snapshot_update_id = 2;
    live.insert(1, changed);
    assert!(project_received(&live, 600000, "BTCUSDT").is_err());
}
