use trading_core::{
    adaptive_depth::{AdaptiveDepthV1, RADII_BPS},
    range_depth::SnapshotDepthCoverageV1,
};

#[test]
fn adaptive_bands_use_actual_prices_and_keep_snapshot_certification() {
    let d = AdaptiveDepthV1::from_book(
        11,
        1001,
        1000,
        Some(SnapshotDepthCoverageV1 {
            snapshot_update_id: 10,
            bid_floor_price: 99.91,
            ask_ceiling_price: 100.09,
        }),
        [(99.999, 1.), (99.96, 2.), (99.92, 4.), (98., 100.)],
        [(100.001, 3.), (100.04, 5.), (100.08, 7.), (102., 100.)],
    )
    .unwrap();
    assert_eq!(
        d.bands.iter().map(|b| b.radius_bps).collect::<Vec<_>>(),
        RADII_BPS
    );
    let at = |r| d.bands.iter().find(|b| b.radius_bps == r).unwrap();
    assert_eq!(at(5.).bid.level_count, 2);
    assert_eq!(at(5.).bid.notional_usdt, 99.999 + 99.96 * 2.);
    assert!(at(8.).bid.coverage_complete && at(8.).ask.coverage_complete);
    assert!(!at(10.).bid.coverage_complete);
    assert!(!at(20.).ask.coverage_complete);
}

#[test]
fn facts_preserve_clock_disagreement_but_bad_books_are_rejected() {
    assert!(AdaptiveDepthV1::from_book(1, 10, 20, None, [(99., 1.)], [(101., 1.)]).is_some());
    assert!(AdaptiveDepthV1::from_book(1, 10, 9, None, [(99., -1.)], [(101., 1.)]).is_none());
    assert!(
        AdaptiveDepthV1::from_book(1, 10, 9, None, [(99., 1.), (99.5, 1.)], [(101., 1.)]).is_none()
    );
    assert!(AdaptiveDepthV1::from_book(1, -1, 9, None, [(99., 1.)], [(101., 1.)]).is_none());
}
