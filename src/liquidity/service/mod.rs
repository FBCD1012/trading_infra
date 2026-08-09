pub mod api;
pub mod contracts;
pub mod http;

use chrono::Utc;
use tokio::sync::{broadcast, watch};

use crate::config::Config;
use crate::liquidity::domain::types::{CvdTrend, DataConfidence, DepthPressure, OrderBookStatus};
use crate::liquidity::engine;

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
        self.inner.snapshot_receiver().borrow().to_api_snapshot()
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

    pub async fn shutdown(&self) -> anyhow::Result<()> {
        self.inner.shutdown().await
    }

    pub fn health(&self) -> LiquidityServiceHealthV1 {
        let snapshot = self.latest_snapshot();
        let now = Utc::now();
        let missing_feeds = missing_liquidity_feeds(&self.config, &snapshot);
        let latency = &snapshot.snapshot.latency;
        let max_total_latency_ms = latency.max_total_latency_ms;
        let max_orderbook_age_ms = latency.max_orderbook_age_ms;
        let last_depth_age_ms = feed_age_ms(latency.depth.as_ref(), now);
        let last_agg_trade_age_ms = feed_age_ms(latency.agg_trade.as_ref(), now);
        let last_book_ticker_age_ms = feed_age_ms(latency.book_ticker.as_ref(), now);
        let monitor = snapshot.snapshot.monitor.as_ref().or(snapshot
            .snapshot
            .liquidity_map
            .monitor
            .as_ref());
        let liquidation_flow = monitor.and_then(|monitor| monitor.liquidation_flow.as_ref());
        let last_liquidation_age_ms = liquidation_flow.and_then(|flow| flow.last_age_ms);
        let liquidation_feed_observed = last_liquidation_age_ms.is_some();
        let liquidation_feed_fresh = last_liquidation_age_ms
            .is_some_and(|age| age <= self.config.liquidity.liquidation_ws_idle_timeout_ms as i64);
        let liquidation_status_reason = match last_liquidation_age_ms {
            None => "never_observed",
            Some(_) if liquidation_feed_fresh => "fresh",
            Some(_) => "idle_timeout_elapsed",
        };
        let trade_flow_ready = monitor
            .and_then(|monitor| monitor.trade_flow.as_ref())
            .is_some_and(|flow| flow.cvd_trend != CvdTrend::Unavailable);
        let realized_volatility = monitor
            .and_then(|monitor| monitor.trade_flow.as_ref())
            .map(|flow| flow.realized_volatility.clone())
            .unwrap_or_else(crate::liquidity::volatility::RealizedVolatilitySnapshot::unavailable);
        let realized_volatility_ready = realized_volatility.all_ready();
        let depth_pressure_ready = monitor
            .map(|monitor| monitor.depth_pressure != DepthPressure::Unavailable)
            .unwrap_or(false);
        let book_ticker_ready =
            feed_latency_is_fresh(&self.config, snapshot.snapshot.latency.book_ticker.as_ref());
        let high_confidence_ready = snapshot.snapshot.orderbook_status == OrderBookStatus::Ready
            && snapshot.snapshot.data_confidence == DataConfidence::High
            && snapshot.snapshot.is_execution_grade
            && latency.is_execution_grade
            && missing_feeds.is_empty()
            && max_total_latency_ms
                .map(|value| value <= self.config.liquidity.max_signal_latency_ms)
                .unwrap_or(false)
            && max_orderbook_age_ms
                .map(|value| value <= self.config.liquidity.max_orderbook_age_ms)
                .unwrap_or(false);
        LiquidityServiceHealthV1 {
            symbol: snapshot.symbol.clone(),
            refresh_ms: snapshot.refresh_ms,
            engine_started_at: self.started_at,
            feeds_connected: [
                feed_latency_is_usable(snapshot.snapshot.latency.depth.as_ref()).then_some("depth"),
                snapshot
                    .snapshot
                    .latency
                    .agg_trade
                    .as_ref()
                    .filter(|feed| feed_latency_is_usable(Some(feed)))
                    .map(|_| "agg_trade"),
                snapshot
                    .snapshot
                    .latency
                    .book_ticker
                    .as_ref()
                    .filter(|feed| feed_latency_is_usable(Some(feed)))
                    .map(|_| "book_ticker"),
            ]
            .into_iter()
            .flatten()
            .map(str::to_string)
            .collect(),
            high_confidence_ready,
            missing_feeds,
            latest_orderbook_status: snapshot.snapshot.orderbook_status,
            latest_data_confidence: snapshot.snapshot.data_confidence,
            latest_execution_grade: snapshot.snapshot.is_execution_grade,
            max_total_latency_ms,
            max_orderbook_age_ms,
            last_depth_age_ms,
            last_agg_trade_age_ms,
            last_book_ticker_age_ms,
            liquidation_feed_observed,
            liquidation_feed_fresh,
            last_liquidation_age_ms,
            liquidation_status_reason: liquidation_status_reason.to_string(),
            trade_flow_ready,
            realized_volatility_ready,
            realized_volatility,
            depth_pressure_ready,
            book_ticker_ready,
            open_interest_contract_version: snapshot.snapshot.open_interest.contract_version,
            open_interest_availability: snapshot.snapshot.open_interest.availability,
            open_interest_observed: snapshot.snapshot.open_interest.value.is_some(),
            open_interest_fresh: snapshot.snapshot.open_interest.fresh,
            open_interest_age_ms: snapshot.snapshot.open_interest.age_ms,
            open_interest_last_error: snapshot.snapshot.open_interest.last_error.clone(),
            open_interest_last_error_kind: snapshot.snapshot.open_interest.last_error_kind,
            open_interest_last_attempt_at: snapshot.snapshot.open_interest.last_attempt_at,
            open_interest_last_success_at: snapshot.snapshot.open_interest.last_success_at,
            open_interest_last_refresh_latency_ms: snapshot
                .snapshot
                .open_interest
                .last_refresh_latency_ms,
            open_interest_last_attempts: snapshot.snapshot.open_interest.last_attempts,
            open_interest_consecutive_failures: snapshot
                .snapshot
                .open_interest
                .consecutive_failures,
        }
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

fn missing_liquidity_feeds(config: &Config, snapshot: &LiquidityApiSnapshotV1) -> Vec<String> {
    [
        (
            "depth",
            !feed_latency_is_fresh(config, snapshot.snapshot.latency.depth.as_ref()),
        ),
        (
            "agg_trade",
            !feed_latency_is_fresh(config, snapshot.snapshot.latency.agg_trade.as_ref()),
        ),
        (
            "book_ticker",
            !feed_latency_is_fresh(config, snapshot.snapshot.latency.book_ticker.as_ref()),
        ),
    ]
    .into_iter()
    .filter_map(|(feed, missing)| missing.then(|| feed.to_string()))
    .collect()
}

fn feed_latency_is_usable(feed: Option<&FeedLatencySnapshot>) -> bool {
    feed.is_some_and(|feed| feed.total_latency_ms.is_some())
}

fn feed_age_ms(feed: Option<&FeedLatencySnapshot>, now: chrono::DateTime<Utc>) -> Option<i64> {
    feed.and_then(|feed| feed.local_received_at)
        .map(|received_at| (now - received_at).num_milliseconds().max(0))
}

fn feed_latency_is_fresh(config: &Config, feed: Option<&FeedLatencySnapshot>) -> bool {
    feed.and_then(|feed| feed.total_latency_ms)
        .is_some_and(|value| value <= config.liquidity.max_signal_latency_ms)
}
