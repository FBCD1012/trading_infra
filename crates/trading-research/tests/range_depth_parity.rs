use trading_core::range_depth::RangeDepthV1;
use trading_research::{
    range_depth_parity::{compare_point, parse_reference},
    wall_candidate_replay::ReplayedRangeEvidence,
};

fn csv() -> String {
    let mut text = "timestamp,percentage,depth,notional\n".to_string();
    for (b, q, n) in [
        (-0.2, 2., 1999.8),
        (-1., 2., 1999.8),
        (-2., 2., 1999.8),
        (0.2, 3., 3000.3),
        (1., 3., 3000.3),
        (2., 3., 3000.3),
    ] {
        text.push_str(&format!("2026-09-30 12:00:00,{b},{q},{n}\n"));
    }
    text
}

#[test]
fn comparison_preserves_partial_coverage_even_with_zero_numeric_error() {
    let (points, rejected) = parse_reference(&csv()).unwrap();
    assert!(rejected.is_empty());
    let t = points[0].notional.time_ms;
    let local = ReplayedRangeEvidence {
        adaptive: None,
        cutoff_ms: t,
        prerequisite_receipt_bound_ms: t - 1,
        tape_metadata_at_ms: t - 1,
        ingress_sequence: 2,
        connection_generation: 1,
        snapshot_ingress_sequence: 1,
        recovery: None,
        observable: None,
        bid_observed_extent_bps: 1.,
        ask_observed_extent_bps: 1.,
        depth: RangeDepthV1::from_book(101, t - 1, t - 2, None, [(999.9, 2.)], [(1000.1, 3.)])
            .unwrap(),
    };
    let differences = compare_point(&local, &points[0]).unwrap();
    assert_eq!(differences.len(), 3);
    for d in differences {
        assert!(!d.both_certified);
        assert!(d.bid_notional_relative_error.unwrap().abs() < 1e-12);
        assert!(d.ask_quantity_relative_error.unwrap().abs() < 1e-12);
        assert!(d.imbalance_error.unwrap().abs() < 1e-12);
    }
    let mut wrong = local;
    wrong.cutoff_ms += 1;
    assert!(compare_point(&wrong, &points[0]).is_err());
}

#[test]
fn quantity_conflict_or_missing_exact_band_invalidates_reference_snapshot() {
    let conflicting = format!("{}2026-09-30 12:00:00,-0.2,9,1999.8\n", csv());
    let (p, bad) = parse_reference(&conflicting).unwrap();
    assert!(p.is_empty());
    assert_eq!(bad.len(), 1);
    let (p, bad) = parse_reference(&csv().replace(",-0.2,", ",-0.20001,")).unwrap();
    assert!(p.is_empty());
    assert_eq!(bad.len(), 1);
}

#[test]
fn zero_reference_side_is_undefined_relative_error_not_zero_error() {
    let text = csv().replace(",-0.2,2,1999.8", ",-0.2,0,0");
    let (points, _) = parse_reference(&text).unwrap();
    assert_eq!(points[0].bid_quantity[0], 0.);
    let t = points[0].notional.time_ms;
    let local = ReplayedRangeEvidence {
        adaptive: None,
        cutoff_ms: t,
        prerequisite_receipt_bound_ms: t - 1,
        tape_metadata_at_ms: t - 1,
        ingress_sequence: 2,
        connection_generation: 1,
        snapshot_ingress_sequence: 1,
        recovery: None,
        observable: None,
        bid_observed_extent_bps: 1.,
        ask_observed_extent_bps: 1.,
        depth: RangeDepthV1::from_book(101, t - 1, t - 2, None, [(999.9, 2.)], [(1000.1, 3.)])
            .unwrap(),
    };
    let c = compare_point(&local, &points[0]).unwrap();
    assert!(c[0].bid_notional_relative_error.is_none());
    assert!(c[0].bid_quantity_relative_error.is_none());
}

#[test]
fn empty_observed_narrow_band_is_retained_instead_of_aborting_entire_audit() {
    let (points, _) = parse_reference(&csv()).unwrap();
    let t = points[0].notional.time_ms;
    let local = ReplayedRangeEvidence {
        adaptive: None,
        cutoff_ms: t,
        prerequisite_receipt_bound_ms: t - 1,
        tape_metadata_at_ms: t - 1,
        ingress_sequence: 2,
        connection_generation: 1,
        snapshot_ingress_sequence: 1,
        recovery: None,
        observable: None,
        bid_observed_extent_bps: 100.,
        ask_observed_extent_bps: 100.,
        depth: RangeDepthV1::from_book(101, t - 1, t - 2, None, [(990., 2.)], [(1010., 3.)])
            .unwrap(),
    };
    let comparisons = compare_point(&local, &points[0]).unwrap();
    assert_eq!(comparisons[0].bid_notional_relative_error, Some(-1.));
    assert_eq!(comparisons[0].ask_notional_relative_error, Some(-1.));
    assert!(comparisons[0].imbalance_error.is_none());
}
