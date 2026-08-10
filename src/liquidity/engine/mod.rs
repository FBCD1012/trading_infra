mod bootstrap;
mod events;
mod ingest;
mod signals;
mod snapshot;
mod state;

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use chrono::{DateTime, Utc};
use tokio::{
    sync::{Mutex, broadcast, mpsc, watch},
    task::JoinHandle,
    time,
};
use tracing::{debug, warn};

use self::{
    bootstrap::{build_initial_snapshot, snapshot_once_detailed as snapshot_once_detailed_impl},
    events::build_api_events,
    ingest::{
        agg_trade_sample_from_event, apply_futures_message, liquidation_sample_from_event,
        merge_closed_candle_seed, run_agg_trade_stream, run_book_ticker_stream, run_depth_stream,
        run_futures_stream, run_liquidation_order_stream,
    },
    signals::{detect_high_signal, update_pinned_signal},
    snapshot::build_engine_snapshot,
};
use crate::{
    buffer::rolling::RollingBuffer,
    config::Config,
    exchange::{
        binance_depth::depth_stream_name,
        binance_rest::BinanceRestClient,
        binance_ws::{
            AggTradeEvent, BookTickerEvent, build_agg_trade_stream_name,
            build_book_ticker_stream_name, build_continuous_stream_name,
            build_liquidation_order_stream_name, combined_stream_url, single_stream_url,
        },
    },
    liquidity::{
        domain::types::{DataConfidence, LiquidityMap, OrderBookStatus},
        microstructure::{
            DepthBehaviorSnapshotV1, DepthBehaviorWindowAccumulator, DepthDeltaTapeMetadata,
            DepthDeltaTapeRow, DepthLevel, PriceBucketSide, classify_depth_delta_levels,
        },
        monitor::{AggTradeSample, MinuteVolumeBuckets},
        orderbook::OrderBook,
        service::contracts::{
            AggTradeSnapshot, BookTickerSnapshot, HighSignalDisplayMode, HighSignalSnapshot,
            LiquidityApiEventV1, LiquidityApiSnapshotV1, LiquidityFeedKind,
            LiquidityLatencySnapshot, LiquiditySnapshotPayloadV1, MarketClockSnapshot,
            PinnedHighSignalSnapshot,
        },
        tape_recorder::{DepthTapeRecorder, DepthTapeRecorderConfig},
        wall_state::WallStateStore,
    },
    open_interest::{
        OiRefreshOutcome, oi_refresh_retry_delays, oi_refresh_timeout, spawn_open_interest_refresh,
    },
};
use state::LiquidityEngineState;

const FUTURES_MARKET_WS_BASE: &str = "wss://fstream.binance.com/market";
const FUTURES_PUBLIC_WS_BASE: &str = "wss://fstream.binance.com/public";
const DEPTH_LIMIT: usize = 1000;
const ORDERBOOK_RESYNC_FIRST_BACKOFF: Duration = Duration::from_secs(1);
const ORDERBOOK_RESYNC_SECOND_BACKOFF: Duration = Duration::from_secs(2);
const ORDERBOOK_RESYNC_MAX_BACKOFF: Duration = Duration::from_secs(5);
const REST_FALLBACK_MIN_INTERVAL: Duration = Duration::from_secs(1);
const REST_FALLBACK_RATE_LIMIT_COOLDOWN: Duration = Duration::from_secs(60);
const LIQUIDITY_SCHEMA_VERSION: &str = "v1";
const FUTURES_SEED_RETRY_MAX_DELAY: Duration = Duration::from_secs(60);

type AggTradeRestFallbackResult = Result<AggTradeEvent, String>;
type BookTickerRestFallbackResult = Result<BookTickerEvent, String>;

pub(crate) fn futures_seed_retry_delay(attempt: u32) -> Duration {
    let delay_secs = match attempt {
        0 => 1,
        1 => 5,
        2 => 15,
        3 => 30,
        _ => FUTURES_SEED_RETRY_MAX_DELAY.as_secs(),
    };
    Duration::from_secs(delay_secs).min(FUTURES_SEED_RETRY_MAX_DELAY)
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct FeedTiming {
    feed: LiquidityFeedKind,
    exchange_event_time: Option<DateTime<Utc>>,
    transaction_time: Option<DateTime<Utc>>,
    local_received_at: Option<DateTime<Utc>>,
}

pub type PinnedHighSignal = PinnedHighSignalSnapshot;

#[derive(Debug, Clone, PartialEq)]
pub struct LiquidityEngineSnapshot {
    pub generated_at: DateTime<Utc>,
    pub symbol: String,
    pub refresh_ms: u64,
    pub map: LiquidityMap,
    pub high_signal: Option<HighSignalSnapshot>,
    pub pinned_high_signal: Option<PinnedHighSignal>,
    pub latency: LiquidityLatencySnapshot,
    pub market_clock: MarketClockSnapshot,
    pub signal_age_ms: Option<i64>,
    pub is_execution_grade: bool,
    pub book_ticker: Option<BookTickerSnapshot>,
    pub recent_agg_trades: Vec<AggTradeSnapshot>,
    pub depth_behavior: Option<DepthBehaviorSnapshotV1>,
    pub open_interest: crate::open_interest::OpenInterestSnapshotV1,
}

pub struct LiquidityWatchHandle {
    snapshot_rx: watch::Receiver<LiquidityEngineSnapshot>,
    event_rx: broadcast::Receiver<LiquidityApiEventV1>,
    event_tx: broadcast::Sender<LiquidityApiEventV1>,
    runtime: Arc<Mutex<Option<LiquidityRuntime>>>,
}

struct LiquidityTaskSet {
    shutdown_tx: watch::Sender<bool>,
    abort_tasks: Vec<JoinHandle<()>>,
    drain_tasks: Vec<JoinHandle<()>>,
}

struct LiquidityRuntime {
    tasks: LiquidityTaskSet,
    maintenance: crate::storage::StorageMaintenance,
    maintenance_task: JoinHandle<()>,
}

impl LiquidityTaskSet {
    async fn shutdown(self) -> anyhow::Result<()> {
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

impl LiquidityRuntime {
    async fn shutdown(self) -> anyhow::Result<()> {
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

    #[cfg(test)]
    pub(crate) fn from_parts_for_tests(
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

#[derive(Debug, Clone, PartialEq, Eq)]
struct LiquidityStreamUrls {
    futures: String,
    depth: String,
    trade: String,
    liquidation: String,
    book_ticker: String,
}

pub async fn snapshot_once(config: Config) -> anyhow::Result<LiquidityApiSnapshotV1> {
    let snapshot = snapshot_once_detailed(config, 0).await?;
    Ok(snapshot.to_api_snapshot())
}

pub async fn snapshot_once_detailed(
    config: Config,
    refresh_ms: u64,
) -> anyhow::Result<LiquidityEngineSnapshot> {
    snapshot_once_detailed_impl(config, refresh_ms, DEPTH_LIMIT).await
}

pub async fn watch(config: Config, interval_ms: u64) -> anyhow::Result<LiquidityWatchHandle> {
    let refresh_ms = interval_ms.clamp(250, 3_000);
    let rest = BinanceRestClient::with_proxy(config.liquidity.binance_proxy_url.as_deref());

    // Do not make the HTTP service wait for Binance REST warmup. DNS or REST
    // outages are expected to degrade readiness temporarily, not prevent the
    // service from binding its health/snapshot endpoints. The driver retries
    // the depth snapshot, while the historical candle seed is merged when it
    // eventually arrives.
    let futures_1m = RollingBuffer::new(config.lookback.kline_1m);
    let orderbook = None;
    let state_last_resync_attempt = Instant::now();

    let (futures_tx, mut futures_rx) = mpsc::channel(256);
    let (depth_tx, mut depth_rx) = mpsc::channel(1024);
    let (trade_tx, mut trade_rx) = mpsc::channel(4096);
    let (liquidation_tx, mut liquidation_rx) = mpsc::channel(1024);
    let (book_ticker_tx, mut book_ticker_rx) = mpsc::channel(4096);
    let (agg_trade_rest_tx, mut agg_trade_rest_rx) = mpsc::channel::<AggTradeRestFallbackResult>(8);
    let (book_ticker_rest_tx, mut book_ticker_rest_rx) =
        mpsc::channel::<BookTickerRestFallbackResult>(8);
    let (oi_refresh_tx, mut oi_refresh_rx) = mpsc::channel::<OiRefreshOutcome>(1);

    let urls = build_liquidity_stream_urls(&config);
    let binance_proxy_url = config.liquidity.binance_proxy_url.clone();

    let (futures_seed_tx, mut futures_seed_rx) = mpsc::channel(1);
    let seed_rest = rest.clone();
    let seed_pair = config.futures_pair.clone();
    let seed_contract_type = config.futures_contract_type.clone();
    let seed_limit = config.lookback.kline_1m;
    let bootstrap_task = tokio::spawn(async move {
        let mut attempt = 0u32;
        loop {
            match seed_rest
                .fetch_continuous_klines(&seed_pair, &seed_contract_type, "1m", seed_limit)
                .await
            {
                Ok(seed) if !seed.is_empty() => {
                    if futures_seed_tx.send(seed).await.is_err() {
                        break;
                    }
                    break;
                }
                Ok(_) => warn!(
                    "deferred futures 1m seed returned no candles; retrying in {}s",
                    futures_seed_retry_delay(attempt).as_secs()
                ),
                Err(err) => warn!(
                    "deferred futures 1m seed unavailable; retrying in {}s: {err:#}",
                    futures_seed_retry_delay(attempt).as_secs()
                ),
            }
            time::sleep(futures_seed_retry_delay(attempt)).await;
            attempt = attempt.saturating_add(1);
        }
    });

    let mut tasks = vec![
        bootstrap_task,
        tokio::spawn(run_futures_stream(
            urls.futures,
            futures_tx,
            binance_proxy_url.clone(),
        )),
        tokio::spawn(run_depth_stream(
            urls.depth,
            depth_tx,
            depth_websocket_idle_timeout(&config),
            binance_proxy_url.clone(),
        )),
        tokio::spawn(run_agg_trade_stream(
            urls.trade,
            trade_tx,
            agg_trade_websocket_idle_timeout(&config),
            binance_proxy_url.clone(),
        )),
        tokio::spawn(run_liquidation_order_stream(
            urls.liquidation,
            liquidation_tx,
            liquidation_websocket_idle_timeout(&config),
            binance_proxy_url.clone(),
        )),
    ];
    let (storage_maintenance, storage_maintenance_task) =
        crate::storage::StorageMaintenance::start(64);
    if config.liquidity.enable_book_ticker {
        tasks.push(tokio::spawn(run_book_ticker_stream(
            urls.book_ticker,
            book_ticker_tx,
            book_ticker_websocket_idle_timeout(&config),
            binance_proxy_url.clone(),
        )));
    }

    let mut state = LiquidityEngineState {
        futures_1m,
        live_candle: None,
        orderbook,
        needs_orderbook_resync: false,
        last_resync_attempt: state_last_resync_attempt,
        orderbook_resync_failures: 0,
        last_agg_trade_rest_attempt: Instant::now() - REST_FALLBACK_MIN_INTERVAL,
        last_book_ticker_rest_attempt: Instant::now() - REST_FALLBACK_MIN_INTERVAL,
        last_wall_state_save_attempt: Instant::now()
            - Duration::from_secs(config.liquidity.wall_state_save_interval_secs),
        wall_state: WallStateStore::load(&config.liquidity.wall_state_path),
        trade_buffer: RollingBuffer::new(20_000),
        realized_volatility: crate::liquidity::volatility::RealizedVolatilityTracker::default(),
        minute_volume_buckets: MinuteVolumeBuckets::new(24 * 60 + 1),
        liquidation_buffer: RollingBuffer::new(2_000),
        depth_history: RollingBuffer::new(600),
        last_depth_delta_tape_at: None,
        depth_behavior_windows: DepthBehaviorWindowAccumulator::new(
            config
                .microstructure_samples
                .depth_behavior_window_secs
                .clone(),
        ),
        latest_depth_behavior: None,
        pinned_signal: None,
        latest_book_ticker: None,
        open_interest: crate::open_interest::OpenInterestFeedState::default(),
    };
    state.needs_orderbook_resync = state.orderbook.is_none();

    let initial_snapshot = build_initial_snapshot(&config, &mut state, refresh_ms);

    let (snapshot_tx, snapshot_rx) = watch::channel(initial_snapshot.clone());
    let (event_tx, _) = broadcast::channel(256);
    let event_rx = event_tx.subscribe();
    let (shutdown_tx, mut shutdown_rx) = watch::channel(false);

    for event in build_api_events(None, &initial_snapshot) {
        let _ = event_tx.send(event);
    }

    let driver_config = config.clone();
    let event_tx_driver = event_tx.clone();
    let storage_maintenance_driver = storage_maintenance.clone();
    let depth_tape_recorder =
        DepthTapeRecorder::start(DepthTapeRecorderConfig::from_config(&config));
    let driver_task = tokio::spawn(async move {
        let mut refresh_tick = time::interval(Duration::from_millis(refresh_ms));
        refresh_tick.set_missed_tick_behavior(time::MissedTickBehavior::Delay);
        let mut previous_snapshot = initial_snapshot;
        let mut agg_trade_rest_in_flight = false;
        let mut book_ticker_rest_in_flight = false;
        let mut agg_trade_rest_failures: u32 = 0;
        let mut book_ticker_rest_failures: u32 = 0;
        let mut agg_trade_rest_retry_delay = REST_FALLBACK_MIN_INTERVAL;
        let mut book_ticker_rest_retry_delay = REST_FALLBACK_MIN_INTERVAL;
        let mut oi_refresh_tick = time::interval(Duration::from_secs(
            driver_config.oi.refresh_interval_secs.max(1),
        ));
        oi_refresh_tick.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
        let mut oi_refresh_in_flight = false;

        loop {
            tokio::select! {
                changed = shutdown_rx.changed() => {
                    if changed.is_err() || *shutdown_rx.borrow() {
                        break;
                    }
                }
                _ = oi_refresh_tick.tick() => {
                    if !oi_refresh_in_flight {
                        oi_refresh_in_flight = true;
                        spawn_open_interest_refresh(
                            rest.clone(),
                            driver_config.futures_pair.clone(),
                            oi_refresh_timeout(&driver_config),
                            oi_refresh_retry_delays(&driver_config),
                            oi_refresh_tx.clone(),
                        );
                    }
                }
                Some(outcome) = oi_refresh_rx.recv() => {
                    oi_refresh_in_flight = false;
                    let attempts = outcome.attempts;
                    let error = outcome.error.clone();
                    let recovered = outcome.point.is_some() && attempts > 1;
                    state.open_interest.apply(outcome);
                    if recovered {
                        debug!(attempts, "shared open interest refresh recovered");
                    } else if let Some(error) = error {
                        warn!(attempts, "shared open interest refresh failed; retaining last good point: {error}");
                    }
                    let next_snapshot = build_engine_snapshot(
                        &driver_config,
                        refresh_ms,
                        &mut state,
                    );
                    emit_engine_snapshot(
                        &snapshot_tx,
                        &event_tx_driver,
                        &mut previous_snapshot,
                        next_snapshot,
                    );
                }
                Some(seed) = futures_seed_rx.recv() => {
                    merge_closed_candle_seed(&mut state.futures_1m, seed);
                    let next_snapshot = build_engine_snapshot(
                        &driver_config,
                        refresh_ms,
                        &mut state,
                    );
                    emit_engine_snapshot(
                        &snapshot_tx,
                        &event_tx_driver,
                        &mut previous_snapshot,
                        next_snapshot,
                    );
                }
                Some(message) = futures_rx.recv() => {
                    match apply_futures_message(&mut state.futures_1m, &mut state.live_candle, message) {
                        Ok(_) => {}
                        Err(err) => warn!("failed to decode liquidity futures candle: {err:#}"),
                    }
                }
                Some(update) = depth_rx.recv() => {
                    match state.orderbook.as_mut() {
                        Some(book) => {
                            let old_bids = book.bids();
                            let old_asks = book.asks();
                            let update_received_at = update.local_received_at;
                            let tape_metadata = DepthDeltaTapeMetadata {
                                schema_version: "depth.v3".to_string(),
                                observation_id: format!(
                                    "depth:{}:{}",
                                    driver_config.futures_pair, update.final_update_id
                                ),
                                symbol: driver_config.futures_pair.clone(),
                                exchange_event_time_ms: Some(update.event_time),
                                transaction_time_ms: update.transaction_time,
                                received_time_ms: update_received_at.timestamp_millis(),
                                first_update_id: update.first_update_id,
                                final_update_id: update.final_update_id,
                                previous_final_update_id: update.previous_final_update_id,
                            };
                            let since = state
                                .last_depth_delta_tape_at
                                .unwrap_or(update_received_at - chrono::Duration::seconds(1));
                            if !book.apply_update(update) {
                                state.needs_orderbook_resync = true;
                            } else {
                                let rows = build_depth_delta_tape_rows(
                                    update_received_at.timestamp_millis(),
                                    &tape_metadata,
                                    &old_bids,
                                    &old_asks,
                                    &book.bids(),
                                    &book.asks(),
                                    &state.trade_buffer,
                                    since,
                                    update_received_at,
                                );
                                if !rows.is_empty() {
                                    let depth_path = std::path::PathBuf::from(
                                        &driver_config.alert.depth_delta_tape_csv_path,
                                    );
                                    let behavior_rows = state
                                        .depth_behavior_windows
                                        .observe(update_received_at.timestamp_millis(), &rows);
                                    if let Some(latest) = behavior_rows.iter().max_by_key(|row| {
                                        (
                                            row.window_start_ms.saturating_add(
                                                i64::try_from(row.window_secs)
                                                    .unwrap_or(i64::MAX)
                                                    .saturating_mul(1_000),
                                            ),
                                            u64::MAX - row.window_secs,
                                        )
                                    }) {
                                        state.latest_depth_behavior =
                                            Some(DepthBehaviorSnapshotV1::from_window(latest));
                                    }
                                    let behavior_path = std::path::PathBuf::from(
                                        &driver_config.alert.depth_behavior_windows_csv_path,
                                    );
                                    depth_tape_recorder.try_record(rows, behavior_rows);
                                    storage_maintenance_driver.enqueue(
                                        depth_path,
                                        crate::storage::StorageRetention {
                                            max_file_bytes: driver_config.storage.max_file_bytes,
                                            max_archives: driver_config.storage.max_archives,
                                        },
                                        std::path::PathBuf::from("logs"),
                                        driver_config.storage.research_budget_bytes.saturating_mul(3) / 4,
                                        vec![
                                            std::path::PathBuf::from(
                                                &driver_config.alert.depth_delta_tape_csv_path,
                                            ),
                                            std::path::PathBuf::from(
                                                &driver_config.alert.depth_behavior_windows_csv_path,
                                            ),
                                        ],
                                        std::path::PathBuf::from(&driver_config.slo.artifacts_dir),
                                    );
                                    storage_maintenance_driver.enqueue(
                                        behavior_path,
                                        crate::storage::StorageRetention {
                                            max_file_bytes: driver_config.storage.max_file_bytes,
                                            max_archives: driver_config.storage.max_archives,
                                        },
                                        std::path::PathBuf::from("logs"),
                                        driver_config.storage.research_budget_bytes.saturating_mul(3) / 4,
                                        vec![
                                            std::path::PathBuf::from(
                                                &driver_config.alert.depth_delta_tape_csv_path,
                                            ),
                                            std::path::PathBuf::from(
                                                &driver_config.alert.depth_behavior_windows_csv_path,
                                            ),
                                        ],
                                        std::path::PathBuf::from(&driver_config.slo.artifacts_dir),
                                    );
                                }
                                state.last_depth_delta_tape_at = Some(update_received_at);
                            }
                        }
                        None => state.needs_orderbook_resync = true,
                    }
                    if driver_config.liquidity.event_driven_signals {
                        let next_snapshot = build_engine_snapshot(
                            &driver_config,
                            refresh_ms,
                            &mut state,
                        );
                        emit_engine_snapshot(
                            &snapshot_tx,
                            &event_tx_driver,
                            &mut previous_snapshot,
                            next_snapshot,
                        );
                    }
                }
                Some(trade) = trade_rx.recv() => {
                    if let Some(sample) = agg_trade_sample_from_event(&trade) {
                        state.realized_volatility.observe(sample.ts, sample.price);
                        state.minute_volume_buckets.push(sample.clone());
                        state.trade_buffer.push(sample);
                    }
                    if driver_config.liquidity.event_driven_signals {
                        let next_snapshot = build_engine_snapshot(
                            &driver_config,
                            refresh_ms,
                            &mut state,
                        );
                        emit_engine_snapshot(
                            &snapshot_tx,
                            &event_tx_driver,
                            &mut previous_snapshot,
                            next_snapshot,
                        );
                    }
                }
                Some(liquidation) = liquidation_rx.recv() => {
                    if let Some(sample) = liquidation_sample_from_event(&liquidation) {
                        state.liquidation_buffer.push(sample);
                    } else {
                        warn!("liquidation websocket returned an unparsable sample");
                    }
                    if driver_config.liquidity.event_driven_signals {
                        let next_snapshot = build_engine_snapshot(
                            &driver_config,
                            refresh_ms,
                            &mut state,
                        );
                        emit_engine_snapshot(
                            &snapshot_tx,
                            &event_tx_driver,
                            &mut previous_snapshot,
                            next_snapshot,
                        );
                    }
                }
                Some(result) = agg_trade_rest_rx.recv() => {
                    agg_trade_rest_in_flight = false;
                    match result {
                        Ok(trade) => {
                            agg_trade_rest_failures = 0;
                            agg_trade_rest_retry_delay = REST_FALLBACK_MIN_INTERVAL;
                            if let Some(sample) = agg_trade_sample_from_event(&trade) {
                                state.realized_volatility.observe(sample.ts, sample.price);
                                state.minute_volume_buckets.push(sample.clone());
                                state.trade_buffer.push(sample);
                            } else {
                                warn!("agg trade REST fallback returned an unparsable trade sample");
                            }
                        }
                        Err(err) => {
                            agg_trade_rest_failures = agg_trade_rest_failures.saturating_add(1);
                            agg_trade_rest_retry_delay = rest_fallback_retry_delay_after_error(
                                &err,
                                agg_trade_rest_failures,
                            );
                            debug!(
                                "{err}; agg trade REST fallback cooling down for {}s",
                                agg_trade_rest_retry_delay.as_secs()
                            );
                        }
                    }
                    if driver_config.liquidity.event_driven_signals {
                        let next_snapshot = build_engine_snapshot(
                            &driver_config,
                            refresh_ms,
                            &mut state,
                        );
                        emit_engine_snapshot(
                            &snapshot_tx,
                            &event_tx_driver,
                            &mut previous_snapshot,
                            next_snapshot,
                        );
                    }
                }
                Some(book_ticker) = book_ticker_rx.recv() => {
                    state.latest_book_ticker = Some(book_ticker);
                    if driver_config.liquidity.event_driven_signals {
                        let next_snapshot = build_engine_snapshot(
                            &driver_config,
                            refresh_ms,
                            &mut state,
                        );
                        emit_engine_snapshot(
                            &snapshot_tx,
                            &event_tx_driver,
                            &mut previous_snapshot,
                            next_snapshot,
                        );
                    }
                }
                Some(result) = book_ticker_rest_rx.recv() => {
                    book_ticker_rest_in_flight = false;
                    match result {
                        Ok(book_ticker) => {
                            book_ticker_rest_failures = 0;
                            book_ticker_rest_retry_delay = REST_FALLBACK_MIN_INTERVAL;
                            state.latest_book_ticker = Some(book_ticker);
                        }
                        Err(err) => {
                            book_ticker_rest_failures = book_ticker_rest_failures.saturating_add(1);
                            book_ticker_rest_retry_delay = rest_fallback_retry_delay_after_error(
                                &err,
                                book_ticker_rest_failures,
                            );
                            debug!(
                                "{err}; book ticker REST fallback cooling down for {}s",
                                book_ticker_rest_retry_delay.as_secs()
                            );
                        }
                    }
                    if driver_config.liquidity.event_driven_signals {
                        let next_snapshot = build_engine_snapshot(
                            &driver_config,
                            refresh_ms,
                            &mut state,
                        );
                        emit_engine_snapshot(
                            &snapshot_tx,
                            &event_tx_driver,
                            &mut previous_snapshot,
                            next_snapshot,
                        );
                    }
                }
                _ = refresh_tick.tick() => {
                    if state.orderbook.as_ref().is_some_and(|book| book.status() == OrderBookStatus::Stale) {
                        state.needs_orderbook_resync = true;
                    }

                    let resync_delay = depth_resync_delay_for_failure(state.orderbook_resync_failures);
                    if state.needs_orderbook_resync && state.last_resync_attempt.elapsed() >= resync_delay {
                        state.last_resync_attempt = Instant::now();
                        match rest.fetch_depth_snapshot(&driver_config.futures_pair, DEPTH_LIMIT).await {
                            Ok(snapshot) => {
                                state.orderbook = Some(OrderBook::from_snapshot(snapshot));
                                state.needs_orderbook_resync = false;
                                state.orderbook_resync_failures = 0;
                            }
                            Err(err) => {
                                state.orderbook_resync_failures = state.orderbook_resync_failures.saturating_add(1);
                                if should_log_depth_resync_failure(state.orderbook_resync_failures) {
                                    let next_delay = depth_resync_delay_for_failure(state.orderbook_resync_failures);
                                    warn!(
                                        "depth resync failed; next retry in {}s: {err:#}",
                                        next_delay.as_secs()
                                    );
                                }
                            }
                        }
                    }

                    if agg_trade_needs_rest_fallback(&driver_config, state.trade_buffer.last(), Utc::now())
                        && state.last_agg_trade_rest_attempt.elapsed() >= agg_trade_rest_retry_delay
                        && !agg_trade_rest_in_flight
                    {
                        state.last_agg_trade_rest_attempt = Instant::now();
                        agg_trade_rest_in_flight = true;
                        let rest_client = rest.clone();
                        let symbol = driver_config.futures_pair.clone();
                        let timeout = agg_trade_rest_fallback_timeout(&driver_config);
                        let result_tx = agg_trade_rest_tx.clone();
                        tokio::spawn(async move {
                            let result = match time::timeout(
                                timeout,
                                rest_client.fetch_latest_agg_trade(&symbol),
                            )
                            .await
                            {
                                Ok(Ok(trade)) => Ok(trade),
                                Ok(Err(err)) => {
                                    Err(format!("agg trade REST fallback failed: {err:#}"))
                                }
                                Err(_) => Err(format!(
                                    "agg trade REST fallback timed out after {}ms; websocket driver kept responsive",
                                    timeout.as_millis()
                                )),
                            };
                            let _ = result_tx.send(result).await;
                        });
                    }

                    if driver_config.liquidity.enable_book_ticker
                        && book_ticker_needs_rest_fallback(&driver_config, state.latest_book_ticker.as_ref(), Utc::now())
                        && state.last_book_ticker_rest_attempt.elapsed() >= book_ticker_rest_retry_delay
                        && !book_ticker_rest_in_flight
                    {
                        state.last_book_ticker_rest_attempt = Instant::now();
                        book_ticker_rest_in_flight = true;
                        let rest_client = rest.clone();
                        let symbol = driver_config.futures_pair.clone();
                        let timeout = book_ticker_rest_fallback_timeout(&driver_config);
                        let result_tx = book_ticker_rest_tx.clone();
                        tokio::spawn(async move {
                            let result = match time::timeout(
                                timeout,
                                rest_client.fetch_book_ticker(&symbol),
                            )
                            .await
                            {
                                Ok(Ok(book_ticker)) => Ok(book_ticker),
                                Ok(Err(err)) => {
                                    Err(format!("book ticker REST fallback failed: {err:#}"))
                                }
                                Err(_) => Err(format!(
                                    "book ticker REST fallback timed out after {}ms; websocket driver kept responsive",
                                    timeout.as_millis()
                                )),
                            };
                            let _ = result_tx.send(result).await;
                        });
                    }

                    let next_snapshot = build_engine_snapshot(
                        &driver_config,
                        refresh_ms,
                        &mut state,
                    );
                    emit_engine_snapshot(
                        &snapshot_tx,
                        &event_tx_driver,
                        &mut previous_snapshot,
                        next_snapshot,
                    );
                }
            }
        }
        match tokio::task::spawn_blocking(move || depth_tape_recorder.shutdown()).await {
            Ok(Ok(_stats)) => {}
            Ok(Err(error)) => warn!("depth tape recorder shutdown failed: {error:#}"),
            Err(error) => warn!("depth tape recorder shutdown task failed: {error}"),
        }
    });

    Ok(LiquidityWatchHandle {
        snapshot_rx,
        event_rx,
        event_tx,
        runtime: Arc::new(Mutex::new(Some(LiquidityRuntime {
            tasks: LiquidityTaskSet {
                shutdown_tx,
                abort_tasks: tasks,
                drain_tasks: vec![driver_task],
            },
            maintenance: storage_maintenance,
            maintenance_task: storage_maintenance_task,
        }))),
    })
}

fn build_depth_delta_tape_rows(
    ts_ms: i64,
    metadata: &DepthDeltaTapeMetadata,
    old_bids: &[crate::liquidity::orderbook::OrderBookLevel],
    old_asks: &[crate::liquidity::orderbook::OrderBookLevel],
    new_bids: &[crate::liquidity::orderbook::OrderBookLevel],
    new_asks: &[crate::liquidity::orderbook::OrderBookLevel],
    trades: &RollingBuffer<AggTradeSample>,
    since: DateTime<Utc>,
    until: DateTime<Utc>,
) -> Vec<DepthDeltaTapeRow> {
    let bid_executed = executed_depth_levels(PriceBucketSide::Bid, trades, since, until);
    let ask_executed = executed_depth_levels(PriceBucketSide::Ask, trades, since, until);
    let elapsed_secs = (until - since).num_milliseconds().max(1) as f64 / 1_000.0;
    let mut rows = DepthDeltaTapeRow::from_deltas_with_metadata(
        ts_ms,
        metadata,
        &classify_depth_delta_levels(
            PriceBucketSide::Bid,
            &depth_levels_from_orderbook(old_bids),
            &depth_levels_from_orderbook(new_bids),
            &bid_executed,
            elapsed_secs,
        ),
    );
    rows.extend(DepthDeltaTapeRow::from_deltas_with_metadata(
        ts_ms,
        metadata,
        &classify_depth_delta_levels(
            PriceBucketSide::Ask,
            &depth_levels_from_orderbook(old_asks),
            &depth_levels_from_orderbook(new_asks),
            &ask_executed,
            elapsed_secs,
        ),
    ));
    rows
}

fn depth_levels_from_orderbook(
    levels: &[crate::liquidity::orderbook::OrderBookLevel],
) -> Vec<DepthLevel> {
    levels
        .iter()
        .map(|level| DepthLevel {
            price: level.price,
            quantity: level.quantity,
        })
        .collect()
}

fn executed_depth_levels(
    side: PriceBucketSide,
    trades: &RollingBuffer<AggTradeSample>,
    since: DateTime<Utc>,
    until: DateTime<Utc>,
) -> Vec<DepthLevel> {
    let mut by_price = std::collections::BTreeMap::<i64, f64>::new();
    for trade in trades.iter().rev() {
        if trade.local_received_at <= since {
            break;
        }
        if trade.local_received_at > until {
            continue;
        }
        let hits_side = match side {
            PriceBucketSide::Bid => !trade.aggressive_buy,
            PriceBucketSide::Ask => trade.aggressive_buy,
        };
        if !hits_side {
            continue;
        }
        let key = (trade.price * 100.0).round() as i64;
        *by_price.entry(key).or_default() += trade.quantity;
    }
    by_price
        .into_iter()
        .map(|(price, quantity)| DepthLevel {
            price: price as f64 / 100.0,
            quantity,
        })
        .collect()
}

fn build_liquidity_stream_urls(config: &Config) -> LiquidityStreamUrls {
    LiquidityStreamUrls {
        futures: combined_stream_url(
            FUTURES_MARKET_WS_BASE,
            &[build_continuous_stream_name(
                &config.futures_pair,
                &config.futures_contract_type,
                "1m",
            )],
        ),
        depth: combined_stream_url(
            FUTURES_PUBLIC_WS_BASE,
            &[depth_stream_name(
                &config.futures_pair,
                &config.liquidity.depth_speed,
            )],
        ),
        trade: combined_stream_url(
            FUTURES_MARKET_WS_BASE,
            &[build_agg_trade_stream_name(&config.futures_pair)],
        ),
        liquidation: combined_stream_url(
            FUTURES_MARKET_WS_BASE,
            &[build_liquidation_order_stream_name(&config.futures_pair)],
        ),
        book_ticker: single_stream_url(
            FUTURES_PUBLIC_WS_BASE,
            &build_book_ticker_stream_name(&config.futures_pair),
        ),
    }
}

fn book_ticker_needs_rest_fallback(
    config: &Config,
    latest_book_ticker: Option<&crate::exchange::binance_ws::BookTickerEvent>,
    now: DateTime<Utc>,
) -> bool {
    latest_book_ticker
        .map(|book_ticker| {
            (now - book_ticker.local_received_at).num_milliseconds()
                > config.liquidity.book_ticker_ws_idle_timeout_ms as i64
        })
        .unwrap_or(true)
}

fn agg_trade_needs_rest_fallback(
    config: &Config,
    latest_trade: Option<&crate::liquidity::monitor::AggTradeSample>,
    now: DateTime<Utc>,
) -> bool {
    latest_trade
        .map(|trade| {
            (now - trade.local_received_at).num_milliseconds()
                > config.liquidity.agg_trade_ws_idle_timeout_ms as i64
        })
        .unwrap_or(true)
}

fn book_ticker_rest_fallback_timeout(config: &Config) -> Duration {
    Duration::from_millis(config.liquidity.book_ticker_rest_fallback_timeout_ms)
}

fn agg_trade_rest_fallback_timeout(config: &Config) -> Duration {
    Duration::from_millis(config.liquidity.agg_trade_rest_fallback_timeout_ms)
}

fn depth_websocket_idle_timeout(config: &Config) -> Duration {
    Duration::from_millis(config.liquidity.depth_ws_idle_timeout_ms)
}

fn book_ticker_websocket_idle_timeout(config: &Config) -> Duration {
    Duration::from_millis(config.liquidity.book_ticker_ws_idle_timeout_ms)
}

fn agg_trade_websocket_idle_timeout(config: &Config) -> Duration {
    Duration::from_millis(config.liquidity.agg_trade_ws_idle_timeout_ms)
}

fn liquidation_websocket_idle_timeout(config: &Config) -> Duration {
    Duration::from_millis(config.liquidity.liquidation_ws_idle_timeout_ms)
}

pub(crate) fn rest_fallback_retry_delay_for_failures(failures: u32) -> Duration {
    match failures {
        0 => REST_FALLBACK_MIN_INTERVAL,
        1 => Duration::from_secs(5),
        2 => Duration::from_secs(15),
        _ => REST_FALLBACK_RATE_LIMIT_COOLDOWN,
    }
}

pub(crate) fn rest_fallback_retry_delay_after_error(error: &str, failures: u32) -> Duration {
    if error.contains("HTTP status client error (429")
        || error.contains("Too Many Requests")
        || error.contains("HTTP status client error (418")
        || error.contains("I'm a teapot")
    {
        return REST_FALLBACK_RATE_LIMIT_COOLDOWN;
    }
    rest_fallback_retry_delay_for_failures(failures)
}

fn emit_engine_snapshot(
    snapshot_tx: &watch::Sender<LiquidityEngineSnapshot>,
    event_tx: &broadcast::Sender<LiquidityApiEventV1>,
    previous_snapshot: &mut LiquidityEngineSnapshot,
    next_snapshot: LiquidityEngineSnapshot,
) {
    let _ = snapshot_tx.send(next_snapshot.clone());
    for event in build_api_events(Some(previous_snapshot), &next_snapshot) {
        let _ = event_tx.send(event);
    }
    *previous_snapshot = next_snapshot;
}

pub(crate) fn depth_resync_delay_for_failure(failures: u32) -> Duration {
    match failures {
        0 => Duration::ZERO,
        1 => ORDERBOOK_RESYNC_FIRST_BACKOFF,
        2 => ORDERBOOK_RESYNC_SECOND_BACKOFF,
        _ => ORDERBOOK_RESYNC_MAX_BACKOFF,
    }
}

fn should_log_depth_resync_failure(failures: u32) -> bool {
    failures <= 3 || failures % 5 == 0
}

impl LiquidityEngineSnapshot {
    pub fn to_api_snapshot(&self) -> LiquidityApiSnapshotV1 {
        let mut liquidity_map = self.map.clone();
        liquidity_map.monitor = None;
        LiquidityApiSnapshotV1 {
            schema_version: LIQUIDITY_SCHEMA_VERSION.to_string(),
            generated_at: self.generated_at,
            symbol: self.symbol.clone(),
            refresh_ms: self.refresh_ms,
            snapshot: LiquiditySnapshotPayloadV1 {
                liquidity_map,
                monitor: self.map.monitor.clone(),
                high_signal: self.high_signal.clone(),
                pinned_high_signal: self.pinned_high_signal.clone(),
                high_signal_display_mode: match (
                    self.high_signal.is_some(),
                    self.pinned_high_signal.is_some(),
                ) {
                    (true, _) => HighSignalDisplayMode::Live,
                    (false, true) => HighSignalDisplayMode::Pinned,
                    (false, false) => HighSignalDisplayMode::None,
                },
                orderbook_status: self.map.orderbook_status,
                data_confidence: self
                    .map
                    .monitor
                    .as_ref()
                    .map(|monitor| monitor.data_confidence)
                    .unwrap_or(DataConfidence::Low),
                latency: self.latency.clone(),
                market_clock: self.market_clock.clone(),
                recent_agg_trades: self.recent_agg_trades.clone(),
                depth_behavior: self.depth_behavior.clone(),
                open_interest: self.open_interest.clone(),
                signal_age_ms: self.signal_age_ms,
                is_execution_grade: self.is_execution_grade,
            },
        }
    }
}

#[cfg(test)]
mod tests;
