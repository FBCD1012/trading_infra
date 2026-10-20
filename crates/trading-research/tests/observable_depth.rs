use trading_core::range_depth::{ObservableDepthV1, SnapshotDepthCoverageV1};
use trading_research::observable_depth::{ObservablePhase, feature_names, project};

fn phase(t: i64, id: u64) -> ObservablePhase {
    ObservablePhase {
        cutoff_ms: t,
        available_by_ms: t - 1,
        source_identity: "fixture".into(),
        generation: 1,
        snapshot_sequence: 1,
        snapshot_at_ms: 500000,
        bridge_at_ms: 500100,
        continuous: true,
        depth: ObservableDepthV1::from_book(
            id,
            t - 2,
            t - 3,
            Some(SnapshotDepthCoverageV1 {
                snapshot_update_id: 1,
                bid_floor_price: 99.85,
                ask_ceiling_price: 100.15,
            }),
            [(99.99, 3.), (99.9, 2.), (98., 4.)],
            [(100.01, 1.), (100.1, 2.), (102., 4.)],
        )
        .unwrap(),
    }
}
#[test]
fn partial_is_eligible_but_explicit_and_feature_order_stable() {
    let p = [phase(600000, 2), phase(720000, 3), phase(780000, 4)];
    let x = project(600000, [&p[0], &p[1], &p[2]]).unwrap();
    assert_eq!(x.len(), feature_names().len());
    let value = |name: &str| x[feature_names().iter().position(|n| n == name).unwrap()];
    assert_eq!(value("m3_bid_complete_10bps"), 1.);
    assert_eq!(value("m3_bid_complete_200bps"), 0.);
    assert!(value("m3_log_observed_total_200bps") > 0.);
    assert!(x.iter().all(|x| x.is_finite()));
}
#[test]
fn causal_quality_failures_never_become_zero_pressure() {
    for case in 0..7 {
        let mut p = [phase(600000, 2), phase(720000, 3), phase(780000, 4)];
        match case {
            0 => p[2].available_by_ms = 780001,
            1 => p[2].depth.exchange_event_at_ms = 777000,
            2 => p[2].continuous = false,
            3 => p[2].generation = 2,
            4 => p[2].snapshot_sequence = 2,
            5 => p[2].bridge_at_ms = 780001,
            _ => p[2].depth.bands[3].bid.coverage_complete = true,
        }
        assert!(
            project(600000, [&p[0], &p[1], &p[2]]).is_err(),
            "case {case}"
        );
    }
}
