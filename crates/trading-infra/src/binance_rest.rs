use anyhow::Context;
use chrono::{DateTime, Utc};
use reqwest::{Client, Proxy, StatusCode, header::RETRY_AFTER};
use serde::{Deserialize, de::DeserializeOwned};
use std::{sync::Arc, time::Duration};
use tokio::time::sleep;

use crate::binance_rest_gateway::{
    RestRequestClass, SharedBinanceRestGateway, SharedGatewayStatus, process_shared_gateway,
};
use crate::binance_rest_gateway_service::{BinanceRestMarket, LocalGatewayRequest};
use crate::binance_ws::{AggTradeEvent, BookTickerEvent};
use crate::orderbook::{DepthSnapshot, OrderBookLevel};
use trading_core::{
    market_data::{Candle, FundingPoint, OiPoint},
    recent_series::sort_dedup_keep_recent_by_key,
};

const FUTURES_CONTINUOUS_KLINES_PAGE_LIMIT: usize = 1_500;
const SPOT_KLINES_PAGE_LIMIT: usize = 1_000;
const PAGINATED_KLINE_SLEEP_MS: u64 = 250;
const KLINE_PAGE_RETRY_DELAYS_MS: [u64; 5] = [1_000, 2_000, 5_000, 10_000, 20_000];

#[derive(Debug, Deserialize)]
struct FuturesBookTickerResponse {
    symbol: String,
    #[serde(rename = "bidPrice")]
    bid_price: String,
    #[serde(rename = "bidQty")]
    bid_qty: String,
    #[serde(rename = "askPrice")]
    ask_price: String,
    #[serde(rename = "askQty")]
    ask_qty: String,
    time: i64,
}

#[derive(Debug, Clone)]
pub struct BinanceRestClient {
    client: Client,
    futures_base: String,
    spot_base: String,
    gateway: Arc<SharedBinanceRestGateway>,
    local_gateway_base: Option<String>,
    allow_direct_for_test: bool,
    caller_id: String,
}

impl BinanceRestClient {
    pub fn new() -> Self {
        Self::with_proxy(None)
    }

    pub fn with_proxy(proxy_url: Option<&str>) -> Self {
        Self {
            client: build_rest_client(proxy_url).expect("reqwest client should build"),
            futures_base: std::env::var("BINANCE_FUTURES_REST")
                .unwrap_or_else(|_| "https://fapi.binance.com".into()),
            spot_base: std::env::var("BINANCE_SPOT_REST")
                .unwrap_or_else(|_| "https://api.binance.com".into()),
            gateway: process_shared_gateway(),
            local_gateway_base: std::env::var("BINANCE_REST_GATEWAY_URL")
                .ok()
                .and_then(|value| validated_local_gateway_base(&value)),
            allow_direct_for_test: false,
            caller_id: std::env::var("BINANCE_REST_CALLER_ID")
                .ok()
                .filter(|value| !value.trim().is_empty())
                .unwrap_or_else(|| "unidentified".to_string()),
        }
    }

    pub async fn fetch_continuous_klines(
        &self,
        pair: &str,
        contract_type: &str,
        interval: &str,
        limit: usize,
    ) -> anyhow::Result<Vec<Candle>> {
        self.fetch_continuous_klines_page(pair, contract_type, interval, limit, None)
            .await
    }

    pub async fn fetch_recent_continuous_klines(
        &self,
        pair: &str,
        contract_type: &str,
        interval: &str,
        limit: usize,
    ) -> anyhow::Result<Vec<Candle>> {
        let mut candles = Vec::new();
        let mut end_time = None;
        while candles.len() < limit {
            let page_limit = (limit - candles.len()).min(FUTURES_CONTINUOUS_KLINES_PAGE_LIMIT);
            let mut page = self
                .fetch_continuous_klines_page(pair, contract_type, interval, page_limit, end_time)
                .await?;
            if page.is_empty() {
                break;
            }
            page.sort_by_key(|candle| candle.open_time);
            let next_end_time = page
                .first()
                .map(|candle| candle.open_time.saturating_sub(1));
            candles.extend(page);
            sort_dedup_keep_recent_by_key(&mut candles, limit, |candle| candle.open_time);
            if candles.len() >= limit || next_end_time == end_time || next_end_time.is_none() {
                break;
            }
            end_time = next_end_time;
            sleep(Duration::from_millis(PAGINATED_KLINE_SLEEP_MS)).await;
        }
        sort_dedup_keep_recent_by_key(&mut candles, limit, |candle| candle.open_time);
        Ok(candles)
    }

    async fn fetch_continuous_klines_page(
        &self,
        pair: &str,
        contract_type: &str,
        interval: &str,
        limit: usize,
        end_time: Option<i64>,
    ) -> anyhow::Result<Vec<Candle>> {
        let mut query = vec![
            ("pair".to_string(), pair.to_string()),
            ("contractType".to_string(), contract_type.to_string()),
            ("interval".to_string(), interval.to_string()),
            (
                "limit".to_string(),
                limit.min(FUTURES_CONTINUOUS_KLINES_PAGE_LIMIT).to_string(),
            ),
        ];
        if let Some(end_time) = end_time {
            query.push(("endTime".to_string(), end_time.to_string()));
        }
        let rows: Vec<Vec<serde_json::Value>> = self
            .get_futures_json(
                &format!("{}/fapi/v1/continuousKlines", self.futures_base),
                &query,
                RestRequestClass::Kline,
                Duration::from_secs(1),
                None,
                "continuous klines",
            )
            .await?;
        rows.into_iter().map(parse_rest_candle).collect()
    }

    pub async fn fetch_open_interest(&self, symbol: &str) -> anyhow::Result<OiPoint> {
        #[derive(Deserialize)]
        struct OpenInterestResponse {
            #[serde(rename = "openInterest")]
            open_interest: String,
            time: i64,
        }

        let response: OpenInterestResponse = self
            .get_futures_json(
                &format!("{}/fapi/v1/openInterest", self.futures_base),
                &[("symbol".to_string(), symbol.to_string())],
                RestRequestClass::OpenInterest,
                Duration::from_secs(5),
                None,
                "open interest",
            )
            .await?;
        Ok(OiPoint {
            ts: response.time,
            open_interest: response
                .open_interest
                .parse()
                .context("invalid open interest")?,
        })
    }

    pub async fn fetch_open_interest_once(
        &self,
        symbol: &str,
        request_timeout: Duration,
    ) -> anyhow::Result<OiPoint> {
        #[derive(Deserialize)]
        struct OpenInterestResponse {
            #[serde(rename = "openInterest")]
            open_interest: String,
            time: i64,
        }

        let query = vec![("symbol".to_string(), symbol.to_string())];
        let body = self
            .gateway_get(
                "/fapi/v1/openInterest",
                &query,
                RestRequestClass::OpenInterest,
                Duration::from_secs(5),
                Some(request_timeout),
                "open interest",
            )
            .await?;
        let response: OpenInterestResponse =
            serde_json::from_slice(&body).context("failed to parse open interest")?;
        Ok(OiPoint {
            ts: response.time,
            open_interest: response
                .open_interest
                .parse()
                .context("invalid open interest")?,
        })
    }

    /// Read the machine-wide gateway state without consuming Binance REST
    /// weight. Production callers use this to honor a shared 418/429 cooldown
    /// before they enqueue another upstream request.
    pub async fn gateway_status(
        &self,
        request_timeout: Duration,
    ) -> anyhow::Result<SharedGatewayStatus> {
        let base = self
            .local_gateway_base
            .as_deref()
            .context("BINANCE_REST_GATEWAY_URL is required to read gateway status")?;
        let mut request = self
            .client
            .get(format!("{base}/v1/status"))
            .timeout(request_timeout);
        if let Ok(session_id) = std::env::var("TRADING_SESSION_ID") {
            request = request.header("x-trading-session-id", session_id);
        }
        request
            .send()
            .await
            .context("failed to reach local gateway status")?
            .error_for_status()
            .context("local gateway status request failed")?
            .json()
            .await
            .context("failed to parse local gateway status")
    }

    pub async fn fetch_depth_snapshot(
        &self,
        symbol: &str,
        limit: usize,
    ) -> anyhow::Result<DepthSnapshot> {
        #[derive(Deserialize)]
        struct DepthResponse {
            #[serde(rename = "lastUpdateId")]
            last_update_id: u64,
            bids: Vec<[String; 2]>,
            asks: Vec<[String; 2]>,
        }

        let response: DepthResponse = self
            .get_futures_json(
                &format!("{}/fapi/v1/depth", self.futures_base),
                &[
                    ("symbol".to_string(), symbol.to_string()),
                    ("limit".to_string(), limit.to_string()),
                ],
                RestRequestClass::DepthResync,
                Duration::ZERO,
                None,
                "futures depth snapshot",
            )
            .await?;
        Ok(DepthSnapshot {
            last_update_id: response.last_update_id,
            bids: parse_depth_levels(response.bids)?,
            asks: parse_depth_levels(response.asks)?,
        })
    }

    pub async fn fetch_book_ticker(&self, symbol: &str) -> anyhow::Result<BookTickerEvent> {
        let query = vec![("symbol".to_string(), symbol.to_string())];
        let body = self
            .gateway_get(
                "/fapi/v1/ticker/bookTicker",
                &query,
                RestRequestClass::CurrentPrice,
                Duration::from_millis(250),
                None,
                "futures book ticker",
            )
            .await?;
        let text = std::str::from_utf8(&body).context("futures book ticker was not UTF-8")?;
        parse_futures_book_ticker(&text, Utc::now())
    }

    pub async fn fetch_latest_agg_trade(&self, symbol: &str) -> anyhow::Result<AggTradeEvent> {
        self.fetch_recent_agg_trades(symbol, 1)
            .await?
            .pop()
            .context("futures agg trade response was empty")
    }

    pub async fn fetch_recent_agg_trades(
        &self,
        symbol: &str,
        limit: usize,
    ) -> anyhow::Result<Vec<AggTradeEvent>> {
        self.fetch_agg_trades(symbol, None, limit).await
    }

    pub async fn fetch_agg_trades_from_id(
        &self,
        symbol: &str,
        from_id: u64,
        limit: usize,
    ) -> anyhow::Result<Vec<AggTradeEvent>> {
        self.fetch_agg_trades(symbol, Some(from_id), limit).await
    }

    async fn fetch_agg_trades(
        &self,
        symbol: &str,
        from_id: Option<u64>,
        limit: usize,
    ) -> anyhow::Result<Vec<AggTradeEvent>> {
        let mut query = vec![
            ("symbol".to_string(), symbol.to_string()),
            ("limit".to_string(), limit.clamp(1, 1_000).to_string()),
        ];
        if let Some(from_id) = from_id {
            query.push(("fromId".to_string(), from_id.to_string()));
        }
        let body = self
            .gateway_get(
                "/fapi/v1/aggTrades",
                &query,
                RestRequestClass::AggTradeRecovery,
                Duration::ZERO,
                None,
                "futures agg trades",
            )
            .await?;
        let text = std::str::from_utf8(&body).context("futures agg trades were not UTF-8")?;
        parse_futures_agg_trades(text, symbol, Utc::now())
    }

    pub async fn fetch_spot_klines(
        &self,
        symbol: &str,
        interval: &str,
        limit: usize,
    ) -> anyhow::Result<Vec<Candle>> {
        self.fetch_spot_klines_page(symbol, interval, limit, None)
            .await
    }

    pub async fn fetch_recent_spot_klines(
        &self,
        symbol: &str,
        interval: &str,
        limit: usize,
    ) -> anyhow::Result<Vec<Candle>> {
        let mut candles = Vec::new();
        let mut end_time = None;
        while candles.len() < limit {
            let page_limit = (limit - candles.len()).min(SPOT_KLINES_PAGE_LIMIT);
            let mut page = self
                .fetch_spot_klines_page(symbol, interval, page_limit, end_time)
                .await?;
            if page.is_empty() {
                break;
            }
            page.sort_by_key(|candle| candle.open_time);
            let next_end_time = page
                .first()
                .map(|candle| candle.open_time.saturating_sub(1));
            candles.extend(page);
            sort_dedup_keep_recent_by_key(&mut candles, limit, |candle| candle.open_time);
            if candles.len() >= limit || next_end_time == end_time || next_end_time.is_none() {
                break;
            }
            end_time = next_end_time;
            sleep(Duration::from_millis(PAGINATED_KLINE_SLEEP_MS)).await;
        }
        sort_dedup_keep_recent_by_key(&mut candles, limit, |candle| candle.open_time);
        Ok(candles)
    }

    async fn fetch_spot_klines_page(
        &self,
        symbol: &str,
        interval: &str,
        limit: usize,
        end_time: Option<i64>,
    ) -> anyhow::Result<Vec<Candle>> {
        let mut query = vec![
            ("symbol".to_string(), symbol.to_string()),
            ("interval".to_string(), interval.to_string()),
            (
                "limit".to_string(),
                limit.min(SPOT_KLINES_PAGE_LIMIT).to_string(),
            ),
        ];
        if let Some(end_time) = end_time {
            query.push(("endTime".to_string(), end_time.to_string()));
        }
        let rows: Vec<Vec<serde_json::Value>> = self
            .get_json_with_retry(
                &format!("{}/api/v3/klines", self.spot_base),
                &query,
                "spot klines",
            )
            .await?;
        rows.into_iter().map(parse_rest_candle).collect()
    }

    pub async fn fetch_open_interest_hist(
        &self,
        symbol: &str,
        period: &str,
        limit: usize,
    ) -> anyhow::Result<Vec<OiPoint>> {
        #[derive(Deserialize)]
        struct OiHistResponse {
            #[serde(rename = "sumOpenInterest")]
            open_interest: String,
            timestamp: i64,
        }

        let rows: Vec<OiHistResponse> = self
            .get_futures_json(
                &format!("{}/futures/data/openInterestHist", self.futures_base),
                &[
                    ("symbol".to_string(), symbol.to_string()),
                    ("period".to_string(), period.to_string()),
                    ("limit".to_string(), limit.to_string()),
                ],
                RestRequestClass::HistoricalResearch,
                Duration::from_secs(30),
                None,
                "open interest history",
            )
            .await?;
        rows.into_iter()
            .map(|row| {
                Ok(OiPoint {
                    ts: row.timestamp,
                    open_interest: row
                        .open_interest
                        .parse()
                        .context("invalid history open interest")?,
                })
            })
            .collect()
    }

    pub async fn fetch_funding_rate(
        &self,
        symbol: &str,
        limit: usize,
    ) -> anyhow::Result<Vec<FundingPoint>> {
        #[derive(Deserialize)]
        struct FundingResponse {
            #[serde(rename = "fundingTime")]
            funding_time: i64,
            #[serde(rename = "fundingRate")]
            funding_rate: String,
        }

        let rows: Vec<FundingResponse> = self
            .get_futures_json(
                &format!("{}/fapi/v1/fundingRate", self.futures_base),
                &[
                    ("symbol".to_string(), symbol.to_string()),
                    ("limit".to_string(), limit.to_string()),
                ],
                RestRequestClass::HistoricalResearch,
                Duration::from_secs(30),
                None,
                "funding rate",
            )
            .await?;
        rows.into_iter()
            .map(|row| {
                Ok(FundingPoint {
                    ts: row.funding_time,
                    funding_rate: row.funding_rate.parse().context("invalid funding rate")?,
                })
            })
            .collect()
    }

    async fn get_futures_json<T>(
        &self,
        url: &str,
        query: &[(String, String)],
        class: RestRequestClass,
        cache_ttl: Duration,
        request_timeout: Option<Duration>,
        label: &str,
    ) -> anyhow::Result<T>
    where
        T: DeserializeOwned,
    {
        let path = url
            .strip_prefix(&self.futures_base)
            .context("Futures REST URL does not match configured Binance base")?;
        let body = self
            .gateway_get(path, query, class, cache_ttl, request_timeout, label)
            .await?;
        serde_json::from_slice(&body).with_context(|| format!("failed to parse {label}"))
    }

    async fn gateway_get(
        &self,
        path: &str,
        query: &[(String, String)],
        class: RestRequestClass,
        cache_ttl: Duration,
        request_timeout: Option<Duration>,
        label: &str,
    ) -> anyhow::Result<Vec<u8>> {
        if let Some(base) = &self.local_gateway_base {
            let request = LocalGatewayRequest {
                market: BinanceRestMarket::Futures,
                caller_id: self.caller_id.clone(),
                path: path.to_string(),
                query: query.iter().cloned().collect(),
                class,
                cache_ttl_ms: u64::try_from(cache_ttl.as_millis()).unwrap_or(u64::MAX),
                timeout_ms: request_timeout
                    .map(|timeout| u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX)),
            };
            let mut request_builder = self.client.post(format!("{base}/v1/request"));
            if let Ok(session_id) = std::env::var("TRADING_SESSION_ID") {
                request_builder = request_builder.header("x-trading-session-id", session_id);
            }
            return request_builder
                .json(&request)
                .send()
                .await
                .with_context(|| format!("failed to reach local gateway for {label}"))?
                .error_for_status()
                .with_context(|| format!("local gateway rejected {label}"))?
                .bytes()
                .await
                .with_context(|| format!("failed to read local gateway response for {label}"))
                .map(|body| body.to_vec());
        }
        anyhow::ensure!(
            self.allow_direct_for_test,
            "BINANCE_REST_GATEWAY_URL is required; direct Binance Futures REST is disabled"
        );
        self.gateway
            .get(
                &self.client,
                &format!("{}{}", self.futures_base, path),
                query,
                class,
                cache_ttl,
                request_timeout,
                label,
            )
            .await
    }

    async fn get_json_with_retry<T>(
        &self,
        url: &str,
        query: &[(String, String)],
        label: &str,
    ) -> anyhow::Result<T>
    where
        T: DeserializeOwned,
    {
        anyhow::ensure!(
            self.local_gateway_base.is_some() || self.allow_direct_for_test,
            "BINANCE_REST_GATEWAY_URL is required; direct Binance Spot REST is disabled"
        );
        if let Some(base) = &self.local_gateway_base {
            let path = url
                .strip_prefix(&self.spot_base)
                .context("Spot REST URL does not match configured Binance base")?;
            let request = LocalGatewayRequest {
                market: BinanceRestMarket::Spot,
                caller_id: self.caller_id.clone(),
                path: path.to_string(),
                query: query.iter().cloned().collect(),
                class: RestRequestClass::Kline,
                cache_ttl_ms: 1_000,
                timeout_ms: None,
            };
            let mut request_builder = self.client.post(format!("{base}/v1/request"));
            if let Ok(session_id) = std::env::var("TRADING_SESSION_ID") {
                request_builder = request_builder.header("x-trading-session-id", session_id);
            }
            let body = request_builder
                .json(&request)
                .send()
                .await
                .with_context(|| format!("failed to reach local gateway for {label}"))?
                .error_for_status()
                .with_context(|| format!("local gateway rejected {label}"))?
                .bytes()
                .await
                .with_context(|| format!("failed to read local gateway response for {label}"))?;
            return serde_json::from_slice(&body)
                .with_context(|| format!("failed to parse {label}"));
        }
        for attempt in 0..=KLINE_PAGE_RETRY_DELAYS_MS.len() {
            let response = self.client.get(url).query(query).send().await;
            match response {
                Ok(response) => {
                    if response.status() == StatusCode::TOO_MANY_REQUESTS
                        && attempt < KLINE_PAGE_RETRY_DELAYS_MS.len()
                    {
                        let delay = retry_after_delay_ms(
                            attempt,
                            response
                                .headers()
                                .get(RETRY_AFTER)
                                .and_then(|value| value.to_str().ok()),
                        );
                        tracing::warn!(
                            "{} request hit Binance rate limit; retrying in {}ms",
                            label,
                            delay
                        );
                        sleep(Duration::from_millis(delay)).await;
                        continue;
                    }
                    return response
                        .error_for_status()
                        .with_context(|| format!("{} request failed", label))?
                        .json()
                        .await
                        .with_context(|| format!("failed to parse {}", label));
                }
                Err(err)
                    if attempt < KLINE_PAGE_RETRY_DELAYS_MS.len()
                        && is_retryable_kline_error(&err) =>
                {
                    let delay = KLINE_PAGE_RETRY_DELAYS_MS[attempt];
                    tracing::warn!(
                        "{} request failed transiently: {}; retrying in {}ms",
                        label,
                        err,
                        delay
                    );
                    sleep(Duration::from_millis(delay)).await;
                    continue;
                }
                Err(err) => {
                    return Err(err).with_context(|| format!("failed to request {}", label));
                }
            }
        }
        anyhow::bail!("{} request retry loop exhausted", label)
    }
}

fn validated_local_gateway_base(value: &str) -> Option<String> {
    let value = value.trim().trim_end_matches('/');
    let parsed = reqwest::Url::parse(value).ok()?;
    if parsed.scheme() != "http"
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || !matches!(parsed.host_str(), Some("127.0.0.1" | "localhost"))
        || parsed.port().is_none()
        || parsed.path() != "/"
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return None;
    }
    Some(value.to_string())
}

fn build_rest_client(configured_proxy_url: Option<&str>) -> anyhow::Result<Client> {
    let connect_timeout = Duration::from_millis(env_u64("BINANCE_REST_CONNECT_TIMEOUT_MS", 2_000));
    let request_timeout = Duration::from_millis(env_u64("BINANCE_REST_TIMEOUT_MS", 6_000));
    let pool_idle_timeout = Duration::from_millis(env_u64("BINANCE_REST_POOL_IDLE_MS", 90_000));
    let pool_max_idle_per_host = env_usize("BINANCE_REST_POOL_MAX_IDLE_PER_HOST", 8);

    let mut builder = Client::builder()
        .connect_timeout(connect_timeout)
        .timeout(request_timeout)
        .pool_idle_timeout(pool_idle_timeout)
        .pool_max_idle_per_host(pool_max_idle_per_host)
        .tcp_nodelay(true);

    let proxy_url = configured_proxy_url
        .filter(|value| !value.trim().is_empty())
        .map(str::to_owned)
        .or_else(|| {
            first_nonempty_env(&[
                "BINANCE_PROXY",
                "HTTPS_PROXY",
                "https_proxy",
                "HTTP_PROXY",
                "http_proxy",
                "ALL_PROXY",
                "all_proxy",
            ])
        });
    if let Some(proxy_url) = proxy_url {
        builder = builder.proxy(Proxy::all(&proxy_url)?);
    }

    Ok(builder.build()?)
}

fn first_nonempty_env(keys: &[&str]) -> Option<String> {
    keys.iter()
        .filter_map(|key| std::env::var(key).ok())
        .find(|value| !value.trim().is_empty())
}

fn env_u64(key: &str, fallback: u64) -> u64 {
    std::env::var(key)
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(fallback)
}

fn env_usize(key: &str, fallback: usize) -> usize {
    std::env::var(key)
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(fallback)
}

pub fn parse_futures_book_ticker(
    text: &str,
    local_received_at: DateTime<Utc>,
) -> anyhow::Result<BookTickerEvent> {
    let response: FuturesBookTickerResponse =
        serde_json::from_str(text).context("failed to parse futures book ticker")?;
    Ok(BookTickerEvent {
        event_time: response.time,
        transaction_time: response.time,
        update_id: 0,
        symbol: response.symbol,
        bid_price: response.bid_price,
        bid_qty: response.bid_qty,
        ask_price: response.ask_price,
        ask_qty: response.ask_qty,
        local_received_at,
    })
}

pub fn parse_futures_agg_trade(
    text: &str,
    symbol: &str,
    local_received_at: DateTime<Utc>,
) -> anyhow::Result<AggTradeEvent> {
    parse_futures_agg_trades(text, symbol, local_received_at)?
        .pop()
        .context("futures agg trade response was empty")
}

pub fn parse_futures_agg_trades(
    text: &str,
    symbol: &str,
    local_received_at: DateTime<Utc>,
) -> anyhow::Result<Vec<AggTradeEvent>> {
    #[derive(Deserialize)]
    struct FuturesAggTradeResponse {
        #[serde(rename = "a")]
        aggregate_trade_id: Option<u64>,
        #[serde(rename = "p")]
        price: String,
        #[serde(rename = "q")]
        quantity: String,
        #[serde(rename = "f", default)]
        first_trade_id: Option<u64>,
        #[serde(rename = "l", default)]
        last_trade_id: Option<u64>,
        #[serde(rename = "T")]
        trade_time: i64,
        #[serde(rename = "m")]
        is_buyer_maker: bool,
    }

    let rows: Vec<FuturesAggTradeResponse> =
        serde_json::from_str(text).context("failed to parse futures agg trade")?;
    Ok(rows
        .into_iter()
        .map(|response| AggTradeEvent {
            aggregate_trade_id: response.aggregate_trade_id,
            first_trade_id: response.first_trade_id,
            last_trade_id: response.last_trade_id,
            event_time: response.trade_time,
            symbol: symbol.to_string(),
            price: response.price,
            quantity: response.quantity,
            is_buyer_maker: response.is_buyer_maker,
            trade_time: response.trade_time,
            local_received_at,
            committed_frame: None,
        })
        .collect())
}

fn parse_depth_levels(raw: Vec<[String; 2]>) -> anyhow::Result<Vec<OrderBookLevel>> {
    raw.into_iter()
        .map(|[price, quantity]| {
            Ok(OrderBookLevel {
                price: price.parse().context("invalid depth price")?,
                quantity: quantity.parse().context("invalid depth quantity")?,
            })
        })
        .collect()
}

fn is_retryable_kline_error(err: &reqwest::Error) -> bool {
    err.is_connect() || err.is_timeout() || err.is_request() || err.is_body()
}

fn retry_after_delay_ms(attempt: usize, retry_after: Option<&str>) -> u64 {
    retry_after
        .and_then(|value| value.parse::<u64>().ok())
        .map(|seconds| seconds.saturating_mul(1_000).max(1_000))
        .unwrap_or_else(|| KLINE_PAGE_RETRY_DELAYS_MS[attempt])
}

fn parse_rest_candle(row: Vec<serde_json::Value>) -> anyhow::Result<Candle> {
    Ok(Candle {
        open_time: row
            .first()
            .and_then(|v| v.as_i64())
            .context("missing open time")?,
        open: row
            .get(1)
            .and_then(|v| v.as_str())
            .context("missing open")?
            .parse()
            .context("invalid open")?,
        high: row
            .get(2)
            .and_then(|v| v.as_str())
            .context("missing high")?
            .parse()
            .context("invalid high")?,
        low: row
            .get(3)
            .and_then(|v| v.as_str())
            .context("missing low")?
            .parse()
            .context("invalid low")?,
        close: row
            .get(4)
            .and_then(|v| v.as_str())
            .context("missing close")?
            .parse()
            .context("invalid close")?,
        volume: row
            .get(5)
            .and_then(|v| v.as_str())
            .context("missing volume")?
            .parse()
            .context("invalid volume")?,
        close_time: row
            .get(6)
            .and_then(|v| v.as_i64())
            .context("missing close time")?,
        is_closed: true,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    #[test]
    fn local_gateway_url_accepts_only_explicit_loopback_http() {
        assert_eq!(
            super::validated_local_gateway_base("http://127.0.0.1:18787/"),
            Some("http://127.0.0.1:18787".to_string())
        );
        assert_eq!(
            super::validated_local_gateway_base("http://localhost:18787"),
            Some("http://localhost:18787".to_string())
        );
        for unsafe_url in [
            "https://127.0.0.1:18787",
            "http://localhost:18787@remote.example",
            "http://remote.example:18787",
            "http://127.0.0.1:18787/untrusted",
        ] {
            assert_eq!(super::validated_local_gateway_base(unsafe_url), None);
        }
    }

    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    use super::*;

    #[test]
    fn paginated_kline_sleep_keeps_large_backtests_under_rate_limit_pressure() {
        assert!(PAGINATED_KLINE_SLEEP_MS >= 250);
    }

    #[test]
    fn retry_after_delay_uses_exchange_hint_when_present() {
        assert_eq!(retry_after_delay_ms(0, Some("3")), 3_000);
    }

    #[test]
    fn retry_after_delay_falls_back_to_attempt_schedule() {
        assert_eq!(retry_after_delay_ms(2, None), 5_000);
        assert_eq!(retry_after_delay_ms(1, Some("not-a-number")), 2_000);
    }

    #[test]
    fn futures_agg_trade_rest_fallback_preserves_first_and_last_trade_ids() {
        let received_at = Utc::now();
        let raw =
            r#"[{"a":42,"p":"100.5","q":"2.25","f":1001,"l":1004,"T":1710000000100,"m":false}]"#;
        let event = parse_futures_agg_trade(raw, "BTCUSDT", received_at).unwrap();

        assert_eq!(event.aggregate_trade_id, Some(42));
        assert_eq!(event.first_trade_id, Some(1001));
        assert_eq!(event.last_trade_id, Some(1004));
        assert_eq!(event.event_time, event.trade_time);
        assert_eq!(event.local_received_at, received_at);
    }

    #[test]
    fn futures_agg_trade_recovery_preserves_every_trade_in_order() {
        let received_at = Utc::now();
        let raw = r#"[{"a":42,"p":"100.5","q":"2.25","f":1001,"l":1004,"T":1710000000100,"m":false},{"a":43,"p":"100.6","q":"1.00","f":1005,"l":1005,"T":1710000000200,"m":true}]"#;
        let events = parse_futures_agg_trades(raw, "BTCUSDT", received_at).unwrap();

        assert_eq!(events.len(), 2);
        assert_eq!(events[0].aggregate_trade_id, Some(42));
        assert_eq!(events[1].aggregate_trade_id, Some(43));
        assert_eq!(events[1].first_trade_id, Some(1005));
    }

    #[test]
    fn futures_agg_trade_recovery_accepts_a_successful_empty_response() {
        let events = parse_futures_agg_trades("[]", "BTCUSDT", Utc::now()).unwrap();
        assert!(events.is_empty());
    }

    #[tokio::test]
    async fn agg_trade_recovery_requests_from_the_first_missing_id() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0_u8; 2_048];
            let read = stream.read(&mut request).await.unwrap();
            let request = String::from_utf8_lossy(&request[..read]);
            assert!(request.contains("symbol=BTCUSDT"));
            assert!(request.contains("fromId=43"));
            assert!(request.contains("limit=1000"));
            let body =
                r#"[{"a":43,"p":"100.6","q":"1.00","f":1005,"l":1005,"T":1710000000200,"m":true}]"#;
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            stream.write_all(response.as_bytes()).await.unwrap();
        });
        let client = BinanceRestClient {
            client: Client::builder().no_proxy().build().unwrap(),
            futures_base: format!("http://{address}"),
            spot_base: format!("http://{address}"),
            gateway: Arc::new(SharedBinanceRestGateway::default()),
            local_gateway_base: None,
            allow_direct_for_test: true,
            caller_id: "test-client".to_string(),
        };

        let events = client
            .fetch_agg_trades_from_id("BTCUSDT", 43, 1_000)
            .await
            .unwrap();
        assert_eq!(events[0].aggregate_trade_id, Some(43));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn open_interest_once_does_not_enter_shared_retry_loop() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let requests = Arc::new(AtomicUsize::new(0));
        let server_requests = Arc::clone(&requests);
        let server = tokio::spawn(async move {
            while let Ok(Ok((mut stream, _))) =
                tokio::time::timeout(Duration::from_millis(250), listener.accept()).await
            {
                server_requests.fetch_add(1, Ordering::SeqCst);
                let mut request = [0_u8; 1_024];
                let _ = stream.read(&mut request).await;
                stream
                    .write_all(
                        b"HTTP/1.1 429 Too Many Requests\r\nContent-Length: 0\r\nRetry-After: 0\r\nConnection: close\r\n\r\n",
                    )
                    .await
                    .unwrap();
            }
        });
        let client = BinanceRestClient {
            client: Client::builder().no_proxy().build().unwrap(),
            futures_base: format!("http://{address}"),
            spot_base: format!("http://{address}"),
            gateway: Arc::new(SharedBinanceRestGateway::default()),
            local_gateway_base: None,
            allow_direct_for_test: true,
            caller_id: "test-client".to_string(),
        };

        assert!(
            client
                .fetch_open_interest_once("BTCUSDT", Duration::from_secs(1))
                .await
                .is_err()
        );
        server.await.unwrap();
        assert_eq!(requests.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn open_interest_once_honors_its_explicit_request_timeout() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0_u8; 1_024];
            let _ = stream.read(&mut request).await;
            tokio::time::sleep(Duration::from_millis(100)).await;
            let _ = stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 64\r\nConnection: close\r\n\r\n{\"openInterest\":\"12345.0\",\"symbol\":\"BTCUSDT\",\"time\":1800000}",
                )
                .await;
        });
        let client = BinanceRestClient {
            client: Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(5))
                .build()
                .unwrap(),
            futures_base: format!("http://{address}"),
            spot_base: format!("http://{address}"),
            gateway: Arc::new(SharedBinanceRestGateway::default()),
            local_gateway_base: None,
            allow_direct_for_test: true,
            caller_id: "test-client".to_string(),
        };

        let error = client
            .fetch_open_interest_once("BTCUSDT", Duration::from_millis(20))
            .await
            .expect_err("OI-specific timeout must override the shared client default");

        assert!(format!("{error:#}").contains("timed out"));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn shared_gateway_coalesces_concurrent_open_interest_requests() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let requests = Arc::new(AtomicUsize::new(0));
        let server_requests = Arc::clone(&requests);
        let server = tokio::spawn(async move {
            while let Ok(Ok((mut stream, _))) =
                tokio::time::timeout(Duration::from_millis(300), listener.accept()).await
            {
                server_requests.fetch_add(1, Ordering::SeqCst);
                let mut request = [0_u8; 1_024];
                let _ = stream.read(&mut request).await;
                tokio::time::sleep(Duration::from_millis(40)).await;
                stream
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 60\r\nConnection: close\r\n\r\n{\"openInterest\":\"12345.0\",\"symbol\":\"BTCUSDT\",\"time\":1800000}",
                    )
                    .await
                    .unwrap();
            }
        });
        let client = BinanceRestClient {
            client: Client::builder().no_proxy().build().unwrap(),
            futures_base: format!("http://{address}"),
            spot_base: format!("http://{address}"),
            gateway: Arc::new(SharedBinanceRestGateway::default()),
            local_gateway_base: None,
            allow_direct_for_test: true,
            caller_id: "test-client".to_string(),
        };

        let (left, right) = tokio::join!(
            client.fetch_open_interest_once("BTCUSDT", Duration::from_secs(1)),
            client.fetch_open_interest_once("BTCUSDT", Duration::from_secs(1)),
        );

        assert_eq!(left.unwrap().open_interest, 12_345.0);
        assert_eq!(right.unwrap().open_interest, 12_345.0);
        server.await.unwrap();
        assert_eq!(requests.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn shared_gateway_blocks_followup_after_http_418() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let requests = Arc::new(AtomicUsize::new(0));
        let server_requests = Arc::clone(&requests);
        let server = tokio::spawn(async move {
            while let Ok(Ok((mut stream, _))) =
                tokio::time::timeout(Duration::from_millis(300), listener.accept()).await
            {
                server_requests.fetch_add(1, Ordering::SeqCst);
                let mut request = [0_u8; 1_024];
                let _ = stream.read(&mut request).await;
                stream
                    .write_all(
                        b"HTTP/1.1 418 I'm a teapot\r\nContent-Length: 0\r\nRetry-After: 60\r\nConnection: close\r\n\r\n",
                    )
                    .await
                    .unwrap();
            }
        });
        let client = BinanceRestClient {
            client: Client::builder().no_proxy().build().unwrap(),
            futures_base: format!("http://{address}"),
            spot_base: format!("http://{address}"),
            gateway: Arc::new(SharedBinanceRestGateway::default()),
            local_gateway_base: None,
            allow_direct_for_test: true,
            caller_id: "test-client".to_string(),
        };

        assert!(
            client
                .fetch_open_interest_once("BTCUSDT", Duration::from_secs(1))
                .await
                .is_err()
        );
        let second = client
            .fetch_open_interest_once("BTCUSDT", Duration::from_secs(1))
            .await
            .expect_err("global cooldown must reject the second request locally");

        assert!(format!("{second:#}").contains("cooldown"));
        server.await.unwrap();
        assert_eq!(requests.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn configured_local_gateway_routes_futures_requests() {
        let upstream = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let upstream_address = upstream.local_addr().unwrap();
        let upstream_task = tokio::spawn(async move {
            let (mut stream, _) = upstream.accept().await.unwrap();
            let mut request = [0_u8; 2_048];
            let read = stream.read(&mut request).await.unwrap();
            assert!(String::from_utf8_lossy(&request[..read]).contains("symbol=BTCUSDT"));
            stream.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 60\r\nConnection: close\r\n\r\n{\"openInterest\":\"12345.0\",\"symbol\":\"BTCUSDT\",\"time\":1800000}",
            ).await.unwrap();
        });
        let gateway_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let gateway_address = gateway_listener.local_addr().unwrap();
        let service = crate::binance_rest_gateway_service::BinanceRestGatewayService::new(
            Arc::new(SharedBinanceRestGateway::default()),
            Client::builder().no_proxy().build().unwrap(),
            format!("http://{upstream_address}"),
        );
        let gateway_task = tokio::spawn(async move {
            axum::serve(gateway_listener, service.router())
                .await
                .unwrap();
        });
        let client = BinanceRestClient {
            client: Client::builder().no_proxy().build().unwrap(),
            futures_base: "http://127.0.0.1:9".to_string(),
            spot_base: "http://127.0.0.1:9".to_string(),
            gateway: Arc::new(SharedBinanceRestGateway::default()),
            local_gateway_base: Some(format!("http://{gateway_address}")),
            allow_direct_for_test: false,
            caller_id: "test-client".to_string(),
        };

        let point = client.fetch_open_interest("BTCUSDT").await.unwrap();
        assert_eq!(point.open_interest, 12_345.0);
        upstream_task.await.unwrap();
        gateway_task.abort();
    }

    #[tokio::test]
    async fn configured_client_reads_typed_local_gateway_status() {
        let gateway_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let gateway_address = gateway_listener.local_addr().unwrap();
        let service = crate::binance_rest_gateway_service::BinanceRestGatewayService::new(
            Arc::new(SharedBinanceRestGateway::default()),
            Client::builder().no_proxy().build().unwrap(),
            "http://127.0.0.1:9",
        );
        let gateway_task = tokio::spawn(async move {
            axum::serve(gateway_listener, service.router())
                .await
                .unwrap();
        });
        let client = BinanceRestClient {
            client: Client::builder().no_proxy().build().unwrap(),
            futures_base: "http://127.0.0.1:9".to_string(),
            spot_base: "http://127.0.0.1:9".to_string(),
            gateway: Arc::new(SharedBinanceRestGateway::default()),
            local_gateway_base: Some(format!("http://{gateway_address}")),
            allow_direct_for_test: false,
            caller_id: "test-client".to_string(),
        };

        let status = client
            .gateway_status(Duration::from_millis(250))
            .await
            .unwrap();

        assert_eq!(status.weight_limit_per_minute, 1_200);
        assert_eq!(status.cooldown_until_ms, None);
        assert_eq!(status.cooldown_reason, None);
        gateway_task.abort();
    }

    #[tokio::test]
    async fn production_client_without_local_gateway_never_contacts_upstream() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let requests = Arc::new(AtomicUsize::new(0));
        let server_requests = Arc::clone(&requests);
        let server = tokio::spawn(async move {
            if let Ok(Ok((mut stream, _))) =
                tokio::time::timeout(Duration::from_millis(200), listener.accept()).await
            {
                server_requests.fetch_add(1, Ordering::SeqCst);
                let mut request = [0_u8; 1_024];
                let _ = stream.read(&mut request).await;
                stream
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 60\r\nConnection: close\r\n\r\n{\"openInterest\":\"12345.0\",\"symbol\":\"BTCUSDT\",\"time\":1800000}",
                    )
                    .await
                    .unwrap();
            }
        });
        let client = BinanceRestClient {
            client: Client::builder().no_proxy().build().unwrap(),
            futures_base: format!("http://{address}"),
            spot_base: format!("http://{address}"),
            gateway: Arc::new(SharedBinanceRestGateway::default()),
            local_gateway_base: None,
            allow_direct_for_test: false,
            caller_id: "test-client".to_string(),
        };

        let error = client
            .fetch_open_interest_once("BTCUSDT", Duration::from_millis(100))
            .await
            .expect_err("production REST must fail closed without the machine gateway");

        assert!(format!("{error:#}").contains("BINANCE_REST_GATEWAY_URL"));
        server.await.unwrap();
        assert_eq!(requests.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn production_client_without_local_gateway_never_contacts_spot_upstream() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let requests = Arc::new(AtomicUsize::new(0));
        let server_requests = Arc::clone(&requests);
        let server = tokio::spawn(async move {
            if let Ok(Ok((mut stream, _))) =
                tokio::time::timeout(Duration::from_millis(200), listener.accept()).await
            {
                server_requests.fetch_add(1, Ordering::SeqCst);
                let mut request = [0_u8; 1_024];
                let _ = stream.read(&mut request).await;
                stream
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n[]",
                    )
                    .await
                    .unwrap();
            }
        });
        let client = BinanceRestClient {
            client: Client::builder().no_proxy().build().unwrap(),
            futures_base: format!("http://{address}"),
            spot_base: format!("http://{address}"),
            gateway: Arc::new(SharedBinanceRestGateway::default()),
            local_gateway_base: None,
            allow_direct_for_test: false,
            caller_id: "test-client".to_string(),
        };

        let error = client
            .fetch_spot_klines("BTCUSDT", "1m", 1)
            .await
            .expect_err("production spot REST must fail closed without the machine gateway");

        assert!(format!("{error:#}").contains("BINANCE_REST_GATEWAY_URL"));
        server.await.unwrap();
        assert_eq!(requests.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn configured_local_gateway_routes_spot_requests() {
        let upstream = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let upstream_address = upstream.local_addr().unwrap();
        let gateway_requests = Arc::new(AtomicUsize::new(0));
        let gateway_request_count = Arc::clone(&gateway_requests);
        let upstream_task = tokio::spawn(async move {
            if let Ok(Ok((mut stream, _))) =
                tokio::time::timeout(Duration::from_millis(300), upstream.accept()).await
            {
                gateway_request_count.fetch_add(1, Ordering::SeqCst);
                let mut request = [0_u8; 2_048];
                let read = stream.read(&mut request).await.unwrap();
                let request = String::from_utf8_lossy(&request[..read]);
                assert!(request.contains("GET /api/v3/klines?"));
                assert!(request.contains("symbol=BTCUSDT"));
                stream
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n[]",
                    )
                    .await
                    .unwrap();
            }
        });
        let direct = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let direct_address = direct.local_addr().unwrap();
        let direct_requests = Arc::new(AtomicUsize::new(0));
        let direct_request_count = Arc::clone(&direct_requests);
        let direct_task = tokio::spawn(async move {
            if let Ok(Ok((mut stream, _))) =
                tokio::time::timeout(Duration::from_millis(300), direct.accept()).await
            {
                direct_request_count.fetch_add(1, Ordering::SeqCst);
                let mut request = [0_u8; 2_048];
                let _ = stream.read(&mut request).await;
                stream
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n[]",
                    )
                    .await
                    .unwrap();
            }
        });
        let gateway_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let gateway_address = gateway_listener.local_addr().unwrap();
        let service = crate::binance_rest_gateway_service::BinanceRestGatewayService::new(
            Arc::new(SharedBinanceRestGateway::default()),
            Client::builder().no_proxy().build().unwrap(),
            format!("http://{upstream_address}"),
        );
        let gateway_task = tokio::spawn(async move {
            axum::serve(gateway_listener, service.router())
                .await
                .unwrap();
        });
        let client = BinanceRestClient {
            client: Client::builder().no_proxy().build().unwrap(),
            futures_base: "http://127.0.0.1:9".to_string(),
            spot_base: format!("http://{direct_address}"),
            gateway: Arc::new(SharedBinanceRestGateway::default()),
            local_gateway_base: Some(format!("http://{gateway_address}")),
            allow_direct_for_test: false,
            caller_id: "test-client".to_string(),
        };

        assert!(client.fetch_spot_klines("BTCUSDT", "1m", 1).await.is_ok());
        upstream_task.await.unwrap();
        direct_task.await.unwrap();
        gateway_task.abort();
        assert_eq!(gateway_requests.load(Ordering::SeqCst), 1);
        assert_eq!(direct_requests.load(Ordering::SeqCst), 0);
    }
}
