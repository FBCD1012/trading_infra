pub mod api;
pub mod contracts;
pub mod http;

use chrono::Utc;
use std::{future::Future, pin::Pin};
use tokio::sync::{broadcast, watch};

use crate::config::Config;
use crate::liquidity::engine;
use trading_core::liquidity_engine::{LiquidityHealthPolicy, build_liquidity_service_health};
use trading_core::liquidity_wall_v2::{LiquidityApiEventV2, LiquidityApiSnapshotV2};

pub use api::LiquidityServiceHealthV1;
pub use api::{
    BookTickerSnapshot, FeedLatencySnapshot, HighSignalDisplayMode, HighSignalSnapshot,
    LiquidityApiEventPayloadV1, LiquidityApiEventV1, LiquidityApiSnapshotV1,
    LiquidityEngineSnapshot, LiquidityEventKind, LiquidityLatencySnapshot,
    LiquiditySnapshotPayloadV1, MarketClockSnapshot, PinnedHighSignal, PinnedHighSignalSnapshot,
};
pub use contracts::AggTradeSnapshot;

pub struct LiquidityEngine;

#[derive(Clone)]
pub struct LiquidityEngineHandle {
    inner: engine::LiquidityWatchHandle,
    started_at: chrono::DateTime<Utc>,
    config: Config,
}

impl LiquidityEngine {
    pub async fn snapshot_once(config: Config) -> anyhow::Result<LiquidityApiSnapshotV1> {
        engine::snapshot_once(config).await
    }

    pub async fn snapshot_once_detailed(
        config: Config,
        refresh_ms: u64,
    ) -> anyhow::Result<LiquidityEngineSnapshot> {
        engine::snapshot_once_detailed(config, refresh_ms).await
    }

    pub async fn start(config: Config, refresh_ms: u64) -> anyhow::Result<LiquidityEngineHandle> {
        Ok(LiquidityEngineHandle {
            inner: engine::watch(config.clone(), refresh_ms).await?,
            started_at: Utc::now(),
            config,
        })
    }
}

impl LiquidityEngineHandle {
    pub fn latest_snapshot(&self) -> LiquidityApiSnapshotV1 {
        let mut snapshot = self.inner.snapshot_receiver().borrow().to_api_snapshot();
        snapshot.agg_trade_transport = self.inner.agg_trade_transport();
        snapshot
    }

    pub fn latest_engine_snapshot(&self) -> LiquidityEngineSnapshot {
        self.inner.snapshot_receiver().borrow().clone()
    }

    pub fn subscribe_snapshots(&self) -> watch::Receiver<LiquidityEngineSnapshot> {
        self.inner.snapshot_receiver()
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<LiquidityApiEventV1> {
        self.inner.event_receiver()
    }

    pub fn latest_wall_v2_snapshot(&self) -> LiquidityApiSnapshotV2 {
        let snapshot = self.inner.wall_v2_snapshot_receiver().borrow().clone();
        let mut snapshot = crate::liquidity_wall_v2::freshness::age_cached_snapshot(
            snapshot,
            Utc::now().timestamp_millis(),
            i64::try_from(self.config.wall_v2.source_freshness_ms).unwrap_or(i64::MAX),
        );
        if !self.inner.analysis_is_current()
            || self
                .inner
                .agg_trade_transport()
                .is_some_and(|transport| !transport.connected)
        {
            crate::liquidity_wall_v2::freshness::invalidate_snapshot(&mut snapshot);
        }
        snapshot
    }

    /// Raw historical/as-of notifications, not a readiness API. On every read,
    /// use `latest_wall_v2_snapshot` for current generation and freshness checks.
    pub fn subscribe_wall_v2_snapshots(&self) -> watch::Receiver<LiquidityApiSnapshotV2> {
        self.inner.wall_v2_snapshot_receiver()
    }

    pub fn subscribe_wall_v2_events(&self) -> broadcast::Receiver<LiquidityApiEventV2> {
        self.inner.wall_v2_event_receiver()
    }

    pub async fn shutdown(&self) -> anyhow::Result<()> {
        self.inner.shutdown().await
    }

    pub fn health(&self) -> LiquidityServiceHealthV1 {
        let snapshot = self.latest_snapshot();
        let mut health = build_liquidity_service_health(
            liquidity_health_policy(&self.config),
            &snapshot,
            self.started_at,
            Utc::now(),
        );
        health.feed_transports = self.inner.feed_transport_snapshots();
        health.feeds_connected = health
            .feed_transports
            .iter()
            .filter_map(|(feed, transport)| transport.connected.then(|| feed.clone()))
            .collect();
        health
    }

    #[cfg(test)]
    pub(crate) fn from_engine_watch_handle_for_tests(
        inner: engine::LiquidityWatchHandle,
        started_at: chrono::DateTime<Utc>,
    ) -> Self {
        Self {
            inner,
            started_at,
            config: Config::default(),
        }
    }
}

impl crate::liquidity_http::LiquidityServiceHandle for LiquidityEngineHandle {
    fn latest_snapshot(&self) -> LiquidityApiSnapshotV1 {
        LiquidityEngineHandle::latest_snapshot(self)
    }

    fn health(&self) -> LiquidityServiceHealthV1 {
        LiquidityEngineHandle::health(self)
    }

    fn subscribe_events(&self) -> broadcast::Receiver<LiquidityApiEventV1> {
        LiquidityEngineHandle::subscribe_events(self)
    }

    fn latest_wall_v2_snapshot(&self) -> LiquidityApiSnapshotV2 {
        LiquidityEngineHandle::latest_wall_v2_snapshot(self)
    }

    fn subscribe_wall_v2_events(&self) -> broadcast::Receiver<LiquidityApiEventV2> {
        LiquidityEngineHandle::subscribe_wall_v2_events(self)
    }

    fn shutdown(&self) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + '_>> {
        Box::pin(LiquidityEngineHandle::shutdown(self))
    }
}

fn liquidity_health_policy(config: &Config) -> LiquidityHealthPolicy {
    LiquidityHealthPolicy {
        max_signal_latency_ms: config.liquidity.max_signal_latency_ms,
        max_orderbook_age_ms: config.liquidity.max_orderbook_age_ms,
        liquidation_idle_timeout_ms: config.liquidity.liquidation_ws_idle_timeout_ms as i64,
    }
}
