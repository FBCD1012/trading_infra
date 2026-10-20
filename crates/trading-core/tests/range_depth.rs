use trading_core::range_depth::{RangeDepthV1, SnapshotDepthCoverageV1};

#[test]
fn observable_contract_separates_complete_near_range_from_partial_outer_ranges() {
    use trading_core::range_depth::ObservableDepthV1;
    let d = ObservableDepthV1::from_book(
        11,
        1000,
        990,
        Some(SnapshotDepthCoverageV1 {
            snapshot_update_id: 10,
            bid_floor_price: 99.85,
            ask_ceiling_price: 100.15,
        }),
        [(99.99, 1.), (99.9, 2.), (98., 4.)],
        [(100.01, 1.), (100.1, 2.), (102., 4.)],
    )
    .unwrap();
    assert_eq!(d.schema_version, "observable_depth.v1");
    assert_eq!(d.bands.map(|b| b.radius_bps), [10, 20, 100, 200]);
    assert_eq!(
        d.bands.map(|b| b.bid.coverage_complete),
        [true, false, false, false]
    );
    assert_eq!(
        d.bands.map(|b| b.ask.coverage_complete),
        [true, false, false, false]
    );
    assert_eq!(d.bands[0].bid.quantity, 3.);
    assert_eq!(d.bands[3].bid.quantity, 7.);
}

fn coverage() -> SnapshotDepthCoverageV1 {
    SnapshotDepthCoverageV1 {
        snapshot_update_id: 10,
        bid_floor_price: 98.0,
        ask_ceiling_price: 102.0,
    }
}

fn sample(c: Option<SnapshotDepthCoverageV1>) -> RangeDepthV1 {
    RangeDepthV1::from_book(
        11,
        1_000,
        990,
        c,
        [(99.99, 1.0), (99.8, 2.0), (99.0, 3.0), (98.0, 4.0)],
        [(100.01, 1.0), (100.2, 2.0), (101.0, 3.0), (102.0, 4.0)],
    )
    .unwrap()
}

#[test]
fn inclusive_cumulative_midpoint_bands_have_exact_quantity_and_notional() {
    let d = sample(Some(coverage()));
    assert_eq!(d.reference_mid_price, 100.0);
    assert_eq!(d.bands.map(|b| b.radius_bps), [20, 100, 200]);
    assert_eq!(d.bands.map(|b| b.bid.quantity), [3.0, 6.0, 10.0]);
    assert_eq!(d.bands.map(|b| b.ask.quantity), [3.0, 6.0, 10.0]);
    assert!((d.bands[2].bid.notional_usdt - 988.59).abs() < 1e-9);
    assert!(
        d.bands
            .iter()
            .all(|b| b.bid.coverage_complete && b.ask.coverage_complete)
    );
}

#[test]
fn observed_far_levels_do_not_certify_missing_intermediate_depth() {
    let mut c = coverage();
    c.bid_floor_price = 99.5;
    let d = sample(Some(c));
    assert!(d.bands[0].bid.coverage_complete);
    assert!(!d.bands[1].bid.coverage_complete);
    assert!(!d.bands[2].bid.coverage_complete);
    assert!(d.bands[2].ask.coverage_complete);
    assert_eq!(d.bands[2].bid.quantity, 10.0); // partial factual sum, not a model-ready total
    assert!(
        sample(None)
            .bands
            .iter()
            .all(|b| !b.bid.coverage_complete && !b.ask.coverage_complete)
    );
}

#[test]
fn boundaries_follow_current_mid_but_certificate_does_not_move() {
    let d = RangeDepthV1::from_book(
        11,
        1_000,
        990,
        Some(coverage()),
        [(100.99, 1.0), (98.0, 2.0)],
        [(101.01, 1.0), (102.0, 2.0)],
    )
    .unwrap();
    assert!(d.bands[2].bid.coverage_complete);
    assert!(!d.bands[1].ask.coverage_complete);
}

#[test]
fn invalid_books_clocks_certificates_and_numeric_overflow_are_rejected() {
    for (bids, asks) in [
        (vec![], vec![(101.0, 1.0)]),
        (vec![(102.0, 1.0)], vec![(101.0, 1.0)]),
        (vec![(99.0, f64::NAN)], vec![(101.0, 1.0)]),
        (vec![(99.0, -1.0)], vec![(101.0, 1.0)]),
        (vec![(99.0, f64::MAX)], vec![(101.0, 1.0)]),
        (vec![(99.0, 1.0), (99.0, 2.0)], vec![(101.0, 1.0)]),
    ] {
        assert!(RangeDepthV1::from_book(11, 1_000, 990, Some(coverage()), bids, asks).is_none());
    }
    assert!(
        RangeDepthV1::from_book(
            9,
            1_000,
            990,
            Some(coverage()),
            [(99.0, 1.0)],
            [(101.0, 1.0)]
        )
        .is_none()
    );
    assert!(
        RangeDepthV1::from_book(11, -1, 990, Some(coverage()), [(99.0, 1.0)], [(101.0, 1.0)])
            .is_none()
    );
}

#[test]
fn range_depth_preserves_ahead_exchange_clock_as_factual_evidence() {
    // Natural M2/M3 clock pairs from the 2026-10-06 00:20 prediction.
    for (received, exchange) in [
        (1791216719852, 1791216719862),
        (1791216779823, 1791216779840),
    ] {
        let depth = RangeDepthV1::from_book(
            11,
            received,
            exchange,
            Some(coverage()),
            [(99.99, 1.0), (98.0, 4.0)],
            [(100.01, 1.0), (102.0, 4.0)],
        )
        .expect("cross-machine clock disagreement must not erase received depth facts");
        assert_eq!(depth.received_at_ms, received);
        assert_eq!(depth.exchange_event_at_ms, exchange);
        assert_eq!(depth.bands[2].bid.quantity, 5.0);
        assert_eq!(depth.snapshot_coverage, Some(coverage()));
    }
}
