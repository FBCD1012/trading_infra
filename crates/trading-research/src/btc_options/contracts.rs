use anyhow::ensure;
use serde::{Deserialize, Serialize};

pub const BTC_OPTIONS_CONTRACT_SCHEMA_V1: &str = "btc_option_contract.v1";
pub const BTC_OPTIONS_QUOTE_SCHEMA_V1: &str = "btc_option_quote.v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OptionTypeV1 {
    Call,
    Put,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OptionDataStatusV1 {
    Warming,
    Available,
    Partial,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BtcOptionContractV1 {
    pub schema_version: String,
    pub symbol: String,
    pub underlying: String,
    pub expiry_ms: i64,
    pub strike: f64,
    pub option_type: OptionTypeV1,
    pub status: String,
}

impl BtcOptionContractV1 {
    pub fn validate(&self) -> anyhow::Result<()> {
        ensure!(
            self.schema_version == BTC_OPTIONS_CONTRACT_SCHEMA_V1,
            "unsupported BTC option contract schema"
        );
        ensure!(!self.symbol.trim().is_empty(), "empty option symbol");
        ensure!(
            self.underlying.to_ascii_uppercase().starts_with("BTC"),
            "BTC options research rejects non-BTC underlying"
        );
        ensure!(self.expiry_ms > 0, "invalid option expiry");
        ensure!(
            self.strike.is_finite() && self.strike > 0.0,
            "invalid option strike"
        );
        ensure!(!self.status.trim().is_empty(), "empty option status");
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BtcOptionQuoteV1 {
    pub schema_version: String,
    pub symbol: String,
    pub event_time_ms: i64,
    pub received_time_ms: i64,
    pub underlying_price: Option<f64>,
    pub mark_price: Option<f64>,
    pub bid_price: Option<f64>,
    pub bid_quantity: Option<f64>,
    pub ask_price: Option<f64>,
    pub ask_quantity: Option<f64>,
    pub mark_iv: Option<f64>,
    pub bid_iv: Option<f64>,
    pub ask_iv: Option<f64>,
    pub delta: Option<f64>,
    pub gamma: Option<f64>,
    pub theta: Option<f64>,
    pub vega: Option<f64>,
    pub open_interest: Option<f64>,
    pub volume: Option<f64>,
}

impl BtcOptionQuoteV1 {
    pub fn validate(&self) -> anyhow::Result<()> {
        ensure!(
            self.schema_version == BTC_OPTIONS_QUOTE_SCHEMA_V1,
            "unsupported BTC option quote schema"
        );
        ensure!(!self.symbol.trim().is_empty(), "empty option symbol");
        ensure!(
            self.event_time_ms >= 0 && self.received_time_ms >= self.event_time_ms,
            "invalid option quote clocks"
        );
        validate_non_negative("underlying_price", self.underlying_price)?;
        validate_non_negative("mark_price", self.mark_price)?;
        validate_non_negative("bid_price", self.bid_price)?;
        validate_non_negative("bid_quantity", self.bid_quantity)?;
        validate_non_negative("ask_price", self.ask_price)?;
        validate_non_negative("ask_quantity", self.ask_quantity)?;
        validate_non_negative("mark_iv", self.mark_iv)?;
        validate_non_negative("bid_iv", self.bid_iv)?;
        validate_non_negative("ask_iv", self.ask_iv)?;
        validate_finite("delta", self.delta)?;
        validate_finite("gamma", self.gamma)?;
        validate_finite("theta", self.theta)?;
        validate_finite("vega", self.vega)?;
        validate_non_negative("open_interest", self.open_interest)?;
        validate_non_negative("volume", self.volume)?;
        if let (Some(bid), Some(ask)) = (self.bid_price, self.ask_price) {
            ensure!(bid <= ask, "crossed option quote");
        }
        Ok(())
    }
}

fn validate_non_negative(name: &str, value: Option<f64>) -> anyhow::Result<()> {
    validate_finite(name, value)?;
    if let Some(value) = value {
        ensure!(value >= 0.0, "negative {name}");
    }
    Ok(())
}

fn validate_finite(name: &str, value: Option<f64>) -> anyhow::Result<()> {
    if let Some(value) = value {
        ensure!(value.is_finite(), "non-finite {name}");
    }
    Ok(())
}
