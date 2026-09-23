//! Stable identities shared by durable market ingestion and downstream consumers.

use anyhow::ensure;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

pub const MARKET_FRAME_IDENTITY_SCHEMA_V1: &str = "market_frame_identity.v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MarketFeedKind {
    Futures,
    Depth,
    AggTrade,
    BookTicker,
    Liquidation,
}

impl MarketFeedKind {
    pub const ALL: [Self; 5] = [
        Self::Futures,
        Self::Depth,
        Self::AggTrade,
        Self::BookTicker,
        Self::Liquidation,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Futures => "futures",
            Self::Depth => "depth",
            Self::AggTrade => "agg_trade",
            Self::BookTicker => "book_ticker",
            Self::Liquidation => "liquidation",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MarketFrameSourceV1 {
    #[serde(rename = "websocket")]
    WebSocket,
    RestRecovery,
    RestStateRecovery,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MarketFrameIdentityV1 {
    pub schema_version: String,
    pub feed: MarketFeedKind,
    pub symbol: String,
    pub ingress_sequence: u64,
    pub connection_generation: u64,
    pub received_at: DateTime<Utc>,
}

impl MarketFrameIdentityV1 {
    pub fn new(
        feed: MarketFeedKind,
        symbol: impl Into<String>,
        ingress_sequence: u64,
        connection_generation: u64,
        received_at: DateTime<Utc>,
    ) -> anyhow::Result<Self> {
        let symbol = symbol.into();
        ensure!(!symbol.trim().is_empty(), "market frame symbol is empty");
        ensure!(
            ingress_sequence > 0,
            "market frame ingress sequence must be positive"
        );
        ensure!(
            connection_generation > 0,
            "market frame connection generation must be positive"
        );
        Ok(Self {
            schema_version: MARKET_FRAME_IDENTITY_SCHEMA_V1.to_string(),
            feed,
            symbol,
            ingress_sequence,
            connection_generation,
            received_at,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DurableMarketFrame<T> {
    pub identity: MarketFrameIdentityV1,
    pub durable_at: DateTime<Utc>,
    pub source: MarketFrameSourceV1,
    pub event: T,
}
