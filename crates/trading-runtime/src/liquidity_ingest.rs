use std::{
    future::Future,
    time::{Duration, Instant},
};

use anyhow::Context;
use chrono::Utc;
use tokio::{
    sync::{mpsc, watch},
    time,
};
use tracing::debug;

use trading_core::market_ingress::{CommittedMarketFrameEvidenceV1, MarketFeedKind};
use trading_core::{market_data::Candle, rolling_buffer::RollingBuffer};
use trading_infra::{
    binance_depth::{parse_depth_stream_event, subscribe_depth_stream_observed},
    binance_ws::{
        AggTradeEvent, BookTickerEvent, FUTURES_MARKET_STREAM_IDLE_TIMEOUT, LiquidationOrderEvent,
        MarketStreamMessage, candle_from_kline, parse_agg_trade_event, parse_book_ticker_event,
        parse_continuous_event, parse_liquidation_order_event, subscribe_agg_trade_stream_observed,
        subscribe_book_ticker_stream_observed, subscribe_liquidation_order_stream_observed,
        subscribe_market_stream_observed,
    },
    market_tape::{
        CommittedMarketRawFrame, MarketTapeIngress, MarketTapeReader, RawMarketPayload,
        subscribe_journaled_binance_stream,
    },
    orderbook::{DepthSnapshot, DepthUpdate},
    websocket_transport::HeartbeatSettings,
};

use crate::{
    liquidity_feed_observability::FeedObserver,
    liquidity_monitor::{AggTradeSample, LiquidationSample},
};

pub struct JournaledFeedRuntime {
    pub ingress: MarketTapeIngress,
    pub reader: MarketTapeReader,
    pub fair_read_batch: usize,
    pub boundary_tx: mpsc::Sender<JournaledFeedBoundary>,
    pub shutdown_rx: watch::Receiver<bool>,
}

#[derive(Debug, Clone)]
pub enum FuturesIngressEvent {
    Stream(MarketStreamMessage),
    RecoveryCandle(Candle),
}

#[derive(Debug, Clone)]
pub enum DepthIngressEvent {
    Delta(DepthUpdate),
    RecoverySnapshot(DepthSnapshot),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JournaledFeedBoundary {
    pub feed: MarketFeedKind,
    pub generation_invalidated: bool,
}

pub async fn run_futures_stream(
    url: String,
    sender: mpsc::Sender<FuturesIngressEvent>,
    proxy_url: Option<String>,
    observer: FeedObserver,
    journal: Option<JournaledFeedRuntime>,
) {
    if let Some(journal) = journal {
        run_journaled_feed(
            observer,
            "futures",
            url,
            sender,
            FUTURES_MARKET_STREAM_IDLE_TIMEOUT,
            proxy_url,
            journal,
            parse_journaled_futures,
            MarketFeedKind::Futures,
        )
        .await;
        return;
    }
    let (legacy_tx, mut legacy_rx) = mpsc::channel(1_024);
    let legacy_task = tokio::spawn(run_observed_feed(
        observer,
        "futures",
        move |connected_hook| {
            let url = url.clone();
            let sender = legacy_tx.clone();
            let proxy_url = proxy_url.clone();
            async move {
                subscribe_market_stream_observed(
                    url,
                    sender,
                    true,
                    FUTURES_MARKET_STREAM_IDLE_TIMEOUT,
                    proxy_url.as_deref(),
                    Some(&connected_hook),
                )
                .await
            }
        },
    ));
    while let Some(message) = legacy_rx.recv().await {
        if sender
            .send(FuturesIngressEvent::Stream(message))
            .await
            .is_err()
        {
            break;
        }
    }
    legacy_task.abort();
    let _ = legacy_task.await;
}

pub async fn run_depth_stream(
    url: String,
    sender: mpsc::Sender<DepthIngressEvent>,
    idle_timeout: Duration,
    proxy_url: Option<String>,
    observer: FeedObserver,
    journal: Option<JournaledFeedRuntime>,
) {
    if let Some(journal) = journal {
        run_journaled_feed(
            observer,
            "depth",
            url,
            sender,
            idle_timeout,
            proxy_url,
            journal,
            parse_journaled_depth,
            MarketFeedKind::Depth,
        )
        .await;
        return;
    }
    let (legacy_tx, mut legacy_rx) = mpsc::channel(1_024);
    let legacy_task = tokio::spawn(run_observed_feed(
        observer,
        "depth",
        move |connected_hook| {
            let url = url.clone();
            let sender = legacy_tx.clone();
            let proxy_url = proxy_url.clone();
            async move {
                subscribe_depth_stream_observed(
                    url,
                    sender,
                    idle_timeout,
                    proxy_url.as_deref(),
                    Some(&connected_hook),
                )
                .await
            }
        },
    ));
    while let Some(update) = legacy_rx.recv().await {
        if sender.send(DepthIngressEvent::Delta(update)).await.is_err() {
            break;
        }
    }
    legacy_task.abort();
    let _ = legacy_task.await;
}

pub async fn run_agg_trade_stream(
    url: String,
    sender: mpsc::Sender<AggTradeEvent>,
    idle_timeout: Duration,
    proxy_url: Option<String>,
    observer: FeedObserver,
    journal: Option<JournaledFeedRuntime>,
) {
    if let Some(journal) = journal {
        run_journaled_feed(
            observer,
            "agg trade",
            url,
            sender,
            idle_timeout,
            proxy_url,
            journal,
            parse_journaled_agg_trade,
            MarketFeedKind::AggTrade,
        )
        .await;
        return;
    }
    run_observed_feed(observer, "agg trade", move |connected_hook| {
        let url = url.clone();
        let sender = sender.clone();
        let proxy_url = proxy_url.clone();
        async move {
            subscribe_agg_trade_stream_observed(
                url,
                sender,
                idle_timeout,
                proxy_url.as_deref(),
                Some(&connected_hook),
            )
            .await
        }
    })
    .await;
}

pub async fn run_book_ticker_stream(
    url: String,
    sender: mpsc::Sender<BookTickerEvent>,
    idle_timeout: Duration,
    proxy_url: Option<String>,
    observer: FeedObserver,
    journal: Option<JournaledFeedRuntime>,
) {
    if let Some(journal) = journal {
        run_journaled_feed(
            observer,
            "book ticker",
            url,
            sender,
            idle_timeout,
            proxy_url,
            journal,
            parse_journaled_book_ticker,
            MarketFeedKind::BookTicker,
        )
        .await;
        return;
    }
    run_observed_feed(observer, "book ticker", move |connected_hook| {
        let url = url.clone();
        let sender = sender.clone();
        let proxy_url = proxy_url.clone();
        async move {
            subscribe_book_ticker_stream_observed(
                url,
                sender,
                idle_timeout,
                proxy_url.as_deref(),
                Some(&connected_hook),
            )
            .await
        }
    })
    .await;
}

pub async fn run_liquidation_order_stream(
    url: String,
    sender: mpsc::Sender<LiquidationOrderEvent>,
    idle_timeout: Duration,
    proxy_url: Option<String>,
    observer: FeedObserver,
    journal: Option<JournaledFeedRuntime>,
) {
    if let Some(journal) = journal {
        run_journaled_feed(
            observer,
            "liquidation",
            url,
            sender,
            idle_timeout,
            proxy_url,
            journal,
            parse_journaled_liquidation,
            MarketFeedKind::Liquidation,
        )
        .await;
        return;
    }
    run_observed_feed(observer, "liquidation", move |connected_hook| {
        let url = url.clone();
        let sender = sender.clone();
        let proxy_url = proxy_url.clone();
        async move {
            subscribe_liquidation_order_stream_observed(
                url,
                sender,
                idle_timeout,
                proxy_url.as_deref(),
                Some(&connected_hook),
            )
            .await
        }
    })
    .await;
}

async fn run_journaled_feed<T, Parse>(
    observer: FeedObserver,
    feed_label: &'static str,
    url: String,
    sender: mpsc::Sender<T>,
    idle_timeout: Duration,
    proxy_url: Option<String>,
    mut journal: JournaledFeedRuntime,
    parse: Parse,
    feed: MarketFeedKind,
) where
    T: Send + 'static,
    Parse: Fn(CommittedMarketRawFrame) -> anyhow::Result<T> + Copy + Send + Sync + 'static,
{
    let _lifecycle = ObservedFeedLifecycle::new(observer.clone());
    let mut backoff = ReconnectBackoff::new();
    loop {
        let connected_for = Instant::now();
        let connected_hook = observer.connection_established_hook();
        let mut heartbeat = match HeartbeatSettings::from_env() {
            Ok(settings) => settings,
            Err(error) => {
                if observe_reconnect_result(
                    &observer,
                    &mut backoff,
                    connected_for,
                    Err(error.context("invalid WebSocket heartbeat settings")),
                    feed_label,
                    Some(&mut journal.shutdown_rx),
                )
                .await
                {
                    return;
                }
                continue;
            }
        };
        heartbeat.fair_read_batch = journal.fair_read_batch;
        let generation_boundary_tx = journal.boundary_tx.clone();
        let result = subscribe_journaled_binance_stream(
            &url,
            &journal.ingress,
            &mut journal.reader,
            idle_timeout,
            proxy_url.as_deref(),
            Some(&connected_hook),
            heartbeat,
            Some(&mut journal.shutdown_rx),
            |previous, current| {
                let boundary_tx = generation_boundary_tx.clone();
                async move {
                    boundary_tx
                        .send(JournaledFeedBoundary {
                            feed,
                            generation_invalidated: true,
                        })
                        .await
                        .map_err(|_| {
                            anyhow::anyhow!(
                                "market tape generation boundary receiver closed ({previous}->{current})"
                            )
                        })
                }
            },
            |frame| {
                let parsed = parse(frame);
                let sender = sender.clone();
                async move {
                    sender
                        .send(parsed?)
                        .await
                        .map_err(|_| anyhow::anyhow!("journaled market feed downstream closed"))
                }
            },
        )
        .await;
        if *journal.shutdown_rx.borrow() {
            return;
        }
        if result.is_err() {
            let _ = journal
                .boundary_tx
                .send(JournaledFeedBoundary {
                    feed,
                    generation_invalidated: true,
                })
                .await;
        }
        if observe_reconnect_result(
            &observer,
            &mut backoff,
            connected_for,
            result,
            feed_label,
            Some(&mut journal.shutdown_rx),
        )
        .await
        {
            return;
        }
    }
}

fn journaled_text(
    frame: CommittedMarketRawFrame,
) -> anyhow::Result<(String, chrono::DateTime<Utc>)> {
    let received_at = frame
        .identity
        .as_ref()
        .context("journaled frame has no stable identity")?
        .received_at;
    let bytes = match frame.payload {
        RawMarketPayload::Text(bytes) | RawMarketPayload::Binary(bytes) => bytes,
        RawMarketPayload::None => anyhow::bail!("journaled data frame has no payload"),
    };
    Ok((
        String::from_utf8(bytes).context("journaled market payload is not UTF-8")?,
        received_at,
    ))
}

fn parse_journaled_futures(frame: CommittedMarketRawFrame) -> anyhow::Result<FuturesIngressEvent> {
    let source = frame.source;
    let (text, _) = journaled_text(frame)?;
    if source == Some(trading_core::market_ingress::MarketFrameSourceV1::RestRecovery) {
        return Ok(FuturesIngressEvent::RecoveryCandle(
            serde_json::from_str(&text).context("failed to parse recovered futures candle")?,
        ));
    }
    Ok(FuturesIngressEvent::Stream(MarketStreamMessage::Futures(
        parse_continuous_event(&text)?.data,
    )))
}

fn parse_journaled_depth(frame: CommittedMarketRawFrame) -> anyhow::Result<DepthIngressEvent> {
    let source = frame.source;
    let (text, received_at) = journaled_text(frame)?;
    if source == Some(trading_core::market_ingress::MarketFrameSourceV1::RestStateRecovery) {
        return Ok(DepthIngressEvent::RecoverySnapshot(
            serde_json::from_str(&text).context("failed to parse recovered depth snapshot")?,
        ));
    }
    let mut update = parse_depth_stream_event(&text)?;
    update.local_received_at = received_at;
    Ok(DepthIngressEvent::Delta(update))
}

fn parse_journaled_agg_trade(frame: CommittedMarketRawFrame) -> anyhow::Result<AggTradeEvent> {
    let identity = frame
        .identity
        .clone()
        .context("journaled aggregate trade has no stable identity")?;
    anyhow::ensure!(
        identity.feed == MarketFeedKind::AggTrade,
        "journaled aggregate trade has wrong feed identity"
    );
    let committed_frame = CommittedMarketFrameEvidenceV1::new(
        identity,
        frame.durable_at,
        frame
            .source
            .context("journaled aggregate trade has no frame source")?,
        frame.payload_sha256.clone(),
    )?;
    let (text, received_at) = journaled_text(frame)?;
    let mut event = parse_agg_trade_event(&text)?.data;
    event.local_received_at = received_at;
    event.committed_frame = Some(committed_frame);
    Ok(event)
}

fn parse_journaled_book_ticker(frame: CommittedMarketRawFrame) -> anyhow::Result<BookTickerEvent> {
    let (text, received_at) = journaled_text(frame)?;
    let mut event = parse_book_ticker_event(&text)?.data;
    event.local_received_at = received_at;
    Ok(event)
}

fn parse_journaled_liquidation(
    frame: CommittedMarketRawFrame,
) -> anyhow::Result<LiquidationOrderEvent> {
    let (text, received_at) = journaled_text(frame)?;
    let mut event = parse_liquidation_order_event(&text)?.data;
    event.local_received_at = received_at;
    Ok(event)
}

async fn run_observed_feed<Connect, Attempt>(
    observer: FeedObserver,
    feed_label: &'static str,
    mut connect: Connect,
) where
    Connect: FnMut(trading_infra::websocket_transport::ConnectionEstablishedHook) -> Attempt,
    Attempt: Future<Output = anyhow::Result<()>>,
{
    let _lifecycle = ObservedFeedLifecycle::new(observer.clone());
    let mut backoff = ReconnectBackoff::new();
    loop {
        let connected_for = Instant::now();
        let connected_hook = observer.connection_established_hook();
        let result = connect(connected_hook).await;
        let _ = observe_reconnect_result(
            &observer,
            &mut backoff,
            connected_for,
            result,
            feed_label,
            None,
        )
        .await;
    }
}

/// A task-scoped lifecycle aspect. Dropping an aborted or normally completed
/// stream future still produces the terminal lifecycle event exactly once.
struct ObservedFeedLifecycle {
    observer: FeedObserver,
}

impl ObservedFeedLifecycle {
    fn new(observer: FeedObserver) -> Self {
        Self { observer }
    }
}

impl Drop for ObservedFeedLifecycle {
    fn drop(&mut self) {
        self.observer.stopped();
    }
}

async fn observe_reconnect_result(
    observer: &FeedObserver,
    backoff: &mut ReconnectBackoff,
    connected_for: Instant,
    result: anyhow::Result<()>,
    feed_label: &str,
    mut shutdown: Option<&mut watch::Receiver<bool>>,
) -> bool {
    let (error, delay) = match result {
        Ok(()) => (
            anyhow::anyhow!("{feed_label} websocket stream ended"),
            Duration::ZERO,
        ),
        Err(error) => {
            let delay = backoff.record_failure(connected_for.elapsed());
            (error, delay)
        }
    };
    observer.disconnected(&error);
    observer.reconnect_scheduled(delay.as_millis() as u64, &error);
    if backoff.should_log_warning() {
        debug!(
            "liquidity {feed_label} websocket reconnecting in {}s after error: {error:#}",
            delay.as_secs()
        );
    }
    if !delay.is_zero() {
        if let Some(shutdown_rx) = shutdown.as_mut() {
            tokio::select! {
                _ = time::sleep(delay) => {}
                changed = shutdown_rx.changed() => {
                    if changed.is_err() || *shutdown_rx.borrow() {
                        return true;
                    }
                }
            }
        } else {
            time::sleep(delay).await;
        }
    }
    false
}

#[derive(Debug, Clone)]
struct ReconnectBackoff {
    failures: u32,
}

impl ReconnectBackoff {
    fn new() -> Self {
        Self { failures: 0 }
    }

    fn record_failure(&mut self, connected_for: Duration) -> Duration {
        if connected_for >= Duration::from_secs(30) {
            self.failures = 0;
        }
        self.failures = self.failures.saturating_add(1);
        reconnect_delay_for_attempt(self.failures)
    }

    fn should_log_warning(&self) -> bool {
        self.failures <= 3 || self.failures.is_multiple_of(5)
    }
}

pub(crate) fn reconnect_delay_for_attempt(attempt: u32) -> Duration {
    let capped = attempt.saturating_sub(1).min(5);
    Duration::from_secs(2_u64.saturating_pow(capped).clamp(1, 30))
}

pub fn push_closed_candle(buffer: &mut RollingBuffer<Candle>, candle: Candle) {
    if buffer
        .last()
        .is_some_and(|last| last.close_time == candle.close_time)
    {
        return;
    }
    buffer.push(candle);
}

pub fn merge_closed_candle_seed(buffer: &mut RollingBuffer<Candle>, seed: Vec<Candle>) {
    merge_closed_candle_seed_at(buffer, seed, Utc::now().timestamp_millis());
}

pub fn merge_closed_candle_seed_at(
    buffer: &mut RollingBuffer<Candle>,
    seed: Vec<Candle>,
    now_ms: i64,
) {
    let mut candles = buffer.values();
    candles.extend(
        seed.into_iter()
            .filter(|candle| candle.is_closed && candle.close_time <= now_ms),
    );
    candles.sort_by_key(|candle| candle.close_time);
    candles.dedup_by_key(|candle| candle.close_time);

    let keep_from = candles.len().saturating_sub(buffer.cap());
    let mut merged = RollingBuffer::new(buffer.cap());
    for candle in candles.into_iter().skip(keep_from) {
        merged.push(candle);
    }
    *buffer = merged;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClosedCandleHistoryQuality {
    pub closed_count_10m: usize,
    pub last_closed_age_ms: Option<i64>,
    pub gap_count_10m: usize,
    pub needs_refresh: bool,
}

pub fn closed_candle_history_quality(
    buffer: &RollingBuffer<Candle>,
    now_ms: i64,
) -> ClosedCandleHistoryQuality {
    let cutoff_ms = now_ms.saturating_sub(600_000);
    let mut close_times = buffer
        .iter()
        .filter(|candle| {
            candle.is_closed && candle.close_time <= now_ms && candle.close_time >= cutoff_ms
        })
        .map(|candle| candle.close_time)
        .collect::<Vec<_>>();
    close_times.sort_unstable();
    close_times.dedup();
    let gap_count_10m = close_times
        .windows(2)
        .map(|pair| {
            pair[1]
                .saturating_sub(pair[0])
                .div_euclid(60_000)
                .saturating_sub(1)
        })
        .sum::<i64>()
        .max(0) as usize;
    let last_closed_age_ms = close_times
        .last()
        .map(|close_time| now_ms.saturating_sub(*close_time).max(0));
    let needs_refresh = gap_count_10m > 0
        || last_closed_age_ms.is_none_or(|age_ms| age_ms > 90_000)
        || close_times.len() < 9;
    ClosedCandleHistoryQuality {
        closed_count_10m: close_times.len(),
        last_closed_age_ms,
        gap_count_10m,
        needs_refresh,
    }
}

pub fn apply_futures_message(
    buffer: &mut RollingBuffer<Candle>,
    live_candle: &mut Option<Candle>,
    message: MarketStreamMessage,
) -> anyhow::Result<bool> {
    if let MarketStreamMessage::Futures(event) = message {
        let candle = candle_from_kline(&event.kline)?;
        if candle.is_closed {
            push_closed_candle(buffer, candle.clone());
        }
        *live_candle = Some(candle);
        return Ok(true);
    }
    Ok(false)
}

pub fn agg_trade_sample_from_event(event: &AggTradeEvent) -> Option<AggTradeSample> {
    Some(AggTradeSample {
        aggregate_trade_id: event.aggregate_trade_id,
        first_trade_id: event.first_trade_id,
        last_trade_id: event.last_trade_id,
        ts: chrono::DateTime::<Utc>::from_timestamp_millis(event.trade_time)?,
        price: event.price.parse().ok()?,
        quantity: event.quantity.parse().ok()?,
        aggressive_buy: !event.is_buyer_maker,
        exchange_event_time: chrono::DateTime::<Utc>::from_timestamp_millis(event.event_time),
        transaction_time: chrono::DateTime::<Utc>::from_timestamp_millis(event.trade_time),
        local_received_at: event.local_received_at,
        committed_frame: event.committed_frame.clone(),
    })
}

pub fn liquidation_sample_from_event(event: &LiquidationOrderEvent) -> Option<LiquidationSample> {
    let quantity = event.quantity_f64()?;
    let avg_price = event.avg_price_f64()?;
    Some(LiquidationSample {
        ts: chrono::DateTime::<Utc>::from_timestamp_millis(event.order.trade_time)?,
        symbol: event.symbol().to_string(),
        side: event.side().to_string(),
        quantity,
        avg_price,
        notional_usdt: quantity * avg_price,
        is_long_liquidation: event.is_long_liquidation(),
        exchange_event_time: chrono::DateTime::<Utc>::from_timestamp_millis(event.event_time),
        transaction_time: chrono::DateTime::<Utc>::from_timestamp_millis(event.order.trade_time),
        local_received_at: event.local_received_at,
    })
}

#[cfg(test)]
mod tests {
    use super::{
        DepthIngressEvent, FuturesIngressEvent, ReconnectBackoff, agg_trade_sample_from_event,
        closed_candle_history_quality, liquidation_sample_from_event, merge_closed_candle_seed,
        merge_closed_candle_seed_at, parse_journaled_agg_trade, parse_journaled_depth,
        parse_journaled_futures, reconnect_delay_for_attempt,
    };
    use chrono::Utc;
    use std::time::Duration;
    use trading_core::{
        market_data::Candle,
        market_ingress::{MarketFeedKind, MarketFrameIdentityV1, MarketFrameSourceV1},
        rolling_buffer::RollingBuffer,
    };
    use trading_infra::{
        binance_ws::{AggTradeEvent, LiquidationOrderEvent, LiquidationOrderPayload},
        market_tape::{CommittedMarketRawFrame, MarketRawRecordKindV1, RawMarketPayload},
        orderbook::{DepthSnapshot, OrderBookLevel},
    };

    fn recovery_frame(
        feed: MarketFeedKind,
        source: MarketFrameSourceV1,
        payload: Vec<u8>,
    ) -> CommittedMarketRawFrame {
        let received_at = Utc::now();
        CommittedMarketRawFrame {
            kind: MarketRawRecordKindV1::Data,
            feed,
            symbol: "BTCUSDT".into(),
            connection_generation: 7,
            identity: Some(MarketFrameIdentityV1::new(feed, "BTCUSDT", 1, 7, received_at).unwrap()),
            durable_at: received_at,
            source: Some(source),
            payload: RawMarketPayload::Text(payload),
            payload_sha256: "test".into(),
            reason: None,
        }
    }

    #[test]
    fn depth_rest_snapshot_is_decoded_as_a_recovery_event_from_committed_tape() {
        let snapshot = DepthSnapshot {
            last_update_id: 42,
            bids: vec![OrderBookLevel {
                price: 100.0,
                quantity: 2.0,
            }],
            asks: vec![],
        };
        let event = parse_journaled_depth(recovery_frame(
            MarketFeedKind::Depth,
            MarketFrameSourceV1::RestStateRecovery,
            serde_json::to_vec(&snapshot).unwrap(),
        ))
        .unwrap();
        let DepthIngressEvent::RecoverySnapshot(decoded) = event else {
            panic!("expected recovery snapshot")
        };
        assert_eq!(decoded, snapshot);
    }

    #[test]
    fn futures_rest_candle_is_decoded_as_a_recovery_event_from_committed_tape() {
        let candle = Candle {
            open_time: 1,
            close_time: 2,
            open: 100.0,
            high: 101.0,
            low: 99.0,
            close: 100.5,
            volume: 4.0,
            is_closed: true,
        };
        let event = parse_journaled_futures(recovery_frame(
            MarketFeedKind::Futures,
            MarketFrameSourceV1::RestRecovery,
            serde_json::to_vec(&candle).unwrap(),
        ))
        .unwrap();
        let FuturesIngressEvent::RecoveryCandle(decoded) = event else {
            panic!("expected recovery candle")
        };
        assert_eq!(decoded, candle);
    }

    #[test]
    fn aggregate_trade_normalization_preserves_execution_id_range_and_clocks() {
        let received_at = Utc::now();
        let event = AggTradeEvent {
            aggregate_trade_id: Some(42),
            first_trade_id: Some(1001),
            last_trade_id: Some(1004),
            event_time: 1_710_000_000_000,
            symbol: "BTCUSDT".into(),
            price: "100.5".into(),
            quantity: "2.25".into(),
            is_buyer_maker: false,
            trade_time: 1_710_000_000_100,
            local_received_at: received_at,
            committed_frame: None,
        };

        let sample = agg_trade_sample_from_event(&event).expect("valid trade should normalize");
        assert_eq!(sample.aggregate_trade_id, Some(42));
        assert_eq!(sample.first_trade_id, Some(1001));
        assert_eq!(sample.last_trade_id, Some(1004));
        assert_eq!(
            sample.exchange_event_time.unwrap().timestamp_millis(),
            event.event_time
        );
        assert_eq!(
            sample.transaction_time.unwrap().timestamp_millis(),
            event.trade_time
        );
        assert_eq!(sample.local_received_at, received_at);
        assert!(sample.aggressive_buy);
        assert!(sample.committed_frame.is_none());
    }

    #[test]
    fn journaled_aggregate_trade_preserves_committed_frame_evidence() {
        let received_at = Utc::now();
        let durable_at = received_at + chrono::Duration::milliseconds(5);
        let mut frame = recovery_frame(
            MarketFeedKind::AggTrade,
            MarketFrameSourceV1::WebSocket,
            br#"{"stream":"btcusdt@aggTrade","data":{"a":42,"f":1001,"l":1004,"E":1710000000000,"s":"BTCUSDT","p":"100.5","q":"2.25","m":false,"T":1710000000100}}"#.to_vec(),
        );
        frame.identity = Some(
            MarketFrameIdentityV1::new(MarketFeedKind::AggTrade, "BTCUSDT", 91, 7, received_at)
                .unwrap(),
        );
        frame.durable_at = durable_at;
        frame.payload_sha256 = "a".repeat(64);

        let event = parse_journaled_agg_trade(frame).unwrap();
        let sample = agg_trade_sample_from_event(&event).unwrap();
        let committed = sample.committed_frame.unwrap();
        assert_eq!(committed.identity.ingress_sequence, 91);
        assert_eq!(committed.identity.connection_generation, 7);
        assert_eq!(committed.identity.received_at, received_at);
        assert_eq!(committed.durable_at, durable_at);
        assert_eq!(committed.source, MarketFrameSourceV1::WebSocket);
        assert_eq!(committed.payload_sha256, "a".repeat(64));
    }

    #[test]
    fn deferred_candle_seed_merges_without_reordering_live_candles() {
        let mut buffer = RollingBuffer::new(3);
        buffer.push(Candle {
            open_time: 3,
            close_time: 3,
            open: 103.0,
            high: 103.0,
            low: 103.0,
            close: 103.0,
            volume: 1.0,
            is_closed: true,
        });
        merge_closed_candle_seed(
            &mut buffer,
            vec![
                Candle {
                    open_time: 1,
                    close_time: 1,
                    open: 101.0,
                    high: 101.0,
                    low: 101.0,
                    close: 101.0,
                    volume: 1.0,
                    is_closed: true,
                },
                Candle {
                    open_time: 2,
                    close_time: 2,
                    open: 102.0,
                    high: 102.0,
                    low: 102.0,
                    close: 102.0,
                    volume: 1.0,
                    is_closed: true,
                },
            ],
        );

        assert_eq!(
            buffer
                .values()
                .iter()
                .map(|candle| candle.close_time)
                .collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
    }

    #[test]
    fn closed_candle_quality_detects_internal_gap_and_stale_tail() {
        let now_ms = 1_700_000_660_000_i64;
        let mut buffer = RollingBuffer::new(16);
        for minute in [0_i64, 1, 2, 4, 5, 6, 7, 8, 9] {
            let close_time = 1_700_000_000_000 + minute * 60_000;
            buffer.push(Candle {
                open_time: close_time - 59_999,
                close_time,
                open: 100.0,
                high: 100.0,
                low: 100.0,
                close: 100.0,
                volume: 1.0,
                is_closed: true,
            });
        }

        let quality = closed_candle_history_quality(&buffer, now_ms);

        assert_eq!(quality.gap_count_10m, 1);
        assert_eq!(quality.last_closed_age_ms, Some(120_000));
        assert!(quality.needs_refresh);
    }

    #[test]
    fn causal_seed_merge_ignores_unclosed_and_future_candles() {
        let now_ms = 1_700_000_120_000_i64;
        let mut buffer = RollingBuffer::new(8);
        merge_closed_candle_seed_at(
            &mut buffer,
            vec![
                Candle {
                    open_time: now_ms - 120_000,
                    close_time: now_ms - 60_001,
                    open: 100.0,
                    high: 101.0,
                    low: 99.0,
                    close: 100.5,
                    volume: 1.0,
                    is_closed: true,
                },
                Candle {
                    open_time: now_ms - 60_000,
                    close_time: now_ms - 1,
                    open: 100.5,
                    high: 101.0,
                    low: 100.0,
                    close: 100.8,
                    volume: 1.0,
                    is_closed: false,
                },
                Candle {
                    open_time: now_ms,
                    close_time: now_ms + 59_999,
                    open: 100.8,
                    high: 101.0,
                    low: 100.0,
                    close: 100.9,
                    volume: 1.0,
                    is_closed: true,
                },
            ],
            now_ms,
        );

        assert_eq!(buffer.len(), 1);
        assert_eq!(buffer.last().unwrap().close_time, now_ms - 60_001);
    }

    #[test]
    fn websocket_reconnect_delay_uses_capped_exponential_backoff() {
        assert_eq!(reconnect_delay_for_attempt(1), Duration::from_secs(1));
        assert_eq!(reconnect_delay_for_attempt(2), Duration::from_secs(2));
        assert_eq!(reconnect_delay_for_attempt(3), Duration::from_secs(4));
        assert_eq!(reconnect_delay_for_attempt(6), Duration::from_secs(30));
        assert_eq!(reconnect_delay_for_attempt(20), Duration::from_secs(30));
    }

    #[test]
    fn websocket_backoff_resets_after_stable_connection() {
        let mut backoff = ReconnectBackoff::new();
        assert_eq!(
            backoff.record_failure(Duration::from_secs(0)),
            Duration::from_secs(1)
        );
        assert_eq!(
            backoff.record_failure(Duration::from_secs(0)),
            Duration::from_secs(2)
        );
        assert_eq!(
            backoff.record_failure(Duration::from_secs(31)),
            Duration::from_secs(1)
        );
    }

    #[test]
    fn liquidation_sample_from_force_order_event_marks_long_and_short_liquidations() {
        let now = Utc::now();
        let sell_event = LiquidationOrderEvent {
            event_type: "forceOrder".to_string(),
            event_time: 1_710_000_000_000,
            order: LiquidationOrderPayload {
                symbol: "BTCUSDT".to_string(),
                side: "SELL".to_string(),
                quantity: "0.50".to_string(),
                price: "64000.0".to_string(),
                avg_price: "63950.0".to_string(),
                trade_time: 1_710_000_000_100,
            },
            local_received_at: now,
        };
        let buy_event = LiquidationOrderEvent {
            order: LiquidationOrderPayload {
                side: "BUY".to_string(),
                ..sell_event.order.clone()
            },
            ..sell_event.clone()
        };

        let sell = liquidation_sample_from_event(&sell_event).expect("SELL should parse");
        let buy = liquidation_sample_from_event(&buy_event).expect("BUY should parse");

        assert!(sell.is_long_liquidation);
        assert!(!buy.is_long_liquidation);
        assert_eq!(sell.notional_usdt, 31_975.0);
        assert_eq!(buy.notional_usdt, 31_975.0);
    }
}
