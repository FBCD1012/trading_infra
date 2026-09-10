use std::time::Duration;

use anyhow::{Context, ensure};
use chrono::{DateTime, Utc};
use reqwest::blocking::Client;
use serde::Deserialize;
use trading_core::liquidity_service::AggTradeSnapshot;

const MAXIMUM_FUTURE_SKEW_MS: i64 = 1_000;

#[derive(Debug, Clone, PartialEq)]
pub struct PathStructureLiquidityFacts {
    pub generated_at_ms: i64,
    pub symbol: String,
    pub refresh_ms: u64,
    pub recent_agg_trades: Vec<AggTradeSnapshot>,
    pub execution_grade: bool,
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
        ensure!(
            now_ms >= 0 && maximum_age_ms >= 0,
            "invalid path structure source freshness policy"
        );
        let response = self.client.get(&self.endpoint).send().with_context(|| {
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
        let response: PartialLiquiditySnapshotV1 = response
            .json()
            .context("failed to decode path structure liquidity source")?;
        ensure!(
            response.schema_version == "v1" && !response.symbol.trim().is_empty(),
            "unsupported path structure liquidity protocol"
        );
        ensure!(
            response.snapshot.is_execution_grade,
            "path structure liquidity source is not execution-grade"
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
            generated_at_ms,
            symbol: response.symbol,
            refresh_ms: response.refresh_ms,
            recent_agg_trades: response.snapshot.recent_agg_trades,
            execution_grade: response.snapshot.is_execution_grade,
        })
    }
}

#[derive(Debug, Deserialize)]
struct PartialLiquiditySnapshotV1 {
    schema_version: String,
    generated_at: DateTime<Utc>,
    symbol: String,
    refresh_ms: u64,
    snapshot: PartialLiquidityPayloadV1,
}

#[derive(Debug, Deserialize)]
struct PartialLiquidityPayloadV1 {
    #[serde(default)]
    recent_agg_trades: Vec<AggTradeSnapshot>,
    is_execution_grade: bool,
}
