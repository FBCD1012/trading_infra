use std::time::Duration;

use anyhow::{Context, ensure};
use reqwest::{Client, Proxy};
use serde::Deserialize;

pub const DEFAULT_DERIBIT_REST: &str = "https://www.deribit.com/api/v2";
pub const DEFAULT_DERIBIT_HISTORY_REST: &str = "https://history.deribit.com/api/v2";

#[derive(Debug, Clone, PartialEq)]
pub struct DeribitOptionInstrumentWire {
    pub instrument_name: String,
    pub expiration_timestamp: i64,
    pub strike: f64,
    pub option_type: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DeribitOptionSummaryWire {
    pub exchange_time_ms: i64,
    pub received_time_ms: i64,
    pub instrument_name: String,
    pub underlying_price: Option<f64>,
    pub mark_price: Option<f64>,
    pub bid_price: Option<f64>,
    pub ask_price: Option<f64>,
    pub mark_iv: Option<f64>,
    pub delta: Option<f64>,
    pub gamma: Option<f64>,
    pub theta: Option<f64>,
    pub vega: Option<f64>,
    pub open_interest: Option<f64>,
    pub volume: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DeribitOptionTradeWire {
    pub trade_seq: u64,
    pub trade_id: String,
    pub timestamp_ms: i64,
    pub received_time_ms: i64,
    pub instrument_name: String,
    pub direction: String,
    pub price: f64,
    pub amount: f64,
    pub index_price: Option<f64>,
    pub mark_price: Option<f64>,
    pub iv: Option<f64>,
    pub block_trade_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DeribitTradeHistoryPage {
    pub trades: Vec<DeribitOptionTradeWire>,
    pub has_more: bool,
}

#[derive(Deserialize)]
struct RpcResult<T> {
    result: T,
}

#[derive(Deserialize)]
struct InstrumentRow {
    instrument_name: String,
    kind: String,
    base_currency: String,
    expiration_timestamp: i64,
    strike: f64,
    option_type: String,
    is_active: bool,
}

#[derive(Deserialize)]
struct GreeksRow {
    delta: Option<f64>,
    gamma: Option<f64>,
    theta: Option<f64>,
    vega: Option<f64>,
}

#[derive(Deserialize)]
struct SummaryRow {
    creation_timestamp: i64,
    instrument_name: String,
    underlying_price: Option<f64>,
    mark_price: Option<f64>,
    bid_price: Option<f64>,
    ask_price: Option<f64>,
    mark_iv: Option<f64>,
    open_interest: Option<f64>,
    volume: Option<f64>,
    greeks: Option<GreeksRow>,
}

#[derive(Deserialize)]
struct TradeRow {
    trade_seq: u64,
    trade_id: String,
    timestamp: i64,
    instrument_name: String,
    direction: String,
    price: f64,
    amount: f64,
    index_price: Option<f64>,
    mark_price: Option<f64>,
    iv: Option<f64>,
    block_trade_id: Option<String>,
}

#[derive(Deserialize)]
struct TradePageRow {
    trades: Vec<TradeRow>,
    has_more: bool,
}

pub fn parse_instruments(
    text: &str,
    now_ms: i64,
    maximum_expiry_horizon_ms: i64,
) -> anyhow::Result<Vec<DeribitOptionInstrumentWire>> {
    ensure!(now_ms >= 0, "invalid Deribit observation time");
    ensure!(maximum_expiry_horizon_ms > 0, "invalid expiry horizon");
    let response: RpcResult<Vec<InstrumentRow>> =
        serde_json::from_str(text).context("invalid Deribit instruments JSON-RPC response")?;
    response
        .result
        .into_iter()
        .filter(|row| {
            row.kind == "option"
                && row.base_currency == "BTC"
                && row.instrument_name.starts_with("BTC-")
                && row.is_active
                && row.expiration_timestamp > now_ms
                && row.expiration_timestamp.saturating_sub(now_ms) <= maximum_expiry_horizon_ms
        })
        .map(|row| {
            ensure!(
                row.strike.is_finite() && row.strike > 0.0,
                "invalid Deribit strike"
            );
            ensure!(
                matches!(row.option_type.as_str(), "call" | "put"),
                "invalid Deribit option type"
            );
            Ok(DeribitOptionInstrumentWire {
                instrument_name: row.instrument_name,
                expiration_timestamp: row.expiration_timestamp,
                strike: row.strike,
                option_type: row.option_type,
            })
        })
        .collect()
}

pub fn parse_book_summaries(
    text: &str,
    received_time_ms: i64,
) -> anyhow::Result<Vec<DeribitOptionSummaryWire>> {
    ensure!(received_time_ms >= 0, "invalid Deribit receive time");
    let response: RpcResult<Vec<SummaryRow>> =
        serde_json::from_str(text).context("invalid Deribit book-summary JSON-RPC response")?;
    response
        .result
        .into_iter()
        .filter(|row| row.instrument_name.starts_with("BTC-"))
        .map(|row| {
            ensure!(
                row.creation_timestamp >= 0 && row.creation_timestamp <= received_time_ms,
                "invalid Deribit summary clocks"
            );
            validate_market("underlying_price", row.underlying_price)?;
            validate_market("mark_price", row.mark_price)?;
            validate_market("bid_price", row.bid_price)?;
            validate_market("ask_price", row.ask_price)?;
            validate_market("mark_iv", row.mark_iv)?;
            validate_market("open_interest", row.open_interest)?;
            validate_market("volume", row.volume)?;
            if let (Some(bid), Some(ask)) = (row.bid_price, row.ask_price) {
                ensure!(bid <= ask, "crossed Deribit option summary");
            }
            let greeks = row.greeks;
            let (delta, gamma, theta, vega) = greeks
                .map(|value| (value.delta, value.gamma, value.theta, value.vega))
                .unwrap_or((None, None, None, None));
            for (name, value) in [
                ("delta", delta),
                ("gamma", gamma),
                ("theta", theta),
                ("vega", vega),
            ] {
                validate_finite(name, value)?;
            }
            Ok(DeribitOptionSummaryWire {
                exchange_time_ms: row.creation_timestamp,
                received_time_ms,
                instrument_name: row.instrument_name,
                underlying_price: row.underlying_price,
                mark_price: row.mark_price,
                bid_price: row.bid_price,
                ask_price: row.ask_price,
                mark_iv: normalize_iv_percent(row.mark_iv),
                delta,
                gamma,
                theta,
                vega,
                open_interest: row.open_interest,
                volume: row.volume,
            })
        })
        .collect()
}

pub fn parse_trade_history(
    text: &str,
    received_time_ms: i64,
) -> anyhow::Result<DeribitTradeHistoryPage> {
    ensure!(received_time_ms >= 0, "invalid Deribit receive time");
    let response: RpcResult<TradePageRow> =
        serde_json::from_str(text).context("invalid Deribit trade-history JSON-RPC response")?;
    let trades = response
        .result
        .trades
        .into_iter()
        .map(|row| normalize_trade(row, received_time_ms))
        .collect::<anyhow::Result<_>>()?;
    Ok(DeribitTradeHistoryPage {
        trades,
        has_more: response.result.has_more,
    })
}

fn normalize_trade(row: TradeRow, received_time_ms: i64) -> anyhow::Result<DeribitOptionTradeWire> {
    ensure!(
        row.instrument_name.starts_with("BTC-"),
        "non-BTC Deribit option trade"
    );
    ensure!(
        matches!(row.direction.as_str(), "buy" | "sell"),
        "invalid Deribit trade direction"
    );
    ensure!(
        row.timestamp >= 0 && row.timestamp <= received_time_ms,
        "invalid Deribit trade clocks"
    );
    ensure!(
        row.price.is_finite() && row.price >= 0.0,
        "invalid Deribit trade price"
    );
    ensure!(
        row.amount.is_finite() && row.amount > 0.0,
        "invalid Deribit trade amount"
    );
    for (name, value) in [
        ("index_price", row.index_price),
        ("mark_price", row.mark_price),
        ("iv", row.iv),
    ] {
        validate_market(name, value)?;
    }
    Ok(DeribitOptionTradeWire {
        trade_seq: row.trade_seq,
        trade_id: row.trade_id,
        timestamp_ms: row.timestamp,
        received_time_ms,
        instrument_name: row.instrument_name,
        direction: row.direction,
        price: row.price,
        amount: row.amount,
        index_price: row.index_price,
        mark_price: row.mark_price,
        iv: normalize_iv_percent(row.iv),
        block_trade_id: row.block_trade_id,
    })
}

fn validate_market(name: &str, value: Option<f64>) -> anyhow::Result<()> {
    validate_finite(name, value)?;
    if let Some(value) = value {
        ensure!(value >= 0.0, "negative Deribit {name}");
    }
    Ok(())
}

fn validate_finite(name: &str, value: Option<f64>) -> anyhow::Result<()> {
    if let Some(value) = value {
        ensure!(value.is_finite(), "non-finite Deribit {name}");
    }
    Ok(())
}

pub(crate) fn normalize_iv_percent(value: Option<f64>) -> Option<f64> {
    value.map(|value| value / 100.0)
}

#[derive(Clone)]
pub struct DeribitOptionsRestClient {
    client: Client,
    base_url: String,
    history_base_url: String,
}

impl DeribitOptionsRestClient {
    pub fn new(proxy_url: Option<&str>) -> anyhow::Result<Self> {
        Self::with_base_urls(
            proxy_url,
            std::env::var("DERIBIT_REST").unwrap_or_else(|_| DEFAULT_DERIBIT_REST.into()),
            std::env::var("DERIBIT_HISTORY_REST")
                .unwrap_or_else(|_| DEFAULT_DERIBIT_HISTORY_REST.into()),
        )
    }

    pub fn with_base_urls(
        proxy_url: Option<&str>,
        base_url: impl Into<String>,
        history_base_url: impl Into<String>,
    ) -> anyhow::Result<Self> {
        let mut builder = Client::builder().timeout(Duration::from_secs(10));
        if let Some(proxy_url) = proxy_url.filter(|value| !value.trim().is_empty()) {
            builder = builder.proxy(Proxy::all(proxy_url).context("invalid Deribit proxy")?);
        }
        Ok(Self {
            client: builder.build()?,
            base_url: base_url.into().trim_end_matches('/').into(),
            history_base_url: history_base_url.into().trim_end_matches('/').into(),
        })
    }

    pub async fn fetch_instruments(
        &self,
        now_ms: i64,
        horizon_ms: i64,
    ) -> anyhow::Result<Vec<DeribitOptionInstrumentWire>> {
        let text = self
            .get(
                &self.base_url,
                "/public/get_instruments",
                &[
                    ("currency", "BTC"),
                    ("kind", "option"),
                    ("expired", "false"),
                ],
            )
            .await?;
        parse_instruments(&text, now_ms, horizon_ms)
    }

    pub async fn fetch_book_summaries(
        &self,
        received_time_ms: i64,
    ) -> anyhow::Result<Vec<DeribitOptionSummaryWire>> {
        let text = self
            .get(
                &self.base_url,
                "/public/get_book_summary_by_currency",
                &[("currency", "BTC"), ("kind", "option")],
            )
            .await?;
        parse_book_summaries(&text, received_time_ms)
    }

    pub async fn fetch_trade_history(
        &self,
        start_ms: i64,
        end_ms: i64,
        count: u16,
        received_time_ms: i64,
    ) -> anyhow::Result<DeribitTradeHistoryPage> {
        ensure!(
            start_ms >= 0 && end_ms >= start_ms,
            "invalid Deribit history range"
        );
        ensure!(
            (1..=10_000).contains(&count),
            "invalid Deribit history count"
        );
        let start = start_ms.to_string();
        let end = end_ms.to_string();
        let count = count.to_string();
        let text = self
            .get(
                &self.history_base_url,
                "/public/get_last_trades_by_currency_and_time",
                &[
                    ("currency", "BTC"),
                    ("kind", "option"),
                    ("start_timestamp", &start),
                    ("end_timestamp", &end),
                    ("count", &count),
                    ("include_old", "true"),
                    ("sorting", "asc"),
                ],
            )
            .await?;
        parse_trade_history(&text, received_time_ms)
    }

    async fn get(&self, base: &str, path: &str, query: &[(&str, &str)]) -> anyhow::Result<String> {
        self.client
            .get(format!("{base}{path}"))
            .query(query)
            .send()
            .await
            .with_context(|| format!("failed to request Deribit {path}"))?
            .error_for_status()
            .with_context(|| format!("Deribit request failed for {path}"))?
            .text()
            .await
            .with_context(|| format!("failed to read Deribit {path}"))
    }
}
