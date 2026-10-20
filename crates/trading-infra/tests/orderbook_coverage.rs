use chrono::Utc;
use trading_infra::orderbook::{DepthSnapshot, DepthUpdate, OrderBook, OrderBookLevel};

fn level(price: f64, quantity: f64) -> OrderBookLevel {
    OrderBookLevel { price, quantity }
}
fn book() -> OrderBook {
    OrderBook::from_snapshot(DepthSnapshot {
        last_update_id: 10,
        bids: vec![level(99.99, 1.0), level(99.5, 1.0)],
        asks: vec![level(100.01, 1.0), level(100.5, 1.0)],
    })
}
fn update(previous: u64) -> DepthUpdate {
    DepthUpdate {
        event_time: 1_000,
        transaction_time: Some(999),
        local_received_at: Utc::now(),
        first_update_id: previous + 1,
        final_update_id: previous + 1,
        previous_final_update_id: Some(previous),
        bids: vec![level(98.0, 10.0), level(99.5, 0.0)],
        asks: vec![level(102.0, 10.0)],
    }
}

#[test]
fn continuous_delta_preserves_snapshot_bounds_not_observed_extent() {
    let mut b = book();
    let c = b.snapshot_depth_coverage().unwrap();
    assert_eq!(c.snapshot_update_id, 10);
    assert_eq!(c.bid_floor_price, 99.5);
    assert_eq!(c.ask_ceiling_price, 100.5);
    assert!(b.apply_update(update(10)));
    assert_eq!(b.snapshot_depth_coverage(), Some(c));
    assert!(b.bids().iter().any(|x| x.price == 98.0));
    assert!(!b.bids().iter().any(|x| x.price == 99.5));
}

#[test]
fn gap_invalidates_certificate_and_only_new_snapshot_restores_it() {
    let mut b = book();
    assert!(!b.apply_update(update(12)));
    assert!(b.snapshot_depth_coverage().is_none());
    assert!(!b.apply_update(update(10)));
    assert!(b.snapshot_depth_coverage().is_none());
    assert!(book().snapshot_depth_coverage().is_some());
}

#[test]
fn empty_or_bad_snapshot_cannot_certify_coverage() {
    for bids in [vec![], vec![level(99.0, f64::NAN)], vec![level(99.0, -1.0)]] {
        assert!(
            OrderBook::from_snapshot(DepthSnapshot {
                last_update_id: 1,
                bids,
                asks: vec![level(101.0, 1.0)]
            })
            .snapshot_depth_coverage()
            .is_none()
        );
    }
}

#[test]
fn ignored_old_delta_cannot_certify_current_book_under_old_identity() {
    let mut b = book();
    let applied = update(10);
    assert!(b.apply_update(applied.clone()));
    assert!(b.matches_applied_depth(11, 1000, applied.local_received_at.timestamp_millis()));
    let mut ignored = update(9);
    ignored.event_time = 999;
    assert!(b.apply_update(ignored.clone())); // successful no-op, not an applied observation
    assert!(!b.matches_applied_depth(10, 999, ignored.local_received_at.timestamp_millis()));
    assert!(!b.matches_applied_depth(11, 999, applied.local_received_at.timestamp_millis()));
    assert!(!b.matches_applied_depth(11, 1000, applied.local_received_at.timestamp_millis() + 1));
}
