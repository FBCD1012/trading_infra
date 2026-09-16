use anyhow::Context;
use chrono::Utc;
use futures_util::{SinkExt, Stream, StreamExt};
use serde::Deserialize;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;
use tracing::{debug, warn};

use crate::websocket_transport::{
    ConnectionEstablishedHook, connect_binance_websocket, notify_connection_established,
};
use trading_core::market_data::Candle;

pub const FUTURES_MARKET_STREAM_IDLE_TIMEOUT: Duration = Duration::from_secs(30);
pub const SPOT_MARKET_STREAM_IDLE_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Deserialize)]
pub struct ContinuousKlineEnvelope {
    pub stream: String,
    pub data: ContinuousKlineEvent,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ContinuousKlineEvent {
    #[serde(rename = "e")]
    pub event_type: String,
    #[serde(rename = "E")]
    pub event_time: i64,
    #[serde(rename = "ps")]
    pub pair: String,
    #[serde(rename = "ct")]
    pub contract_type: String,
    #[serde(rename = "k")]
    pub kline: KlinePayload,
}

#[derive(Debug, Clone, Deserialize)]
pub struct KlinePayload {
    #[serde(rename = "t")]
    pub start_time: i64,
    #[serde(rename = "T")]
    pub close_time: i64,
    #[serde(rename = "i")]
    pub interval: String,
    #[serde(rename = "o")]
    pub open: String,
    #[serde(rename = "c")]
    pub close: String,
    #[serde(rename = "h")]
    pub high: String,
    #[serde(rename = "l")]
    pub low: String,
    #[serde(rename = "v")]
    pub volume: String,
    #[serde(rename = "x")]
    pub is_closed: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SpotKlineEnvelope {
    pub stream: String,
    pub data: SpotKlineEvent,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SpotKlineEvent {
    #[serde(rename = "e")]
    pub event_type: String,
    #[serde(rename = "E")]
    pub event_time: i64,
    #[serde(rename = "s")]
    pub symbol: String,
    #[serde(rename = "k")]
    pub kline: KlinePayload,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AggTradeEnvelope {
    pub stream: String,
    pub data: AggTradeEvent,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AggTradeEvent {
    #[serde(rename = "a", default)]
    pub aggregate_trade_id: Option<u64>,
    #[serde(rename = "f", default)]
    pub first_trade_id: Option<u64>,
    #[serde(rename = "l", default)]
    pub last_trade_id: Option<u64>,
    #[serde(rename = "E")]
    pub event_time: i64,
    #[serde(rename = "s")]
    pub symbol: String,
    #[serde(rename = "p")]
    pub price: String,
    #[serde(rename = "q")]
    pub quantity: String,
    #[serde(rename = "m")]
    pub is_buyer_maker: bool,
    #[serde(rename = "T")]
    pub trade_time: i64,
    #[serde(skip, default = "Utc::now")]
    pub local_received_at: chrono::DateTime<Utc>,
}

/// Complete exchange evidence required to attribute a visible depth reduction
/// to executions without inventing a cancellation/spoof score.
#[derive(Debug, Clone, PartialEq)]
pub struct AggTradeEvidenceV1 {
    pub aggregate_trade_id: Option<u64>,
    pub first_trade_id: Option<u64>,
    pub last_trade_id: Option<u64>,
    pub symbol: String,
    pub price: f64,
    pub quantity: f64,
    pub exchange_event_time_ms: i64,
    pub trade_time_ms: i64,
    pub is_buyer_maker: bool,
    pub local_received_at: chrono::DateTime<Utc>,
}

pub fn agg_trade_evidence_from_event(event: &AggTradeEvent) -> Option<AggTradeEvidenceV1> {
    Some(AggTradeEvidenceV1 {
        aggregate_trade_id: event.aggregate_trade_id,
        first_trade_id: event.first_trade_id,
        last_trade_id: event.last_trade_id,
        symbol: event.symbol.clone(),
        price: event.price.parse().ok()?,
        quantity: event.quantity.parse().ok()?,
        exchange_event_time_ms: event.event_time,
        trade_time_ms: event.trade_time,
        is_buyer_maker: event.is_buyer_maker,
        local_received_at: event.local_received_at,
    })
}

#[derive(Debug, Clone, Deserialize)]
pub struct BookTickerEnvelope {
    pub stream: String,
    pub data: BookTickerEvent,
}

#[derive(Debug, Clone, Deserialize)]
pub struct BookTickerEvent {
    #[serde(rename = "E")]
    pub event_time: i64,
    #[serde(rename = "T")]
    pub transaction_time: i64,
    #[serde(rename = "u")]
    pub update_id: u64,
    #[serde(rename = "s")]
    pub symbol: String,
    #[serde(rename = "b")]
    pub bid_price: String,
    #[serde(rename = "B")]
    pub bid_qty: String,
    #[serde(rename = "a")]
    pub ask_price: String,
    #[serde(rename = "A")]
    pub ask_qty: String,
    #[serde(skip, default = "Utc::now")]
    pub local_received_at: chrono::DateTime<Utc>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct LiquidationOrderEnvelope {
    pub stream: String,
    pub data: LiquidationOrderEvent,
}

#[derive(Debug, Clone, Deserialize)]
pub struct LiquidationOrderEvent {
    #[serde(rename = "e")]
    pub event_type: String,
    #[serde(rename = "E")]
    pub event_time: i64,
    #[serde(rename = "o")]
    pub order: LiquidationOrderPayload,
    #[serde(skip, default = "Utc::now")]
    pub local_received_at: chrono::DateTime<Utc>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct LiquidationOrderPayload {
    #[serde(rename = "s")]
    pub symbol: String,
    #[serde(rename = "S")]
    pub side: String,
    #[serde(rename = "q")]
    pub quantity: String,
    #[serde(rename = "p")]
    pub price: String,
    #[serde(rename = "ap")]
    pub avg_price: String,
    #[serde(rename = "T")]
    pub trade_time: i64,
}

impl LiquidationOrderEvent {
    pub fn symbol(&self) -> &str {
        &self.order.symbol
    }

    pub fn side(&self) -> &str {
        &self.order.side
    }

    pub fn quantity_f64(&self) -> Option<f64> {
        self.order.quantity.parse().ok()
    }

    pub fn avg_price_f64(&self) -> Option<f64> {
        self.order.avg_price.parse().ok()
    }

    pub fn notional_usdt(&self) -> Option<f64> {
        Some(self.quantity_f64()? * self.avg_price_f64()?)
    }

    pub fn is_long_liquidation(&self) -> bool {
        self.order.side.eq_ignore_ascii_case("SELL")
    }

    pub fn is_short_liquidation(&self) -> bool {
        self.order.side.eq_ignore_ascii_case("BUY")
    }
}

#[derive(Debug, Clone)]
pub enum MarketStreamMessage {
    Futures(ContinuousKlineEvent),
    Spot(SpotKlineEvent),
    AggTrade(AggTradeEvent),
}

pub fn build_continuous_stream_name(pair: &str, contract_type: &str, interval: &str) -> String {
    format!(
        "{}_{}@continuousKline_{}",
        pair.to_lowercase(),
        contract_type.to_lowercase(),
        interval
    )
}

pub fn build_spot_stream_name(symbol: &str, interval: &str) -> String {
    format!("{}@kline_{}", symbol.to_lowercase(), interval)
}

pub fn build_agg_trade_stream_name(symbol: &str) -> String {
    format!("{}@aggTrade", symbol.to_lowercase())
}

pub fn build_book_ticker_stream_name(symbol: &str) -> String {
    format!("{}@bookTicker", symbol.to_lowercase())
}

pub fn build_liquidation_order_stream_name(symbol: &str) -> String {
    format!("{}@forceOrder", symbol.to_lowercase())
}

pub fn combined_stream_url(base: &str, streams: &[String]) -> String {
    format!(
        "{}/stream?streams={}",
        base.trim_end_matches('/'),
        streams.join("/")
    )
}

pub fn single_stream_url(base: &str, stream: &str) -> String {
    format!("{}/ws/{}", base.trim_end_matches('/'), stream)
}

pub fn parse_continuous_event(text: &str) -> anyhow::Result<ContinuousKlineEnvelope> {
    serde_json::from_str(text).context("failed to parse continuous kline message")
}

pub fn parse_spot_event(text: &str) -> anyhow::Result<SpotKlineEnvelope> {
    serde_json::from_str(text).context("failed to parse spot kline message")
}

pub fn parse_agg_trade_event(text: &str) -> anyhow::Result<AggTradeEnvelope> {
    serde_json::from_str(text).context("failed to parse agg trade message")
}

pub fn parse_book_ticker_event(text: &str) -> anyhow::Result<BookTickerEnvelope> {
    if let Ok(envelope) = serde_json::from_str(text) {
        return Ok(envelope);
    }
    let data: BookTickerEvent =
        serde_json::from_str(text).context("failed to parse book ticker message")?;
    Ok(BookTickerEnvelope {
        stream: build_book_ticker_stream_name(&data.symbol),
        data,
    })
}

pub fn parse_liquidation_order_event(text: &str) -> anyhow::Result<LiquidationOrderEnvelope> {
    serde_json::from_str(text).context("failed to parse liquidation order message")
}

pub fn candle_from_kline(payload: &KlinePayload) -> anyhow::Result<Candle> {
    Ok(Candle {
        open_time: payload.start_time,
        close_time: payload.close_time,
        open: payload.open.parse().context("invalid open")?,
        high: payload.high.parse().context("invalid high")?,
        low: payload.low.parse().context("invalid low")?,
        close: payload.close.parse().context("invalid close")?,
        volume: payload.volume.parse().context("invalid volume")?,
        is_closed: payload.is_closed,
    })
}

pub async fn subscribe_liquidation_order_stream(
    url: String,
    sender: mpsc::Sender<LiquidationOrderEvent>,
    idle_timeout: Duration,
    proxy_url: Option<&str>,
) -> anyhow::Result<()> {
    subscribe_liquidation_order_stream_observed(url, sender, idle_timeout, proxy_url, None).await
}

pub async fn subscribe_liquidation_order_stream_observed(
    url: String,
    sender: mpsc::Sender<LiquidationOrderEvent>,
    idle_timeout: Duration,
    proxy_url: Option<&str>,
    connected_hook: Option<&ConnectionEstablishedHook>,
) -> anyhow::Result<()> {
    let (mut socket, _) = connect_binance_websocket(&url, proxy_url)
        .await
        .context("failed to connect liquidation websocket")?;
    notify_connection_established(connected_hook);
    while let Some(message) =
        next_message_with_timeout(&mut socket, "liquidation", idle_timeout).await?
    {
        match message {
            Message::Text(text) => {
                let mut envelope = parse_liquidation_order_event(&text)?;
                envelope.data.local_received_at = Utc::now();
                sender
                    .send(envelope.data)
                    .await
                    .context("failed to dispatch liquidation event")?;
            }
            Message::Ping(payload) => {
                socket
                    .send(Message::Pong(payload))
                    .await
                    .context("failed to respond liquidation pong")?;
            }
            Message::Close(frame) => {
                warn!("liquidation websocket closed: {:?}", frame);
                break;
            }
            other => debug!("ignored liquidation websocket message: {:?}", other),
        }
    }
    Ok(())
}

pub async fn subscribe_agg_trade_stream(
    url: String,
    sender: mpsc::Sender<AggTradeEvent>,
    idle_timeout: Duration,
    proxy_url: Option<&str>,
) -> anyhow::Result<()> {
    subscribe_agg_trade_stream_observed(url, sender, idle_timeout, proxy_url, None).await
}

pub async fn subscribe_agg_trade_stream_observed(
    url: String,
    sender: mpsc::Sender<AggTradeEvent>,
    idle_timeout: Duration,
    proxy_url: Option<&str>,
    connected_hook: Option<&ConnectionEstablishedHook>,
) -> anyhow::Result<()> {
    let (mut socket, _) = connect_binance_websocket(&url, proxy_url)
        .await
        .context("failed to connect agg trade websocket")?;
    notify_connection_established(connected_hook);
    while let Some(message) =
        next_message_with_timeout(&mut socket, "agg trade", idle_timeout).await?
    {
        match message {
            Message::Text(text) => {
                let mut envelope = parse_agg_trade_event(&text)?;
                envelope.data.local_received_at = Utc::now();
                sender
                    .send(envelope.data)
                    .await
                    .context("failed to dispatch agg trade event")?;
            }
            Message::Ping(payload) => {
                socket
                    .send(Message::Pong(payload))
                    .await
                    .context("failed to respond agg trade pong")?;
            }
            Message::Close(frame) => {
                warn!("agg trade websocket closed: {:?}", frame);
                break;
            }
            other => debug!("ignored agg trade websocket message: {:?}", other),
        }
    }
    Ok(())
}

pub async fn subscribe_book_ticker_stream(
    url: String,
    sender: mpsc::Sender<BookTickerEvent>,
    idle_timeout: Duration,
    proxy_url: Option<&str>,
) -> anyhow::Result<()> {
    subscribe_book_ticker_stream_observed(url, sender, idle_timeout, proxy_url, None).await
}

pub async fn subscribe_book_ticker_stream_observed(
    url: String,
    sender: mpsc::Sender<BookTickerEvent>,
    idle_timeout: Duration,
    proxy_url: Option<&str>,
    connected_hook: Option<&ConnectionEstablishedHook>,
) -> anyhow::Result<()> {
    let (mut socket, _) = connect_binance_websocket(&url, proxy_url)
        .await
        .context("failed to connect book ticker websocket")?;
    notify_connection_established(connected_hook);
    while let Some(message) =
        next_message_with_timeout(&mut socket, "book ticker", idle_timeout).await?
    {
        match message {
            Message::Text(text) => {
                let mut envelope = parse_book_ticker_event(&text)?;
                envelope.data.local_received_at = Utc::now();
                sender
                    .send(envelope.data)
                    .await
                    .context("failed to dispatch book ticker event")?;
            }
            Message::Ping(payload) => {
                socket
                    .send(Message::Pong(payload))
                    .await
                    .context("failed to respond book ticker pong")?;
            }
            Message::Close(frame) => {
                warn!("book ticker websocket closed: {:?}", frame);
                break;
            }
            other => debug!("ignored book ticker websocket message: {:?}", other),
        }
    }
    Ok(())
}

pub async fn subscribe_market_stream(
    url: String,
    sender: mpsc::Sender<MarketStreamMessage>,
    is_futures: bool,
    idle_timeout: Duration,
    proxy_url: Option<&str>,
) -> anyhow::Result<()> {
    subscribe_market_stream_observed(url, sender, is_futures, idle_timeout, proxy_url, None).await
}

pub async fn subscribe_market_stream_observed(
    url: String,
    sender: mpsc::Sender<MarketStreamMessage>,
    is_futures: bool,
    idle_timeout: Duration,
    proxy_url: Option<&str>,
    connected_hook: Option<&ConnectionEstablishedHook>,
) -> anyhow::Result<()> {
    let (mut socket, _) = connect_binance_websocket(&url, proxy_url)
        .await
        .context("failed to connect websocket")?;
    notify_connection_established(connected_hook);
    while let Some(message) = next_message_with_timeout(&mut socket, "market", idle_timeout).await?
    {
        match message {
            Message::Text(text) => {
                if is_futures {
                    let envelope = parse_continuous_event(&text)?;
                    sender
                        .send(MarketStreamMessage::Futures(envelope.data))
                        .await
                        .context("failed to dispatch futures event")?;
                } else {
                    let envelope = parse_spot_event(&text)?;
                    sender
                        .send(MarketStreamMessage::Spot(envelope.data))
                        .await
                        .context("failed to dispatch spot event")?;
                }
            }
            Message::Ping(payload) => {
                socket
                    .send(Message::Pong(payload))
                    .await
                    .context("failed to respond pong")?;
            }
            Message::Close(frame) => {
                warn!("websocket closed: {:?}", frame);
                break;
            }
            other => debug!("ignored websocket message: {:?}", other),
        }
    }
    Ok(())
}

pub async fn next_message_with_timeout<S>(
    socket: &mut S,
    label: &str,
    idle_timeout: Duration,
) -> anyhow::Result<Option<Message>>
where
    S: Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
{
    match tokio::time::timeout(idle_timeout, socket.next()).await {
        Ok(Some(message)) => message
            .with_context(|| format!("{label} websocket read failed"))
            .map(Some),
        Ok(None) => Ok(None),
        Err(_) => anyhow::bail!(
            "{} websocket idle for {}ms",
            label,
            idle_timeout.as_millis()
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        FUTURES_MARKET_STREAM_IDLE_TIMEOUT, SPOT_MARKET_STREAM_IDLE_TIMEOUT,
        agg_trade_evidence_from_event, build_agg_trade_stream_name, build_continuous_stream_name,
        candle_from_kline, combined_stream_url, next_message_with_timeout, parse_agg_trade_event,
        parse_book_ticker_event, parse_continuous_event, parse_liquidation_order_event,
        single_stream_url,
    };
    use std::time::Duration;
    use tokio_tungstenite::tungstenite::Message;

    #[test]
    fn builds_continuous_stream_name() {
        assert_eq!(
            build_continuous_stream_name("BTCUSDT", "PERPETUAL", "1m"),
            "btcusdt_perpetual@continuousKline_1m"
        );
    }

    #[test]
    fn builds_combined_stream_url() {
        let url = combined_stream_url(
            "wss://fstream.binance.com/market",
            &["btcusdt_perpetual@continuousKline_1m".into()],
        );
        assert_eq!(
            url,
            "wss://fstream.binance.com/market/stream?streams=btcusdt_perpetual@continuousKline_1m"
        );
    }

    #[test]
    fn builds_single_stream_url() {
        let url = single_stream_url("wss://fstream.binance.com/public", "btcusdt@bookTicker");

        assert_eq!(
            url,
            "wss://fstream.binance.com/public/ws/btcusdt@bookTicker"
        );
    }

    #[test]
    fn market_kline_idle_timeout_allows_documented_kline_cadence() {
        assert!(FUTURES_MARKET_STREAM_IDLE_TIMEOUT >= Duration::from_secs(30));
        assert!(SPOT_MARKET_STREAM_IDLE_TIMEOUT >= Duration::from_secs(30));
    }

    #[test]
    fn parses_continuous_kline_payload() {
        let raw = r#"{
          "stream":"btcusdt_perpetual@continuousKline_1m",
          "data":{
            "e":"continuous_kline",
            "E":1710000000000,
            "ps":"BTCUSDT",
            "ct":"PERPETUAL",
            "k":{"t":1710000000000,"T":1710000059999,"i":"1m","o":"100.0","c":"101.0","h":"102.0","l":"99.0","v":"10.5","x":true}
          }
        }"#;
        let envelope = parse_continuous_event(raw).expect("parse should succeed");
        assert_eq!(envelope.data.pair, "BTCUSDT");
        assert_eq!(envelope.data.contract_type, "PERPETUAL");
        let candle = candle_from_kline(&envelope.data.kline).expect("candle parse should succeed");
        assert!(candle.is_closed);
        assert_eq!(candle.close, 101.0);
    }

    #[test]
    fn parses_agg_trade_payload() {
        let raw = r#"{
          "stream":"btcusdt@aggTrade",
          "data":{"e":"aggTrade","E":1710000000000,"s":"BTCUSDT","p":"100.5","q":"2.25","m":false,"T":1710000000100,"a":42,"f":1001,"l":1004}
        }"#;
        let envelope = parse_agg_trade_event(raw).expect("agg trade parse should succeed");
        assert_eq!(envelope.data.symbol, "BTCUSDT");
        assert_eq!(envelope.data.price, "100.5");
        assert_eq!(envelope.data.aggregate_trade_id, Some(42));
        assert_eq!(envelope.data.first_trade_id, Some(1001));
        assert_eq!(envelope.data.last_trade_id, Some(1004));
        let evidence = agg_trade_evidence_from_event(&envelope.data)
            .expect("complete aggregate trade should normalize");
        assert_eq!(evidence.aggregate_trade_id, Some(42));
        assert_eq!(evidence.first_trade_id, Some(1001));
        assert_eq!(evidence.last_trade_id, Some(1004));
        assert_eq!(evidence.price, 100.5);
        assert_eq!(evidence.quantity, 2.25);
        assert!(!evidence.is_buyer_maker);
        assert_eq!(evidence.exchange_event_time_ms, 1_710_000_000_000);
        assert_eq!(evidence.trade_time_ms, 1_710_000_000_100);
        assert_eq!(build_agg_trade_stream_name("BTCUSDT"), "btcusdt@aggTrade");
    }

    #[test]
    fn parses_raw_book_ticker_payload() {
        let raw = r#"{
          "e":"bookTicker","u":400900217,"s":"BTCUSDT","E":1710000000000,
          "T":1710000000100,"b":"100.5","B":"2.25","a":"100.6","A":"1.75"
        }"#;

        let envelope = parse_book_ticker_event(raw).expect("raw book ticker should parse");

        assert_eq!(envelope.stream, "btcusdt@bookTicker");
        assert_eq!(envelope.data.symbol, "BTCUSDT");
        assert_eq!(envelope.data.bid_price, "100.5");
        assert_eq!(envelope.data.ask_price, "100.6");
    }

    #[test]
    fn parses_liquidation_order_payload() {
        let raw = r#"{
          "stream":"btcusdt@forceOrder",
          "data":{
            "e":"forceOrder",
            "E":1710000000000,
            "o":{
              "s":"BTCUSDT",
              "S":"SELL",
              "o":"LIMIT",
              "f":"IOC",
              "q":"0.50",
              "p":"64000.0",
              "ap":"63950.0",
              "X":"FILLED",
              "l":"0.50",
              "z":"0.50",
              "T":1710000000100
            }
          }
        }"#;

        let envelope = parse_liquidation_order_event(raw).expect("liquidation event should parse");

        assert_eq!(envelope.stream, "btcusdt@forceOrder");
        assert_eq!(envelope.data.symbol(), "BTCUSDT");
        assert_eq!(envelope.data.side(), "SELL");
        assert_eq!(envelope.data.avg_price_f64(), Some(63_950.0));
        assert_eq!(envelope.data.quantity_f64(), Some(0.5));
        assert_eq!(envelope.data.notional_usdt(), Some(31_975.0));
        assert!(envelope.data.is_long_liquidation());
        assert!(!envelope.data.is_short_liquidation());
    }

    #[tokio::test]
    async fn websocket_reader_returns_error_on_idle_timeout() {
        let mut stream = futures_util::stream::pending::<
            Result<Message, tokio_tungstenite::tungstenite::Error>,
        >();

        let err = next_message_with_timeout(&mut stream, "book ticker", Duration::from_millis(1))
            .await
            .expect_err("idle stream should time out");

        assert!(err.to_string().contains("book ticker websocket idle"));
    }
}
