use trading_core::{adaptive_depth::AdaptiveDepthV1, range_depth::SnapshotDepthCoverageV1};

fn book(radius: f64) -> AdaptiveDepthV1 {
    AdaptiveDepthV1::from_book(
        2,
        1000,
        999,
        Some(SnapshotDepthCoverageV1 {
            snapshot_update_id: 1,
            bid_floor_price: 100. - radius / 100.,
            ask_ceiling_price: 100. + radius / 100.,
        }),
        [
            (99.99999, 1.),
            (99.96, 2.),
            (99.9257, 3.),
            (99.8, 4.),
            (99.74, 5.),
        ],
        [
            (100.00001, 6.),
            (100.04, 7.),
            (100.0743, 8.),
            (100.2, 9.),
            (100.26, 10.),
        ],
    )
    .unwrap()
}

#[test]
fn continuous_evidence_is_not_bucketed_and_sums_real_price_levels() {
    let d = book(7.43);
    let c = d
        .continuous
        .as_ref()
        .expect("exact price evidence must be published");
    let r = c.max_radius_bps;
    assert!((r - 7.43).abs() < 1e-10);
    let band = c
        .at_radius(d.reference_mid_price, d.snapshot_coverage.unwrap(), r)
        .unwrap();
    assert_eq!(band.bid.level_count, 3);
    assert_eq!(band.bid.notional_usdt, 99.99999 + 99.96 * 2. + 99.9257 * 3.);
    assert_eq!(band.ask.level_count, 3);
    let narrow = c
        .at_radius(d.reference_mid_price, d.snapshot_coverage.unwrap(), 4.1)
        .unwrap();
    assert_eq!(narrow.bid.level_count, 2);
    assert!(
        c.at_radius(d.reference_mid_price, d.snapshot_coverage.unwrap(), 8.)
            .is_none()
    );
}

#[test]
fn continuous_radius_has_neither_twenty_bps_ceiling_nor_point_one_floor() {
    for radius in [0.03, 26.] {
        let d = book(radius);
        let c = d.continuous.as_ref().unwrap();
        assert!((c.max_radius_bps - radius).abs() < 1e-10);
        assert!(
            c.at_radius(
                d.reference_mid_price,
                d.snapshot_coverage.unwrap(),
                c.max_radius_bps
            )
            .is_some()
        );
    }
}

#[test]
fn old_envelope_is_readable_but_never_fabricates_exact_evidence() {
    let d = book(7.43);
    let mut json = serde_json::to_value(&d).unwrap();
    json.as_object_mut().unwrap().remove("continuous");
    let old: AdaptiveDepthV1 = serde_json::from_value(json).unwrap();
    assert_eq!(old.bands, d.bands);
    assert!(old.continuous.is_none());
    let no_certificate =
        AdaptiveDepthV1::from_book(2, 1000, 999, None, [(99., 1.)], [(101., 1.)]).unwrap();
    assert!(no_certificate.continuous.is_none());
}

#[test]
fn exact_evidence_rejects_malformed_levels_and_outside_midpoint_has_zero_radius() {
    let d = book(7.43);
    for case in 0..5 {
        let mut c = d.continuous.clone().unwrap();
        match case {
            0 => c.bids[0][1] = f64::NAN,
            1 => c.bids.swap(0, 1),
            2 => c.asks[0][0] = 99.,
            3 => c.max_radius_bps = 20.,
            _ => c.bids.push([99., 1.]),
        }
        assert!(
            c.at_radius(100., d.snapshot_coverage.unwrap(), 4.)
                .is_none()
        );
    }
    let c = SnapshotDepthCoverageV1 {
        snapshot_update_id: 1,
        bid_floor_price: 100.1,
        ask_ceiling_price: 100.2,
    };
    let d =
        AdaptiveDepthV1::from_book(2, 1000, 999, Some(c), [(99.99, 1.)], [(100.01, 1.)]).unwrap();
    assert_eq!(d.continuous.as_ref().unwrap().max_radius_bps, 0.);
    assert!(d.continuous.unwrap().at_radius(100., c, 0.001).is_none());
}

#[test]
fn exceeding_resource_budget_does_not_truncate_or_shrink_the_radius() {
    use trading_core::continuous_depth::MAX_LEVELS_PER_SIDE;
    let c = SnapshotDepthCoverageV1 {
        snapshot_update_id: 1,
        bid_floor_price: 98.,
        ask_ceiling_price: 102.,
    };
    for count in [MAX_LEVELS_PER_SIDE, MAX_LEVELS_PER_SIDE + 1] {
        let d = AdaptiveDepthV1::from_book(
            2,
            1000,
            999,
            Some(c),
            (0..count).map(|i| (99.9999 - i as f64 * 0.0001, 1.)),
            [(100.0001, 1.)],
        )
        .unwrap();
        assert_eq!(d.continuous.is_some(), count == MAX_LEVELS_PER_SIDE);
        assert_eq!(d.bands.len(), 11, "legacy data remains available");
    }
}
