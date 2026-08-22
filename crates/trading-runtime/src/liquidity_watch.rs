use std::sync::Arc;

use tokio::{
    sync::{Mutex, broadcast, watch},
    task::JoinHandle,
};
use trading_core::{
    liquidity_engine::LiquidityEngineSnapshot, liquidity_service::LiquidityApiEventV1,
};
use trading_infra::storage_maintenance::StorageMaintenance;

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
        let _ = self.shutdown_tx.send(true);
        let mut first_error = None;
        for task in &self.abort_tasks {
            task.abort();
        }
        for task in self.drain_tasks {
            if let Err(error) = task.await {
                first_error.get_or_insert_with(|| anyhow::Error::from(error));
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
}

impl LiquidityRuntime {
    pub fn new(
        tasks: LiquidityTaskSet,
        maintenance: StorageMaintenance,
        maintenance_task: JoinHandle<()>,
    ) -> Self {
        Self {
            tasks,
            maintenance,
            maintenance_task,
        }
    }

    pub async fn shutdown(self) -> anyhow::Result<()> {
        let mut first_error = self.tasks.shutdown().await.err();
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

pub struct LiquidityWatchHandle {
    snapshot_rx: watch::Receiver<LiquidityEngineSnapshot>,
    event_rx: broadcast::Receiver<LiquidityApiEventV1>,
    event_tx: broadcast::Sender<LiquidityApiEventV1>,
    runtime: Arc<Mutex<Option<LiquidityRuntime>>>,
}

impl Clone for LiquidityWatchHandle {
    fn clone(&self) -> Self {
        Self {
            snapshot_rx: self.snapshot_rx.clone(),
            event_rx: self.event_tx.subscribe(),
            event_tx: self.event_tx.clone(),
            runtime: Arc::clone(&self.runtime),
        }
    }
}

impl LiquidityWatchHandle {
    pub fn new(
        snapshot_rx: watch::Receiver<LiquidityEngineSnapshot>,
        event_tx: broadcast::Sender<LiquidityApiEventV1>,
        runtime: LiquidityRuntime,
    ) -> Self {
        Self {
            snapshot_rx,
            event_rx: event_tx.subscribe(),
            event_tx,
            runtime: Arc::new(Mutex::new(Some(runtime))),
        }
    }

    pub fn snapshot_receiver(&self) -> watch::Receiver<LiquidityEngineSnapshot> {
        self.snapshot_rx.clone()
    }

    pub fn event_receiver(&self) -> broadcast::Receiver<LiquidityApiEventV1> {
        self.event_tx.subscribe()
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
        Self {
            snapshot_rx,
            event_rx: event_tx.subscribe(),
            event_tx,
            runtime: Arc::new(Mutex::new(None)),
        }
    }
}
