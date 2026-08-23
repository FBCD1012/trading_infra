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

mod collector;
#[path = "polymarket_probability/discovery.rs"]
mod discovery;
#[path = "polymarket_probability/persistence.rs"]
mod persistence;
#[path = "polymarket_probability/rest.rs"]
mod rest;
#[path = "polymarket_probability/tape.rs"]
mod tape;

pub use collector::run_polymarket_probability_collector;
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
