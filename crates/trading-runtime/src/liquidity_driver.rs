use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::Arc,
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
    liquidity_microstructure::DepthDeltaTapeMetadata,
    liquidity_wall_v2::LiquidityApiSnapshotV2,
    market_ingress::MarketFeedKind,
    market_ingress::MarketFrameSourceV1,
};
use trading_infra::{
    binance_rest::BinanceRestClient,
    binance_ws::{AggTradeEvent, BookTickerEvent, build_agg_trade_stream_name},
    depth_tape_recorder::{DepthTapeRecorder, DepthTapeRecorderConfig},
    liquidity_wall_storage::{LiquidityWallRecorderConfigV2, LiquidityWallRecorderV2},
    market_tape::{MarketTapeSet, MarketTapeSettings, RawMarketPayload},
    observability::{ProcessIdentity, current_process_identity},
    storage_maintenance::{StorageMaintenance, StorageRetention},
};

use crate::{
    liquidity_bootstrap::build_initial_snapshot_with_policy,
    liquidity_compute_observability::{
        LiquidityComputeObservers, engine_snapshot_operation, engine_snapshot_output,
        wall_snapshot_operation, wall_snapshot_output,
    },
    liquidity_depth_resync::{DepthResync, next_depth_update},
    liquidity_driver_policy::*,
    liquidity_engine_snapshot::{LiquiditySnapshotPolicy, build_engine_snapshot_with_policy},
    liquidity_engine_state::{LiquidityEngineState, LiquidityEngineStatePolicy},
    liquidity_feed_observability::{FeedObserver, MarketFeed},
    liquidity_ingest::{
        DepthIngressEvent, FuturesIngressEvent, JournaledFeedRuntime, agg_trade_sample_from_event,
        apply_futures_message, liquidation_sample_from_event, merge_closed_candle_seed,
        run_agg_trade_stream, run_book_ticker_stream, run_depth_stream, run_futures_stream,
        run_liquidation_order_stream,
    },
    liquidity_processing_timing::ProcessingStarted,
    liquidity_wall_publication::{WallPublicationState, WallPublicationWorker},
    liquidity_wall_v2::engine::{LiquidityWallV2Engine, LiquidityWallV2EnginePolicy},
    liquidity_watch::{LiquidityRuntime, LiquidityTaskSet, LiquidityWatchHandle},
    open_interest::{OiRefreshOutcome, oi_refresh_is_due, spawn_open_interest_refresh},
    path_risk_v2_worker::PathRiskV2Worker,
};

const DEPTH_LIMIT: usize = 1000;
const REST_FALLBACK_MIN_INTERVAL: Duration = Duration::from_secs(1);

type AggTradeRestFallbackResult = Result<Vec<AggTradeEvent>, String>;
type BookTickerRestFallbackResult = Result<Option<BookTickerEvent>, String>;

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
    pub market_tape: Option<MarketTapeRuntimePolicy>,
}

#[derive(Debug, Clone)]
pub struct MarketTapeRuntimePolicy {
    pub settings: MarketTapeSettings,
    pub fair_read_batch: usize,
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
    let (shutdown_tx, mut shutdown_rx) = watch::channel(false);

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
        feed_identity.clone(),
        MarketFeed::BookTicker,
        feed_symbol,
        &urls.book_ticker,
    );
    let feed_observers = vec![
        futures_observer.clone(),
        depth_observer.clone(),
        trade_observer.clone(),
        liquidation_observer.clone(),
        book_ticker_observer.clone(),
    ];
    let (tape_boundary_tx, mut tape_boundary_rx) = mpsc::channel(64);

    let (market_tape_set, market_tape_guard) = match &policy.market_tape {
        Some(tape) => {
            let (set, guard) = MarketTapeSet::open(tape.settings.clone(), feed_identity.clone())?;
            (Some(set), Some(guard))
        }
        None => (None, None),
    };
    let tape_fair_read_batch = policy
        .market_tape
        .as_ref()
        .map_or(64, |tape| tape.fair_read_batch);
    let futures_journal = build_journaled_feed(
        market_tape_set.as_ref(),
        MarketFeedKind::Futures,
        &policy.driver.futures_pair,
        tape_fair_read_batch,
        tape_boundary_tx.clone(),
        shutdown_rx.clone(),
    )?;
    let depth_journal = build_journaled_feed(
        market_tape_set.as_ref(),
        MarketFeedKind::Depth,
        &policy.driver.futures_pair,
        tape_fair_read_batch,
        tape_boundary_tx.clone(),
        shutdown_rx.clone(),
    )?;
    let agg_trade_journal = build_journaled_feed(
        market_tape_set.as_ref(),
        MarketFeedKind::AggTrade,
        &policy.driver.futures_pair,
        tape_fair_read_batch,
        tape_boundary_tx.clone(),
        shutdown_rx.clone(),
    )?;
    let liquidation_journal = build_journaled_feed(
        market_tape_set.as_ref(),
        MarketFeedKind::Liquidation,
        &policy.driver.futures_pair,
        tape_fair_read_batch,
        tape_boundary_tx.clone(),
        shutdown_rx.clone(),
    )?;
    let book_ticker_journal = build_journaled_feed(
        market_tape_set.as_ref(),
        MarketFeedKind::BookTicker,
        &policy.driver.futures_pair,
        tape_fair_read_batch,
        tape_boundary_tx,
        shutdown_rx.clone(),
    )?;
    let agg_trade_recovery_tape = agg_trade_journal
        .as_ref()
        .map(|journal| journal.ingress.clone());
    let futures_recovery_tape = futures_journal
        .as_ref()
        .map(|journal| journal.ingress.clone());
    let depth_recovery_tape = depth_journal
        .as_ref()
        .map(|journal| journal.ingress.clone());
    let book_ticker_recovery_tape = book_ticker_journal
        .as_ref()
        .map(|journal| journal.ingress.clone());

    let (futures_seed_tx, mut futures_seed_rx) = mpsc::channel(4);
    let seed_rest = rest.clone();
    let seed_pair = policy.driver.futures_pair.clone();
    let seed_contract_type = policy.driver.futures_contract_type.clone();
    let seed_limit = policy.kline_1m_lookback;
    let seed_recovery_tape = futures_recovery_tape.clone();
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
                    let seed = if let Some(tape) = seed_recovery_tape.as_ref() {
                        let payloads = seed
                            .iter()
                            .map(|candle| {
                                serde_json::to_vec(candle)
                                    .map(RawMarketPayload::Text)
                                    .map(|payload| (Utc::now(), payload))
                                    .map_err(|error| {
                                        format!("failed to encode futures REST recovery: {error}")
                                    })
                            })
                            .collect::<Result<Vec<_>, String>>();
                        match payloads {
                            Ok(payloads) => match tape
                                .append_recovery_payloads(
                                    MarketFrameSourceV1::RestRecovery,
                                    payloads,
                                    "closed futures kline recovery",
                                )
                                .await
                            {
                                Ok(Some(identity)) => match tape
                                    .wait_consumed_at_least(identity.ingress_sequence)
                                    .await
                                {
                                    Ok(()) => Vec::new(),
                                    Err(error) => {
                                        let _ = futures_seed_tx
                                            .send(FuturesSeedEvent::Failed(format!(
                                                "futures tape consumer failed: {error:#}"
                                            )))
                                            .await;
                                        time::sleep(futures_seed_retry_delay(attempt)).await;
                                        attempt = attempt.saturating_add(1);
                                        continue;
                                    }
                                },
                                Ok(None) => Vec::new(),
                                Err(error) => {
                                    let _ = futures_seed_tx
                                        .send(FuturesSeedEvent::Failed(format!(
                                            "futures tape recovery failed: {error:#}"
                                        )))
                                        .await;
                                    time::sleep(futures_seed_retry_delay(attempt)).await;
                                    attempt = attempt.saturating_add(1);
                                    continue;
                                }
                            },
                            Err(error) => {
                                let _ = futures_seed_tx.send(FuturesSeedEvent::Failed(error)).await;
                                time::sleep(futures_seed_retry_delay(attempt)).await;
                                attempt = attempt.saturating_add(1);
                                continue;
                            }
                        }
                    } else {
                        seed
                    };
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

    let mut tasks = vec![bootstrap_task];
    let mut journal_tasks = Vec::new();
    let futures_is_journaled = futures_journal.is_some();
    let futures_task = tokio::spawn(run_futures_stream(
        urls.futures,
        futures_tx,
        binance_proxy_url.clone(),
        futures_observer,
        futures_journal,
    ));
    if futures_is_journaled {
        journal_tasks.push(futures_task)
    } else {
        tasks.push(futures_task)
    }
    let depth_is_journaled = depth_journal.is_some();
    let depth_task = tokio::spawn(run_depth_stream(
        urls.depth,
        depth_tx,
        depth_websocket_idle_timeout(&policy.driver),
        binance_proxy_url.clone(),
        depth_observer,
        depth_journal,
    ));
    if depth_is_journaled {
        journal_tasks.push(depth_task)
    } else {
        tasks.push(depth_task)
    }
    let trade_is_journaled = agg_trade_journal.is_some();
    let trade_task = tokio::spawn(run_agg_trade_stream(
        urls.trade,
        trade_tx,
        agg_trade_websocket_idle_timeout(&policy.driver),
        binance_proxy_url.clone(),
        trade_observer.clone(),
        agg_trade_journal,
    ));
    if trade_is_journaled {
        journal_tasks.push(trade_task)
    } else {
        tasks.push(trade_task)
    }
    let liquidation_is_journaled = liquidation_journal.is_some();
    let liquidation_task = tokio::spawn(run_liquidation_order_stream(
        urls.liquidation,
        liquidation_tx,
        liquidation_websocket_idle_timeout(&policy.driver),
        binance_proxy_url.clone(),
        liquidation_observer,
        liquidation_journal,
    ));
    if liquidation_is_journaled {
        journal_tasks.push(liquidation_task)
    } else {
        tasks.push(liquidation_task)
    }
    let (storage_maintenance, mut storage_maintenance_task) = StorageMaintenance::start(64);
    if policy.enable_book_ticker {
        let book_ticker_is_journaled = book_ticker_journal.is_some();
        let book_ticker_task = tokio::spawn(run_book_ticker_stream(
            urls.book_ticker,
            book_ticker_tx,
            book_ticker_websocket_idle_timeout(&policy.driver),
            binance_proxy_url.clone(),
            book_ticker_observer,
            book_ticker_journal,
        ));
        if book_ticker_is_journaled {
            journal_tasks.push(book_ticker_task)
        } else {
            tasks.push(book_ticker_task)
        }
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
            Ok(recorder) => Some(Arc::new(recorder)),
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
        wall_v2_recorder.as_deref(),
    );
    let (wall_v2_snapshot_tx, wall_v2_snapshot_rx) = watch::channel(initial_wall_v2.clone());
    let (wall_v2_event_tx, _) = broadcast::channel(256);
    for event in build_api_events(None, &initial_snapshot) {
        let _ = event_tx.send(event);
    }

    let event_tx_driver = event_tx.clone();
    let wall_v2_event_tx_driver = wall_v2_event_tx.clone();
    let storage_maintenance_driver = storage_maintenance.clone();
    let depth_tape_recorder = DepthTapeRecorder::start(policy.tape_recorder.clone());
    let (behavior_tx, behavior_rx) = watch::channel(
        trading_core::liquidity_microstructure::DepthBehaviorPublicationV1::default(),
    );
    let (delta_compute_ready_tx, mut delta_compute_ready_rx) = mpsc::channel::<()>(1);
    let delta_compute = crate::liquidity_depth_analysis::start_delta_compute_pool(move || {
        let _ = delta_compute_ready_tx.try_send(());
    })?;
    let mut analysis_state = LiquidityEngineState::new(&policy.state, state.wall_v2.take());
    if let Some(engine) = analysis_state.wall_v2.as_mut() {
        engine.require_trade_progress();
    }
    let publisher_result = WallPublicationWorker::start(
        WallPublicationState::new(
            compute_observers.wall_publish().clone(),
            initial_wall_v2,
            wall_v2_snapshot_tx,
            wall_v2_event_tx_driver,
            wall_v2_recorder.clone(),
        ),
        64,
    );
    let publisher = match require_started(
        publisher_result,
        &mut tasks,
        &mut journal_tasks,
        &mut storage_maintenance_task,
    )
    .await
    {
        Ok(publisher) => publisher,
        Err(error) => {
            // No scientific worker owns these recorders yet. Finalize them
            // explicitly rather than detaching a partially initialized sink.
            tokio::task::spawn_blocking(move || {
                drop(depth_tape_recorder);
                if let Some(recorder) = wall_v2_recorder {
                    match Arc::try_unwrap(recorder) {
                        Ok(recorder) => {
                            if let Err(error) = recorder.shutdown() {
                                warn!("wall recorder startup cleanup failed: {error:#}");
                            }
                        }
                        Err(_) => {
                            warn!("wall recorder startup cleanup retained an unexpected owner")
                        }
                    }
                }
            })
            .await?;
            return Err(error.into());
        }
    };
    let (analysis_shutdown_tx, analysis_shutdown_rx) = std::sync::mpsc::channel();
    let (analysis_finish_tx, analysis_finish_rx) = std::sync::mpsc::channel();
    let analysis_result = crate::liquidity_analysis_worker::OrderedAnalysisWorker::start(
        crate::liquidity_depth_analysis::DepthAnalysisState {
            delta: Default::default(),
            delta_compute,
            seen_trade_ids: Default::default(),
            recent_trade_ids: Default::default(),
            state: analysis_state,
            policy: policy.clone(),
            run_id: wall_v2_run_id.clone(),
            config_hash: wall_v2_config_hash.clone(),
            depth_recorder: depth_tape_recorder,
            wall_recorder: wall_v2_recorder,
            maintenance: storage_maintenance_driver,
            observers: compute_observers.clone(),
            publisher,
            behavior_tx,
        },
        4096,
        64,
        crate::liquidity_depth_analysis::DepthAnalysisState::reset,
        move |state| {
            let _ = analysis_finish_tx.send(state.finish_checked());
        },
        analysis_failure_observer(),
    );
    let analysis_worker = require_started(
        analysis_result,
        &mut tasks,
        &mut journal_tasks,
        &mut storage_maintenance_task,
    )
    .await?;
    let trade_observer_driver = trade_observer.clone();
    let analysis_validity = analysis_worker.validity();
    let analysis_validity_driver = analysis_validity.clone();
    let mut path_risk_v2_feature_tape =
        policy.path_risk_v2_feature_tape.clone().and_then(|config| {
            match PathRiskV2Worker::start(config, &policy.driver.futures_pair) {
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
        let mut previous_depth_exchange_ms = None;
        let mut previous_book_levels: Option<(
            std::sync::Arc<[trading_infra::orderbook::OrderBookLevel]>,
            std::sync::Arc<[trading_infra::orderbook::OrderBookLevel]>,
        )> = None;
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
        let mut oi_retry_not_before = None;
        let mut depth_resync = DepthResync::new();
        let mut journaled_depth_snapshot_pending = false;
        let mut replay_depth_updates = VecDeque::new();
        let mut feed_queue_high_water = [0_usize; 5];

        loop {
            for (high, queued) in feed_queue_high_water.iter_mut().zip([
                futures_rx.len(),
                depth_rx.len(),
                trade_rx.len(),
                book_ticker_rx.len(),
                liquidation_rx.len(),
            ]) {
                *high = (*high).max(queued);
            }
            let behavior_publication = behavior_rx.borrow().clone();
            if analysis_validity_driver.is_current() {
                state.latest_depth_behavior = behavior_publication.snapshot;
                state.depth_behavior_health = behavior_publication.health;
            } else {
                state.latest_depth_behavior = None;
                state.depth_behavior_health = behavior_publication.health;
                state.depth_behavior_health.status =
                    trading_core::liquidity_microstructure::DepthBehaviorAvailabilityV1::Degraded;
                state.depth_behavior_health.ready = false;
                state.depth_behavior_health.last_rejection_reason =
                    Some("ANALYSIS_GENERATION_INVALID".to_string());
            }
            tokio::select! {
                changed = shutdown_rx.changed() => {
                    if changed.is_err() || *shutdown_rx.borrow() {
                        break;
                    }
                }
                Some(boundary) = tape_boundary_rx.recv() => {
                    debug!(
                        event_code = "market.tape.generation_invalidated",
                        feed = boundary.feed.as_str(),
                        "durable market feed generation invalidated"
                    );
                    match boundary.feed {
                        MarketFeedKind::Depth => {
                            journaled_depth_snapshot_pending = false;
                            state.orderbook = None;
                            state.needs_orderbook_resync = true;
                            state.processing_timings.depth = None;
                            replay_depth_updates.clear();
                            previous_book_levels = None;
                            previous_depth_exchange_ms = None;
                            analysis_worker.reset();
                        }
                        MarketFeedKind::AggTrade => {
                            state.processing_timings.agg_trade = None;
                            analysis_worker.reset();
                        }
                        MarketFeedKind::BookTicker => {
                            state.latest_book_ticker = None;
                            state.processing_timings.book_ticker = None;
                            analysis_worker.reset();
                        }
                        MarketFeedKind::Futures => {
                            state.live_candle = None;
                        }
                        MarketFeedKind::Liquidation => {}
                    }
                }
                _ = oi_refresh_tick.tick() => {
                    if !oi_refresh_in_flight && oi_refresh_is_due(Utc::now(), oi_retry_not_before) {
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
                Some(()) = delta_compute_ready_rx.recv() => {
                    if !analysis_worker.offer_tagged(
                        false,
                        crate::liquidity_worker_diagnostics::TaskKind::Tick,
                        |analysis, generation| analysis.tick(generation),
                    ) {
                        state.needs_orderbook_resync = true;
                    }
                }
                Some(outcome) = oi_refresh_rx.recv() => {
                    oi_refresh_in_flight = false;
                    if outcome.point.is_some() {
                        oi_retry_not_before = None;
                    } else if let Some(deadline) = outcome.retry_not_before {
                        oi_retry_not_before = Some(deadline);
                    }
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
                    match message {
                        FuturesIngressEvent::Stream(message) => {
                            match apply_futures_message(&mut state.futures_1m, &mut state.live_candle, message) {
                                Ok(_) => {}
                                Err(err) => warn!("failed to decode liquidity futures candle: {err:#}"),
                            }
                        }
                        FuturesIngressEvent::RecoveryCandle(candle) => {
                            merge_closed_candle_seed(&mut state.futures_1m, vec![candle]);
                        }
                    }
                }
                result = depth_resync.next() => {
                    match result.and_then(|snapshot| match snapshot {
                        Some(snapshot) => depth_resync.reconcile(snapshot).map(Some),
                        None => Ok(None),
                    }) {
                        Ok(None) => {}
                        Ok(Some(recovered)) => {
                            state.orderbook = Some(recovered.book);
                            replay_depth_updates = recovered.updates;
                            state.needs_orderbook_resync = false;
                            state.orderbook_resync_failures = 0;
                        }
                        Err(error) => {
                            journaled_depth_snapshot_pending = false;
                            state.orderbook_resync_failures = state.orderbook_resync_failures.saturating_add(1);
                            if should_log_depth_resync_failure(state.orderbook_resync_failures) {
                                let next_delay = depth_resync_delay_for_failure(state.orderbook_resync_failures);
                                warn!("depth resync failed; next retry in {}s: {error}", next_delay.as_secs());
                            }
                        }
                    }
                }
                Some(depth_event) = next_depth_update(&mut depth_rx, &mut replay_depth_updates) => {
                    let update = match depth_event {
                        DepthIngressEvent::Delta(update) => update,
                        DepthIngressEvent::RecoverySnapshot(snapshot) => {
                            journaled_depth_snapshot_pending = false;
                            match depth_resync.reconcile(snapshot) {
                                Ok(recovered) => {
                                    state.orderbook = Some(recovered.book);
                                    replay_depth_updates = recovered.updates;
                                    state.needs_orderbook_resync = false;
                                    state.orderbook_resync_failures = 0;
                                }
                                Err(error) => {
                                    state.orderbook_resync_failures = state.orderbook_resync_failures.saturating_add(1);
                                    warn!("journaled depth resync failed: {error}");
                                }
                            }
                            continue;
                        }
                    };
                    if depth_resync.should_buffer_updates(journaled_depth_snapshot_pending) {
                        depth_resync.buffer_update(update);
                        continue;
                    }
                    let processing = ProcessingStarted::new(update.final_update_id, update.local_received_at);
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
                    match state.orderbook.as_mut() {
                        Some(book) => {
                            let (old_bids, old_asks) = previous_book_levels.take()
                                .unwrap_or_else(|| (std::sync::Arc::from(book.bids()), std::sync::Arc::from(book.asks())));
                            let since = state.last_depth_delta_tape_at
                                .unwrap_or(update_received_at - chrono::Duration::seconds(1));
                            if !book.apply_update(update) {
                                state.needs_orderbook_resync = true;
                                analysis_worker.reset();
                            } else {
                                let bids: std::sync::Arc<[trading_infra::orderbook::OrderBookLevel]> = book.bids().into();
                                let asks: std::sync::Arc<[trading_infra::orderbook::OrderBookLevel]> = book.asks().into();
                                previous_book_levels = Some((bids.clone(), asks.clone()));
                                let mut trade_transport = trade_observer_driver.transport_snapshot();
                                let transport_connected = trade_transport.connected;
                                let gap_free = !agg_trade_recovery_cursor.has_gap();
                                let interval_complete = trade_rx.is_empty() && transport_connected && gap_free;
                                // Market silence is not a transport failure. The
                                // socket owner already supervises heartbeat and
                                // reconnect state; attribution only needs that
                                // transport continuity plus a gap-free tape.
                                let stream_healthy = transport_connected && gap_free;
                                if let Some(evidence) = trade_transport.ingestion.as_mut() {
                                    // Keep its original clock/cursors. A later empty
                                    // queue must not refresh an older receipt.
                                    evidence.runtime_queue_frames = evidence.runtime_queue_frames.max(trade_rx.len());
                                    evidence.healthy &= stream_healthy && !agg_trade_rest_in_flight
                                        && tape_boundary_rx.is_empty();
                                }
                                let trade_connection_ms = trade_transport.connected_at_ms;
                                let execution_until_ms = tape_metadata.transaction_time_ms.or(tape_metadata.exchange_event_time_ms);
                                let input = crate::liquidity_depth_analysis::DepthAnalysisInput {
                                    aggregate_depth_event_at_ms: tape_metadata.exchange_event_time_ms.filter(|event_ms| {
                                        book.matches_applied_depth(tape_metadata.final_update_id, *event_ms, tape_metadata.received_time_ms)
                                    }),
                                    snapshot_depth_coverage: book.snapshot_depth_coverage(),
                                    execution_since_ms: previous_depth_exchange_ms,
                                    trade_connection_ms,
                                    trade_transport: Some(trade_transport),
                                    metadata: tape_metadata, since, old_bids, old_asks, bids, asks,
                                    book_ticker: state.latest_book_ticker.clone(),
                                    trade_stream_healthy: stream_healthy,
                                    consumed_trade_through_ms: if interval_complete { state.trade_buffer.last().map(|trade| trade.ts.timestamp_millis()) } else { None },
                                    receipt_interval_complete: interval_complete,
                                };
                                previous_depth_exchange_ms = execution_until_ms;
                                if !analysis_worker.offer_tagged(true, crate::liquidity_worker_diagnostics::TaskKind::Depth, move |analysis, generation| analysis.depth(input, generation)) {
                                    state.needs_orderbook_resync = true;
                                }
                                state.last_depth_delta_tape_at = Some(update_received_at);
                            }
                        }
                        None => state.needs_orderbook_resync = true,
                    }
                    state.processing_timings.depth = Some(processing.finish());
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
                    let processing = trade.aggregate_trade_id.map(|id| ProcessingStarted::new(id, trade.local_received_at));
                    if let Some(sample) = agg_trade_sample_from_event(&trade) {
                        if let Some(aggregate_trade_id) = sample.aggregate_trade_id {
                            agg_trade_recovery_cursor.observe_live_id(aggregate_trade_id);
                        }
                        let analysis_sample = sample.clone();
                        if !analysis_worker.offer_tagged(false, crate::liquidity_worker_diagnostics::TaskKind::Trade, move |analysis, generation| { analysis.trade(analysis_sample, true); analysis.tick(generation); }) {
                            state.needs_orderbook_resync = true;
                        }
                        if let Some(worker) = path_risk_v2_feature_tape.as_ref() {
                            worker.try_observe_trade(&sample);
                        }
                        state.realized_volatility.observe(sample.ts, sample.price);
                        state.minute_volume_buckets.push(sample.clone());
                        state.trade_buffer.push(sample);
                    }
                    state.processing_timings.agg_trade = processing.map(ProcessingStarted::finish);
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
                            let analysis_samples = recovered.clone();
                            if !analysis_worker.offer_tagged(false, crate::liquidity_worker_diagnostics::TaskKind::RecoveredTrades, move |analysis, _| analysis.recovered_trades(analysis_samples)) {
                                state.needs_orderbook_resync = true;
                            }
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
                                if let Some(worker) = path_risk_v2_feature_tape.as_ref() {
                                    worker.try_observe_trade(sample);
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
                    let processing = ProcessingStarted::new(book_ticker.update_id, book_ticker.local_received_at);
                    state.latest_book_ticker = Some(book_ticker);
                    state.processing_timings.book_ticker = Some(processing.finish());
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
                            if let Some(book_ticker) = book_ticker {
                                state.latest_book_ticker = Some(book_ticker);
                            }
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
                    analysis_worker.offer_tagged(false, crate::liquidity_worker_diagnostics::TaskKind::Tick, |analysis, generation| analysis.tick(generation));
                    debug!(event_code = "liquidity.analysis.queue_state", metrics = %analysis_worker.metrics(),
                        depth_queue = depth_rx.len(), agg_trade_queue = trade_rx.len(), book_ticker_queue = book_ticker_rx.len(),
                        sampled_feed_queue_high_water = ?feed_queue_high_water,
                        "liquidity processing queues");
                    if let Some(tape) = market_tape_set.as_ref() {
                        let health = tape.health_snapshot();
                        if let Some(stream)=health.streams.iter().find(|s|s.feed==MarketFeedKind::AggTrade) {
                            trade_observer_driver.record_ingestion(trading_core::liquidity_service::AggTradeIngestionV1 {
                                schema_version:"agg_trade_ingestion.v1".into(),
                                observed_at_ms:Utc::now().timestamp_millis(),
                                received_sequence:stream.received_sequence,
                                durable_sequence:stream.durable_sequence,
                                consumed_sequence:stream.consumed_sequence,
                                runtime_queue_frames:trade_rx.len(),
                                applied_trade_id:state.trade_buffer.last().and_then(|t|t.aggregate_trade_id),
                                gap_count:stream.external_gaps,parse_rejections:stream.parse_rejections,
                                healthy:stream.fatal_error.is_none() && !stream.deadline_degraded
                                    && !agg_trade_recovery_cursor.has_gap() && !agg_trade_rest_in_flight
                                    && tape_boundary_rx.is_empty(),
                            });
                        }
                        debug!(
                            event_code = "market.tape.health",
                            stream_count = health.streams.len(),
                            streams = ?health.streams,
                            "durable market tape health"
                        );
                    }
                    if analysis_worker.failed() { state.needs_orderbook_resync = true; }
                    if let Some(worker) = path_risk_v2_feature_tape.as_mut() {
                        let now_ms = Utc::now().timestamp_millis();
                        worker.try_tick(now_ms, || (state.futures_1m.values(), state.trade_buffer.values()));
                    }
                    if state.orderbook.as_ref().is_some_and(|book| book.status() == OrderBookStatus::Stale) {
                        state.needs_orderbook_resync = true;
                    }

                    if policy.wall_v2.is_some() && !state.needs_orderbook_resync {
                        if let Some(evidence) = depth_resync.coverage_refresh(
                            state.orderbook.as_ref(), journaled_depth_snapshot_pending,
                            state.last_resync_attempt.elapsed(),
                        ) {
                            state.needs_orderbook_resync = true;
                            tracing::info!(event_code="depth.coverage.refresh_requested",
                                snapshot_update_id=evidence.snapshot_update_id,
                                depth_update_id=evidence.depth_update_id,
                                mid_price=evidence.mid_price, radius_bps=evidence.radius_bps,
                                bid_floor_price=evidence.bid_floor_price,
                                ask_ceiling_price=evidence.ask_ceiling_price,
                                "certified range exhausted; requesting budgeted snapshot and delta rebridge");
                        }
                    }

                    let resync_delay = depth_resync_delay_for_failure(state.orderbook_resync_failures);
                    if state.needs_orderbook_resync && depth_resync.can_start_request(journaled_depth_snapshot_pending) && state.last_resync_attempt.elapsed() >= resync_delay {
                        state.last_resync_attempt = Instant::now();
                        // Never publish the old book as execution-grade during recovery.
                        state.orderbook = None;
                        state.processing_timings.depth = None;
                        replay_depth_updates.clear();
                        state.last_depth_delta_tape_at = None;
                        previous_book_levels = None;
                        previous_depth_exchange_ms = None;
                        analysis_worker.reset();
                        let journaled = depth_recovery_tape.is_some();
                        if depth_resync.start(
                            rest.clone(),
                            policy.driver.futures_pair.clone(),
                            DEPTH_LIMIT,
                            depth_recovery_tape.clone(),
                        ) {
                            journaled_depth_snapshot_pending = journaled;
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
                        let recovery_tape = agg_trade_recovery_tape.clone();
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
                                Ok(Ok(trades)) => {
                                    if let Some(tape) = recovery_tape {
                                        let stream = build_agg_trade_stream_name(&symbol);
                                        let payloads = trades
                                            .iter()
                                            .map(|trade| {
                                                let payload = serde_json::to_vec(&serde_json::json!({
                                                    "stream": stream,
                                                    "data": trade,
                                                }))
                                                .map(RawMarketPayload::Text)
                                                .map_err(|error| format!("failed to encode agg trade REST recovery: {error}"))?;
                                                Ok((trade.local_received_at, payload))
                                            })
                                            .collect::<Result<Vec<_>, String>>();
                                        match payloads {
                                            Ok(payloads) => match tape
                                                .append_recovery_payloads(
                                                    MarketFrameSourceV1::RestRecovery,
                                                    payloads,
                                                    "agg trade ID recovery",
                                                )
                                                .await
                                            {
                                                Ok(Some(identity)) => match tape
                                                    .wait_consumed_at_least(identity.ingress_sequence)
                                                    .await
                                                {
                                                    Ok(()) => Ok(Vec::new()),
                                                    Err(error) => Err(format!(
                                                        "agg trade tape consumer failed: {error:#}"
                                                    )),
                                                },
                                                Ok(None) => Ok(Vec::new()),
                                                Err(error) => Err(format!(
                                                    "agg trade tape recovery failed: {error:#}"
                                                )),
                                            },
                                            Err(error) => Err(error),
                                        }
                                    } else {
                                        Ok(trades)
                                    }
                                }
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
                        let recovery_tape = book_ticker_recovery_tape.clone();
                        tokio::spawn(async move {
                            let result = match time::timeout(
                                timeout,
                                rest_client.fetch_book_ticker(&symbol),
                            )
                            .await
                            {
                                Ok(Ok(book_ticker)) => {
                                    if let Some(tape) = recovery_tape {
                                        let payload = serde_json::to_vec(&book_ticker)
                                            .map(RawMarketPayload::Text)
                                            .map_err(|error| format!(
                                                "failed to encode book ticker REST recovery: {error}"
                                            ));
                                        match payload {
                                            Ok(payload) => match tape
                                                .append_recovery_payloads(
                                                    MarketFrameSourceV1::RestStateRecovery,
                                                    vec![(book_ticker.local_received_at, payload)],
                                                    "book ticker current BBO recovery",
                                                )
                                                .await
                                            {
                                                Ok(Some(identity)) => match tape
                                                    .wait_consumed_at_least(identity.ingress_sequence)
                                                    .await
                                                {
                                                    Ok(()) => Ok(None),
                                                    Err(error) => Err(format!(
                                                        "book ticker tape consumer failed: {error:#}"
                                                    )),
                                                },
                                                Ok(None) => Ok(None),
                                                Err(error) => Err(format!(
                                                    "book ticker tape recovery failed: {error:#}"
                                                )),
                                            },
                                            Err(error) => Err(error),
                                        }
                                    } else {
                                        Ok(Some(book_ticker))
                                    }
                                }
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
        drop(depth_resync);
        if let Some(worker) = path_risk_v2_feature_tape {
            match tokio::task::spawn_blocking(move || worker.shutdown()).await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => warn!("Path Risk V2 worker shutdown failed: {error:#}"),
                Err(error) => warn!("Path Risk V2 worker shutdown task failed: {error}"),
            }
        }
        let analysis_result = tokio::task::spawn_blocking(move || {
            analysis_worker.shutdown_with_finish_result(analysis_finish_rx)
        })
        .await
        .map_err(anyhow::Error::from)
        .and_then(|result| result);
        if let Err(error) = &analysis_result {
            warn!("liquidity analysis shutdown failed: {error:#}");
        }
        let _ = analysis_shutdown_tx.send(analysis_result);
    });

    Ok(LiquidityWatchHandle::new(
        snapshot_rx,
        event_tx,
        wall_v2_snapshot_rx,
        wall_v2_event_tx,
        LiquidityRuntime::new(
            {
                journal_tasks.push(driver_task);
                LiquidityTaskSet::new(shutdown_tx, tasks, journal_tasks)
            },
            storage_maintenance,
            storage_maintenance_task,
            market_tape_guard,
        )
        .with_analysis_shutdown_result(analysis_shutdown_rx),
    )
    .with_trade_observer(trade_observer)
    .with_feed_observers(feed_observers)
    .with_analysis_validity(analysis_validity))
}

fn build_journaled_feed(
    set: Option<&MarketTapeSet>,
    feed: MarketFeedKind,
    symbol: &str,
    fair_read_batch: usize,
    boundary_tx: mpsc::Sender<crate::liquidity_ingest::JournaledFeedBoundary>,
    shutdown_rx: watch::Receiver<bool>,
) -> anyhow::Result<Option<JournaledFeedRuntime>> {
    let Some(set) = set else {
        return Ok(None);
    };
    if !set.feed_enabled(feed) {
        return Ok(None);
    }
    Ok(Some(JournaledFeedRuntime {
        ingress: set.ingress(feed, symbol)?,
        reader: set.reader(feed, symbol)?,
        fair_read_batch,
        boundary_tx,
        shutdown_rx,
    }))
}

pub(crate) fn analysis_failure_observer() -> impl Fn() + Send + Sync + 'static {
    // Epoch invalidation is already atomic. API readiness and the driver-side
    // behavior read both check AnalysisValidity; historical watch notifications
    // are as-of facts, not permission to use an obsolete generation. Never take
    // subscriber locks on the scientific worker, including during recovery.
    || {
        tracing::debug!(
            event_code = "liquidity.analysis.outputs_invalidated",
            "derived outputs unavailable until a fresh generation publishes"
        )
    }
}

async fn require_started<T>(
    result: std::io::Result<T>,
    tasks: &mut Vec<tokio::task::JoinHandle<()>>,
    journal_tasks: &mut Vec<tokio::task::JoinHandle<()>>,
    maintenance: &mut tokio::task::JoinHandle<()>,
) -> std::io::Result<T> {
    if result.is_err() {
        for task in tasks.iter() {
            task.abort();
        }
        for task in journal_tasks.iter() {
            task.abort();
        }
        maintenance.abort();
        for task in tasks.drain(..) {
            let _ = task.await;
        }
        for task in journal_tasks.drain(..) {
            let _ = task.await;
        }
        let _ = maintenance.await;
    }
    result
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
            trade_input: None,
            aggregate_depth: None,
            adaptive_depth: None,
            near_book: None,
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
    enrich_wall_persistence(&mut snapshot, recorder);
    snapshot
}

pub(crate) fn enrich_wall_persistence(
    snapshot: &mut LiquidityApiSnapshotV2,
    recorder: Option<&LiquidityWallRecorderV2>,
) {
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
pub(crate) fn compute_wall_v2_snapshot(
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

#[cfg(test)]
mod startup_tests {
    use super::*;

    struct Completion(std::sync::mpsc::Sender<()>);
    impl Drop for Completion {
        fn drop(&mut self) {
            let _ = self.0.send(());
        }
    }

    #[tokio::test]
    async fn failed_worker_start_aborts_and_reaps_all_owned_upstream_tasks() {
        let (tx, rx) = std::sync::mpsc::channel();
        let spawn = |completion| {
            tokio::spawn(async move {
                let _completion = Completion(completion);
                std::future::pending::<()>().await;
            })
        };
        let mut tasks = vec![spawn(tx.clone()), spawn(tx.clone())];
        let mut journal_tasks = vec![spawn(tx.clone())];
        let mut maintenance = spawn(tx);
        tokio::task::yield_now().await;
        let result = require_started::<()>(
            Err(std::io::Error::other("injected publisher spawn failure")),
            &mut tasks,
            &mut journal_tasks,
            &mut maintenance,
        )
        .await;
        assert!(result.is_err());
        assert!(tasks.is_empty());
        assert!(journal_tasks.is_empty());
        assert!(maintenance.is_finished());
        assert_eq!(
            rx.try_iter().count(),
            4,
            "owned task resources were not reaped before error return"
        );
    }
}
