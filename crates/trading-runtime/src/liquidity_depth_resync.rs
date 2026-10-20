//! Single-flight depth REST recovery, owned and cancelled by the driver.
use std::{collections::VecDeque, future::Future, time::Duration};

use tokio::{sync::mpsc, task::JoinHandle, time};
use trading_core::market_ingress::MarketFrameSourceV1;
use trading_infra::{
    binance_rest::BinanceRestClient,
    market_tape::{MarketTapeIngress, RawMarketPayload},
    orderbook::{DepthSnapshot, DepthUpdate, OrderBook},
};

use crate::liquidity_ingest::DepthIngressEvent;

type ResyncResult = Result<Option<DepthSnapshot>, String>;

#[derive(Debug)]
pub(crate) struct CoverageRefreshEvidence {
    pub snapshot_update_id: u64,
    pub depth_update_id: u64,
    pub mid_price: f64,
    pub radius_bps: f64,
    pub bid_floor_price: f64,
    pub ask_ceiling_price: f64,
}

pub(crate) struct ReconciledDepth {
    pub book: OrderBook,
    pub updates: VecDeque<DepthUpdate>,
}

pub(crate) async fn next_depth_update(
    receiver: &mut mpsc::Receiver<DepthIngressEvent>,
    replay: &mut VecDeque<DepthUpdate>,
) -> Option<DepthIngressEvent> {
    match replay.pop_front() {
        Some(update) => Some(DepthIngressEvent::Delta(update)),
        None => receiver.recv().await,
    }
}

pub(crate) struct DepthResync {
    sender: mpsc::Sender<ResyncResult>,
    receiver: mpsc::Receiver<ResyncResult>,
    task: Option<JoinHandle<()>>,
    updates: VecDeque<DepthUpdate>,
    buffer_overflow: bool,
    snapshot_reconciled: bool,
}

impl DepthResync {
    pub(crate) fn coverage_refresh(
        &self,
        book: Option<&OrderBook>,
        journaled_snapshot_pending: bool,
        since_last_attempt: Duration,
    ) -> Option<CoverageRefreshEvidence> {
        // Bound successful refreshes too, not only failed requests. The actual
        // request still goes through the normal shared REST budget/cooldown.
        if since_last_attempt < Duration::from_secs(60)
            || !self.can_start_request(journaled_snapshot_pending)
        {
            return None;
        }
        let book = book?;
        // Snapshot alone is not a bridged live observation; never refresh-loop
        // a new book waiting for its first applicable delta.
        book.local_received_at()?;
        let coverage = book.snapshot_depth_coverage()?;
        let (bid, ask) = (book.best_bid()?.price, book.best_ask()?.price);
        if !bid.is_finite() || !ask.is_finite() || bid <= 0. || ask <= bid {
            return None;
        }
        let mid = bid / 2. + ask / 2.;
        let radius = trading_core::continuous_depth::certified_radius(mid, coverage)?;
        (radius == 0.).then_some(CoverageRefreshEvidence {
            snapshot_update_id: coverage.snapshot_update_id,
            depth_update_id: book.last_update_id(),
            mid_price: mid,
            radius_bps: radius,
            bid_floor_price: coverage.bid_floor_price,
            ask_ceiling_price: coverage.ask_ceiling_price,
        })
    }

    pub(crate) fn new() -> Self {
        let (sender, receiver) = mpsc::channel(1);
        Self {
            sender,
            receiver,
            task: None,
            updates: VecDeque::new(),
            buffer_overflow: false,
            snapshot_reconciled: false,
        }
    }

    pub(crate) fn in_flight(&self) -> bool {
        self.task.is_some()
    }

    pub(crate) fn can_start_request(&self, journaled_snapshot_pending: bool) -> bool {
        // An ACK ends the request task, not necessarily its queued snapshot
        // handoff. Do not let that old snapshot reconcile a newer request.
        !self.in_flight() && !journaled_snapshot_pending
    }

    pub(crate) fn should_buffer_updates(&self, journaled_snapshot_pending: bool) -> bool {
        // A durable snapshot can reach the driver before the request's Tape
        // acknowledgement. Keep request ownership/single-flight until next(),
        // but never re-buffer its already-reconciled replay or newer deltas.
        // Conversely, an acknowledgement can arrive before the queued snapshot.
        (self.in_flight() && !self.snapshot_reconciled) || journaled_snapshot_pending
    }

    pub(crate) fn buffer_update(&mut self, update: DepthUpdate) {
        if self.updates.len() >= 1024 {
            self.buffer_overflow = true;
        } else if !self.buffer_overflow {
            self.updates.push_back(update);
        }
    }

    pub(crate) fn reconcile(&mut self, snapshot: DepthSnapshot) -> Result<ReconciledDepth, String> {
        let mut updates = std::mem::take(&mut self.updates);
        if self.buffer_overflow {
            return Err("depth resync delta buffer overflow; fresh resync required".into());
        }
        // Deltas older than the snapshot are not new observations of that book.
        updates.retain(|update| update.final_update_id >= snapshot.last_update_id);
        let book = OrderBook::from_snapshot(snapshot);
        let mut validated = book.clone();
        for update in &updates {
            if !validated.apply_update(update.clone()) {
                return Err(
                    "depth resync snapshot/delta sequence gap; fresh resync required".into(),
                );
            }
        }
        // The driver replays these through its full Wall/tape/context pipeline.
        self.snapshot_reconciled = true;
        Ok(ReconciledDepth { book, updates })
    }

    pub(crate) fn start(
        &mut self,
        rest: BinanceRestClient,
        symbol: String,
        limit: usize,
        recovery_tape: Option<MarketTapeIngress>,
    ) -> bool {
        self.start_request(
            async move {
                let snapshot = rest
                    .fetch_depth_snapshot(&symbol, limit)
                    .await
                    .map_err(|error| format!("{error:#}"))?;
                let Some(tape) = recovery_tape else {
                    return Ok(Some(snapshot));
                };
                let payload = serde_json::to_vec(&snapshot)
                    .map(RawMarketPayload::Text)
                    .map_err(|error| format!("failed to encode depth REST recovery: {error}"))?;
                let identity = tape
                    .append_recovery_payloads(
                        MarketFrameSourceV1::RestStateRecovery,
                        vec![(chrono::Utc::now(), payload)],
                        "depth snapshot recovery",
                    )
                    .await
                    .map_err(|error| format!("depth tape recovery failed: {error:#}"))?
                    .ok_or_else(|| "depth tape recovery committed no frame".to_string())?;
                tape.wait_consumed_at_least(identity.ingress_sequence)
                    .await
                    .map_err(|error| format!("depth tape consumer failed: {error:#}"))?;
                Ok(None)
            },
            Duration::from_secs(6),
        )
    }

    fn start_request(
        &mut self,
        request: impl Future<Output = ResyncResult> + Send + 'static,
        timeout: Duration,
    ) -> bool {
        if self.in_flight() {
            return false;
        }
        self.updates.clear();
        self.buffer_overflow = false;
        self.snapshot_reconciled = false;
        let sender = self.sender.clone();
        self.task = Some(tokio::spawn(async move {
            let result = match time::timeout(timeout, request).await {
                Ok(result) => result,
                Err(_) => Err(format!(
                    "depth resync timed out after {}ms; market ingestion remains active",
                    timeout.as_millis()
                )),
            };
            let _ = sender.send(result).await;
        }));
        true
    }

    pub(crate) async fn next(&mut self) -> ResyncResult {
        // The original sender remains owned: no closed-channel busy poll.
        let result = self
            .receiver
            .recv()
            .await
            .expect("depth resync result channel");
        self.task.take();
        result
    }
}

impl Drop for DepthResync {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

#[cfg(test)]
#[path = "liquidity_depth_resync_stress.rs"]
mod stress;

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::oneshot;

    fn coverage_book(mid: f64) -> OrderBook {
        use trading_infra::orderbook::OrderBookLevel;
        let level = |price| OrderBookLevel {
            price,
            quantity: 1.,
        };
        let mut book = OrderBook::from_snapshot(DepthSnapshot {
            last_update_id: 100,
            bids: vec![level(99.99), level(99.5)],
            asks: vec![level(100.01), level(100.5)],
        });
        let mut update = delta(100, 101, 99);
        update.bids = vec![
            OrderBookLevel {
                price: 99.99,
                quantity: 0.,
            },
            OrderBookLevel {
                price: 99.5,
                quantity: 0.,
            },
            level(mid - 0.01),
        ];
        update.asks = vec![
            OrderBookLevel {
                price: 100.01,
                quantity: 0.,
            },
            OrderBookLevel {
                price: 100.5,
                quantity: 0.,
            },
            level(mid + 0.01),
        ];
        assert!(book.apply_update(update));
        book
    }

    #[test]
    fn coverage_refresh_requires_exhausted_bridged_book_and_bounded_interval() {
        let r = DepthResync::new();
        let ready = Duration::from_secs(60);
        assert!(r.coverage_refresh(None, false, ready).is_none());
        // OrderBook stores prices at cent precision, so do not build a
        // purported inside-boundary fixture which rounds onto the boundary.
        for mid in [100., 99.51, 100.49] {
            assert!(
                r.coverage_refresh(Some(&coverage_book(mid)), false, ready)
                    .is_none()
            );
        }
        for mid in [99.49, 100.51] {
            let b = coverage_book(mid);
            assert!(
                r.coverage_refresh(Some(&b), false, Duration::from_secs(59))
                    .is_none()
            );
            let evidence = r.coverage_refresh(Some(&b), false, ready).unwrap();
            assert_eq!(evidence.snapshot_update_id, 100);
            assert_eq!(evidence.depth_update_id, 101);
            assert_eq!(evidence.radius_bps, 0.);
            assert!((evidence.mid_price - mid).abs() < 1e-12);
            assert!(r.coverage_refresh(Some(&b), true, ready).is_none());
            // Deltas never extend the certified bounds themselves.
            assert_eq!(b.snapshot_depth_coverage().unwrap().bid_floor_price, 99.5);
        }
    }

    #[test]
    fn coverage_refresh_preserves_a_positive_sub_grid_radius() {
        use trading_infra::orderbook::OrderBookLevel;
        let level = |price, quantity| OrderBookLevel { price, quantity };
        let mut book = OrderBook::from_snapshot(DepthSnapshot {
            last_update_id: 100,
            bids: vec![level(9999.99, 1.), level(9950., 1.)],
            asks: vec![level(10000.01, 1.), level(10050., 1.)],
        });
        let mut update = delta(100, 101, 99);
        update.bids = vec![level(9999.99, 0.)];
        update.asks = vec![level(10000.01, 0.), level(10050., 0.), level(9950.02, 1.)];
        assert!(book.apply_update(update));
        let mid = book.best_bid().unwrap().price / 2. + book.best_ask().unwrap().price / 2.;
        let radius = trading_core::continuous_depth::certified_radius(
            mid,
            book.snapshot_depth_coverage().unwrap(),
        )
        .unwrap();
        assert!(radius > 0. && radius < 0.1);
        assert!(
            DepthResync::new()
                .coverage_refresh(Some(&book), false, Duration::from_secs(60))
                .is_none()
        );
    }

    #[tokio::test]
    async fn coverage_refresh_does_not_overlap_snapshot_owner() {
        let mut r = DepthResync::new();
        let (_send, recv) = oneshot::channel::<ResyncResult>();
        assert!(r.start_request(async { recv.await.unwrap() }, Duration::from_secs(30)));
        assert!(
            r.coverage_refresh(Some(&coverage_book(99.49)), false, Duration::from_secs(60))
                .is_none()
        );
    }

    #[tokio::test]
    async fn coverage_refresh_rebridges_a_new_snapshot_without_extending_old_certificate() {
        use trading_infra::orderbook::OrderBookLevel;
        let mut r = DepthResync::new();
        let old = coverage_book(99.49);
        assert!(
            r.coverage_refresh(Some(&old), false, Duration::from_secs(60))
                .is_some()
        );
        let level = |price| OrderBookLevel {
            price,
            quantity: 1.,
        };
        let snapshot = DepthSnapshot {
            last_update_id: 200,
            bids: vec![level(99.48), level(99.0)],
            asks: vec![level(99.50), level(100.)],
        };
        assert!(r.start_request(async move { Ok(Some(snapshot)) }, Duration::from_secs(1)));
        r.buffer_update(delta(200, 201, 199));
        let snapshot = r.next().await.unwrap().unwrap();
        let recovered = r.reconcile(snapshot).unwrap();
        let mut book = recovered.book;
        assert!(book.local_received_at().is_none());
        for update in recovered.updates {
            assert!(book.apply_update(update));
        }
        assert_eq!(book.last_update_id(), 201);
        assert_eq!(
            book.snapshot_depth_coverage().unwrap().snapshot_update_id,
            200
        );
        assert!(
            r.coverage_refresh(Some(&book), false, Duration::from_secs(60))
                .is_none()
        );
        assert_eq!(
            old.snapshot_depth_coverage().unwrap().snapshot_update_id,
            100
        );
        // A second price move cannot cause an immediate second refresh.
        assert!(
            r.coverage_refresh(Some(&old), false, Duration::ZERO)
                .is_none()
        );
    }

    #[test]
    fn coverage_refresh_does_not_infer_missing_certificate_or_unbridged_book() {
        let r = DepthResync::new();
        let mut b = OrderBook::from_snapshot(DepthSnapshot {
            last_update_id: 100,
            bids: vec![],
            asks: vec![],
        });
        assert!(
            r.coverage_refresh(Some(&b), false, Duration::from_secs(60))
                .is_none()
        );
        assert!(b.apply_update(delta(100, 101, 99)));
        assert!(
            r.coverage_refresh(Some(&b), false, Duration::from_secs(60))
                .is_none()
        );
        let mut b = coverage_book(99.49);
        assert!(!b.apply_update(delta(110, 111, 109)));
        assert!(
            r.coverage_refresh(Some(&b), false, Duration::from_secs(60))
                .is_none()
        );
    }

    fn delta(first: u64, last: u64, previous: u64) -> DepthUpdate {
        DepthUpdate {
            event_time: 1_000,
            transaction_time: Some(1_000),
            local_received_at: chrono::Utc::now(),
            first_update_id: first,
            final_update_id: last,
            previous_final_update_id: Some(previous),
            bids: vec![],
            asks: vec![],
        }
    }

    async fn assert_snapshot_handoff_before_request_completion() {
        let mut resync = DepthResync::new();
        let (complete, completion) = oneshot::channel();
        assert!(resync.start_request(async { completion.await.unwrap() }, Duration::from_secs(30)));
        assert!(resync.should_buffer_updates(true));
        resync.buffer_update(delta(98, 100, 97));
        resync.buffer_update(delta(101, 102, 100));
        // Tape delivers the durable snapshot before wait_consumed_at_least
        // finishes. The request owner must remain alive and single-flight.
        let recovered = resync
            .reconcile(DepthSnapshot {
                last_update_id: 99,
                bids: vec![],
                asks: vec![],
            })
            .unwrap();
        assert!(resync.in_flight());
        assert!(!resync.start_request(
            async { panic!("duplicate REST request after snapshot handoff") },
            Duration::from_secs(30)
        ));
        let mut book = recovered.book;
        let mut replay = recovered.updates;
        let (sender, mut receiver) = mpsc::channel(1);
        sender
            .send(DepthIngressEvent::Delta(delta(103, 103, 102)))
            .await
            .unwrap();
        let mut applied = Vec::new();
        for _ in 0..3 {
            let DepthIngressEvent::Delta(update) =
                next_depth_update(&mut receiver, &mut replay).await.unwrap()
            else {
                panic!("expected delta")
            };
            // The same predicate used by the real ordered driver.
            if resync.should_buffer_updates(false) {
                resync.buffer_update(update);
            } else {
                applied.push(update.final_update_id);
                assert!(book.apply_update(update));
            }
        }
        complete.send(Ok(None)).unwrap();
        assert!(resync.next().await.unwrap().is_none());
        assert_eq!(
            applied,
            vec![100, 102, 103],
            "handed-off deltas were re-buffered instead of applied"
        );
        assert!(resync.updates.is_empty());
        assert!(!resync.in_flight());
        assert!(!resync.should_buffer_updates(false));
        assert!(book.apply_update(delta(104, 104, 103)));
        assert_eq!(book.last_update_id(), 104);

        // A later recovery must buffer again, not inherit the prior handoff.
        assert!(resync.start_request(std::future::pending(), Duration::from_secs(30)));
        assert!(resync.should_buffer_updates(false));
    }

    #[tokio::test]
    async fn journaled_snapshot_handoff_keeps_replay_and_live_deltas_current_thread() {
        assert_snapshot_handoff_before_request_completion().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn journaled_snapshot_handoff_keeps_replay_and_live_deltas_four_threads() {
        assert_snapshot_handoff_before_request_completion().await;
    }

    #[tokio::test]
    async fn journaled_completion_before_snapshot_still_buffers_until_handoff() {
        let mut resync = DepthResync::new();
        assert!(resync.start_request(async { Ok(None) }, Duration::from_secs(2)));
        assert!(resync.next().await.unwrap().is_none());
        assert!(!resync.in_flight());
        // A refresh between ACK and snapshot must not begin request B. Its
        // snapshot A is still queued and could otherwise be mistaken for B.
        let restarted = resync.can_start_request(true)
            && resync.start_request(std::future::pending(), Duration::from_secs(30));
        assert!(
            !restarted,
            "started another recovery before snapshot handoff"
        );
        assert!(resync.should_buffer_updates(true));
        resync.buffer_update(delta(98, 100, 97));
        let recovered = resync
            .reconcile(DepthSnapshot {
                last_update_id: 99,
                bids: vec![],
                asks: vec![],
            })
            .unwrap();
        assert!(!resync.should_buffer_updates(false));
        let mut book = recovered.book;
        for update in recovered.updates {
            assert!(book.apply_update(update));
        }
        assert_eq!(book.last_update_id(), 100);
    }

    #[tokio::test]
    async fn failed_snapshot_does_not_mark_a_successful_handoff() {
        let mut resync = DepthResync::new();
        assert!(resync.start_request(std::future::pending(), Duration::from_secs(30)));
        resync.buffer_update(delta(101, 102, 100));
        assert!(
            resync
                .reconcile(DepthSnapshot {
                    last_update_id: 99,
                    bids: vec![],
                    asks: vec![],
                })
                .is_err()
        );
        assert!(resync.in_flight());
        assert!(resync.should_buffer_updates(false));
        assert!(!resync.snapshot_reconciled);
    }

    #[test]
    fn snapshot_replays_buffered_bridge_and_ordered_deltas() {
        let mut resync = DepthResync::new();
        resync.buffer_update(delta(98, 100, 97));
        resync.buffer_update(delta(101, 102, 100));
        let recovered = resync
            .reconcile(DepthSnapshot {
                last_update_id: 99,
                bids: vec![],
                asks: vec![],
            })
            .unwrap();
        let mut book = recovered.book;
        assert_eq!(book.last_update_id(), 99);
        assert_eq!(recovered.updates.len(), 2);
        for update in recovered.updates {
            assert!(book.apply_update(update));
        }
        assert_eq!(book.last_update_id(), 102);
        assert_eq!(
            book.status(),
            trading_core::liquidity_domain::OrderBookStatus::Ready
        );
    }

    #[tokio::test]
    async fn replay_precedes_live_depth_without_skipping_observations() {
        let mut replay = VecDeque::from([delta(98, 100, 97), delta(101, 102, 100)]);
        let (sender, mut receiver) = mpsc::channel(1);
        sender
            .send(DepthIngressEvent::Delta(delta(103, 103, 102)))
            .await
            .unwrap();
        let mut seen = Vec::new();
        for _ in 0..3 {
            let DepthIngressEvent::Delta(update) =
                next_depth_update(&mut receiver, &mut replay).await.unwrap()
            else {
                panic!("unexpected depth recovery snapshot")
            };
            seen.push(update.final_update_id);
        }
        assert_eq!(seen, vec![100, 102, 103]);
        assert!(replay.is_empty());
    }

    #[test]
    fn snapshot_gap_and_buffer_overflow_never_publish_a_ready_book() {
        let mut resync = DepthResync::new();
        resync.buffer_update(delta(101, 102, 100));
        assert!(
            resync
                .reconcile(DepthSnapshot {
                    last_update_id: 99,
                    bids: vec![],
                    asks: vec![]
                })
                .err()
                .unwrap()
                .contains("sequence gap")
        );
        for _ in 0..1025 {
            resync.buffer_update(delta(98, 100, 97));
        }
        assert!(
            resync
                .reconcile(DepthSnapshot {
                    last_update_id: 99,
                    bids: vec![],
                    asks: vec![]
                })
                .err()
                .unwrap()
                .contains("overflow")
        );
    }

    #[tokio::test]
    async fn stalled_depth_rest_does_not_block_feed_consumption_and_is_single_flight() {
        let mut resync = DepthResync::new();
        let (complete, completion) = oneshot::channel();
        assert!(resync.start_request(async { completion.await.unwrap() }, Duration::from_secs(2)));
        assert!(!resync.start_request(
            async { unreachable!("duplicate request") },
            Duration::from_secs(2)
        ));
        let (trade_tx, mut trade_rx) = mpsc::channel(1);
        trade_tx.send(3453581701_u64).await.unwrap();
        tokio::select! {
            biased;
            result = resync.next() => panic!("unexpected recovery result: {result:?}"),
            trade = trade_rx.recv() => assert_eq!(trade, Some(3453581701)),
        }
        assert!(resync.in_flight());
        complete.send(Err("request failed".into())).unwrap();
        assert_eq!(resync.next().await.unwrap_err(), "request failed");
        assert!(!resync.in_flight());
        assert!(resync.start_request(
            async {
                Ok(Some(DepthSnapshot {
                    last_update_id: 42,
                    bids: vec![],
                    asks: vec![],
                }))
            },
            Duration::from_secs(2)
        ));
        assert_eq!(resync.next().await.unwrap().unwrap().last_update_id, 42);
    }

    #[tokio::test]
    async fn request_timeout_releases_single_flight_for_bounded_retry() {
        let mut resync = DepthResync::new();
        assert!(resync.start_request(std::future::pending(), Duration::from_millis(1)));
        assert!(resync.next().await.unwrap_err().contains("timed out"));
        assert!(!resync.in_flight());
        assert!(resync.can_start_request(false));
    }

    #[tokio::test]
    async fn driver_shutdown_cancels_owned_request() {
        struct Cancelled(Option<oneshot::Sender<()>>);
        impl Drop for Cancelled {
            fn drop(&mut self) {
                let _ = self.0.take().unwrap().send(());
            }
        }
        let (cancelled_tx, cancelled_rx) = oneshot::channel();
        let guard = Cancelled(Some(cancelled_tx));
        let mut resync = DepthResync::new();
        resync.start_request(
            async move {
                let _guard = guard;
                std::future::pending().await
            },
            Duration::from_secs(30),
        );
        drop(resync);
        time::timeout(Duration::from_secs(2), cancelled_rx)
            .await
            .unwrap()
            .unwrap();
    }
}
