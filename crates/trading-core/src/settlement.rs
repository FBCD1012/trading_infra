use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SettlementLane {
    TenMinutePricing,
    PolyTwoLeg,
    CrossMarketProbability,
    AlphaContext,
    AlphaPaper,
    Microstructure,
    CrowdEntryForecast,
}

impl SettlementLane {
    pub const ALL: [Self; 7] = [
        Self::TenMinutePricing,
        Self::PolyTwoLeg,
        Self::CrossMarketProbability,
        Self::AlphaContext,
        Self::AlphaPaper,
        Self::Microstructure,
        Self::CrowdEntryForecast,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::TenMinutePricing => "ten_minute_pricing",
            Self::PolyTwoLeg => "poly_two_leg",
            Self::CrossMarketProbability => "cross_market_probability",
            Self::AlphaContext => "alpha_context",
            Self::AlphaPaper => "alpha_paper",
            Self::Microstructure => "microstructure",
            Self::CrowdEntryForecast => "crowd_entry_forecast",
        }
    }

    pub fn parse(value: &str) -> anyhow::Result<Self> {
        Self::ALL
            .into_iter()
            .find(|lane| lane.as_str() == value)
            .with_context(|| format!("unknown settlement lane `{value}`"))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SettlementId(String);

impl SettlementId {
    pub fn new(lane: SettlementLane, external_key: impl AsRef<str>) -> anyhow::Result<Self> {
        let external_key = external_key.as_ref().trim();
        ensure!(!external_key.is_empty(), "settlement external key is empty");
        ensure!(
            external_key.len() <= 480,
            "settlement external key exceeds 480 bytes"
        );
        ensure!(
            !external_key.chars().any(char::is_control),
            "settlement external key contains control characters"
        );
        Ok(Self(format!("{}:{external_key}", lane.as_str())))
    }

    pub fn parse(value: impl Into<String>) -> anyhow::Result<Self> {
        let value = value.into();
        let (lane, external_key) = value
            .split_once(':')
            .context("settlement id must contain a namespace")?;
        ensure!(
            SettlementLane::ALL
                .into_iter()
                .any(|candidate| candidate.as_str() == lane),
            "unknown settlement namespace `{lane}`"
        );
        ensure!(!external_key.is_empty(), "settlement external key is empty");
        ensure!(
            !external_key.chars().any(char::is_control),
            "settlement external key contains control characters"
        );
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for SettlementId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SettlementState {
    Registered,
    Armed,
    Due,
    Resolved,
    InvalidLate,
    Delivered,
    Acknowledged,
    RetryableError,
    Quarantined,
}

impl SettlementState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Registered => "registered",
            Self::Armed => "armed",
            Self::Due => "due",
            Self::Resolved => "resolved",
            Self::InvalidLate => "invalid_late",
            Self::Delivered => "delivered",
            Self::Acknowledged => "acknowledged",
            Self::RetryableError => "retryable_error",
            Self::Quarantined => "quarantined",
        }
    }

    pub fn parse(value: &str) -> anyhow::Result<Self> {
        match value {
            "registered" => Ok(Self::Registered),
            "armed" => Ok(Self::Armed),
            "due" => Ok(Self::Due),
            "resolved" => Ok(Self::Resolved),
            "invalid_late" => Ok(Self::InvalidLate),
            "delivered" => Ok(Self::Delivered),
            "acknowledged" => Ok(Self::Acknowledged),
            "retryable_error" => Ok(Self::RetryableError),
            "quarantined" => Ok(Self::Quarantined),
            _ => anyhow::bail!("unknown settlement state `{value}`"),
        }
    }

    pub const fn can_transition_to(self, next: Self) -> bool {
        use SettlementState::{
            Acknowledged, Armed, Delivered, Due, InvalidLate, Quarantined, Registered, Resolved,
            RetryableError,
        };
        matches!(
            (self, next),
            (Registered, Armed | Quarantined)
                | (Armed, Due | RetryableError | Quarantined)
                | (Due, Resolved | InvalidLate | RetryableError | Quarantined)
                | (
                    Resolved | InvalidLate,
                    Delivered | RetryableError | Quarantined
                )
                | (Delivered, Acknowledged | RetryableError | Quarantined)
                | (
                    RetryableError,
                    Due | Resolved | InvalidLate | Delivered | Quarantined
                )
        )
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SettlementTaskDraft {
    pub settlement_id: SettlementId,
    pub trace_id: String,
    pub lane: SettlementLane,
    pub adapter_version: String,
    pub payload_version: String,
    pub payload_json: serde_json::Value,
    pub target_ts_ms: i64,
    pub max_lag_ms: i64,
    pub price_protocol: String,
    pub track_extrema: bool,
}

impl SettlementTaskDraft {
    pub fn new(
        lane: SettlementLane,
        external_key: impl AsRef<str>,
        trace_id: impl Into<String>,
        adapter_version: impl Into<String>,
        payload_version: impl Into<String>,
        payload_json: serde_json::Value,
        target_ts_ms: i64,
        max_lag_ms: i64,
        price_protocol: impl Into<String>,
        track_extrema: bool,
    ) -> anyhow::Result<Self> {
        Ok(Self {
            settlement_id: SettlementId::new(lane, external_key)?,
            trace_id: trace_id.into(),
            lane,
            adapter_version: adapter_version.into(),
            payload_version: payload_version.into(),
            payload_json,
            target_ts_ms,
            max_lag_ms,
            price_protocol: price_protocol.into(),
            track_extrema,
        })
    }

    pub fn validate(&self) -> anyhow::Result<()> {
        ensure!(
            self.settlement_id
                .as_str()
                .starts_with(&format!("{}:", self.lane.as_str())),
            "settlement id namespace does not match lane"
        );
        ensure!(!self.trace_id.trim().is_empty(), "trace id is empty");
        ensure!(
            !self.trace_id.chars().any(char::is_control),
            "trace id contains control characters"
        );
        ensure!(
            !self.adapter_version.trim().is_empty(),
            "adapter version is empty"
        );
        ensure!(
            !self.payload_version.trim().is_empty(),
            "payload version is empty"
        );
        ensure!(self.target_ts_ms >= 0, "target timestamp is negative");
        ensure!(self.max_lag_ms >= 0, "maximum settlement lag is negative");
        ensure!(
            !self.price_protocol.trim().is_empty(),
            "price protocol is empty"
        );
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SettlementTrade {
    pub aggregate_trade_id: i64,
    pub event_ts_ms: i64,
    pub price: f64,
    pub source: String,
    #[serde(default)]
    pub aggressive_buy: Option<bool>,
}

impl SettlementTrade {
    pub fn validate(&self) -> anyhow::Result<()> {
        ensure!(
            self.aggregate_trade_id >= 0,
            "aggregate trade id is negative"
        );
        ensure!(self.event_ts_ms >= 0, "trade event timestamp is negative");
        ensure!(
            self.price.is_finite() && self.price > 0.0,
            "trade price must be finite and positive"
        );
        ensure!(!self.source.trim().is_empty(), "trade source is empty");
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SettlementEvidence {
    pub settlement_id: SettlementId,
    pub aggregate_trade_id: i64,
    pub source: String,
    pub target_ts_ms: i64,
    pub actual_ts_ms: i64,
    pub price: f64,
    pub lag_ms: i64,
    pub timely: bool,
    #[serde(default)]
    pub aggressive_buy: Option<bool>,
    pub high_price: Option<f64>,
    pub high_ts_ms: Option<i64>,
    pub low_price: Option<f64>,
    pub low_ts_ms: Option<i64>,
}

impl SettlementEvidence {
    pub fn ensure_matches(
        &self,
        expected_id: &SettlementId,
        expected_target_ts_ms: Option<i64>,
        context: &str,
    ) -> anyhow::Result<()> {
        ensure!(
            self.settlement_id == *expected_id,
            "{context} evidence does not match payload"
        );
        ensure!(
            expected_target_ts_ms.map_or(true, |target| self.target_ts_ms == target),
            "{context} evidence target does not match payload"
        );
        Ok(())
    }
}
