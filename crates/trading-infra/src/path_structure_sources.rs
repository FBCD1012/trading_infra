use std::time::{Duration, Instant};

use anyhow::{Context, ensure};
use chrono::{DateTime, Utc};
use reqwest::blocking::Client;
use serde::Deserialize;
use trading_core::liquidity_service::AggTradeSnapshot;

const MAXIMUM_FUTURE_SKEW_MS: i64 = 1_000;

#[derive(Debug, Clone, PartialEq)]
pub struct PathStructureLiquidityFacts {
    pub closed_kline_health: trading_core::liquidity_service::ClosedKlineHealthV1,
    pub ten_minute_pricing: Option<trading_core::ten_minute_context::TenMinuteBaseFeaturesV1>,
    pub generated_at_ms: i64,
    pub symbol: String,
    pub refresh_ms: u64,
    pub recent_agg_trades: Vec<AggTradeSnapshot>,
    pub execution_grade: bool,
    pub agg_trade_transport: Option<trading_core::liquidity_service::AggTradeTransportV1>,
    pub source_session_id: Option<String>,
    pub source_run_id: Option<String>,
    pub source_event_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct PathStructureLiquidityClient {
    endpoint: String,
    client: Client,
}

impl PathStructureLiquidityClient {
    pub fn new(endpoint: impl Into<String>, timeout: Duration) -> anyhow::Result<Self> {
        let endpoint = endpoint.into();
        ensure!(
            !endpoint.trim().is_empty(),
            "path structure liquidity endpoint must not be empty"
        );
        ensure!(
            !timeout.is_zero(),
            "path structure liquidity timeout must be positive"
        );
        Ok(Self {
            endpoint,
            client: Client::builder().timeout(timeout).build()?,
        })
    }

    pub fn fetch_fresh(
        &self,
        now_ms: i64,
        maximum_age_ms: i64,
    ) -> anyhow::Result<PathStructureLiquidityFacts> {
        let started = Instant::now();
        tracing::debug!(
            event_code = "analysis.evaluate.started",
            module = "path-structure-source",
            source = "liquidity-service",
            feed = "v1-liquidity-snapshot",
            "path source evaluation started"
        );
        let result = self.fetch_fresh_inner(now_ms, maximum_age_ms);
        match &result {
            Ok(facts) => tracing::debug!(
                event_code = "analysis.evaluate.completed",
                module = "path-structure-source",
                source = "liquidity-service",
                feed = "v1-liquidity-snapshot",
                symbol = %facts.symbol,
                source_time_ms = facts.generated_at_ms,
                receive_time_ms = now_ms,
                age_ms = now_ms.saturating_sub(facts.generated_at_ms),
                latency_ms = started.elapsed().as_millis() as u64,
                execution_grade = facts.execution_grade,
                sequence_id = facts.recent_agg_trades.last().and_then(|trade| trade.aggregate_trade_id),
                source_session_id = facts.source_session_id.as_deref().unwrap_or(""),
                source_run_id = facts.source_run_id.as_deref().unwrap_or(""),
                source_event_id = facts.source_event_id.as_deref().unwrap_or(""),
                "path source evaluation completed"
            ),
            Err(error) => tracing::warn!(
                event_code = "analysis.evaluate.rejected",
                module = "path-structure-source",
                source = "liquidity-service",
                feed = "v1-liquidity-snapshot",
                latency_ms = started.elapsed().as_millis() as u64,
                rejection_reason = "source_unavailable_or_stale",
                error_chain = %format!("{error:#}"),
                "path source evaluation rejected"
            ),
        }
        result
    }

    fn fetch_fresh_inner(
        &self,
        now_ms: i64,
        maximum_age_ms: i64,
    ) -> anyhow::Result<PathStructureLiquidityFacts> {
        ensure!(
            now_ms >= 0 && maximum_age_ms >= 0,
            "invalid path structure source freshness policy"
        );
        let mut request = self.client.get(&self.endpoint);
        if let Ok(session_id) = std::env::var("TRADING_SESSION_ID") {
            request = request.header("x-trading-session-id", session_id);
        }
        let response = request.send().with_context(|| {
            format!(
                "failed to fetch path structure liquidity source {}",
                self.endpoint
            )
        })?;
        ensure!(
            response.status().is_success(),
            "path structure liquidity source returned HTTP {}",
            response.status()
        );
        let source_session_id = response
            .headers()
            .get("x-trading-source-session-id")
            .and_then(|value| value.to_str().ok())
            .map(ToOwned::to_owned);
        let source_run_id = response
            .headers()
            .get("x-trading-source-run-id")
            .and_then(|value| value.to_str().ok())
            .map(ToOwned::to_owned);
        let source_event_id = response
            .headers()
            .get("x-trading-source-event-id")
            .and_then(|value| value.to_str().ok())
            .map(ToOwned::to_owned);
        let response: PartialLiquiditySnapshotV1 = response
            .json()
            .context("failed to decode path structure liquidity source")?;
        ensure!(
            response.schema_version == "v1" && !response.symbol.trim().is_empty(),
            "unsupported path structure liquidity protocol"
        );
        let generated_at_ms = response.generated_at.timestamp_millis();
        let source_age_ms = now_ms - generated_at_ms;
        ensure!(
            source_age_ms >= -MAXIMUM_FUTURE_SKEW_MS && source_age_ms <= maximum_age_ms,
            "path structure liquidity source is stale: age={source_age_ms}ms limit={maximum_age_ms}ms"
        );
        ensure!(
            response.snapshot.recent_agg_trades.iter().all(|trade| {
                trade.ts.timestamp_millis() <= generated_at_ms
                    && trade.price.is_finite()
                    && trade.price > 0.0
                    && trade.quantity.is_finite()
                    && trade.quantity > 0.0
            }),
            "path structure liquidity source contains invalid trades"
        );
        Ok(PathStructureLiquidityFacts {
            closed_kline_health: response.snapshot.closed_kline_health,
            ten_minute_pricing: response.snapshot.ten_minute_pricing,
            generated_at_ms,
            symbol: response.symbol,
            refresh_ms: response.refresh_ms,
            recent_agg_trades: response.snapshot.recent_agg_trades,
            execution_grade: response.snapshot.is_execution_grade,
            agg_trade_transport: response.agg_trade_transport,
            source_session_id,
            source_run_id,
            source_event_id,
        })
    }
}

#[derive(Debug, Deserialize)]
struct PartialLiquiditySnapshotV1 {
    schema_version: String,
    generated_at: DateTime<Utc>,
    symbol: String,
    refresh_ms: u64,
    #[serde(default)]
    agg_trade_transport: Option<trading_core::liquidity_service::AggTradeTransportV1>,
    snapshot: PartialLiquidityPayloadV1,
}

#[derive(Debug, Deserialize)]
struct PartialLiquidityPayloadV1 {
    #[serde(default)]
    closed_kline_health: trading_core::liquidity_service::ClosedKlineHealthV1,
    #[serde(default)]
    ten_minute_pricing: Option<trading_core::ten_minute_context::TenMinuteBaseFeaturesV1>,
    #[serde(default)]
    recent_agg_trades: Vec<AggTradeSnapshot>,
    is_execution_grade: bool,
}
