use std::{error::Error, fmt, time::Duration};

use anyhow::{Context, ensure};
use reqwest::{Client, Proxy};
use serde::Deserialize;
use tokio::time::sleep;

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
    base_url: String,
}

impl BinanceOptionsRestClient {
    pub fn new(proxy_url: Option<&str>) -> anyhow::Result<Self> {
        let base_url = std::env::var("BINANCE_OPTIONS_REST")
            .unwrap_or_else(|_| DEFAULT_BINANCE_OPTIONS_REST.to_string());
        Self::with_base_url(proxy_url, base_url)
    }

    pub fn with_base_url(
        proxy_url: Option<&str>,
        base_url: impl Into<String>,
    ) -> anyhow::Result<Self> {
        let mut builder = Client::builder().timeout(Duration::from_secs(10));
        if let Some(proxy_url) = proxy_url.filter(|value| !value.trim().is_empty()) {
            builder =
                builder.proxy(Proxy::all(proxy_url).context("invalid Binance options proxy")?);
        }
        Ok(Self {
            client: builder.build()?,
            base_url: base_url.into().trim_end_matches('/').to_string(),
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
        const DELAYS_MS: [u64; 3] = [250, 1_000, 2_000];
        let mut last_error = None;
        for (attempt, delay_ms) in DELAYS_MS.into_iter().enumerate() {
            let result = async {
                let response = self
                    .client
                    .get(format!("{}{path}", self.base_url))
                    .query(query)
                    .send()
                    .await
                    .with_context(|| format!("failed to request Binance options {path}"))?;
                let status = response.status().as_u16();
                if let Some(cooldown) = options_rate_limit_cooldown(
                    status,
                    response
                        .headers()
                        .get(reqwest::header::RETRY_AFTER)
                        .and_then(|value| value.to_str().ok()),
                ) {
                    return Err(anyhow::Error::new(BinanceOptionsRateLimitError {
                        status,
                        cooldown,
                    }));
                }
                response
                    .error_for_status()
                    .with_context(|| format!("Binance options request failed for {path}"))?
                    .text()
                    .await
                    .with_context(|| format!("failed to read Binance options {path}"))
            }
            .await;
            match result {
                Ok(text) => return Ok(text),
                Err(error) if options_rate_limit_from_error(&error).is_some() => {
                    return Err(error);
                }
                Err(error) => last_error = Some(error),
            }
            if attempt + 1 < DELAYS_MS.len() {
                sleep(Duration::from_millis(delay_ms)).await;
            }
        }
        Err(last_error.expect("at least one options REST attempt"))
    }
}
