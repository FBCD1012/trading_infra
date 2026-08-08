use std::time::Duration;

use anyhow::Context;
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::{sync::mpsc, time::Instant};
use tokio_tungstenite::tungstenite::Message;
use tracing::debug;

use crate::exchange::binance_transport::connect_websocket;

pub const MARKET_WEBSOCKET_URL: &str = "wss://ws-subscriptions-clob.polymarket.com/ws/market";
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq)]
pub struct ProbabilityLevel {
    pub price: f64,
    pub size: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BookEvent {
    pub asset_id: String,
    pub market: String,
    pub bids: Vec<ProbabilityLevel>,
    pub asks: Vec<ProbabilityLevel>,
    pub timestamp_ms: i64,
    pub hash: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PriceLevelChange {
    pub asset_id: String,
    pub price: f64,
    pub size: f64,
    pub side: String,
    pub hash: String,
    pub best_bid: Option<f64>,
    pub best_ask: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PriceChangeEvent {
    pub market: String,
    pub timestamp_ms: i64,
    pub changes: Vec<PriceLevelChange>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BestBidAskEvent {
    pub asset_id: String,
    pub market: String,
    pub best_bid: f64,
    pub best_ask: f64,
    pub spread: f64,
    pub timestamp_ms: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LastTradeEvent {
    pub asset_id: String,
    pub market: String,
    pub price: f64,
    pub side: String,
    pub size: f64,
    pub fee_rate_bps: f64,
    pub timestamp_ms: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum MarketEvent {
    Book(BookEvent),
    PriceChange(PriceChangeEvent),
    BestBidAsk(BestBidAskEvent),
    LastTrade(LastTradeEvent),
}

#[derive(Debug, Serialize)]
struct MarketSubscription<'a> {
    assets_ids: &'a [String],
    #[serde(rename = "type")]
    channel_type: &'static str,
    custom_feature_enabled: bool,
}

#[derive(Debug, Deserialize)]
struct RawLevel {
    price: String,
    size: String,
}

#[derive(Debug, Deserialize)]
struct RawBookEvent {
    asset_id: String,
    market: String,
    bids: Vec<RawLevel>,
    asks: Vec<RawLevel>,
    timestamp: String,
    #[serde(default)]
    hash: String,
}

#[derive(Debug, Deserialize)]
struct RawPriceLevelChange {
    asset_id: String,
    price: String,
    size: String,
    side: String,
    #[serde(default)]
    hash: String,
    best_bid: Option<String>,
    best_ask: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RawPriceChangeEvent {
    market: String,
    timestamp: String,
    price_changes: Vec<RawPriceLevelChange>,
}

#[derive(Debug, Deserialize)]
struct RawBestBidAskEvent {
    asset_id: String,
    market: String,
    best_bid: String,
    best_ask: String,
    spread: String,
    timestamp: String,
}

#[derive(Debug, Deserialize)]
struct RawLastTradeEvent {
    asset_id: String,
    market: String,
    price: String,
    side: String,
    size: String,
    fee_rate_bps: String,
    timestamp: String,
}

pub fn build_subscription_message(asset_ids: &[String]) -> String {
    serde_json::to_string(&MarketSubscription {
        assets_ids: asset_ids,
        channel_type: "market",
        custom_feature_enabled: true,
    })
    .expect("market subscription is serializable")
}

pub fn parse_market_messages(text: &str) -> anyhow::Result<Vec<MarketEvent>> {
    let value: Value = serde_json::from_str(text).context("invalid Polymarket JSON")?;
    let values = match value {
        Value::Array(values) => values,
        Value::Object(_) => vec![value],
        _ => anyhow::bail!("invalid Polymarket market message envelope"),
    };

    values
        .into_iter()
        .filter_map(|value| {
            let event_type = value
                .get("event_type")
                .and_then(Value::as_str)
                .unwrap_or_default();
            match event_type {
                "book" => Some(parse_book(value).map(MarketEvent::Book)),
                "price_change" => Some(parse_price_change(value).map(MarketEvent::PriceChange)),
                "best_bid_ask" => Some(parse_best_bid_ask(value).map(MarketEvent::BestBidAsk)),
                "last_trade_price" => Some(parse_last_trade(value).map(MarketEvent::LastTrade)),
                _ => None,
            }
        })
        .collect()
}

pub async fn run_market_session(
    websocket_url: &str,
    asset_ids: &[String],
    sender: mpsc::Sender<MarketEvent>,
    idle_timeout: Duration,
    proxy_url: Option<&str>,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        !asset_ids.is_empty(),
        "Polymarket asset_ids cannot be empty"
    );
    let (mut socket, _) = connect_websocket("Polymarket", websocket_url, proxy_url)
        .await
        .context("failed to connect Polymarket market websocket")?;
    socket
        .send(Message::Text(build_subscription_message(asset_ids)))
        .await
        .context("failed to subscribe Polymarket market channel")?;

    let mut heartbeat = tokio::time::interval(HEARTBEAT_INTERVAL);
    heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    heartbeat.tick().await;
    let idle = tokio::time::sleep(idle_timeout);
    tokio::pin!(idle);

    loop {
        tokio::select! {
            _ = heartbeat.tick() => {
                socket
                    .send(Message::Text("PING".into()))
                    .await
                    .context("failed to send Polymarket heartbeat")?;
            }
            _ = &mut idle => {
                anyhow::bail!("Polymarket market websocket idle for {}ms", idle_timeout.as_millis());
            }
            message = socket.next() => {
                idle.as_mut().reset(Instant::now() + idle_timeout);
                let Some(message) = message else {
                    anyhow::bail!("Polymarket market websocket closed");
                };
                match message.context("Polymarket market websocket read failed")? {
                    Message::Text(text) if text == "PONG" => {}
                    Message::Text(text) => {
                        for event in parse_market_messages(&text)? {
                            sender.send(event).await.context("failed to dispatch Polymarket event")?;
                        }
                    }
                    Message::Ping(payload) => {
                        socket.send(Message::Pong(payload)).await.context("failed to send Polymarket pong")?;
                    }
                    Message::Close(frame) => anyhow::bail!("Polymarket market websocket closed: {frame:?}"),
                    other => debug!("ignored Polymarket websocket message: {other:?}"),
                }
            }
        }
    }
}

fn parse_book(value: Value) -> anyhow::Result<BookEvent> {
    let raw: RawBookEvent = serde_json::from_value(value).context("invalid Polymarket book")?;
    Ok(BookEvent {
        asset_id: raw.asset_id,
        market: raw.market,
        bids: parse_levels(raw.bids)?,
        asks: parse_levels(raw.asks)?,
        timestamp_ms: parse_timestamp(&raw.timestamp)?,
        hash: raw.hash,
    })
}

fn parse_price_change(value: Value) -> anyhow::Result<PriceChangeEvent> {
    let raw: RawPriceChangeEvent =
        serde_json::from_value(value).context("invalid Polymarket price change")?;
    let changes = raw
        .price_changes
        .into_iter()
        .map(|change| {
            Ok(PriceLevelChange {
                asset_id: change.asset_id,
                price: parse_probability(&change.price)?,
                size: parse_non_negative(&change.size, "level size")?,
                side: change.side,
                hash: change.hash,
                best_bid: change
                    .best_bid
                    .as_deref()
                    .map(parse_probability)
                    .transpose()?,
                best_ask: change
                    .best_ask
                    .as_deref()
                    .map(parse_probability)
                    .transpose()?,
            })
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    Ok(PriceChangeEvent {
        market: raw.market,
        timestamp_ms: parse_timestamp(&raw.timestamp)?,
        changes,
    })
}

fn parse_best_bid_ask(value: Value) -> anyhow::Result<BestBidAskEvent> {
    let raw: RawBestBidAskEvent =
        serde_json::from_value(value).context("invalid Polymarket best bid/ask")?;
    Ok(BestBidAskEvent {
        asset_id: raw.asset_id,
        market: raw.market,
        best_bid: parse_probability(&raw.best_bid)?,
        best_ask: parse_probability(&raw.best_ask)?,
        spread: parse_non_negative(&raw.spread, "spread")?,
        timestamp_ms: parse_timestamp(&raw.timestamp)?,
    })
}

fn parse_last_trade(value: Value) -> anyhow::Result<LastTradeEvent> {
    let raw: RawLastTradeEvent =
        serde_json::from_value(value).context("invalid Polymarket last trade")?;
    Ok(LastTradeEvent {
        asset_id: raw.asset_id,
        market: raw.market,
        price: parse_probability(&raw.price)?,
        side: raw.side,
        size: parse_non_negative(&raw.size, "trade size")?,
        fee_rate_bps: parse_non_negative(&raw.fee_rate_bps, "fee rate")?,
        timestamp_ms: parse_timestamp(&raw.timestamp)?,
    })
}

fn parse_levels(levels: Vec<RawLevel>) -> anyhow::Result<Vec<ProbabilityLevel>> {
    levels
        .into_iter()
        .map(|level| {
            Ok(ProbabilityLevel {
                price: parse_probability(&level.price)?,
                size: parse_non_negative(&level.size, "level size")?,
            })
        })
        .collect()
}

fn parse_probability(value: &str) -> anyhow::Result<f64> {
    let parsed = value
        .parse::<f64>()
        .with_context(|| format!("invalid probability {value}"))?;
    anyhow::ensure!(
        parsed.is_finite() && (0.0..=1.0).contains(&parsed),
        "probability outside [0, 1]: {value}"
    );
    Ok(parsed)
}

fn parse_non_negative(value: &str, label: &str) -> anyhow::Result<f64> {
    let parsed = value
        .parse::<f64>()
        .with_context(|| format!("invalid {label}: {value}"))?;
    anyhow::ensure!(
        parsed.is_finite() && parsed >= 0.0,
        "invalid {label}: {value}"
    );
    Ok(parsed)
}

fn parse_timestamp(value: &str) -> anyhow::Result<i64> {
    value
        .parse::<i64>()
        .with_context(|| format!("invalid Polymarket timestamp: {value}"))
}

#[cfg(test)]
mod tests {
    use super::{MarketEvent, build_subscription_message, parse_market_messages};

    #[test]
    fn builds_public_market_subscription() {
        let message = build_subscription_message(&["yes-token".into(), "no-token".into()]);
        let value: serde_json::Value = serde_json::from_str(&message).expect("valid JSON");
        assert_eq!(value["type"], "market");
        assert_eq!(value["custom_feature_enabled"], true);
        assert_eq!(value["assets_ids"][0], "yes-token");
        assert_eq!(value["assets_ids"][1], "no-token");
    }

    #[test]
    fn parses_initial_book_array_and_decimal_probabilities() {
        let events = parse_market_messages(
            r#"[{
                "event_type":"book",
                "asset_id":"yes-token",
                "market":"condition-1",
                "bids":[{"price":".48","size":"30"},{"price":".49","size":"20"}],
                "asks":[{"price":".52","size":"25"},{"price":".53","size":"60"}],
                "timestamp":"1757908892000",
                "hash":"book-hash"
            }]"#,
        )
        .expect("book should parse");

        let MarketEvent::Book(book) = &events[0] else {
            panic!("expected book")
        };
        assert_eq!(book.asset_id, "yes-token");
        assert_eq!(book.bids[1].price, 0.49);
        assert_eq!(book.asks[0].size, 25.0);
        assert_eq!(book.timestamp_ms, 1_757_908_892_000);
    }

    #[test]
    fn parses_level_removal_and_best_prices() {
        let events = parse_market_messages(
            r#"{
                "event_type":"price_change",
                "market":"condition-1",
                "timestamp":"1757908892351",
                "price_changes":[{
                    "asset_id":"yes-token",
                    "price":"0.50",
                    "size":"0",
                    "side":"BUY",
                    "hash":"change-hash",
                    "best_bid":"0.49",
                    "best_ask":"0.52"
                }]
            }"#,
        )
        .expect("change should parse");

        let MarketEvent::PriceChange(change) = &events[0] else {
            panic!("expected price change")
        };
        assert_eq!(change.changes[0].size, 0.0);
        assert_eq!(change.changes[0].best_bid, Some(0.49));
        assert_eq!(change.changes[0].best_ask, Some(0.52));
    }

    #[test]
    fn parses_best_quote_and_trade() {
        let quote = parse_market_messages(
            r#"{
                "event_type":"best_bid_ask",
                "market":"condition-1",
                "asset_id":"yes-token",
                "best_bid":"0.73",
                "best_ask":"0.77",
                "spread":"0.04",
                "timestamp":"1766789469958"
            }"#,
        )
        .expect("quote should parse");
        let MarketEvent::BestBidAsk(quote) = &quote[0] else {
            panic!("expected quote")
        };
        assert_eq!(quote.best_bid, 0.73);
        assert_eq!(quote.best_ask, 0.77);

        let trade = parse_market_messages(
            r#"{
                "event_type":"last_trade_price",
                "asset_id":"yes-token",
                "market":"condition-1",
                "price":"0.456",
                "side":"BUY",
                "size":"219.217767",
                "fee_rate_bps":"0",
                "timestamp":"1750428146322"
            }"#,
        )
        .expect("trade should parse");
        let MarketEvent::LastTrade(trade) = &trade[0] else {
            panic!("expected trade")
        };
        assert_eq!(trade.price, 0.456);
        assert_eq!(trade.size, 219.217767);
    }

    #[test]
    fn rejects_prices_outside_probability_range() {
        let error = parse_market_messages(
            r#"{
                "event_type":"best_bid_ask",
                "market":"condition-1",
                "asset_id":"yes-token",
                "best_bid":"1.20",
                "best_ask":"0.77",
                "spread":"0.04",
                "timestamp":"1766789469958"
            }"#,
        )
        .expect_err("invalid probability must fail");
        assert!(error.to_string().contains("probability"));
    }
}
