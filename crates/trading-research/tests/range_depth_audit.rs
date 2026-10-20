use trading_infra::orderbook::{DepthSnapshot, OrderBookLevel};
use trading_research::range_depth_audit::snapshot_footprint;

fn snapshot(floor: f64, ceiling: f64) -> DepthSnapshot {
    DepthSnapshot {
        last_update_id: 42,
        bids: vec![
            OrderBookLevel {
                price: 99.9,
                quantity: 1.0,
            },
            OrderBookLevel {
                price: floor,
                quantity: 2.0,
            },
        ],
        asks: vec![
            OrderBookLevel {
                price: 100.1,
                quantity: 1.0,
            },
            OrderBookLevel {
                price: ceiling,
                quantity: 2.0,
            },
        ],
    }
}

#[test]
fn snapshot_coverage_uses_price_distance_not_level_count() {
    let f = snapshot_footprint(snapshot(98.0, 102.0)).unwrap();
    assert_eq!(f.mid_price, 100.0);
    assert_eq!(f.bid_levels, 2);
    assert_eq!(f.both_complete, [true, true, true]);
    assert!((f.max_joint_radius_bps - 200.0).abs() < 1e-10);
}

#[test]
fn asymmetric_snapshot_never_calls_one_complete_side_a_complete_band() {
    let f = snapshot_footprint(snapshot(99.5, 104.0)).unwrap();
    assert_eq!(f.bid_complete, [true, false, false]);
    assert_eq!(f.ask_complete, [true, true, true]);
    assert_eq!(f.both_complete, [true, false, false]);
}

#[test]
fn narrow_certificate_cannot_be_fixed_by_moving_the_midpoint() {
    let f = snapshot_footprint(snapshot(99.8, 100.2)).unwrap();
    assert!((f.max_joint_radius_bps - 20.0).abs() < 1e-10);
    assert_eq!(f.both_complete, [true, false, false]);
    // Both bands fit only if floor/(1-r) <= ceiling/(1+r).
    assert!(f.bid_floor_price / 0.99 > f.ask_ceiling_price / 1.01);
}

#[test]
fn malformed_snapshot_is_not_counted_as_partial_valid_depth() {
    let mut empty = snapshot(98.0, 102.0);
    empty.bids.clear();
    let mut unordered = snapshot(98.0, 102.0);
    unordered.bids.reverse();
    let mut zero = snapshot(98.0, 102.0);
    zero.asks[1].quantity = 0.0;
    let mut crossed = snapshot(98.0, 102.0);
    crossed.asks[0].price = 99.0;
    for s in [empty, unordered, zero, crossed] {
        assert!(snapshot_footprint(s).is_err());
    }
}

#[test]
fn bounded_audit_ignores_unselected_old_manifest_but_rejects_selected_corruption() {
    use std::fs;
    use trading_research::range_depth_audit::audit_closed_snapshots;
    let root = std::env::temp_dir().join(format!(
        "range-depth-audit-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let input = root.join("closed");
    let output = root.join("audit");
    fs::create_dir_all(&input).unwrap();
    // This old record is not selected and must not stop a bounded recent audit.
    fs::write(
        input.join("segment-000001-20261001T000000.000Z-00000000000000000001.manifest.json"),
        b"obsolete broken metadata",
    )
    .unwrap();
    let stem = "segment-000002-20261002T000000.000Z-00000000000000000002";
    let manifest = serde_json::json!({
        "schema_version":"market_tape_segment_manifest.v1", "feed":"depth","symbol":"BTCUSDT",
        "raw_bytes":0,"raw_sha256":"incorrect","gzip_bytes":0,"gzip_sha256":"incorrect",
        "closed_at":"2026-10-02T00:00:00Z","last_sequence":2,"last_generation":1,
        "last_data_generation":1,"last_received_at_ms":1790899200000i64,"segment_epoch":2
    });
    fs::write(
        input.join(format!("{stem}.manifest.json")),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    fs::write(
        input.join(format!("{stem}.market-tape-v1.gz")),
        b"corrupted selected input",
    )
    .unwrap();
    let error = audit_closed_snapshots(&input, &output, 1).unwrap_err();
    assert!(
        output.join("protocol.json").exists(),
        "selection was blocked by unselected old metadata: {error:#}"
    );
    assert!(format!("{error:#}").contains("checksum"));
    assert!(!output.join("report.json").exists());
    let protocol: serde_json::Value =
        serde_json::from_slice(&fs::read(output.join("protocol.json")).unwrap()).unwrap();
    assert_eq!(protocol["sources"].as_array().unwrap().len(), 1);
    assert_eq!(protocol["selected_from_segments"], 2);
    assert!(
        audit_closed_snapshots(&input, &output, 1)
            .unwrap_err()
            .to_string()
            .contains("IMMUTABLE_OUTPUT_EXISTS")
    );
}
