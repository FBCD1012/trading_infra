use std::sync::Arc;

use tokio::{
    sync::{Mutex, broadcast, watch},
    task::JoinHandle,
    time::{Duration, Instant, timeout_at},
};
use trading_core::{
    liquidity_engine::LiquidityEngineSnapshot,
    liquidity_service::LiquidityApiEventV1,
    liquidity_wall_v2::{LiquidityApiEventV2, LiquidityApiSnapshotV2},
};
use trading_infra::{market_tape::MarketTapeGuard, storage_maintenance::StorageMaintenance};

pub struct LiquidityTaskSet {
    shutdown_tx: watch::Sender<bool>,
    abort_tasks: Vec<JoinHandle<()>>,
    drain_tasks: Vec<JoinHandle<()>>,
}

impl LiquidityTaskSet {
    pub fn new(
        shutdown_tx: watch::Sender<bool>,
        abort_tasks: Vec<JoinHandle<()>>,
        drain_tasks: Vec<JoinHandle<()>>,
    ) -> Self {
        Self {
            shutdown_tx,
            abort_tasks,
            drain_tasks,
        }
    }

    pub async fn shutdown(self) -> anyhow::Result<()> {
        let deadline = Instant::now() + Duration::from_secs(30);
        let _ = self.shutdown_tx.send(true);
        let mut first_error = None;
        for task in &self.abort_tasks {
            task.abort();
        }
        for mut task in self.drain_tasks {
            match timeout_at(deadline, &mut task).await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    first_error.get_or_insert_with(|| anyhow::Error::from(error));
                }
                Err(_) => {
                    task.abort();
                    let _ = task.await;
                    first_error.get_or_insert_with(|| {
                        anyhow::anyhow!("liquidity journal drain exceeded 30 seconds")
                    });
                }
            }
        }
        for task in self.abort_tasks {
            match task.await {
                Ok(()) => {}
                Err(error) if error.is_cancelled() => {}
                Err(error) => {
                    first_error.get_or_insert_with(|| anyhow::Error::from(error));
                }
            }
        }
        if let Some(error) = first_error {
            return Err(error);
        }
        Ok(())
    }
}

pub struct LiquidityRuntime {
    tasks: LiquidityTaskSet,
    maintenance: StorageMaintenance,
    maintenance_task: JoinHandle<()>,
    market_tape_guard: Option<MarketTapeGuard>,
    analysis_shutdown_result: Option<std::sync::mpsc::Receiver<anyhow::Result<()>>>,
}

impl LiquidityRuntime {
    pub fn new(
        tasks: LiquidityTaskSet,
        maintenance: StorageMaintenance,
        maintenance_task: JoinHandle<()>,
        market_tape_guard: Option<MarketTapeGuard>,
    ) -> Self {
        Self {
            tasks,
            maintenance,
            maintenance_task,
            market_tape_guard,
            analysis_shutdown_result: None,
        }
    }

    pub(crate) fn with_analysis_shutdown_result(
        mut self,
        result: std::sync::mpsc::Receiver<anyhow::Result<()>>,
    ) -> Self {
        self.analysis_shutdown_result = Some(result);
        self
    }

    pub async fn shutdown(mut self) -> anyhow::Result<()> {
        let mut first_error = self.tasks.shutdown().await.err();
        if let Some(result) = self.analysis_shutdown_result.take() {
            match result.try_recv() {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    first_error.get_or_insert(error);
                }
                Err(error) => {
                    first_error.get_or_insert_with(|| {
                        anyhow::anyhow!("analysis shutdown acknowledgement missing: {error}")
                    });
                }
            }
        }
        if let Some(guard) = self.market_tape_guard.take()
            && let Err(error) = guard.shutdown().await
        {
            first_error.get_or_insert(error);
        }
        if let Err(error) = self.maintenance.shutdown().await {
            first_error.get_or_insert(error);
        }
        if let Err(error) = self.maintenance_task.await {
            first_error.get_or_insert_with(|| anyhow::Error::from(error));
        }
        if let Some(error) = first_error {
            return Err(error);
        }
        Ok(())
    }
}

#[cfg(test)]
mod shutdown_tests {
    use super::*;

    #[tokio::test]
    async fn runtime_does_not_hide_analysis_checkpoint_failure() {
        for send_error in [true, false] {
            let (shutdown_tx, _) = watch::channel(false);
            let (maintenance, maintenance_task) = StorageMaintenance::start(1);
            let (result_tx, result_rx) = std::sync::mpsc::channel();
            if send_error {
                result_tx
                    .send(Err(anyhow::anyhow!("injected checkpoint fsync failure")))
                    .unwrap();
            }
            drop(result_tx);
            let runtime = LiquidityRuntime::new(
                LiquidityTaskSet::new(shutdown_tx, vec![], vec![]),
                maintenance,
                maintenance_task,
                None,
            )
            .with_analysis_shutdown_result(result_rx);
            assert!(
                runtime.shutdown().await.is_err(),
                "missing/failed analysis acknowledgement must not be reported as successful shutdown"
            );
        }
    }
}

pub struct LiquidityWatchHandle {
    analysis_validity: Option<crate::liquidity_analysis_worker::AnalysisValidity>,
    trade_observer: Option<crate::liquidity_feed_observability::FeedObserver>,
    feed_observers: Vec<crate::liquidity_feed_observability::FeedObserver>,
    snapshot_rx: watch::Receiver<LiquidityEngineSnapshot>,
    event_rx: broadcast::Receiver<LiquidityApiEventV1>,
    event_tx: broadcast::Sender<LiquidityApiEventV1>,
    wall_v2_snapshot_rx: watch::Receiver<LiquidityApiSnapshotV2>,
    wall_v2_event_tx: broadcast::Sender<LiquidityApiEventV2>,
    runtime: Arc<Mutex<Option<LiquidityRuntime>>>,
}

impl Clone for LiquidityWatchHandle {
    fn clone(&self) -> Self {
        Self {
            trade_observer: self.trade_observer.clone(),
            feed_observers: self.feed_observers.clone(),
            analysis_validity: self.analysis_validity.clone(),
            snapshot_rx: self.snapshot_rx.clone(),
            event_rx: self.event_tx.subscribe(),
            event_tx: self.event_tx.clone(),
            wall_v2_snapshot_rx: self.wall_v2_snapshot_rx.clone(),
            wall_v2_event_tx: self.wall_v2_event_tx.clone(),
            runtime: Arc::clone(&self.runtime),
        }
    }
}

impl LiquidityWatchHandle {
    pub(crate) fn with_analysis_validity(
        mut self,
        validity: crate::liquidity_analysis_worker::AnalysisValidity,
    ) -> Self {
        self.analysis_validity = Some(validity);
        self
    }
    pub fn analysis_is_current(&self) -> bool {
        self.analysis_validity
            .as_ref()
            .is_none_or(|validity| validity.is_current())
    }
    pub fn with_trade_observer(
        mut self,
        observer: crate::liquidity_feed_observability::FeedObserver,
    ) -> Self {
        self.trade_observer = Some(observer);
        self
    }

    pub fn with_feed_observers(
        mut self,
        observers: Vec<crate::liquidity_feed_observability::FeedObserver>,
    ) -> Self {
        self.feed_observers = observers;
        self
    }

    pub fn feed_transport_snapshots(
        &self,
    ) -> std::collections::BTreeMap<String, trading_core::liquidity_service::MarketFeedTransportV1>
    {
        self.feed_observers
            .iter()
            .map(|observer| {
                let snapshot = observer.market_transport_snapshot();
                (snapshot.feed.clone(), snapshot)
            })
            .collect()
    }

    pub fn agg_trade_transport(
        &self,
    ) -> Option<trading_core::liquidity_service::AggTradeTransportV1> {
        self.trade_observer
            .as_ref()
            .map(|observer| observer.transport_snapshot())
    }
    pub fn new(
        snapshot_rx: watch::Receiver<LiquidityEngineSnapshot>,
        event_tx: broadcast::Sender<LiquidityApiEventV1>,
        wall_v2_snapshot_rx: watch::Receiver<LiquidityApiSnapshotV2>,
        wall_v2_event_tx: broadcast::Sender<LiquidityApiEventV2>,
        runtime: LiquidityRuntime,
    ) -> Self {
        Self {
            trade_observer: None,
            feed_observers: Vec::new(),
            analysis_validity: None,
            snapshot_rx,
            event_rx: event_tx.subscribe(),
            event_tx,
            wall_v2_snapshot_rx,
            wall_v2_event_tx,
            runtime: Arc::new(Mutex::new(Some(runtime))),
        }
    }

    pub fn snapshot_receiver(&self) -> watch::Receiver<LiquidityEngineSnapshot> {
        self.snapshot_rx.clone()
    }

    pub fn event_receiver(&self) -> broadcast::Receiver<LiquidityApiEventV1> {
        self.event_tx.subscribe()
    }

    /// As-of facts/notifications only; current use additionally requires
    /// `analysis_is_current` and query-time source aging by the service facade.
    pub fn wall_v2_snapshot_receiver(&self) -> watch::Receiver<LiquidityApiSnapshotV2> {
        self.wall_v2_snapshot_rx.clone()
    }

    pub fn wall_v2_event_receiver(&self) -> broadcast::Receiver<LiquidityApiEventV2> {
        self.wall_v2_event_tx.subscribe()
    }

    pub async fn shutdown(&self) -> anyhow::Result<()> {
        let runtime = self.runtime.lock().await.take();
        if let Some(runtime) = runtime {
            runtime.shutdown().await?;
        }
        Ok(())
    }

    pub fn into_receivers(
        self,
    ) -> (
        watch::Receiver<LiquidityEngineSnapshot>,
        broadcast::Receiver<LiquidityApiEventV1>,
    ) {
        (self.snapshot_rx, self.event_rx)
    }

    #[doc(hidden)]
    pub fn from_parts_for_tests(
        snapshot_rx: watch::Receiver<LiquidityEngineSnapshot>,
        event_tx: broadcast::Sender<LiquidityApiEventV1>,
    ) -> Self {
        let now = chrono::Utc::now();
        let (_, wall_v2_snapshot_rx) = watch::channel(LiquidityApiSnapshotV2 {
            trade_input: None,
            aggregate_depth: None,
            adaptive_depth: None,
            near_book: None,
            schema_version: "liquidity_api_snapshot.v2".into(),
            generated_at: now,
            symbol: "BTCUSDT".into(),
            run_id: "test-disabled".into(),
            config_hash: "disabled".into(),
            warmed_up: false,
            trustworthy_bid_coverage_bps: 0.0,
            trustworthy_ask_coverage_bps: 0.0,
            topology_observed_at: None,
            depth_sequence_continuous: false,
            depth_age_ms: None,
            book_ticker_age_ms: None,
            agg_trade_age_ms: None,
            pending_attributions: 0,
            persistence_paused_low_disk: false,
            persistence_worker_running: true,
            persistence_topology_rows_rejected: 0,
            persistence_available_bytes: None,
            persistence_last_error: None,
            persistence_topology_logical_bytes: 0,
            persistence_topology_compressed_bytes: 0,
            persistence_topology_compression_ratio: None,
            persistence_topology_projected_bytes_per_day: None,
            bid_segments: Vec::new(),
            ask_segments: Vec::new(),
            vacuum_regions: Vec::new(),
            walls: Vec::new(),
        });
        let (wall_v2_event_tx, _) = broadcast::channel(1);
        Self {
            trade_observer: None,
            feed_observers: Vec::new(),
            analysis_validity: None,
            snapshot_rx,
            event_rx: event_tx.subscribe(),
            event_tx,
            wall_v2_snapshot_rx,
            wall_v2_event_tx,
            runtime: Arc::new(Mutex::new(None)),
        }
    }
}
