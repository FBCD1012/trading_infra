use std::{collections::BTreeMap, error::Error, fmt, time::Duration};

use anyhow::{Context, ensure};
use reqwest::Client;
use serde::Deserialize;

use crate::{
    binance_rest_gateway::RestRequestClass,
    binance_rest_gateway_service::{BinanceRestMarket, LocalGatewayRequest},
};

pub const DEFAULT_BINANCE_OPTIONS_REST: &str = "https://eapi.binance.com";

#[derive(Debug)]
pub struct BinanceOptionsRateLimitError {
    pub status: u16,
    pub cooldown: Duration,
}

impl fmt::Display for BinanceOptionsRateLimitError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "Binance options rate limited: HTTP {} · cooldown={}s",
            self.status,
            self.cooldown.as_secs()
        )
    }
}

impl Error for BinanceOptionsRateLimitError {}

pub fn options_rate_limit_cooldown(status: u16, retry_after: Option<&str>) -> Option<Duration> {
    match status {
        418 => Some(
            retry_after
                .and_then(|value| value.parse::<u64>().ok())
                .map(Duration::from_secs)
                .unwrap_or(Duration::from_secs(300)),
        ),
        429 => Some(
            retry_after
                .and_then(|value| value.parse::<u64>().ok())
                .map(Duration::from_secs)
                .unwrap_or(Duration::from_secs(60)),
        ),
        _ => None,
    }
}

pub fn options_rate_limit_from_error(error: &anyhow::Error) -> Option<Duration> {
    error
        .downcast_ref::<BinanceOptionsRateLimitError>()
        .map(|error| error.cooldown)
}

#[derive(Debug, Clone, PartialEq)]
pub struct OptionsExchangeInfo {
    pub exchange_time_ms: i64,
    pub contracts: Vec<OptionContractWire>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OptionContractWire {
    pub symbol: String,
    pub expiry_time_ms: i64,
    pub strike_price: f64,
    pub option_side: String,
    pub underlying: String,
    pub quote_asset: String,
    pub contract_type: Option<String>,
    pub underlying_type: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OptionMarkWire {
    pub observed_at_ms: i64,
    pub symbol: String,
    pub mark_price: Option<f64>,
    pub bid_iv: Option<f64>,
    pub ask_iv: Option<f64>,
    pub mark_iv: Option<f64>,
    pub delta: Option<f64>,
    pub gamma: Option<f64>,
    pub theta: Option<f64>,
    pub vega: Option<f64>,
    pub risk_free_interest: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OptionTickerWire {
    pub observed_at_ms: i64,
    pub symbol: String,
    pub bid_price: Option<f64>,
    pub ask_price: Option<f64>,
    pub last_price: Option<f64>,
    pub last_quantity: Option<f64>,
    pub volume: Option<f64>,
    pub quote_amount: Option<f64>,
    pub trade_count: Option<u64>,
    pub underlying_price: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OptionOpenInterestWire {
    pub observed_at_ms: i64,
    pub symbol: String,
    pub open_interest: f64,
    pub open_interest_usd: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OptionBlockTradeWire {
    pub id: u64,
    pub trade_id: u64,
    pub symbol: String,
    pub price: f64,
    pub quantity: f64,
    pub quote_quantity: f64,
    pub side: i8,
    pub trade_time_ms: i64,
    pub received_time_ms: i64,
}

#[derive(Debug, Deserialize)]
struct ExchangeInfoResponse {
    #[serde(rename = "serverTime")]
    server_time: i64,
    #[serde(rename = "optionSymbols")]
    option_symbols: Vec<OptionContractResponse>,
}

#[derive(Debug, Deserialize)]
struct OptionContractResponse {
    symbol: String,
    #[serde(rename = "expiryDate")]
    expiry_date: i64,
    #[serde(rename = "strikePrice")]
    strike_price: String,
    side: String,
    underlying: String,
    #[serde(rename = "quoteAsset")]
    quote_asset: String,
    status: String,
    #[serde(rename = "contractType", default)]
    contract_type: Option<String>,
    #[serde(rename = "underlyingType", default)]
    underlying_type: Option<String>,
}

#[derive(Debug, Deserialize)]
struct MarkResponse {
    symbol: String,
    #[serde(rename = "markPrice", default)]
    mark_price: Option<String>,
    #[serde(rename = "bidIV", default)]
    bid_iv: Option<String>,
    #[serde(rename = "askIV", default)]
    ask_iv: Option<String>,
    #[serde(rename = "markIV", default)]
    mark_iv: Option<String>,
    #[serde(default)]
    delta: Option<String>,
    #[serde(default)]
    gamma: Option<String>,
    #[serde(default)]
    theta: Option<String>,
    #[serde(default)]
    vega: Option<String>,
    #[serde(rename = "riskFreeInterest", default)]
    risk_free_interest: Option<String>,
}

#[derive(Debug, Deserialize)]
struct TickerResponse {
    symbol: String,
    #[serde(rename = "bidPrice", default)]
    bid_price: Option<String>,
    #[serde(rename = "askPrice", default)]
    ask_price: Option<String>,
    #[serde(rename = "lastPrice", default)]
    last_price: Option<String>,
    #[serde(rename = "lastQty", default)]
    last_quantity: Option<String>,
    #[serde(default)]
    volume: Option<String>,
    #[serde(rename = "amount", default)]
    quote_amount: Option<String>,
    #[serde(rename = "tradeCount", default)]
    trade_count: Option<u64>,
    #[serde(rename = "exercisePrice", default)]
    underlying_price: Option<String>,
    #[serde(rename = "closeTime", default)]
    close_time: i64,
}

#[derive(Debug, Deserialize)]
struct OpenInterestResponse {
    symbol: String,
    #[serde(rename = "sumOpenInterest")]
    open_interest: String,
    #[serde(rename = "sumOpenInterestUsd", default)]
    open_interest_usd: Option<String>,
    timestamp: String,
}

#[derive(Debug, Deserialize)]
struct BlockTradeResponse {
    id: u64,
    #[serde(rename = "tradeId")]
    trade_id: u64,
    symbol: String,
    price: String,
    qty: String,
    #[serde(rename = "quoteQty")]
    quote_quantity: String,
    side: i8,
    time: i64,
}

pub fn parse_exchange_info(text: &str) -> anyhow::Result<OptionsExchangeInfo> {
    let response: ExchangeInfoResponse = serde_json::from_str(text)?;
    let contracts = response
        .option_symbols
        .into_iter()
        .filter(|row| row.status == "TRADING" && row.underlying.starts_with("BTC"))
        .map(|row| {
            let strike_price = row.strike_price.parse().context("invalid option strike")?;
            ensure!(strike_price > 0.0, "option strike must be positive");
            Ok(OptionContractWire {
                symbol: row.symbol,
                expiry_time_ms: row.expiry_date,
                strike_price,
                option_side: row.side,
                underlying: row.underlying,
                quote_asset: row.quote_asset,
                contract_type: row.contract_type,
                underlying_type: row.underlying_type,
            })
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    Ok(OptionsExchangeInfo {
        exchange_time_ms: response.server_time,
        contracts,
    })
}

pub fn parse_mark_rows(text: &str, observed_at_ms: i64) -> anyhow::Result<Vec<OptionMarkWire>> {
    let rows: Vec<MarkResponse> = serde_json::from_str(text)?;
    Ok(rows
        .into_iter()
        .filter(|row| row.symbol.starts_with("BTC-"))
        .map(|row| OptionMarkWire {
            observed_at_ms,
            symbol: row.symbol,
            mark_price: positive(row.mark_price),
            bid_iv: positive(row.bid_iv),
            ask_iv: positive(row.ask_iv),
            mark_iv: positive(row.mark_iv),
            delta: finite(row.delta),
            gamma: finite(row.gamma),
            theta: finite(row.theta),
            vega: finite(row.vega),
            risk_free_interest: finite(row.risk_free_interest),
        })
        .collect())
}

pub fn parse_ticker_rows(text: &str) -> anyhow::Result<Vec<OptionTickerWire>> {
    let rows: Vec<TickerResponse> = serde_json::from_str(text)?;
    Ok(rows
        .into_iter()
        .filter(|row| row.symbol.starts_with("BTC-"))
        .map(|row| OptionTickerWire {
            observed_at_ms: row.close_time,
            symbol: row.symbol,
            bid_price: positive(row.bid_price),
            ask_price: positive(row.ask_price),
            last_price: positive(row.last_price),
            last_quantity: positive(row.last_quantity),
            volume: non_negative(row.volume),
            quote_amount: non_negative(row.quote_amount),
            trade_count: row.trade_count,
            underlying_price: positive(row.underlying_price),
        })
        .collect())
}

pub fn parse_open_interest_rows(text: &str) -> anyhow::Result<Vec<OptionOpenInterestWire>> {
    let rows: Vec<OpenInterestResponse> = serde_json::from_str(text)?;
    rows.into_iter()
        .filter(|row| row.symbol.starts_with("BTC-"))
        .map(|row| {
            let open_interest = row.open_interest.parse::<f64>()?;
            let observed_at_ms = row.timestamp.parse::<i64>()?;
            ensure!(
                open_interest.is_finite() && open_interest >= 0.0,
                "invalid option open interest"
            );
            Ok(OptionOpenInterestWire {
                observed_at_ms,
                symbol: row.symbol,
                open_interest,
                open_interest_usd: non_negative(row.open_interest_usd),
            })
        })
        .collect()
}

pub fn parse_block_trade_rows(
    text: &str,
    received_time_ms: i64,
) -> anyhow::Result<Vec<OptionBlockTradeWire>> {
    ensure!(received_time_ms >= 0, "invalid block-trade receive time");
    let rows: Vec<BlockTradeResponse> = serde_json::from_str(text)?;
    rows.into_iter()
        .filter(|row| row.symbol.starts_with("BTC-"))
        .map(|row| {
            let price = row.price.parse::<f64>()?;
            let quantity = row.qty.parse::<f64>()?;
            let quote_quantity = row.quote_quantity.parse::<f64>()?;
            ensure!(
                price.is_finite() && price > 0.0,
                "invalid block-trade price"
            );
            ensure!(
                quantity.is_finite() && quantity != 0.0,
                "invalid block-trade quantity"
            );
            ensure!(
                quote_quantity.is_finite(),
                "invalid block-trade quote quantity"
            );
            ensure!(matches!(row.side, -1 | 1), "invalid block-trade side");
            ensure!(
                row.time >= 0 && row.time <= received_time_ms,
                "invalid block-trade clocks"
            );
            Ok(OptionBlockTradeWire {
                id: row.id,
                trade_id: row.trade_id,
                symbol: row.symbol,
                price,
                quantity,
                quote_quantity,
                side: row.side,
                trade_time_ms: row.time,
                received_time_ms,
            })
        })
        .collect()
}

fn finite(value: Option<String>) -> Option<f64> {
    value
        .and_then(|raw| raw.parse::<f64>().ok())
        .filter(|v| v.is_finite())
}

fn positive(value: Option<String>) -> Option<f64> {
    finite(value).filter(|value| *value > 0.0)
}

fn non_negative(value: Option<String>) -> Option<f64> {
    finite(value).filter(|value| *value >= 0.0)
}

#[derive(Debug, Clone)]
pub struct BinanceOptionsRestClient {
    client: Client,
    gateway_url: String,
    caller_id: String,
}

impl BinanceOptionsRestClient {
    pub fn new(proxy_url: Option<&str>) -> anyhow::Result<Self> {
        let _ = proxy_url;
        let gateway_url = std::env::var("BINANCE_REST_GATEWAY_URL")
            .context("BINANCE_REST_GATEWAY_URL is required for Binance options REST")?;
        let caller_id = std::env::var("BINANCE_REST_CALLER_ID")
            .unwrap_or_else(|_| "btc-options-research".to_string());
        Self::with_gateway_url(gateway_url, caller_id)
    }

    pub fn with_gateway_url(
        gateway_url: impl Into<String>,
        caller_id: impl Into<String>,
    ) -> anyhow::Result<Self> {
        let gateway_url = gateway_url.into().trim_end_matches('/').to_string();
        let parsed =
            reqwest::Url::parse(&gateway_url).context("invalid Binance REST gateway URL")?;
        ensure!(
            parsed.scheme() == "http"
                && parsed.username().is_empty()
                && parsed.password().is_none()
                && matches!(parsed.host_str(), Some("127.0.0.1" | "localhost")),
            "Binance REST gateway must be a localhost HTTP endpoint"
        );
        Ok(Self {
            client: Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(10))
                .build()?,
            gateway_url,
            caller_id: caller_id.into(),
        })
    }

    pub async fn fetch_exchange_info(&self) -> anyhow::Result<OptionsExchangeInfo> {
        let text = self.get("/eapi/v1/exchangeInfo").await?;
        parse_exchange_info(&text)
    }

    pub async fn fetch_marks(&self) -> anyhow::Result<Vec<OptionMarkWire>> {
        let observed_at_ms = chrono::Utc::now().timestamp_millis();
        let text = self.get("/eapi/v1/mark").await?;
        parse_mark_rows(&text, observed_at_ms)
    }

    pub async fn fetch_tickers(&self) -> anyhow::Result<Vec<OptionTickerWire>> {
        let text = self.get("/eapi/v1/ticker").await?;
        parse_ticker_rows(&text)
    }

    pub async fn fetch_open_interest(
        &self,
        expiration_yymmdd: &str,
    ) -> anyhow::Result<Vec<OptionOpenInterestWire>> {
        ensure!(
            expiration_yymmdd.len() == 6
                && expiration_yymmdd.bytes().all(|byte| byte.is_ascii_digit()),
            "option expiration must be YYMMDD"
        );
        let text = self
            .get_with_query(
                "/eapi/v1/openInterest",
                &[
                    ("underlyingAsset", "BTC"),
                    ("expiration", expiration_yymmdd),
                ],
            )
            .await?;
        parse_open_interest_rows(&text)
    }

    pub async fn fetch_block_trades(
        &self,
        limit: u16,
    ) -> anyhow::Result<Vec<OptionBlockTradeWire>> {
        ensure!(
            (1..=500).contains(&limit),
            "block-trade limit must be 1..=500"
        );
        let received_time_ms = chrono::Utc::now().timestamp_millis();
        let limit = limit.to_string();
        let text = self
            .get_with_query("/eapi/v1/blockTrades", &[("limit", limit.as_str())])
            .await?;
        parse_block_trade_rows(&text, received_time_ms)
    }

    async fn get(&self, path: &str) -> anyhow::Result<String> {
        self.get_with_query(path, &[]).await
    }

    async fn get_with_query(&self, path: &str, query: &[(&str, &str)]) -> anyhow::Result<String> {
        let request = LocalGatewayRequest {
            market: BinanceRestMarket::Options,
            caller_id: self.caller_id.clone(),
            path: path.to_string(),
            query: query
                .iter()
                .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
                .collect::<BTreeMap<_, _>>(),
            class: RestRequestClass::HistoricalResearch,
            cache_ttl_ms: 1_000,
            timeout_ms: Some(10_000),
        };
        let mut request_builder = self.client.post(format!("{}/v1/request", self.gateway_url));
        if let Ok(session_id) = std::env::var("TRADING_SESSION_ID") {
            request_builder = request_builder.header("x-trading-session-id", session_id);
        }
        request_builder
            .json(&request)
            .send()
            .await
            .with_context(|| format!("failed to request Binance options {path} via local gateway"))?
            .error_for_status()
            .with_context(|| format!("Binance options gateway request failed for {path}"))?
            .text()
            .await
            .with_context(|| format!("failed to read Binance options {path} from local gateway"))
    }
}
