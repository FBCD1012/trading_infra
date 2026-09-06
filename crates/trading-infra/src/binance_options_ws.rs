use std::time::Duration;

use anyhow::{Context, bail, ensure};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::Value;
use tokio::{sync::mpsc, time::timeout};
use tokio_tungstenite::tungstenite::Message;

use crate::websocket_transport::connect_binance_websocket;

pub const DEFAULT_BINANCE_OPTIONS_WS: &str = "wss://fstream.binance.com";
pub const OPTIONS_STREAM_IDLE_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptionStreamTermination {
    Closed,
    ReceiverClosed,
}

#[derive(Debug, Clone, PartialEq)]
pub enum OptionStreamEvent {
    Trade(OptionTradeWire),
    Ticker(OptionTickerWire),
}

#[derive(Debug, Clone, PartialEq)]
pub struct OptionTradeWire {
    pub event_time_ms: i64,
    pub trade_time_ms: i64,
    pub symbol: String,
    pub trade_id: u64,
    pub price: f64,
    pub quantity: f64,
    pub buy_order_id: Option<u64>,
    pub sell_order_id: Option<u64>,
    pub trade_type: Option<String>,
    pub direction: Option<String>,
    pub buyer_is_maker: Option<bool>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OptionTickerWire {
    pub event_time_ms: i64,
    pub symbol: String,
    pub last_price: Option<f64>,
    pub last_quantity: Option<f64>,
    pub bid_price: Option<f64>,
    pub ask_price: Option<f64>,
    pub volume: Option<f64>,
    pub quote_amount: Option<f64>,
    pub trade_count: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct TradePayload {
    #[serde(rename = "E")]
    event_time: i64,
    #[serde(rename = "T")]
    trade_time: i64,
    #[serde(rename = "s")]
    symbol: String,
    #[serde(rename = "t")]
    trade_id: u64,
    #[serde(rename = "p")]
    price: String,
    #[serde(rename = "q")]
    quantity: String,
    #[serde(rename = "b", default)]
    buy_order_id: Option<u64>,
    #[serde(rename = "a", default)]
    sell_order_id: Option<u64>,
    #[serde(rename = "S", default)]
    direction: Option<String>,
    #[serde(rename = "X", default)]
    trade_type: Option<String>,
    #[serde(rename = "m", default)]
    buyer_is_maker: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct TickerPayload {
    #[serde(rename = "E")]
    event_time: i64,
    #[serde(rename = "s")]
    symbol: String,
    #[serde(rename = "c", default)]
    last_price: Option<String>,
    #[serde(rename = "Q", default)]
    last_quantity: Option<String>,
    #[serde(rename = "b", default)]
    bid_price: Option<String>,
    #[serde(rename = "a", default)]
    ask_price: Option<String>,
    #[serde(rename = "v", default)]
    volume: Option<String>,
    #[serde(rename = "A", default)]
    quote_amount: Option<String>,
    #[serde(rename = "n", default)]
    trade_count: Option<u64>,
}

pub fn build_options_combined_url(base: &str, streams: &[&str]) -> anyhow::Result<String> {
    ensure!(
        !streams.is_empty(),
        "at least one options stream is required"
    );
    let normalized = streams
        .iter()
        .map(|stream| {
            ensure!(
                stream.to_ascii_uppercase().starts_with("BTCUSDT@")
                    || stream.to_ascii_uppercase().starts_with("BTC-"),
                "only BTC options streams are supported"
            );
            Ok(normalize_stream_name(stream))
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    Ok(format!(
        "{}/public/stream?streams={}",
        base.trim_end_matches('/'),
        normalized.join("/")
    ))
}

pub fn build_options_raw_url(base: &str, stream: &str) -> anyhow::Result<String> {
    ensure!(
        stream.to_ascii_uppercase().starts_with("BTCUSDT@")
            || stream.to_ascii_uppercase().starts_with("BTC-"),
        "only BTC options streams are supported"
    );
    Ok(format!(
        "{}/public/ws/{}",
        base.trim_end_matches('/'),
        normalize_stream_name(stream)
    ))
}

pub fn parse_options_stream_message(text: &str) -> anyhow::Result<OptionStreamEvent> {
    let root: Value = serde_json::from_str(text).context("invalid Binance options stream JSON")?;
    let payload = root.get("data").unwrap_or(&root);
    let event_type = payload
        .get("e")
        .and_then(Value::as_str)
        .context("options stream payload has no event type")?;
    match event_type {
        "trade" => parse_trade(payload.clone()),
        "24hrTicker" | "ticker" => parse_ticker(payload.clone()),
        other => bail!("unsupported Binance options stream event: {other}"),
    }
}

/// Runs one connection generation. A close frame or idle timeout returns to the
/// caller so the collector can apply its bounded reconnect policy explicitly.
pub async fn subscribe_options_stream_once(
    url: &str,
    proxy_url: Option<&str>,
    idle_timeout: Duration,
    sender: mpsc::Sender<OptionStreamEvent>,
) -> anyhow::Result<OptionStreamTermination> {
    let (mut socket, _) = connect_binance_websocket(url, proxy_url)
        .await
        .context("failed to connect Binance options stream")?;
    loop {
        let message = timeout(idle_timeout, socket.next())
            .await
            .context("Binance options stream idle timeout")?;
        let Some(message) = message else {
            return Ok(OptionStreamTermination::Closed);
        };
        match message.context("Binance options websocket receive failed")? {
            Message::Text(text) => {
                let event = parse_options_stream_message(&text)?;
                if sender.send(event).await.is_err() {
                    return Ok(OptionStreamTermination::ReceiverClosed);
                }
            }
            Message::Ping(payload) => socket
                .send(Message::Pong(payload))
                .await
                .context("failed to answer Binance options ping")?,
            Message::Close(_) => return Ok(OptionStreamTermination::Closed),
            _ => {}
        }
    }
}

fn parse_trade(value: Value) -> anyhow::Result<OptionStreamEvent> {
    let row: TradePayload = serde_json::from_value(value)?;
    ensure!(row.symbol.starts_with("BTC-"), "non-BTC option payload");
    let price = row
        .price
        .parse::<f64>()
        .context("invalid option trade price")?;
    let quantity = row
        .quantity
        .parse::<f64>()
        .context("invalid option trade quantity")?;
    ensure!(
        price.is_finite() && price > 0.0,
        "invalid option trade price"
    );
    ensure!(quantity.is_finite(), "invalid option trade quantity");
    Ok(OptionStreamEvent::Trade(OptionTradeWire {
        event_time_ms: row.event_time,
        trade_time_ms: row.trade_time,
        symbol: row.symbol,
        trade_id: row.trade_id,
        price,
        quantity,
        buy_order_id: row.buy_order_id,
        sell_order_id: row.sell_order_id,
        trade_type: row.trade_type,
        direction: row.direction,
        buyer_is_maker: row.buyer_is_maker,
    }))
}

fn normalize_stream_name(stream: &str) -> String {
    let Some((symbol, channel)) = stream.split_once('@') else {
        return stream.to_string();
    };
    format!("{}@{}", symbol.to_ascii_lowercase(), channel)
}

fn parse_ticker(value: Value) -> anyhow::Result<OptionStreamEvent> {
    let row: TickerPayload = serde_json::from_value(value)?;
    ensure!(row.symbol.starts_with("BTC-"), "non-BTC option payload");
    Ok(OptionStreamEvent::Ticker(OptionTickerWire {
        event_time_ms: row.event_time,
        symbol: row.symbol,
        last_price: positive(row.last_price),
        last_quantity: positive(row.last_quantity),
        bid_price: positive(row.bid_price),
        ask_price: positive(row.ask_price),
        volume: non_negative(row.volume),
        quote_amount: non_negative(row.quote_amount),
        trade_count: row.trade_count,
    }))
}

fn finite(value: Option<String>) -> Option<f64> {
    value
        .and_then(|raw| raw.parse::<f64>().ok())
        .filter(|value| value.is_finite())
}

fn positive(value: Option<String>) -> Option<f64> {
    finite(value).filter(|value| *value > 0.0)
}

fn non_negative(value: Option<String>) -> Option<f64> {
    finite(value).filter(|value| *value >= 0.0)
}
