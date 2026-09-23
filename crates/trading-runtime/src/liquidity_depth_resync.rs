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
}

impl DepthResync {
    pub(crate) fn new() -> Self {
        let (sender, receiver) = mpsc::channel(1);
        Self {
            sender,
            receiver,
            task: None,
            updates: VecDeque::new(),
            buffer_overflow: false,
        }
    }

    pub(crate) fn in_flight(&self) -> bool {
        self.task.is_some()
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
