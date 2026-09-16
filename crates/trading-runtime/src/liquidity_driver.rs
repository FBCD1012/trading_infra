use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

use chrono::Utc;
use tokio::{
    sync::{broadcast, mpsc, watch},
    time,
};
use tracing::{debug, warn};

use trading_core::{
    liquidity_domain::OrderBookStatus,
    liquidity_engine::{LiquidityEngineSnapshot, build_api_events},
    liquidity_microstructure::{DepthBehaviorSnapshotV1, DepthDeltaTapeMetadata},
    liquidity_wall_v2::{LiquidityApiEventV2, LiquidityApiSnapshotV2},
};
use trading_infra::{
    binance_rest::BinanceRestClient,
    binance_ws::{AggTradeEvent, BookTickerEvent},
    depth_tape_recorder::{DepthTapeRecorder, DepthTapeRecorderConfig},
    liquidity_wall_storage::{
        AggTradeEvidenceRowV1, DepthContextRowV1, LiquidityWallRecorderConfigV2,
        LiquidityWallRecorderV2,
    },
    liquidity_wall_topology_v2::WallTopologyObservation,
    observability::{ProcessIdentity, current_process_identity},
    orderbook::OrderBook,
    storage_maintenance::{StorageMaintenance, StorageRetention},
};

use crate::{
    liquidity_bootstrap::build_initial_snapshot_with_policy,
    liquidity_compute_observability::{
        LiquidityComputeObservers, engine_snapshot_operation, engine_snapshot_output,
        wall_snapshot_operation, wall_snapshot_output,
    },
    liquidity_depth_delta::build_depth_delta_tape_rows,
    liquidity_driver_policy::*,
    liquidity_engine_snapshot::{LiquiditySnapshotPolicy, build_engine_snapshot_with_policy},
    liquidity_engine_state::{LiquidityEngineState, LiquidityEngineStatePolicy},
    liquidity_feed_observability::{FeedObserver, MarketFeed},
    liquidity_ingest::{
        agg_trade_sample_from_event, apply_futures_message, liquidation_sample_from_event,
        merge_closed_candle_seed, run_agg_trade_stream, run_book_ticker_stream, run_depth_stream,
        run_futures_stream, run_liquidation_order_stream,
    },
    liquidity_wall_v2::attribution::ExecutionEvidenceV1,
    liquidity_wall_v2::engine::{
        LiquidityWallV2Engine, LiquidityWallV2EnginePolicy, WallDepthFrameV2,
    },
    liquidity_wall_v2::events::project_lifecycle_events,
    liquidity_watch::{LiquidityRuntime, LiquidityTaskSet, LiquidityWatchHandle},
    open_interest::{OiRefreshOutcome, spawn_open_interest_refresh},
    path_risk_v2_feature_tape::PathRiskV2FeatureTapeRecorder,
};

const DEPTH_LIMIT: usize = 1000;
const REST_FALLBACK_MIN_INTERVAL: Duration = Duration::from_secs(1);

type AggTradeRestFallbackResult = Result<Vec<AggTradeEvent>, String>;
type BookTickerRestFallbackResult = Result<BookTickerEvent, String>;

enum FuturesSeedEvent {
    Started,
    Succeeded {
        seed: Vec<trading_core::market_data::Candle>,
        completed_at: chrono::DateTime<Utc>,
    },
    Failed(String),
}

#[derive(Debug, Clone)]
pub struct LiquidityWatchPolicy {
    pub driver: LiquidityDriverPolicy,
    pub snapshot: LiquiditySnapshotPolicy,
    pub state: LiquidityEngineStatePolicy,
    pub binance_proxy_url: Option<String>,
    pub enable_book_ticker: bool,
    pub event_driven_signals: bool,
    pub kline_1m_lookback: usize,
    pub tape_recorder: DepthTapeRecorderConfig,
    pub depth_delta_tape_path: PathBuf,
    pub depth_behavior_windows_path: PathBuf,
    pub storage_retention: StorageRetention,
    pub research_budget_bytes: u64,
    pub slo_artifacts_dir: PathBuf,
    pub oi_refresh_interval_secs: u64,
    pub oi_refresh_timeout: Duration,
    pub oi_refresh_retry_delays: Vec<Duration>,
    pub path_risk_v2_feature_tape:
        Option<crate::path_risk_v2_feature_tape::PathRiskV2FeatureTapeConfig>,
    pub wall_v2: Option<LiquidityWallV2EnginePolicy>,
    pub wall_v2_recorder: Option<WallV2RecorderPolicy>,
}

#[derive(Debug, Clone)]
pub struct WallV2RecorderPolicy {
    pub depth_context_path: PathBuf,
    pub agg_trade_evidence_path: PathBuf,
    pub permanent_archive_root: PathBuf,
    pub minimum_free_disk_gib: u64,
    pub channel_capacity: usize,
}

pub async fn watch(
    policy: LiquidityWatchPolicy,
    interval_ms: u64,
) -> anyhow::Result<LiquidityWatchHandle> {
    let refresh_ms = interval_ms.clamp(250, 3_000);
    let rest = BinanceRestClient::with_proxy(policy.binance_proxy_url.as_deref());

    let (futures_tx, mut futures_rx) = mpsc::channel(256);
    let (depth_tx, mut depth_rx) = mpsc::channel(1024);
    let (trade_tx, mut trade_rx) = mpsc::channel(4096);
    let (liquidation_tx, mut liquidation_rx) = mpsc::channel(1024);
    let (book_ticker_tx, mut book_ticker_rx) = mpsc::channel(4096);
    let (agg_trade_rest_tx, mut agg_trade_rest_rx) = mpsc::channel::<AggTradeRestFallbackResult>(8);
    let (book_ticker_rest_tx, mut book_ticker_rest_rx) =
        mpsc::channel::<BookTickerRestFallbackResult>(8);
    let (oi_refresh_tx, mut oi_refresh_rx) = mpsc::channel::<OiRefreshOutcome>(1);

    let urls = build_liquidity_stream_urls(&policy.driver);
    let binance_proxy_url = policy.binance_proxy_url.clone();
    let feed_identity =
        current_process_identity().unwrap_or_else(|| ProcessIdentity::from_env("trading-system"));
    let feed_symbol = policy.driver.futures_pair.clone();
    let futures_observer = FeedObserver::new(
        feed_identity.clone(),
        MarketFeed::Futures,
        feed_symbol.clone(),
        &urls.futures,
    );
    let depth_observer = FeedObserver::new(
        feed_identity.clone(),
        MarketFeed::Depth,
        feed_symbol.clone(),
        &urls.depth,
    );
    let trade_observer = FeedObserver::new(
        feed_identity.clone(),
        MarketFeed::AggTrade,
        feed_symbol.clone(),
        &urls.trade,
    );
    let liquidation_observer = FeedObserver::new(
        feed_identity.clone(),
        MarketFeed::Liquidation,
        feed_symbol.clone(),
        &urls.liquidation,
    );
    let compute_observers =
        LiquidityComputeObservers::new(feed_identity.clone(), env!("CARGO_PKG_VERSION"));
    let book_ticker_observer = FeedObserver::new(
        feed_identity,
        MarketFeed::BookTicker,
        feed_symbol,
        &urls.book_ticker,
    );

    let (futures_seed_tx, mut futures_seed_rx) = mpsc::channel(4);
    let seed_rest = rest.clone();
    let seed_pair = policy.driver.futures_pair.clone();
    let seed_contract_type = policy.driver.futures_contract_type.clone();
    let seed_limit = policy.kline_1m_lookback;
    let bootstrap_task = tokio::spawn(async move {
        let mut attempt = 0u32;
        loop {
            if futures_seed_tx
                .send(FuturesSeedEvent::Started)
                .await
                .is_err()
            {
                break;
            }
            match seed_rest
                .fetch_continuous_klines(&seed_pair, &seed_contract_type, "1m", seed_limit)
                .await
            {
                Ok(seed) if !seed.is_empty() => {
                    if futures_seed_tx
                        .send(FuturesSeedEvent::Succeeded {
                            seed,
                            completed_at: Utc::now(),
                        })
                        .await
                        .is_err()
                    {
                        break;
                    }
                    break;
                }
                Ok(_) => {
                    let _ = futures_seed_tx
                        .send(FuturesSeedEvent::Failed(
                            "deferred futures 1m seed returned no candles".to_string(),
                        ))
                        .await;
                }
                Err(err) => {
                    let _ = futures_seed_tx
                        .send(FuturesSeedEvent::Failed(format!(
                            "deferred futures 1m seed unavailable: {err:#}"
                        )))
                        .await;
                }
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
            futures_observer,
        )),
        tokio::spawn(run_depth_stream(
            urls.depth,
            depth_tx,
            depth_websocket_idle_timeout(&policy.driver),
            binance_proxy_url.clone(),
            depth_observer,
        )),
        tokio::spawn(run_agg_trade_stream(
            urls.trade,
            trade_tx,
            agg_trade_websocket_idle_timeout(&policy.driver),
            binance_proxy_url.clone(),
            trade_observer,
        )),
        tokio::spawn(run_liquidation_order_stream(
            urls.liquidation,
            liquidation_tx,
            liquidation_websocket_idle_timeout(&policy.driver),
            binance_proxy_url.clone(),
            liquidation_observer,
        )),
    ];
    let (storage_maintenance, storage_maintenance_task) = StorageMaintenance::start(64);
    if policy.enable_book_ticker {
        tasks.push(tokio::spawn(run_book_ticker_stream(
            urls.book_ticker,
            book_ticker_tx,
            book_ticker_websocket_idle_timeout(&policy.driver),
            binance_proxy_url.clone(),
            book_ticker_observer,
        )));
    }

    // Bind the service before remote warmup. The runtime state starts degraded
    // and becomes ready as deferred candles and depth snapshots arrive.
    let wall_v2 = policy.wall_v2.clone().map(LiquidityWallV2Engine::new);
    let mut state = LiquidityEngineState::new(&policy.state, wall_v2);

    let initial_compute = compute_observers
        .engine_snapshot()
        .begin(engine_snapshot_operation(
            &policy.driver.futures_pair,
            &state,
        ));
    let initial_snapshot =
        build_initial_snapshot_with_policy(&policy.snapshot, &mut state, refresh_ms);
    initial_compute.complete(engine_snapshot_output(&initial_snapshot));

    let (snapshot_tx, snapshot_rx) = watch::channel(initial_snapshot.clone());
    let (event_tx, _) = broadcast::channel(256);
    let wall_v2_run_id = format!("wall-v2-{}", Utc::now().format("%Y%m%dT%H%M%S%.3fZ"));
    let wall_v2_config_hash = policy
        .wall_v2
        .as_ref()
        .map_or_else(|| "disabled".into(), |value| value.config_hash.clone());
    let wall_v2_recorder = policy.wall_v2_recorder.as_ref().and_then(|recorder| {
        match LiquidityWallRecorderV2::start(LiquidityWallRecorderConfigV2 {
            depth_context_path: recorder.depth_context_path.clone(),
            agg_trade_evidence_path: recorder.agg_trade_evidence_path.clone(),
            permanent_archive_root: recorder.permanent_archive_root.clone(),
            symbol: policy.driver.futures_pair.clone(),
            run_id: wall_v2_run_id.clone(),
            config_hash: wall_v2_config_hash.clone(),
            minimum_free_disk_gib: recorder.minimum_free_disk_gib,
            channel_capacity: recorder.channel_capacity,
        }) {
            Ok(recorder) => Some(recorder),
            Err(error) => {
                warn!("Liquidity Wall V2 persistence unavailable; market data remains active: {error:#}");
                None
            }
        }
    });
    let initial_wall_v2 = compute_wall_v2_snapshot(
        &compute_observers,
        &state,
        &policy.driver.futures_pair,
        &wall_v2_run_id,
        &wall_v2_config_hash,
        Utc::now().timestamp_millis(),
        wall_v2_recorder.as_ref(),
    );
    let (wall_v2_snapshot_tx, wall_v2_snapshot_rx) = watch::channel(initial_wall_v2.clone());
    let (wall_v2_event_tx, _) = broadcast::channel(256);
    let (shutdown_tx, mut shutdown_rx) = watch::channel(false);

    for event in build_api_events(None, &initial_snapshot) {
        let _ = event_tx.send(event);
    }

    let event_tx_driver = event_tx.clone();
    let wall_v2_event_tx_driver = wall_v2_event_tx.clone();
    let storage_maintenance_driver = storage_maintenance.clone();
    let depth_tape_recorder = DepthTapeRecorder::start(policy.tape_recorder.clone());
    let mut path_risk_v2_feature_tape =
        policy.path_risk_v2_feature_tape.clone().and_then(|config| {
            match PathRiskV2FeatureTapeRecorder::open(config) {
                Ok(recorder) => Some(recorder),
                Err(error) => {
                    warn!(
                        "Path Risk V2 feature tape unavailable; liquidity remains active: {error:#}"
                    );
                    None
                }
            }
        });
    let driver_task = tokio::spawn(async move {
        let mut refresh_tick = time::interval(Duration::from_millis(refresh_ms));
        refresh_tick.set_missed_tick_behavior(time::MissedTickBehavior::Delay);
        let mut previous_snapshot = initial_snapshot;
        let mut previous_wall_v2 = initial_wall_v2;
        let mut agg_trade_rest_in_flight = false;
        let mut book_ticker_rest_in_flight = false;
        let mut agg_trade_rest_failures: u32 = 0;
        let mut book_ticker_rest_failures: u32 = 0;
        let mut agg_trade_rest_retry_delay = REST_FALLBACK_MIN_INTERVAL;
        let mut book_ticker_rest_retry_delay = book_ticker_initial_rest_retry_delay(&policy.driver);
        let mut agg_trade_recovery_cursor = AggTradeRecoveryCursor::default();
        agg_trade_recovery_cursor.observe_recovered_ids(
            state
                .trade_buffer
                .iter()
                .filter_map(|sample| sample.aggregate_trade_id),
        );
        let mut oi_refresh_tick =
            time::interval(Duration::from_secs(policy.oi_refresh_interval_secs.max(1)));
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
                            policy.driver.futures_pair.clone(),
                            policy.oi_refresh_timeout,
                            policy.oi_refresh_retry_delays.clone(),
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
                    let next_snapshot = compute_engine_snapshot(
                        &compute_observers,
                        &policy.snapshot,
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
                Some(seed_event) = futures_seed_rx.recv() => {
                    match seed_event {
                        FuturesSeedEvent::Started => state.kline_seed_in_flight = true,
                        FuturesSeedEvent::Succeeded { seed, completed_at } => {
                            merge_closed_candle_seed(&mut state.futures_1m, seed);
                            state.kline_seed_in_flight = false;
                            state.kline_seed_last_success_at = Some(completed_at);
                            state.kline_seed_last_error = None;
                        }
                        FuturesSeedEvent::Failed(error) => {
                            state.kline_seed_in_flight = false;
                            state.kline_seed_last_error = Some(error.clone());
                            warn!("{error}; retrying futures 1m seed");
                        }
                    }
                    let next_snapshot = compute_engine_snapshot(
                        &compute_observers,
                        &policy.snapshot,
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
                    let update_received_at = update.local_received_at;
                    let tape_metadata = DepthDeltaTapeMetadata {
                        schema_version: "depth.v3".to_string(),
                        observation_id: format!(
                            "depth:{}:{}",
                            policy.driver.futures_pair, update.final_update_id
                        ),
                        symbol: policy.driver.futures_pair.clone(),
                        exchange_event_time_ms: Some(update.event_time),
                        transaction_time_ms: update.transaction_time,
                        received_time_ms: update_received_at.timestamp_millis(),
                        first_update_id: update.first_update_id,
                        final_update_id: update.final_update_id,
                        previous_final_update_id: update.previous_final_update_id,
                    };
                    let mut depth_sequence_continuous = false;
                    match state.orderbook.as_mut() {
                        Some(book) => {
                            let old_bids = book.bids();
                            let old_asks = book.asks();
                            let since = state
                                .last_depth_delta_tape_at
                                .unwrap_or(update_received_at - chrono::Duration::seconds(1));
                            if !book.apply_update(update) {
                                state.needs_orderbook_resync = true;
                                if let Some(wall_v2) = state.wall_v2.as_mut() {
                                    wall_v2.reset_after_reconnect(
                                        update_received_at.timestamp_millis(),
                                    );
                                }
                            } else {
                                depth_sequence_continuous = true;
                                if let Some(wall_v2) = state.wall_v2.as_mut() {
                                    let book_ticker_age_ms = state
                                        .latest_book_ticker
                                        .as_ref()
                                        .map_or(i64::MAX, |event| {
                                            update_received_at
                                                .signed_duration_since(event.local_received_at)
                                                .num_milliseconds()
                                                .max(0)
                                        });
                                    let agg_trade_age_ms = state
                                        .trade_buffer
                                        .last()
                                        .map_or(i64::MAX, |trade| {
                                            update_received_at
                                                .signed_duration_since(trade.local_received_at)
                                                .num_milliseconds()
                                                .max(0)
                                        });
                                    let agg_trade_idle_limit_ms = i64::try_from(
                                        agg_trade_websocket_idle_timeout(&policy.driver).as_millis(),
                                    )
                                    .unwrap_or(i64::MAX);
                                    let agg_trade_stream_healthy = agg_trade_age_ms >= 0
                                        && agg_trade_age_ms <= agg_trade_idle_limit_ms;
                                    let best_bid = book.best_bid().map(|level| level.price);
                                    let best_ask = book.best_ask().map(|level| level.price);
                                    if let (Some(best_bid), Some(best_ask)) = (best_bid, best_ask) {
                                        wall_v2.observe_depth(WallDepthFrameV2 {
                                            observed_at_ms: update_received_at.timestamp_millis(),
                                            update_id: tape_metadata.final_update_id,
                                            mid_price: (best_bid + best_ask) / 2.0,
                                            bids: book
                                                .bids()
                                                .into_iter()
                                                .map(|level| (level.price, level.quantity))
                                                .collect(),
                                            asks: book
                                                .asks()
                                                .into_iter()
                                                .map(|level| (level.price, level.quantity))
                                                .collect(),
                                            depth_sequence_continuous: true,
                                            depth_age_ms: 0,
                                            book_ticker_age_ms,
                                            agg_trade_age_ms,
                                            agg_trade_stream_healthy,
                                        });
                                    }
                                }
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
                                    let depth_path = policy.depth_delta_tape_path.clone();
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
                                    let behavior_path = policy.depth_behavior_windows_path.clone();
                                    depth_tape_recorder.try_record(rows, behavior_rows);
                                    storage_maintenance_driver.enqueue(
                                        depth_path,
                                        policy.storage_retention,
                                        std::path::PathBuf::from("logs"),
                                        policy.research_budget_bytes.saturating_mul(3) / 4,
                                        vec![
                                            std::path::PathBuf::from(
                                                &policy.depth_delta_tape_path,
                                            ),
                                            std::path::PathBuf::from(
                                                &policy.depth_behavior_windows_path,
                                            ),
                                        ],
                                        policy.slo_artifacts_dir.clone(),
                                    );
                                    storage_maintenance_driver.enqueue(
                                        behavior_path,
                                        policy.storage_retention,
                                        std::path::PathBuf::from("logs"),
                                        policy.research_budget_bytes.saturating_mul(3) / 4,
                                        vec![
                                            std::path::PathBuf::from(
                                                &policy.depth_delta_tape_path,
                                            ),
                                            std::path::PathBuf::from(
                                                &policy.depth_behavior_windows_path,
                                            ),
                                        ],
                                        policy.slo_artifacts_dir.clone(),
                                    );
                                }
                                state.last_depth_delta_tape_at = Some(update_received_at);
                            }
                        }
                        None => state.needs_orderbook_resync = true,
                    }
                    if let (Some(recorder), Some(book)) =
                        (wall_v2_recorder.as_ref(), state.orderbook.as_ref())
                        && let (Some(best_bid), Some(best_ask)) = (book.best_bid(), book.best_ask())
                    {
                        let wall_snapshot = state
                            .wall_v2
                            .as_ref()
                            .map(|engine| engine.snapshot(update_received_at.timestamp_millis()));
                        let mid_price = (best_bid.price + best_ask.price) / 2.0;
                        if let Err(error) = recorder.try_record_depth(DepthContextRowV1 {
                            schema_version: "depth_context.v1".into(),
                            observation_id: tape_metadata.observation_id.clone(),
                            symbol: tape_metadata.symbol.clone(),
                            exchange_event_time_ms: tape_metadata
                                .exchange_event_time_ms
                                .unwrap_or_default(),
                            transaction_time_ms: tape_metadata.transaction_time_ms,
                            local_received_at_ms: tape_metadata.received_time_ms,
                            first_update_id: tape_metadata.first_update_id,
                            final_update_id: tape_metadata.final_update_id,
                            previous_final_update_id: tape_metadata.previous_final_update_id,
                            best_bid: best_bid.price,
                            best_ask: best_ask.price,
                            mid_price,
                            spread_bps: 10_000.0 * (best_ask.price - best_bid.price) / mid_price,
                            bid_coverage_bps: wall_snapshot
                                .as_ref()
                                .map_or(0.0, |value| value.trustworthy_bid_coverage_bps),
                            ask_coverage_bps: wall_snapshot
                                .as_ref()
                                .map_or(0.0, |value| value.trustworthy_ask_coverage_bps),
                            sequence_continuous: depth_sequence_continuous,
                            config_hash: wall_v2_config_hash.clone(),
                        }) {
                            warn!("Liquidity Wall V2 depth-context queue failed: {error:#}");
                        }
                    }
                    emit_wall_v2_snapshot(
                        &compute_observers,
                        &state,
                        &policy.driver.futures_pair,
                        &wall_v2_run_id,
                        &wall_v2_config_hash,
                        update_received_at.timestamp_millis(),
                        &wall_v2_snapshot_tx,
                        &wall_v2_event_tx_driver,
                        &mut previous_wall_v2,
                        wall_v2_recorder.as_ref(),
                    );
                    if policy.event_driven_signals {
                        let next_snapshot = compute_engine_snapshot(
                            &compute_observers,
                            &policy.snapshot,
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
                        if let Some(aggregate_trade_id) = sample.aggregate_trade_id {
                            agg_trade_recovery_cursor.observe_live_id(aggregate_trade_id);
                        }
                        if let Some(recorder) = wall_v2_recorder.as_ref()
                            && let Err(error) = recorder.try_record_trade(AggTradeEvidenceRowV1 {
                                schema_version: "agg_trade_evidence.v1".into(),
                                aggregate_trade_id: sample.aggregate_trade_id,
                                first_trade_id: sample.first_trade_id,
                                last_trade_id: sample.last_trade_id,
                                symbol: policy.driver.futures_pair.clone(),
                                price: sample.price,
                                quantity: sample.quantity,
                                trade_time_ms: sample.ts.timestamp_millis(),
                                is_buyer_maker: !sample.aggressive_buy,
                                exchange_event_time_ms: sample
                                    .exchange_event_time
                                    .map_or_else(|| sample.ts.timestamp_millis(), |value| value.timestamp_millis()),
                                local_received_at_ms: sample.local_received_at.timestamp_millis(),
                            })
                        {
                            warn!("Liquidity Wall V2 aggregate-trade queue failed: {error:#}");
                        }
                        if let (Some(engine), Some(aggregate_trade_id)) =
                            (state.wall_v2.as_mut(), sample.aggregate_trade_id)
                        {
                            engine.observe_trade(ExecutionEvidenceV1 {
                                aggregate_trade_id,
                                first_trade_id: sample.first_trade_id,
                                last_trade_id: sample.last_trade_id,
                                price: sample.price,
                                quantity: sample.quantity,
                                trade_time_ms: sample.ts.timestamp_millis(),
                                is_buyer_maker: !sample.aggressive_buy,
                            });
                        }
                        if let Some(recorder) = path_risk_v2_feature_tape.as_mut() {
                            if let Err(error) = recorder.observe_runtime_sample(&sample) {
                                warn!("Path Risk V2 path accumulation failed; liquidity remains active: {error:#}");
                            }
                        }
                        state.realized_volatility.observe(sample.ts, sample.price);
                        state.minute_volume_buckets.push(sample.clone());
                        state.trade_buffer.push(sample);
                    }
                    if policy.event_driven_signals {
                        let next_snapshot = compute_engine_snapshot(
                            &compute_observers,
                            &policy.snapshot,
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
                    if policy.event_driven_signals {
                        let next_snapshot = compute_engine_snapshot(
                            &compute_observers,
                            &policy.snapshot,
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
                        Ok(trades) => {
                            agg_trade_rest_failures = 0;
                            agg_trade_rest_retry_delay = REST_FALLBACK_MIN_INTERVAL;
                            let recovered = trades
                                .iter()
                                .filter_map(agg_trade_sample_from_event)
                                .collect::<Vec<_>>();
                            let gap_was_open = agg_trade_recovery_cursor.has_gap();
                            agg_trade_recovery_cursor.observe_recovered_ids(
                                recovered.iter().filter_map(|sample| sample.aggregate_trade_id),
                            );
                            if gap_was_open && !agg_trade_recovery_cursor.has_gap() {
                                debug!(
                                    next_expected_id = ?agg_trade_recovery_cursor.next_expected_id(),
                                    "aggregate-trade ID gap recovered"
                                );
                            }
                            if let Some(sample) = recovered.last() {
                                if let Some(recorder) = path_risk_v2_feature_tape.as_mut() {
                                    if let Err(error) = recorder.observe_runtime_sample(sample) {
                                        warn!("Path Risk V2 fallback path accumulation failed; liquidity remains active: {error:#}");
                                    }
                                }
                                state.realized_volatility.observe(sample.ts, sample.price);
                                state.minute_volume_buckets.push(sample.clone());
                            } else if trades.is_empty() {
                                debug!("aggregate-trade REST recovery found no newer trades");
                            } else {
                                warn!("agg trade REST fallback returned only unparsable trade samples");
                            }
                            state.trade_buffer.merge_by_key(recovered, |sample| {
                                (sample.aggregate_trade_id, sample.ts)
                            });
                        }
                        Err(err) => {
                            agg_trade_rest_failures = agg_trade_rest_failures.saturating_add(1);
                            agg_trade_rest_retry_delay = rest_fallback_retry_delay_after_error(
                                &err,
                                agg_trade_rest_failures,
                            );
                            if agg_trade_rest_failures <= 3
                                || agg_trade_rest_failures.is_multiple_of(5)
                            {
                                warn!(
                                    "{err}; agg trade REST recovery cooling down for {}s",
                                    agg_trade_rest_retry_delay.as_secs()
                                );
                            } else {
                                debug!(
                                    "{err}; agg trade REST recovery cooling down for {}s",
                                    agg_trade_rest_retry_delay.as_secs()
                                );
                            }
                        }
                    }
                    if policy.event_driven_signals {
                        let next_snapshot = compute_engine_snapshot(
                            &compute_observers,
                            &policy.snapshot,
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
                    if policy.event_driven_signals {
                        let next_snapshot = compute_engine_snapshot(
                            &compute_observers,
                            &policy.snapshot,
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
                    if policy.event_driven_signals {
                        let next_snapshot = compute_engine_snapshot(
                            &compute_observers,
                            &policy.snapshot,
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
                    if let Some(recorder) = path_risk_v2_feature_tape.as_mut() {
                        let now_ms = Utc::now().timestamp_millis();
                        if recorder.is_runtime_tick_due(now_ms) {
                            let candles = state.futures_1m.values();
                            let trades = state.trade_buffer.values();
                            match recorder.record_runtime_tick(now_ms, &candles, &trades) {
                                Ok(results) => {
                                    for result in
                                        results.into_iter().filter(|result| result.appended)
                                    {
                                        debug!(
                                            phase = ?result.row.phase,
                                            quality = %result.row.quality_status,
                                            "Path Risk V2 research feature recorded"
                                        );
                                    }
                                }
                                Err(error) => warn!(
                                    "Path Risk V2 feature recording failed; liquidity remains active: {error:#}"
                                ),
                            }
                        }
                        if let Err(error) = recorder.expire_settlements(now_ms) {
                            warn!("Path Risk V2 settlement expiry failed; liquidity remains active: {error:#}");
                        }
                        if let Err(error) = recorder.checkpoint() {
                            warn!("Path Risk V2 checkpoint failed; liquidity remains active: {error:#}");
                        }
                    }
                    if state.orderbook.as_ref().is_some_and(|book| book.status() == OrderBookStatus::Stale) {
                        state.needs_orderbook_resync = true;
                    }

                    let resync_delay = depth_resync_delay_for_failure(state.orderbook_resync_failures);
                    if state.needs_orderbook_resync && state.last_resync_attempt.elapsed() >= resync_delay {
                        state.last_resync_attempt = Instant::now();
                        match rest.fetch_depth_snapshot(&policy.driver.futures_pair, DEPTH_LIMIT).await {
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

                    if agg_trade_recovery_needed(
                        &policy.driver,
                        state.trade_buffer.last(),
                        Utc::now(),
                        &agg_trade_recovery_cursor,
                    )
                        && state.last_agg_trade_rest_attempt.elapsed() >= agg_trade_rest_retry_delay
                        && !agg_trade_rest_in_flight
                    {
                        state.last_agg_trade_rest_attempt = Instant::now();
                        agg_trade_rest_in_flight = true;
                        let rest_client = rest.clone();
                        let symbol = policy.driver.futures_pair.clone();
                        let first_missing_id = agg_trade_recovery_cursor.next_expected_id().or_else(|| {
                            state
                                .trade_buffer
                                .last()
                                .and_then(|trade| trade.aggregate_trade_id)
                                .map(|trade_id| trade_id.saturating_add(1))
                        });
                        let timeout = agg_trade_rest_fallback_timeout(&policy.driver);
                        let result_tx = agg_trade_rest_tx.clone();
                        tokio::spawn(async move {
                            let recovery = async {
                                match first_missing_id {
                                    Some(from_id) => rest_client
                                        .fetch_agg_trades_from_id(&symbol, from_id, 1_000)
                                        .await,
                                    None => rest_client.fetch_recent_agg_trades(&symbol, 1_000).await,
                                }
                            };
                            let result = match time::timeout(timeout, recovery).await {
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

                    if policy.enable_book_ticker
                        && book_ticker_needs_rest_fallback(&policy.driver, state.latest_book_ticker.as_ref(), Utc::now())
                        && state.last_book_ticker_rest_attempt.elapsed() >= book_ticker_rest_retry_delay
                        && !book_ticker_rest_in_flight
                    {
                        state.last_book_ticker_rest_attempt = Instant::now();
                        book_ticker_rest_in_flight = true;
                        let rest_client = rest.clone();
                        let symbol = policy.driver.futures_pair.clone();
                        let timeout = book_ticker_rest_fallback_timeout(&policy.driver);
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

                    let next_snapshot = compute_engine_snapshot(
                        &compute_observers,
                        &policy.snapshot,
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
        if let Some(recorder) = wall_v2_recorder {
            match tokio::task::spawn_blocking(move || recorder.shutdown()).await {
                Ok(Ok(_stats)) => {}
                Ok(Err(error)) => warn!("Liquidity Wall V2 recorder shutdown failed: {error:#}"),
                Err(error) => warn!("Liquidity Wall V2 recorder shutdown task failed: {error}"),
            }
        }
    });

    Ok(LiquidityWatchHandle::new(
        snapshot_rx,
        event_tx,
        wall_v2_snapshot_rx,
        wall_v2_event_tx,
        LiquidityRuntime::new(
            LiquidityTaskSet::new(shutdown_tx, tasks, vec![driver_task]),
            storage_maintenance,
            storage_maintenance_task,
        ),
    ))
}

fn wall_v2_api_snapshot(
    state: &LiquidityEngineState,
    symbol: &str,
    run_id: &str,
    config_hash: &str,
    now_ms: i64,
    recorder: Option<&LiquidityWallRecorderV2>,
) -> LiquidityApiSnapshotV2 {
    let mut snapshot = state.wall_v2.as_ref().map_or_else(
        || LiquidityApiSnapshotV2 {
            schema_version: "liquidity_api_snapshot.v2".into(),
            generated_at: Utc::now(),
            symbol: symbol.into(),
            run_id: run_id.into(),
            config_hash: config_hash.into(),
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
            persistence_available_bytes: None,
            persistence_last_error: None,
            persistence_worker_running: false,
            persistence_topology_rows_rejected: 0,
            persistence_topology_logical_bytes: 0,
            persistence_topology_compressed_bytes: 0,
            persistence_topology_compression_ratio: None,
            persistence_topology_projected_bytes_per_day: None,
            bid_segments: Vec::new(),
            ask_segments: Vec::new(),
            vacuum_regions: Vec::new(),
            walls: Vec::new(),
        },
        |engine| {
            engine
                .snapshot(now_ms)
                .to_api_snapshot(symbol, run_id, config_hash, false, now_ms)
        },
    );
    if let Some(recorder) = recorder {
        let stats = recorder.stats();
        snapshot.persistence_paused_low_disk = stats.persistence_paused_low_disk;
        snapshot.persistence_available_bytes = stats.available_bytes;
        snapshot.persistence_worker_running = stats.worker_running;
        snapshot.persistence_topology_rows_rejected = stats.topology_rows_rejected;
        snapshot.persistence_topology_logical_bytes = stats.topology_logical_bytes_published;
        snapshot.persistence_topology_compressed_bytes = stats.topology_compressed_bytes_published;
        snapshot.persistence_topology_compression_ratio = stats.topology_compression_ratio();
        snapshot.persistence_topology_projected_bytes_per_day =
            stats.projected_topology_bytes_per_day();
        snapshot.persistence_last_error = stats.last_error;
    }
    snapshot
}

fn compute_engine_snapshot(
    observers: &LiquidityComputeObservers,
    policy: &LiquiditySnapshotPolicy,
    refresh_ms: u64,
    state: &mut LiquidityEngineState,
) -> LiquidityEngineSnapshot {
    let operation = observers
        .engine_snapshot()
        .begin(engine_snapshot_operation(&policy.symbol, state));
    let snapshot = build_engine_snapshot_with_policy(policy, refresh_ms, state);
    operation.complete(engine_snapshot_output(&snapshot));
    snapshot
}

#[allow(clippy::too_many_arguments)]
fn compute_wall_v2_snapshot(
    observers: &LiquidityComputeObservers,
    state: &LiquidityEngineState,
    symbol: &str,
    run_id: &str,
    config_hash: &str,
    now_ms: i64,
    recorder: Option<&LiquidityWallRecorderV2>,
) -> LiquidityApiSnapshotV2 {
    let operation = observers
        .wall_snapshot()
        .begin(wall_snapshot_operation(symbol, now_ms, state));
    let snapshot = wall_v2_api_snapshot(state, symbol, run_id, config_hash, now_ms, recorder);
    operation.complete(wall_snapshot_output(&snapshot));
    snapshot
}

#[allow(clippy::too_many_arguments)]
fn emit_wall_v2_snapshot(
    observers: &LiquidityComputeObservers,
    state: &LiquidityEngineState,
    symbol: &str,
    run_id: &str,
    config_hash: &str,
    now_ms: i64,
    snapshot_tx: &watch::Sender<LiquidityApiSnapshotV2>,
    event_tx: &broadcast::Sender<LiquidityApiEventV2>,
    previous: &mut LiquidityApiSnapshotV2,
    recorder: Option<&LiquidityWallRecorderV2>,
) {
    let topology_derivation = state
        .wall_v2
        .as_ref()
        .and_then(LiquidityWallV2Engine::topology_derivation_context);
    let next = compute_wall_v2_snapshot(
        observers,
        state,
        symbol,
        run_id,
        config_hash,
        now_ms,
        recorder,
    );
    if previous.topology_observed_at != next.topology_observed_at
        && let (Some(recorder), Some(observed_at)) = (recorder, next.topology_observed_at)
        && let Some(derivation) = topology_derivation
        && let Err(error) = recorder.try_record_topology(
            WallTopologyObservation {
                observed_at,
                trustworthy_bid_coverage_bps: next.trustworthy_bid_coverage_bps,
                trustworthy_ask_coverage_bps: next.trustworthy_ask_coverage_bps,
                depth_sequence_continuous: next.depth_sequence_continuous,
                bid_segments: next.bid_segments.clone(),
                ask_segments: next.ask_segments.clone(),
                vacuum_regions: next.vacuum_regions.clone(),
            },
            derivation,
        )
    {
        warn!("Liquidity Wall V2 topology persistence queue failed: {error:#}");
    }
    for event in project_lifecycle_events(previous, &next, symbol) {
        let _ = event_tx.send(event.clone());
        if let Some(recorder) = recorder
            && let Err(error) = recorder.try_record_lifecycle(
                event.event.observed_at.timestamp_millis(),
                serde_json::to_value(&event.event).unwrap_or(serde_json::Value::Null),
            )
        {
            warn!("Liquidity Wall V2 lifecycle persistence queue failed: {error:#}");
        }
    }
    let _ = snapshot_tx.send(next.clone());
    *previous = next;
}
