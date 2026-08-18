use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::PathBuf,
    time::Duration,
};

use anyhow::Context;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use tracing::{debug, info, warn};

use crate::{
    config::{Config, PolymarketAssetConfig},
    exchange::polymarket_ws::{
        BestBidAskEvent, BookEvent, LastTradeEvent, MarketEvent, PriceChangeEvent,
        run_market_session,
    },
    storage::{StorageMaintenance, StorageRetention},
};

use trading_infra::storage::managed_csv::{CsvHeaderPolicy, append_csv_rows};

#[path = "polymarket_probability/discovery.rs"]
mod discovery;
#[path = "polymarket_probability/persistence.rs"]
mod persistence;
#[path = "polymarket_probability/rest.rs"]
mod rest;
#[path = "polymarket_probability/tape.rs"]
mod tape;

use discovery::*;
use persistence::*;
use rest::*;

const AS_OF_QUOTE_HISTORY_MS: i64 = 35_000;
const AS_OF_QUOTE_HISTORY_MAX_ENTRIES: usize = 2_048;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TapeRowKind {
    BookBid,
    BookAsk,
    BidUpdate,
    AskUpdate,
    Quote,
    RestMidpoint,
    Trade,
}

impl TapeRowKind {
    fn label(self) -> &'static str {
        match self {
            Self::BookBid => "book_bid",
            Self::BookAsk => "book_ask",
            Self::BidUpdate => "bid_update",
            Self::AskUpdate => "ask_update",
            Self::Quote => "quote",
            Self::RestMidpoint => "rest_midpoint",
            Self::Trade => "trade",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
struct ProbabilityQuote {
    market: String,
    event_at_ms: i64,
    received_at_ms: i64,
    best_bid: Option<f64>,
    best_ask: Option<f64>,
    mid_probability: Option<f64>,
    source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub(super) struct LatestQuoteV1 {
    pub asset_id: String,
    pub label: String,
    pub market: String,
    pub event_at_ms: i64,
    pub received_at_ms: i64,
    pub best_bid: Option<f64>,
    pub best_ask: Option<f64>,
    pub mid_probability: Option<f64>,
    pub spread: Option<f64>,
    #[serde(default)]
    pub source: String,
}

#[derive(Debug, Clone, PartialEq)]
struct RestMidpointQuote {
    asset_id: String,
    mid_probability: f64,
}

#[derive(Debug, Serialize)]
struct RestMidpointRequest<'a> {
    token_id: &'a str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum RestPriority {
    ActiveDirectional,
    NextDirectional,
    Target,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RestBatchPlan {
    asset_ids: Vec<String>,
    requested_at_ms: i64,
}

struct RestBatchResult {
    asset_ids: Vec<String>,
    request_started_at_ms: i64,
    completed_at_ms: i64,
    result: anyhow::Result<Vec<RestMidpointQuote>>,
}

struct RestBatchApply {
    rows: Vec<ProbabilityTapeRow>,
    requested_asset_count: usize,
    returned_asset_count: usize,
    missing_asset_count: usize,
    latency_ms: u64,
}

struct RestRefreshScheduler {
    batch_size: usize,
    batch_min_size: usize,
    batch_max_size: usize,
    max_concurrency: usize,
    active_interval_ms: i64,
    next_interval_ms: i64,
    target_interval_ms: i64,
    ws_fresh_ms: i64,
    degraded_latency_ms: u64,
    recovery_successes: u64,
    healthy_successes: u64,
    in_flight_batches: usize,
    in_flight: HashSet<String>,
    in_flight_priorities: HashMap<String, RestPriority>,
    next_due_ms: HashMap<String, i64>,
    retry_count: HashMap<String, u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub(super) struct LatestQuoteSnapshotV1 {
    pub schema_version: String,
    pub generated_at_ms: i64,
    pub quotes: Vec<LatestQuoteV1>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub(super) struct ResolvedAssetsSnapshotV1 {
    pub schema_version: String,
    pub generated_at_ms: i64,
    pub assets: Vec<PolymarketAssetConfig>,
}

#[derive(Debug, Clone, PartialEq)]
struct ProbabilityTapeRow {
    received_at_ms: i64,
    event_at_ms: i64,
    lag_ms: i64,
    kind: TapeRowKind,
    market: String,
    asset_id: String,
    label: String,
    side: String,
    probability: Option<f64>,
    size: Option<f64>,
    best_bid: Option<f64>,
    best_ask: Option<f64>,
    mid_probability: Option<f64>,
    spread: Option<f64>,
    trade_side: String,
    fee_rate_bps: Option<f64>,
    book_hash: String,
}

impl ProbabilityTapeRow {
    const HEADER: &'static str = "schema_version,received_at_ms,event_at_ms,lag_ms,event_type,market,asset_id,label,side,probability,size,best_bid,best_ask,mid_probability,spread,trade_side,fee_rate_bps,book_hash";

    fn fields(&self) -> Vec<String> {
        vec![
            "v1".into(),
            self.received_at_ms.to_string(),
            self.event_at_ms.to_string(),
            self.lag_ms.to_string(),
            self.kind.label().into(),
            self.market.clone(),
            self.asset_id.clone(),
            self.label.clone(),
            self.side.clone(),
            optional_number(self.probability),
            optional_number(self.size),
            optional_number(self.best_bid),
            optional_number(self.best_ask),
            optional_number(self.mid_probability),
            optional_number(self.spread),
            self.trade_side.clone(),
            optional_number(self.fee_rate_bps),
            self.book_hash.clone(),
        ]
    }
}

struct ProbabilityTape {
    labels: HashMap<String, String>,
    quotes: HashMap<String, ProbabilityQuote>,
    quote_history: HashMap<String, VecDeque<LatestQuoteV1>>,
    record_depth_levels: bool,
    snapshot_quote_interval_ms: i64,
}

pub async fn run_polymarket_probability_collector(
    mut config: Config,
    asset_id_overrides: Vec<String>,
    output_override: Option<PathBuf>,
) -> anyhow::Result<()> {
    if !asset_id_overrides.is_empty() {
        let configured_labels = config
            .polymarket
            .assets
            .iter()
            .map(|asset| (asset.asset_id.clone(), asset.label.clone()))
            .collect::<HashMap<_, _>>();
        config.polymarket.assets = asset_id_overrides
            .into_iter()
            .map(|asset_id| PolymarketAssetConfig {
                label: configured_labels
                    .get(&asset_id)
                    .cloned()
                    .unwrap_or_default(),
                asset_id,
                ..PolymarketAssetConfig::default()
            })
            .collect();
        config.polymarket.auto_markets.clear();
    }
    let mut reconnect_delay = config.polymarket.reconnect_initial_secs.max(1);
    let gamma_client = build_gamma_client(config.polymarket.proxy_url.as_deref())?;
    let mut assets = loop {
        match resolve_runtime_assets(&config, &gamma_client).await {
            Ok(assets) => break assets,
            Err(error) => {
                warn!(
                    "Polymarket market discovery failed: {error:#}; retrying in {reconnect_delay}s"
                );
                tokio::time::sleep(Duration::from_secs(reconnect_delay)).await;
                reconnect_delay = reconnect_delay
                    .saturating_mul(2)
                    .min(config.polymarket.reconnect_max_secs.max(1));
            }
        }
    };
    let mut asset_ids = subscription_asset_ids(&assets, Utc::now().timestamp_millis());
    let output_path =
        output_override.unwrap_or_else(|| PathBuf::from(&config.polymarket.output_csv_path));
    let latest_quotes_path = PathBuf::from(&config.polymarket.latest_quotes_path);
    let resolved_assets_path = PathBuf::from(&config.polymarket.resolved_assets_path);
    let budget_root = output_path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    let retention = StorageRetention {
        max_file_bytes: config.storage.max_file_bytes,
        max_archives: config.storage.max_archives,
    };
    let (maintenance, maintenance_worker) = StorageMaintenance::start(8);
    let mut tape = ProbabilityTape::new_with_snapshot_interval(
        asset_labels(&assets),
        config.polymarket.record_depth_levels,
        config.polymarket.latest_snapshot_interval_ms,
    );
    let mut last_snapshot_publish_ms = None;
    let mut pending_csv_rows = Vec::new();
    let mut dropped_stale_events = 0_u64;
    write_resolved_assets(
        &resolved_assets_path,
        &assets,
        Utc::now().timestamp_millis(),
    )?;
    reconnect_delay = config.polymarket.reconnect_initial_secs.max(1);
    let auto_discovery_enabled =
        !config.polymarket.auto_markets.is_empty() || config.polymarket.target_discovery_enabled;
    let (discovery_sender, mut discovery_receiver) = tokio::sync::mpsc::channel(1);
    let discovery_worker = auto_discovery_enabled.then(|| {
        tokio::spawn(run_discovery_worker(
            config.clone(),
            gamma_client.clone(),
            discovery_sender,
        ))
    });
    let shutdown = crate::shutdown::wait_for_shutdown();
    tokio::pin!(shutdown);
    let mut rest_client_builder = reqwest::Client::builder().timeout(Duration::from_millis(
        config.polymarket.rest_timeout_ms.max(250),
    ));
    if let Some(proxy_url) = config
        .polymarket
        .proxy_url
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        rest_client_builder = rest_client_builder.proxy(reqwest::Proxy::all(proxy_url)?);
    }
    let rest_client = rest_client_builder
        .build()
        .context("failed to build Polymarket CLOB REST client")?;
    let (rest_sender, mut rest_receiver) = tokio::sync::mpsc::channel(
        config
            .polymarket
            .rest_max_concurrency
            .max(1)
            .saturating_mul(2),
    );
    let mut rest_tick = tokio::time::interval(Duration::from_millis(
        config.polymarket.rest_midpoint_interval_ms.max(250),
    ));
    rest_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    rest_tick.tick().await;
    let mut rest_scheduler = RestRefreshScheduler::new(&config.polymarket);
    let mut rest_refresh_failures = 0_u64;
    let mut rest_failure_reasons = HashMap::<String, u64>::new();
    let mut rest_request_count = 0_u64;
    let mut rest_requested_assets = 0_u64;
    let mut rest_returned_assets = 0_u64;
    let mut rest_retry_count = 0_u64;
    let mut rest_batch_latencies = Vec::<u64>::new();

    info!(
        "Polymarket public probability collector started: assets={} output={}",
        asset_ids.len(),
        output_path.display()
    );
    let mut consecutive_ws_startup_failures = 0_u32;
    loop {
        let (sender, mut receiver) = tokio::sync::mpsc::channel(4_096);
        let websocket_url = config.polymarket.websocket_url.clone();
        let session_asset_ids = asset_ids.clone();
        let idle_timeout = Duration::from_millis(config.polymarket.idle_timeout_ms.max(1_000));
        let proxy_url = config.polymarket.proxy_url.clone();
        let mut session = tokio::spawn(async move {
            run_market_session(
                &websocket_url,
                &session_asset_ids,
                sender,
                idle_timeout,
                proxy_url.as_deref(),
            )
            .await
        });
        let mut received_event = false;
        let mut assets_rotated = false;
        let mut flush_tick = tokio::time::interval(Duration::from_millis(100));
        flush_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        flush_tick.tick().await;
        let mut maintenance_tick = tokio::time::interval(Duration::from_secs(30));
        maintenance_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        maintenance_tick.tick().await;

        let disconnect = loop {
            tokio::select! {
                signal = &mut shutdown => {
                    let reason = signal?;
                    info!(?reason, "Polymarket shutdown signal received");
                    session.abort();
                    let _ = session.await;
                    if let Some(worker) = &discovery_worker {
                        worker.abort();
                    }
                    drain_probability_storage(
                        &output_path,
                        &mut pending_csv_rows,
                        maintenance,
                        maintenance_worker,
                    )
                    .await?;
                    println!("[完成] Polymarket 数据服务已安全退出");
                    return Ok(());
                }
                result = &mut session => {
                    break match result {
                        Ok(result) => result,
                        Err(error) => Err(anyhow::anyhow!("Polymarket session task failed: {error}")),
                    };
                }
                event = receiver.recv() => {
                    let Some(event) = event else {
                        break await_session_disconnect(&mut session).await;
                    };
                    received_event = true;
                    let received_at_ms = Utc::now().timestamp_millis();
                    if !event_is_timely(
                        market_event_timestamp_ms(&event),
                        received_at_ms,
                        config.polymarket.max_event_lag_ms,
                    ) {
                        dropped_stale_events = dropped_stale_events.saturating_add(1);
                        continue;
                    }
                    let rows = tape.observe(event, received_at_ms);
                    pending_csv_rows.extend(rows.iter().map(ProbabilityTapeRow::fields));
                    if !rows.is_empty()
                        && snapshot_publish_due(
                            last_snapshot_publish_ms,
                            received_at_ms,
                            config.polymarket.latest_snapshot_interval_ms,
                        )
                    {
                        last_snapshot_publish_ms = Some(received_at_ms);
                        if let Err(error) = write_latest_snapshot(
                            &latest_quotes_path,
                            &tape.latest_snapshot(received_at_ms),
                        ) {
                            warn!(
                                "failed to write Polymarket latest quote snapshot {}: {error:#}",
                                latest_quotes_path.display()
                            );
                            if let Err(slo_error) = crate::slo::append_feed_observation_jsonl(
                                std::path::Path::new(&config.slo.artifacts_dir),
                                "polymarket_latest_snapshot",
                                crate::slo::FeedObservation::dropped(1),
                            ) {
                                warn!("failed to record Polymarket snapshot SLO: {slo_error:#}");
                            }
                        }
                    }
                }
                _ = flush_tick.tick() => {
                    flush_probability_rows(&output_path, &mut pending_csv_rows)?;
                }
                _ = maintenance_tick.tick() => {
                    flush_probability_rows(&output_path, &mut pending_csv_rows)?;
                    if dropped_stale_events > 0 {
                        if let Err(error) = crate::slo::append_feed_observation_jsonl(
                            std::path::Path::new(&config.slo.artifacts_dir),
                            "polymarket_stale_events",
                            crate::slo::FeedObservation::dropped(dropped_stale_events),
                        ) {
                            warn!("failed to record stale Polymarket event SLO: {error:#}");
                        }
                        tracing::debug!(
                            "discarded {} stale Polymarket replay events in the last interval",
                            dropped_stale_events
                        );
                        dropped_stale_events = 0;
                    }
                    if rest_request_count > 0 {
                        let observation = crate::slo::FeedObservation::batch_summary(
                            p95_rest_latency_ms(&rest_batch_latencies),
                            rest_request_count,
                            rest_requested_assets,
                            rest_returned_assets,
                            u64::try_from(rest_scheduler.batch_size).unwrap_or(u64::MAX),
                            rest_retry_count,
                        );
                        if let Err(error) = crate::slo::append_feed_observation_jsonl(
                            std::path::Path::new(&config.slo.artifacts_dir),
                            "polymarket_rest_midpoint_batches",
                            observation,
                        ) {
                            warn!("failed to record Polymarket REST batch SLO: {error:#}");
                        }
                        rest_request_count = 0;
                        rest_requested_assets = 0;
                        rest_returned_assets = 0;
                        rest_retry_count = 0;
                        rest_batch_latencies.clear();
                    }
                    if rest_refresh_failures > 0 {
                        let dominant_reason = rest_failure_reasons
                            .iter()
                            .max_by_key(|(_, count)| **count)
                            .map(|(reason, count)| format!("{reason}:{count}"))
                            .unwrap_or_else(|| "unknown".into());
                        warn!(
                            "Polymarket REST midpoint fallback failed {} times in the last interval (dominant={})",
                            rest_refresh_failures,
                            dominant_reason
                        );
                        rest_refresh_failures = 0;
                        rest_failure_reasons.clear();
                    }
                    maintenance.enqueue(
                        output_path.clone(),
                        retention,
                        budget_root.clone(),
                        config.storage.research_budget_bytes,
                        vec![output_path.clone()],
                        PathBuf::from(&config.slo.artifacts_dir),
                    );
                }
                refreshed = discovery_receiver.recv(), if auto_discovery_enabled => {
                    match refreshed {
                        Some(Ok(mut discovered)) => {
                            let generated_at_ms = Utc::now().timestamp_millis();
                            preserve_active_assets_when_refresh_is_partial(
                                &mut discovered,
                                &assets,
                                generated_at_ms,
                            );
                            if asset_id_set(&discovered) != asset_id_set(&assets) {
                                match write_resolved_assets(
                                    &resolved_assets_path,
                                    &discovered,
                                    generated_at_ms,
                                ) {
                                    Ok(()) => {
                                        assets = discovered;
                                        asset_ids = subscription_asset_ids(&assets, generated_at_ms);
                                        tape.replace_assets(&assets);
                                        rest_scheduler.replace_assets(&assets);
                                        assets_rotated = true;
                                        session.abort();
                                        break Ok(());
                                    }
                                    Err(error) => record_registry_failure(&config, &error),
                                }
                            }
                        }
                        Some(Err(error)) => warn!("Polymarket market refresh failed: {error:#}"),
                        None => warn!("Polymarket discovery worker stopped"),
                    }
                }
                _ = rest_tick.tick() => {
                    let now_ms = Utc::now().timestamp_millis();
                    for plan in rest_scheduler.plan_batches(&assets, &tape.quotes, now_ms) {
                        let client = rest_client.clone();
                        let clob_api_url = config.polymarket.clob_api_url.clone();
                        let sender = rest_sender.clone();
                        tokio::spawn(async move {
                            let result = fetch_rest_midpoints(
                                &client,
                                &clob_api_url,
                                &plan.asset_ids,
                            )
                            .await;
                            let _ = sender
                                .send(RestBatchResult {
                                    asset_ids: plan.asset_ids,
                                    request_started_at_ms: plan.requested_at_ms,
                                    completed_at_ms: Utc::now().timestamp_millis(),
                                    result,
                                })
                                .await;
                        });
                    }
                }
                refreshed = rest_receiver.recv() => {
                    match refreshed {
                        Some(batch) => {
                            let requested_asset_count =
                                u64::try_from(batch.asset_ids.len()).unwrap_or(u64::MAX);
                            let batch_latency_ms = batch
                                .completed_at_ms
                                .saturating_sub(batch.request_started_at_ms)
                                .try_into()
                                .unwrap_or(u64::MAX);
                            rest_request_count = rest_request_count.saturating_add(1);
                            rest_requested_assets = rest_requested_assets
                                .saturating_add(requested_asset_count);
                            rest_batch_latencies.push(batch_latency_ms);
                            let completed_at_ms = batch.completed_at_ms;
                            match handle_rest_batch_result(&mut rest_scheduler, &mut tape, batch) {
                                Ok(outcome) => {
                                    rest_returned_assets = rest_returned_assets.saturating_add(
                                        u64::try_from(outcome.returned_asset_count)
                                            .unwrap_or(u64::MAX),
                                    );
                                    if outcome.missing_asset_count > 0 {
                                        rest_refresh_failures =
                                            rest_refresh_failures.saturating_add(1);
                                        rest_retry_count = rest_retry_count.saturating_add(
                                            u64::try_from(outcome.missing_asset_count)
                                                .unwrap_or(u64::MAX),
                                        );
                                        *rest_failure_reasons
                                            .entry("partial_response".into())
                                            .or_default() += 1;
                                    }
                                    debug_assert_eq!(
                                        outcome.requested_asset_count,
                                        usize::try_from(requested_asset_count).unwrap_or(usize::MAX)
                                    );
                                    debug_assert_eq!(outcome.latency_ms, batch_latency_ms);
                                    pending_csv_rows.extend(
                                        outcome.rows.iter().map(ProbabilityTapeRow::fields),
                                    );
                                    if !outcome.rows.is_empty()
                                        && snapshot_publish_due(
                                            last_snapshot_publish_ms,
                                            completed_at_ms,
                                            config.polymarket.latest_snapshot_interval_ms,
                                        )
                                    {
                                        last_snapshot_publish_ms = Some(completed_at_ms);
                                        if let Err(error) = write_latest_snapshot(
                                            &latest_quotes_path,
                                            &tape.latest_snapshot(completed_at_ms),
                                        ) {
                                            warn!(
                                                "failed to write Polymarket REST-backed quote snapshot {}: {error:#}",
                                                latest_quotes_path.display()
                                            );
                                        }
                                    }
                                }
                                Err(error) => {
                                    rest_refresh_failures = rest_refresh_failures.saturating_add(1);
                                    rest_retry_count =
                                        rest_retry_count.saturating_add(requested_asset_count);
                                    let reason = rest_failure_class(&error).to_string();
                                    *rest_failure_reasons.entry(reason).or_default() += 1;
                                    tracing::debug!(
                                        "Polymarket REST midpoint refresh failed: {error:#}"
                                    );
                                }
                            }
                        }
                        None => warn!("Polymarket REST midpoint worker channel stopped"),
                    }
                }
            }
        };
        flush_probability_rows(&output_path, &mut pending_csv_rows)?;

        if assets_rotated {
            info!(
                "Polymarket contracts rotated: assets={} next websocket subscription ready",
                asset_ids.len()
            );
            reconnect_delay = config.polymarket.reconnect_initial_secs.max(1);
            continue;
        }

        let disconnect = disconnect
            .err()
            .unwrap_or_else(|| anyhow::anyhow!("Polymarket probability stream ended"));
        if received_event {
            reconnect_delay = config.polymarket.reconnect_initial_secs.max(1);
        }
        let reason = format_disconnect_reason(&disconnect);
        let recoverable = is_recoverable_websocket_disconnect(&disconnect);
        record_stream_disconnect(&config);
        if received_event {
            consecutive_ws_startup_failures = 0;
            if recoverable {
                debug!(
                    "Polymarket websocket peer disconnected cleanly enough for recovery: {reason}; reconnecting in {reconnect_delay}s"
                );
            } else {
                warn!(
                    "Polymarket probability stream disconnected: {reason}; reconnecting in {reconnect_delay}s"
                );
            }
        } else if recoverable {
            consecutive_ws_startup_failures = consecutive_ws_startup_failures.saturating_add(1);
            if websocket_disconnect_should_warn(recoverable, consecutive_ws_startup_failures) {
                warn!(
                    "Polymarket probability stream failed before first event {} consecutive times: {reason}; reconnecting in {reconnect_delay}s",
                    consecutive_ws_startup_failures
                );
            } else {
                debug!(
                    "Polymarket websocket startup transient {}/2: {reason}; reconnecting in {reconnect_delay}s",
                    consecutive_ws_startup_failures
                );
            }
        } else {
            consecutive_ws_startup_failures = 0;
            warn!(
                "Polymarket probability stream disconnected: {reason}; reconnecting in {reconnect_delay}s"
            );
        }
        tokio::time::sleep(Duration::from_secs(reconnect_delay)).await;
        reconnect_delay = reconnect_delay
            .saturating_mul(2)
            .min(config.polymarket.reconnect_max_secs.max(1));
    }
}

async fn drain_probability_storage(
    output_path: &std::path::Path,
    pending_csv_rows: &mut Vec<Vec<String>>,
    maintenance: StorageMaintenance,
    maintenance_worker: tokio::task::JoinHandle<()>,
) -> anyhow::Result<()> {
    let mut first_error = flush_probability_rows(output_path, pending_csv_rows).err();
    if let Err(error) = maintenance.shutdown().await {
        first_error.get_or_insert(error);
    }
    if let Err(error) = maintenance_worker.await {
        first_error.get_or_insert_with(|| anyhow::Error::from(error));
    }
    if let Some(error) = first_error {
        return Err(error);
    }
    Ok(())
}

async fn await_session_disconnect(
    session: &mut tokio::task::JoinHandle<anyhow::Result<()>>,
) -> anyhow::Result<()> {
    match session.await {
        Ok(result) => result,
        Err(error) => Err(anyhow::anyhow!("Polymarket session task failed: {error}")),
    }
}

fn is_recoverable_websocket_disconnect(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        let message = cause.to_string();
        if message.starts_with("Polymarket market websocket closed")
            || message.starts_with("Polymarket market websocket idle for ")
        {
            return true;
        }
        let Some(error) = cause.downcast_ref::<tokio_tungstenite::tungstenite::Error>() else {
            return false;
        };
        match error {
            tokio_tungstenite::tungstenite::Error::ConnectionClosed => true,
            tokio_tungstenite::tungstenite::Error::Io(error) => matches!(
                error.kind(),
                std::io::ErrorKind::UnexpectedEof
                    | std::io::ErrorKind::ConnectionReset
                    | std::io::ErrorKind::ConnectionAborted
                    | std::io::ErrorKind::BrokenPipe
                    | std::io::ErrorKind::TimedOut
            ),
            tokio_tungstenite::tungstenite::Error::Protocol(
                tokio_tungstenite::tungstenite::error::ProtocolError::ResetWithoutClosingHandshake,
            ) => true,
            _ => false,
        }
    })
}

fn websocket_disconnect_should_warn(recoverable: bool, consecutive_startup_failures: u32) -> bool {
    !recoverable || consecutive_startup_failures >= 3
}

fn format_disconnect_reason(error: &anyhow::Error) -> String {
    super::concise_error(error)
}

fn record_stream_disconnect(config: &Config) {
    if let Err(error) = crate::slo::append_feed_observation_jsonl(
        std::path::Path::new(&config.slo.artifacts_dir),
        "polymarket_websocket",
        crate::slo::FeedObservation::dropped(1),
    ) {
        warn!("failed to record Polymarket websocket disconnect SLO: {error:#}");
    }
}

fn record_target_discovery_failure(config: &Config) {
    if let Err(error) = crate::slo::append_feed_observation_jsonl(
        std::path::Path::new(&config.slo.artifacts_dir),
        "polymarket_target_discovery",
        crate::slo::FeedObservation::dropped(1),
    ) {
        warn!("failed to record Polymarket target discovery SLO: {error:#}");
    }
}

fn discovery_delay_secs(config: &crate::config::PolymarketConfig, now_secs: i64) -> u64 {
    let normal_delay = config.discovery_refresh_secs.max(5);
    let rollover_delay = config.discovery_rollover_refresh_secs.max(5);
    let mut next_delay = normal_delay;
    for market in &config.auto_markets {
        let horizon = market.contract_horizon_secs;
        let Ok(horizon_i64) = i64::try_from(horizon) else {
            continue;
        };
        if horizon_i64 <= 0 {
            continue;
        }
        let elapsed = u64::try_from(now_secs.rem_euclid(horizon_i64)).unwrap_or(0);
        let remaining = horizon.saturating_sub(elapsed);
        let before = config.discovery_rollover_lead_secs > 0
            && remaining <= config.discovery_rollover_lead_secs;
        let after = config.discovery_rollover_grace_secs > 0
            && elapsed <= config.discovery_rollover_grace_secs;
        if before || after {
            return rollover_delay;
        }
        if config.discovery_rollover_lead_secs > 0 {
            next_delay =
                next_delay.min(remaining.saturating_sub(config.discovery_rollover_lead_secs));
        }
    }
    next_delay
}

async fn run_discovery_worker(
    config: Config,
    gamma_client: reqwest::Client,
    sender: tokio::sync::mpsc::Sender<anyhow::Result<Vec<PolymarketAssetConfig>>>,
) {
    loop {
        let delay_secs = discovery_delay_secs(&config.polymarket, Utc::now().timestamp());
        tokio::time::sleep(Duration::from_secs(delay_secs)).await;
        if sender
            .send(resolve_runtime_assets(&config, &gamma_client).await)
            .await
            .is_err()
        {
            return;
        }
    }
}

fn snapshot_publish_due(last_ms: Option<i64>, now_ms: i64, interval_ms: u64) -> bool {
    let interval_ms = i64::try_from(interval_ms).unwrap_or(i64::MAX);
    last_ms.is_none_or(|last_ms| now_ms.saturating_sub(last_ms) >= interval_ms)
}

fn market_event_timestamp_ms(event: &MarketEvent) -> i64 {
    match event {
        MarketEvent::Book(event) => event.timestamp_ms,
        MarketEvent::PriceChange(event) => event.timestamp_ms,
        MarketEvent::BestBidAsk(event) => event.timestamp_ms,
        MarketEvent::LastTrade(event) => event.timestamp_ms,
    }
}

fn event_is_timely(event_at_ms: i64, received_at_ms: i64, max_lag_ms: u64) -> bool {
    let lag_ms = received_at_ms.saturating_sub(event_at_ms);
    let max_lag_ms = i64::try_from(max_lag_ms).unwrap_or(i64::MAX);
    (-1_000..=max_lag_ms).contains(&lag_ms)
}

fn mid_probability(quote: &ProbabilityQuote) -> Option<f64> {
    quote
        .mid_probability
        .or_else(|| Some((quote.best_bid? + quote.best_ask?) / 2.0))
}

fn parse_rest_midpoints(
    raw: &str,
    requested_asset_ids: &[String],
) -> anyhow::Result<Vec<RestMidpointQuote>> {
    let values: HashMap<String, String> =
        serde_json::from_str(raw).context("invalid Polymarket REST midpoint JSON")?;
    let requested = requested_asset_ids
        .iter()
        .collect::<std::collections::HashSet<_>>();
    let mut midpoints = values
        .into_iter()
        .filter(|(asset_id, _)| requested.contains(asset_id))
        .map(|(asset_id, value)| {
            let mid_probability = value
                .parse::<f64>()
                .with_context(|| format!("invalid REST midpoint {value}"))?;
            anyhow::ensure!(
                mid_probability.is_finite() && (0.0..=1.0).contains(&mid_probability),
                "REST midpoint outside [0, 1]: {value}"
            );
            Ok(RestMidpointQuote {
                asset_id,
                mid_probability,
            })
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    midpoints.sort_by(|left, right| left.asset_id.cmp(&right.asset_id));
    Ok(midpoints)
}

fn spread(quote: &ProbabilityQuote) -> Option<f64> {
    Some(quote.best_ask? - quote.best_bid?)
}

fn optional_number(value: Option<f64>) -> String {
    value.map(format_decimal).unwrap_or_default()
}

fn format_decimal(value: f64) -> String {
    let formatted = format!("{value:.12}");
    formatted
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_string()
}

#[cfg(test)]
#[path = "polymarket_probability/tests.rs"]
mod tests;
