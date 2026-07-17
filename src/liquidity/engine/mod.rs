mod bootstrap;
mod events;
mod ingest;
mod signals;
mod snapshot;
mod state;

use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use tokio::{
    sync::{broadcast, mpsc, watch},
    task::JoinHandle,
    time,
};
use tracing::{debug, warn};

use self::{
    bootstrap::{build_initial_snapshot, snapshot_once_detailed as snapshot_once_detailed_impl},
    events::build_api_events,
    ingest::{
        agg_trade_sample_from_event, apply_futures_message, liquidation_sample_from_event,
        run_agg_trade_stream, run_book_ticker_stream, run_depth_stream, run_futures_stream,
        run_liquidation_order_stream,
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
            DepthBehaviorWindowAccumulator, DepthDeltaTapeMetadata, DepthDeltaTapeRow, DepthLevel,
            PriceBucketSide, append_depth_behavior_window_csv, append_depth_delta_tape_csv,
            classify_depth_delta_levels,
        },
        monitor::AggTradeSample,
        orderbook::OrderBook,
        service::contracts::{
            AggTradeSnapshot, BookTickerSnapshot, HighSignalDisplayMode, HighSignalSnapshot,
            LiquidityApiEventV1, LiquidityApiSnapshotV1, LiquidityFeedKind,
            LiquidityLatencySnapshot, LiquiditySnapshotPayloadV1, MarketClockSnapshot,
            PinnedHighSignalSnapshot,
        },
        wall_state::WallStateStore,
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
const LIQUIDATION_STREAM_IDLE_TIMEOUT: Duration = Duration::from_secs(600);
const LIQUIDITY_SCHEMA_VERSION: &str = "v1";

type AggTradeRestFallbackResult = Result<AggTradeEvent, String>;
type BookTickerRestFallbackResult = Result<BookTickerEvent, String>;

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
}

pub struct LiquidityWatchHandle {
    snapshot_rx: watch::Receiver<LiquidityEngineSnapshot>,
    event_rx: broadcast::Receiver<LiquidityApiEventV1>,
    event_tx: broadcast::Sender<LiquidityApiEventV1>,
    _tasks: Vec<JoinHandle<()>>,
}

impl LiquidityWatchHandle {
    pub fn snapshot_receiver(&self) -> watch::Receiver<LiquidityEngineSnapshot> {
        self.snapshot_rx.clone()
    }

    pub fn event_receiver(&self) -> broadcast::Receiver<LiquidityApiEventV1> {
        self.event_tx.subscribe()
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
            _tasks: Vec::new(),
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
    let rest = BinanceRestClient::new();

    let futures_seed = rest
        .fetch_continuous_klines(
            &config.futures_pair,
            &config.futures_contract_type,
            "1m",
            config.lookback.kline_1m,
        )
        .await
        .unwrap_or_default();

    let mut futures_1m = RollingBuffer::new(config.lookback.kline_1m);
    for candle in futures_seed {
        futures_1m.push(candle);
    }

    let orderbook = match rest
        .fetch_depth_snapshot(&config.futures_pair, DEPTH_LIMIT)
        .await
    {
        Ok(snapshot) => Some(OrderBook::from_snapshot(snapshot)),
        Err(err) => {
            warn!("depth snapshot unavailable when starting liquidity watch: {err:#}");
            None
        }
    };
    let state_last_resync_attempt = Instant::now();

    let (futures_tx, mut futures_rx) = mpsc::channel(256);
    let (depth_tx, mut depth_rx) = mpsc::channel(1024);
    let (trade_tx, mut trade_rx) = mpsc::channel(4096);
    let (liquidation_tx, mut liquidation_rx) = mpsc::channel(1024);
    let (book_ticker_tx, mut book_ticker_rx) = mpsc::channel(4096);
    let (agg_trade_rest_tx, mut agg_trade_rest_rx) = mpsc::channel::<AggTradeRestFallbackResult>(8);
    let (book_ticker_rest_tx, mut book_ticker_rest_rx) =
        mpsc::channel::<BookTickerRestFallbackResult>(8);

    let urls = build_liquidity_stream_urls(&config);

    let mut tasks = vec![
        tokio::spawn(run_futures_stream(urls.futures, futures_tx)),
        tokio::spawn(run_depth_stream(
            urls.depth,
            depth_tx,
            depth_websocket_idle_timeout(&config),
        )),
        tokio::spawn(run_agg_trade_stream(
            urls.trade,
            trade_tx,
            agg_trade_websocket_idle_timeout(&config),
        )),
        tokio::spawn(run_liquidation_order_stream(
            urls.liquidation,
            liquidation_tx,
            LIQUIDATION_STREAM_IDLE_TIMEOUT,
        )),
    ];
    let (storage_maintenance, storage_maintenance_task) =
        crate::storage::StorageMaintenance::start(64);
    tasks.push(storage_maintenance_task);
    if config.liquidity.enable_book_ticker {
        tasks.push(tokio::spawn(run_book_ticker_stream(
            urls.book_ticker,
            book_ticker_tx,
            book_ticker_websocket_idle_timeout(&config),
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
        liquidation_buffer: RollingBuffer::new(2_000),
        depth_history: RollingBuffer::new(600),
        last_depth_delta_tape_at: None,
        depth_behavior_windows: DepthBehaviorWindowAccumulator::new(
            config
                .microstructure_samples
                .depth_behavior_window_secs
                .clone(),
        ),
        pinned_signal: None,
        latest_book_ticker: None,
    };
    state.needs_orderbook_resync = state.orderbook.is_none();

    let initial_snapshot = build_initial_snapshot(&config, &mut state, refresh_ms);

    let (snapshot_tx, snapshot_rx) = watch::channel(initial_snapshot.clone());
    let (event_tx, _) = broadcast::channel(256);
    let event_rx = event_tx.subscribe();

    for event in build_api_events(None, &initial_snapshot) {
        let _ = event_tx.send(event);
    }

    let driver_config = config.clone();
    let event_tx_driver = event_tx.clone();
    let storage_maintenance_driver = storage_maintenance.clone();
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

        loop {
            tokio::select! {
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
                                    if let Err(err) = append_depth_delta_tape_csv(
                                        &depth_path,
                                        &rows,
                                    ) {
                                        warn!("failed to append depth delta tape: {err:#}");
                                    }
                                    let behavior_rows = state
                                        .depth_behavior_windows
                                        .observe(update_received_at.timestamp_millis(), &rows);
                                    let behavior_path = std::path::Path::new(
                                        &driver_config.alert.depth_behavior_windows_csv_path,
                                    );
                                    if let Err(err) = append_depth_behavior_window_csv(
                                        behavior_path,
                                        &behavior_rows,
                                    ) {
                                        warn!("failed to append depth behavior tape: {err:#}");
                                    }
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
                                        behavior_path.to_path_buf(),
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
    });

    Ok(LiquidityWatchHandle {
        snapshot_rx,
        event_rx,
        event_tx,
        _tasks: {
            tasks.push(driver_task);
            tasks
        },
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
                signal_age_ms: self.signal_age_ms,
                is_execution_grade: self.is_execution_grade,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        LiquidityEngineSnapshot, PinnedHighSignal, build_api_events, update_pinned_signal,
    };
    use crate::config::Config;
    use crate::liquidity::{
        domain::types::{
            AbsorptionSignal, CurrentPriceSource, DataConfidence, DepthPressure, LiquidityMap,
            LiquiditySide, LiquiditySource, LiquidityStatus, MonitorSnapshot, OrderBookStatus,
            SpoofRisk, WallEventSummary, WallQuality,
        },
        service::contracts::{
            FeedLatencySnapshot, HighSignalDisplayMode, HighSignalSnapshot, HighSignalType,
            LiquidityApiEventPayloadV1, LiquidityEventKind, LiquidityFeedKind,
            LiquidityLatencySnapshot, MarketClockSnapshot,
        },
    };
    use chrono::{Duration, Utc};
    use std::time::Duration as StdDuration;

    fn base_map() -> LiquidityMap {
        LiquidityMap {
            status: LiquidityStatus::Ready,
            orderbook_status: OrderBookStatus::Ready,
            current_price: 100_000.0,
            current_price_source: CurrentPriceSource::AggTradeLast,
            range_high: Some(100_100.0),
            range_low: Some(99_900.0),
            window_open: 100_000.0,
            window_high: Some(100_080.0),
            window_low: Some(99_960.0),
            orderbook_summary: None,
            above: Vec::new(),
            below: Vec::new(),
            structure_profiles: Vec::new(),
            monitor: Some(MonitorSnapshot {
                data_confidence: DataConfidence::High,
                orderbook_age_ms: Some(100),
                trade_flow: None,
                tick_volume_profile: None,
                volume_profiles: Vec::new(),
                liquidation_flow: None,
                estimated_liquidation_map: None,
                retail_crowding: None,
                depth_bands: Vec::new(),
                depth_pressure: DepthPressure::Unavailable,
                wall_events: Vec::new(),
            }),
        }
    }

    fn high_signal() -> HighSignalSnapshot {
        HighSignalSnapshot {
            signal_type: HighSignalType::AbovePressure,
            signal_label: "上方压制".to_string(),
            structure_price: 100_050.0,
            distance_bps: 5.0,
            strength: 80,
            level_side: LiquiditySide::Above,
            level_sources: vec![LiquiditySource::RangeHigh],
            same_side_notional_5bps: 12_000_000.0,
            opposite_side_notional_5bps: 3_000_000.0,
            wall_notional: 5_000_000.0,
            wall_quality: Some(WallQuality::Confirmed),
            wall_persistence_secs: 35,
            signal_price: 100_000.0,
            captured_at: Utc::now(),
            signal_age_ms: Some(0),
            data_latency_ms: Some(80),
            is_execution_grade: true,
            message: "high signal".to_string(),
        }
    }

    fn snapshot(
        map: LiquidityMap,
        high_signal: Option<HighSignalSnapshot>,
    ) -> LiquidityEngineSnapshot {
        let now = Utc::now();
        LiquidityEngineSnapshot {
            generated_at: now,
            symbol: "BTCUSDT".to_string(),
            refresh_ms: 500,
            map,
            high_signal,
            pinned_high_signal: None,
            latency: LiquidityLatencySnapshot {
                depth: None,
                agg_trade: Some(FeedLatencySnapshot {
                    feed: LiquidityFeedKind::AggTrade,
                    exchange_event_time: Some(now - Duration::milliseconds(80)),
                    transaction_time: Some(now - Duration::milliseconds(85)),
                    local_received_at: Some(now - Duration::milliseconds(5)),
                    engine_processed_at: now,
                    emitted_at: now,
                    feed_latency_ms: Some(75),
                    engine_latency_ms: Some(5),
                    total_latency_ms: Some(80),
                }),
                book_ticker: None,
                freshest: None,
                max_total_latency_ms: Some(80),
                max_orderbook_age_ms: Some(100),
                is_execution_grade: true,
            },
            market_clock: MarketClockSnapshot {
                latest_exchange_event_time: Some(now - Duration::milliseconds(80)),
                latest_transaction_time: Some(now - Duration::milliseconds(85)),
                latest_local_received_at: Some(now - Duration::milliseconds(5)),
                engine_processed_at: now,
                emitted_at: now,
            },
            signal_age_ms: Some(0),
            is_execution_grade: true,
            book_ticker: None,
            recent_agg_trades: Vec::new(),
        }
    }

    #[test]
    fn api_snapshot_contains_required_top_level_fields() {
        let snapshot = snapshot(base_map(), Some(high_signal()));
        let api = snapshot.to_api_snapshot();

        assert_eq!(api.schema_version, "v1");
        assert_eq!(api.symbol, "BTCUSDT");
        assert_eq!(api.refresh_ms, 500);
        assert_eq!(api.snapshot.orderbook_status, OrderBookStatus::Ready);
        assert_eq!(api.snapshot.data_confidence, DataConfidence::High);
        assert!(api.snapshot.latency.is_execution_grade);
        assert!(
            api.snapshot
                .market_clock
                .latest_exchange_event_time
                .is_some()
        );
        assert_eq!(api.snapshot.signal_age_ms, Some(0));
        assert!(api.snapshot.is_execution_grade);
        assert!(api.snapshot.high_signal.is_some());
        assert_eq!(
            api.snapshot.high_signal_display_mode,
            HighSignalDisplayMode::Live
        );
        assert!(api.snapshot.pinned_high_signal.is_none());
    }

    #[test]
    fn api_snapshot_marks_slow_data_as_not_execution_grade() {
        let mut snapshot = snapshot(base_map(), None);
        snapshot.latency.is_execution_grade = false;
        snapshot.latency.max_total_latency_ms = Some(900);
        snapshot.is_execution_grade = false;
        snapshot.signal_age_ms = None;
        let api = snapshot.to_api_snapshot();

        assert!(!api.snapshot.latency.is_execution_grade);
        assert!(!api.snapshot.is_execution_grade);
        assert_eq!(api.snapshot.high_signal, None);
        assert_eq!(
            api.snapshot.high_signal_display_mode,
            HighSignalDisplayMode::None
        );
        assert_eq!(api.snapshot.latency.max_total_latency_ms, Some(900));
    }

    #[test]
    fn non_execution_grade_latency_does_not_clear_pinned_high_display_snapshot() {
        let api_snapshot = high_signal();
        let mut pinned = Some(PinnedHighSignal {
            signal_type: api_snapshot.signal_type,
            message: api_snapshot.message.clone(),
            snapshot_map: base_map(),
            api_snapshot,
        });
        let mut slow_latency = snapshot(base_map(), None).latency;
        slow_latency.is_execution_grade = false;
        slow_latency.max_total_latency_ms = Some(900);

        update_pinned_signal(
            &Config::default(),
            &mut pinned,
            &base_map(),
            &slow_latency,
            Utc::now(),
        );

        assert!(
            pinned.is_some(),
            "LOW/STALE latency must not erase the terminal HIGH detail snapshot"
        );
    }

    #[test]
    fn initial_watch_events_start_with_snapshot_updated_and_high_signal_changed() {
        let current = snapshot(base_map(), Some(high_signal()));
        let events = build_api_events(None, &current);

        assert_eq!(events[0].kind, LiquidityEventKind::SnapshotUpdated);
        assert!(
            events
                .iter()
                .any(|event| event.kind == LiquidityEventKind::HighSignalChanged)
        );
    }

    #[test]
    fn emits_orderbook_status_and_wall_quality_changes_only_when_diff_detected() {
        let mut previous_map = base_map();
        previous_map.orderbook_status = OrderBookStatus::Ready;
        previous_map
            .monitor
            .as_mut()
            .expect("monitor")
            .wall_events
            .push(WallEventSummary {
                price: 100_020.0,
                side: LiquiditySide::Above,
                notional_usdt: 8_000_000.0,
                persistence_secs: 10,
                reliable: false,
                quality: WallQuality::Weak,
                spoof_risk: SpoofRisk::Medium,
                absorption_signal: AbsorptionSignal::None,
                spoof_score: 20,
                absorption_score: 0,
                trade_confirmation_qty: 0.0,
                refill_ratio: 0.0,
                reasons: vec!["初始墙".to_string()],
            });

        let mut current_map = previous_map.clone();
        current_map.orderbook_status = OrderBookStatus::Stale;
        current_map
            .monitor
            .as_mut()
            .expect("monitor")
            .data_confidence = DataConfidence::Low;
        current_map.monitor.as_mut().expect("monitor").wall_events[0].quality =
            WallQuality::Absorbing;
        current_map.monitor.as_mut().expect("monitor").wall_events[0].absorption_signal =
            AbsorptionSignal::Strong;

        let previous = snapshot(previous_map, None);
        let current = snapshot(current_map, None);
        let events = build_api_events(Some(&previous), &current);

        assert!(
            events
                .iter()
                .any(|event| event.kind == LiquidityEventKind::OrderbookStatusChanged)
        );
        assert!(
            events
                .iter()
                .any(|event| event.kind == LiquidityEventKind::WallQualityChanged)
        );
        assert!(
            events
                .iter()
                .any(|event| event.kind == LiquidityEventKind::LatencyUpdated)
        );

        let wall_event = events
            .iter()
            .find(|event| event.kind == LiquidityEventKind::WallQualityChanged)
            .expect("wall change");
        match &wall_event.payload {
            LiquidityApiEventPayloadV1::WallQualityChanged { change } => {
                assert_eq!(change.current.quality, WallQuality::Absorbing);
            }
            _ => panic!("expected wall quality change payload"),
        }
    }

    #[test]
    fn emits_execution_signal_invalidated_when_latency_gate_blocks_previous_high() {
        let previous = snapshot(base_map(), Some(high_signal()));
        let mut current = snapshot(base_map(), None);
        current.latency.is_execution_grade = false;
        current.is_execution_grade = false;
        current.latency.max_total_latency_ms = Some(900);

        let events = build_api_events(Some(&previous), &current);

        assert!(
            events
                .iter()
                .any(|event| event.kind == LiquidityEventKind::ExecutionSignalInvalidated)
        );
    }

    #[test]
    fn depth_resync_delay_uses_capped_exponential_backoff() {
        assert_eq!(super::depth_resync_delay_for_failure(0), StdDuration::ZERO);
        assert_eq!(
            super::depth_resync_delay_for_failure(1),
            StdDuration::from_secs(1)
        );
        assert_eq!(
            super::depth_resync_delay_for_failure(2),
            StdDuration::from_secs(2)
        );
        assert_eq!(
            super::depth_resync_delay_for_failure(3),
            StdDuration::from_secs(5)
        );
        assert_eq!(
            super::depth_resync_delay_for_failure(4),
            StdDuration::from_secs(5)
        );
        assert_eq!(
            super::depth_resync_delay_for_failure(20),
            StdDuration::from_secs(5)
        );
    }

    #[test]
    fn book_ticker_rest_fallback_timeout_uses_network_tolerant_config() {
        let config = crate::config::Config::default();

        assert_eq!(
            super::book_ticker_rest_fallback_timeout(&config),
            StdDuration::from_millis(3_000)
        );
    }

    #[test]
    fn agg_trade_rest_fallback_timeout_uses_network_tolerant_config() {
        let config = crate::config::Config::default();

        assert_eq!(
            super::agg_trade_rest_fallback_timeout(&config),
            StdDuration::from_millis(3_000)
        );
    }

    #[test]
    fn depth_delta_tape_rows_use_recent_trades_to_split_execute_and_cancel() {
        let now = Utc::now();
        let mut trades = crate::buffer::rolling::RollingBuffer::new(16);
        trades.push(crate::liquidity::monitor::AggTradeSample {
            aggregate_trade_id: None,
            ts: now - chrono::Duration::milliseconds(200),
            price: 100.0,
            quantity: 1.5,
            aggressive_buy: false,
            exchange_event_time: Some(now - chrono::Duration::milliseconds(200)),
            transaction_time: Some(now - chrono::Duration::milliseconds(200)),
            local_received_at: now - chrono::Duration::milliseconds(200),
        });

        let rows = super::build_depth_delta_tape_rows(
            now.timestamp_millis(),
            &crate::liquidity::microstructure::DepthDeltaTapeMetadata {
                schema_version: "depth.v3".to_string(),
                observation_id: "depth:BTCUSDT:2".to_string(),
                symbol: "BTCUSDT".to_string(),
                exchange_event_time_ms: Some(now.timestamp_millis()),
                transaction_time_ms: Some(now.timestamp_millis()),
                received_time_ms: now.timestamp_millis(),
                first_update_id: 2,
                final_update_id: 2,
                previous_final_update_id: Some(1),
            },
            &[crate::liquidity::orderbook::OrderBookLevel {
                price: 100.0,
                quantity: 10.0,
            }],
            &[],
            &[crate::liquidity::orderbook::OrderBookLevel {
                price: 100.0,
                quantity: 6.0,
            }],
            &[],
            &trades,
            now - chrono::Duration::seconds(1),
            now,
        );

        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].behavior, "BidPullingWithExecution");
        assert_eq!(rows[0].execute_qty_est, 1.5);
        assert_eq!(rows[0].cancel_qty_est, 2.5);
        assert_eq!(rows[0].schema_version, "depth.v3");
        assert_eq!(rows[0].observation_id, "depth:BTCUSDT:2");
        assert_eq!(rows[0].first_update_id, 2);
        assert_eq!(rows[0].final_update_id, 2);
        assert_eq!(rows[0].previous_final_update_id, Some(1));
    }

    #[test]
    fn agg_trade_websocket_idle_timeout_is_not_the_execution_latency_gate() {
        let config = crate::config::Config::default();

        assert_eq!(
            super::agg_trade_websocket_idle_timeout(&config),
            StdDuration::from_secs(30)
        );
        assert_eq!(config.liquidity.max_signal_latency_ms, 2_000);
    }

    #[test]
    fn liquidity_websocket_idle_timeouts_are_not_the_execution_latency_gate() {
        let config = crate::config::Config::default();

        assert_eq!(
            super::depth_websocket_idle_timeout(&config),
            StdDuration::from_secs(30)
        );
        assert_eq!(
            super::book_ticker_websocket_idle_timeout(&config),
            StdDuration::from_secs(30)
        );
        assert_eq!(config.liquidity.max_signal_latency_ms, 2_000);
    }

    #[test]
    fn rest_fallback_trigger_uses_feed_idle_timeout_not_execution_latency_gate() {
        let config = crate::config::Config::default();
        let now = Utc::now();
        let recent_trade = crate::liquidity::monitor::AggTradeSample {
            aggregate_trade_id: None,
            ts: now - Duration::seconds(3),
            price: 100.0,
            quantity: 1.0,
            aggressive_buy: true,
            exchange_event_time: Some(now - Duration::seconds(3)),
            transaction_time: Some(now - Duration::seconds(3)),
            local_received_at: now - Duration::seconds(3),
        };
        let stale_trade = crate::liquidity::monitor::AggTradeSample {
            local_received_at: now - Duration::seconds(31),
            ..recent_trade.clone()
        };
        let recent_book_ticker = crate::exchange::binance_ws::BookTickerEvent {
            event_time: now.timestamp_millis(),
            transaction_time: now.timestamp_millis(),
            update_id: 1,
            symbol: "BTCUSDT".to_string(),
            bid_price: "100.0".to_string(),
            bid_qty: "1.0".to_string(),
            ask_price: "100.1".to_string(),
            ask_qty: "1.0".to_string(),
            local_received_at: now - Duration::seconds(3),
        };
        let stale_book_ticker = crate::exchange::binance_ws::BookTickerEvent {
            local_received_at: now - Duration::seconds(31),
            ..recent_book_ticker.clone()
        };

        assert!(!super::agg_trade_needs_rest_fallback(
            &config,
            Some(&recent_trade),
            now
        ));
        assert!(super::agg_trade_needs_rest_fallback(
            &config,
            Some(&stale_trade),
            now
        ));
        assert!(!super::book_ticker_needs_rest_fallback(
            &config,
            Some(&recent_book_ticker),
            now
        ));
        assert!(super::book_ticker_needs_rest_fallback(
            &config,
            Some(&stale_book_ticker),
            now
        ));
    }

    #[test]
    fn rest_fallback_retry_delay_backs_off_and_cools_down_rate_limits() {
        assert_eq!(
            super::rest_fallback_retry_delay_for_failures(0),
            StdDuration::from_secs(1)
        );
        assert_eq!(
            super::rest_fallback_retry_delay_for_failures(1),
            StdDuration::from_secs(5)
        );
        assert_eq!(
            super::rest_fallback_retry_delay_for_failures(2),
            StdDuration::from_secs(15)
        );
        assert_eq!(
            super::rest_fallback_retry_delay_after_error(
                "agg trade REST fallback failed: HTTP status client error (429 Too Many Requests)",
                1,
            ),
            StdDuration::from_secs(60)
        );
        assert_eq!(
            super::rest_fallback_retry_delay_after_error(
                "open interest request failed: HTTP status client error (418 I'm a teapot)",
                1,
            ),
            StdDuration::from_secs(60)
        );
    }

    #[test]
    fn liquidity_book_ticker_uses_public_routed_endpoint() {
        let urls = super::build_liquidity_stream_urls(&crate::config::Config::default());

        assert!(urls.trade.contains("/market/stream?"));
        assert!(urls.book_ticker.contains("/public/ws/"));
        assert!(urls.book_ticker.contains("btcusdt@bookTicker"));
    }
}
