use super::*;
use crate::liquidity_offline_stress::{distribution, report};
use serde_json::json;
use std::{
    hint::black_box,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Instant,
};
use tokio::sync::oneshot;

fn delta(id: u64) -> DepthUpdate {
    DepthUpdate {
        event_time: 1000,
        transaction_time: Some(1000),
        local_received_at: chrono::Utc::now(),
        first_update_id: id,
        final_update_id: id,
        previous_final_update_id: Some(id - 1),
        bids: vec![],
        asks: vec![],
    }
}

#[tokio::test]
#[ignore = "opt-in offline release pressure test"]
async fn offline_stress_depth_resync_pending_other_messages_progress() {
    let launches = Arc::new(AtomicU64::new(0));
    let counter = Arc::clone(&launches);
    let (release_tx, release_rx) = oneshot::channel();
    let mut resync = DepthResync::new();
    assert!(resync.start_request(
        async move {
            counter.fetch_add(1, Ordering::Relaxed);
            release_rx.await.unwrap();
            Ok(Some(DepthSnapshot {
                last_update_id: 1,
                bids: vec![],
                asks: vec![],
            }))
        },
        Duration::from_secs(6)
    ));
    let (sender, mut messages) = mpsc::channel(512);
    let producer = tokio::spawn(async move {
        for id in 1..=50_000_u64 {
            sender.send(id).await.unwrap();
        }
    });
    let started = Instant::now();
    let mut waits_ns = Vec::new();
    let mut handled = 0;
    time::timeout(Duration::from_secs(2), async {
        while handled < 50_000 {
            let at = Instant::now();
            tokio::select! {
                _ = resync.next() => panic!("resync completed before release"),
                Some(id) = messages.recv() => {
                    assert_eq!(id, handled + 1);
                    black_box(id.wrapping_mul(12345));
                    handled += 1;
                    assert!(!resync.start_request(async { Err("duplicate request".into()) }, Duration::from_secs(6)));
                    if id % 50 == 0 { resync.buffer_update(delta(id / 50)); }
                }
            }
            waits_ns.push(at.elapsed().as_nanos() as u64);
        }
    }).await.expect("other streams stalled behind pending resync");
    producer.await.unwrap();
    assert_eq!(launches.load(Ordering::Relaxed), 1);
    let input_elapsed = started.elapsed().as_secs_f64();
    // Simulate a REST response still held after all other messages processed.
    time::sleep(Duration::from_millis(250)).await;
    release_tx.send(()).unwrap();
    let snapshot = resync.next().await.unwrap().unwrap();
    let recovered = resync.reconcile(snapshot).unwrap();
    assert_eq!(recovered.updates.len(), 1000);
    let mut book = recovered.book;
    for update in recovered.updates {
        assert!(book.apply_update(update));
    }
    assert_eq!(book.last_update_id(), 1000);
    let mut rejected_overflows = 0;
    for _ in 0..100 {
        assert!(resync.start_request(
            async {
                Ok(Some(DepthSnapshot {
                    last_update_id: 1,
                    bids: vec![],
                    asks: vec![],
                }))
            },
            Duration::from_secs(6)
        ));
        for id in 1..=2048 {
            resync.buffer_update(delta(id));
        }
        let snapshot = resync.next().await.unwrap().unwrap();
        assert!(
            resync
                .reconcile(snapshot)
                .err()
                .unwrap()
                .contains("overflow")
        );
        rejected_overflows += 1;
    }
    assert!(resync.start_request(
        async {
            Ok(Some(DepthSnapshot {
                last_update_id: 1,
                bids: vec![],
                asks: vec![],
            }))
        },
        Duration::from_secs(6)
    ));
    resync.buffer_update(delta(1));
    let snapshot = resync.next().await.unwrap().unwrap();
    assert_eq!(resync.reconcile(snapshot).unwrap().updates.len(), 1);
    report(
        "resync_pending_other_flow",
        json!({"other_messages_handled_before_release": handled, "response_held_extra_ms": 250, "duplicate_launch_attempts": 50_000, "actual_launches_while_pending": 1, "message_elapsed_s": input_elapsed, "select_step": distribution(waits_ns), "replayed_depth_deltas": 1000, "overflow_rounds_fail_closed": rejected_overflows, "recovered_after_overflow": true}),
    );
}
