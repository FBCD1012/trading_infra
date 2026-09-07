use std::{collections::BTreeSet, time::Duration};

use anyhow::{Context, bail, ensure};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::{sync::mpsc, time::timeout};
use tokio_tungstenite::tungstenite::Message;

use crate::{
    deribit_options_rest::{DeribitOptionTradeWire, normalize_iv_percent},
    websocket_transport::connect_websocket,
};

pub const DEFAULT_DERIBIT_WS: &str = "wss://www.deribit.com/ws/api/v2";
pub const DERIBIT_STREAM_IDLE_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, PartialEq)]
pub enum DeribitOptionStreamEvent {
    Trades(Vec<DeribitOptionTradeWire>),
    Ticker(DeribitOptionTickerWire),
    Index(DeribitIndexWire),
    Book(DeribitOptionBookWire),
}

#[derive(Debug, Clone, PartialEq)]
pub struct DeribitOptionTickerWire {
    pub exchange_time_ms: i64,
    pub received_time_ms: i64,
    pub instrument_name: String,
    pub bid_price: Option<f64>,
    pub bid_quantity: Option<f64>,
    pub ask_price: Option<f64>,
    pub ask_quantity: Option<f64>,
    pub underlying_price: Option<f64>,
    pub mark_price: Option<f64>,
    pub mark_iv: Option<f64>,
    pub open_interest: Option<f64>,
    pub volume: Option<f64>,
    pub delta: Option<f64>,
    pub gamma: Option<f64>,
    pub theta: Option<f64>,
    pub vega: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DeribitIndexWire {
    pub exchange_time_ms: i64,
    pub received_time_ms: i64,
    pub index_name: String,
    pub price: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DeribitOptionBookWire {
    pub exchange_time_ms: i64,
    pub received_time_ms: i64,
    pub instrument_name: String,
    pub change_id: u64,
    pub bids: Vec<(f64, f64)>,
    pub asks: Vec<(f64, f64)>,
}

#[derive(Deserialize)]
struct SubscriptionRoot {
    method: Option<String>,
    params: Option<SubscriptionParams>,
}

#[derive(Deserialize)]
struct SubscriptionParams {
    channel: String,
    data: Value,
}

#[derive(Deserialize)]
struct GreeksRow {
    delta: Option<f64>,
    gamma: Option<f64>,
    theta: Option<f64>,
    vega: Option<f64>,
}
#[derive(Deserialize)]
struct StatsRow {
    volume: Option<f64>,
}
#[derive(Deserialize)]
struct TickerRow {
    timestamp: i64,
    instrument_name: String,
    best_bid_price: Option<f64>,
    best_bid_amount: Option<f64>,
    best_ask_price: Option<f64>,
    best_ask_amount: Option<f64>,
    underlying_price: Option<f64>,
    mark_price: Option<f64>,
    mark_iv: Option<f64>,
    open_interest: Option<f64>,
    greeks: Option<GreeksRow>,
    stats: Option<StatsRow>,
}
#[derive(Deserialize)]
struct IndexRow {
    timestamp: i64,
    price: f64,
    index_name: String,
}
#[derive(Deserialize)]
struct BookRow {
    timestamp: i64,
    instrument_name: String,
    change_id: u64,
    bids: Vec<Vec<Value>>,
    asks: Vec<Vec<Value>>,
}

pub fn build_public_subscription(id: u64, channels: &[String]) -> anyhow::Result<String> {
    ensure!(
        !channels.is_empty(),
        "at least one Deribit channel is required"
    );
    let mut unique = BTreeSet::new();
    for channel in channels {
        ensure!(
            channel == "trades.option.BTC.100ms"
                || channel == "deribit_price_index.btc_usd"
                || channel.starts_with("ticker.BTC-") && channel.ends_with(".100ms")
                || channel.starts_with("book.BTC-") && channel.ends_with(".100ms"),
            "unsupported Deribit BTC options channel {channel}"
        );
        ensure!(
            unique.insert(channel),
            "duplicate Deribit channel {channel}"
        );
    }
    Ok(
        json!({"jsonrpc":"2.0","id":id,"method":"public/subscribe","params":{"channels":channels}})
            .to_string(),
    )
}

pub fn parse_subscription_message(
    text: &str,
    received_time_ms: i64,
) -> anyhow::Result<Option<DeribitOptionStreamEvent>> {
    ensure!(received_time_ms >= 0, "invalid Deribit receive time");
    let root: SubscriptionRoot =
        serde_json::from_str(text).context("invalid Deribit websocket JSON")?;
    if root.method.as_deref() != Some("subscription") {
        return Ok(None);
    }
    let params = root.params.context("Deribit subscription has no params")?;
    if params.channel.starts_with("ticker.") {
        let row: TickerRow = serde_json::from_value(params.data)?;
        validate_clock(row.timestamp, received_time_ms)?;
        ensure!(
            row.instrument_name.starts_with("BTC-"),
            "non-BTC Deribit ticker"
        );
        let greeks = row.greeks;
        let (delta, gamma, theta, vega) = greeks
            .map(|x| (x.delta, x.gamma, x.theta, x.vega))
            .unwrap_or((None, None, None, None));
        let out = DeribitOptionTickerWire {
            exchange_time_ms: row.timestamp,
            received_time_ms,
            instrument_name: row.instrument_name,
            bid_price: row.best_bid_price,
            bid_quantity: row.best_bid_amount,
            ask_price: row.best_ask_price,
            ask_quantity: row.best_ask_amount,
            underlying_price: row.underlying_price,
            mark_price: row.mark_price,
            mark_iv: normalize_iv_percent(row.mark_iv),
            open_interest: row.open_interest,
            volume: row.stats.and_then(|x| x.volume),
            delta,
            gamma,
            theta,
            vega,
        };
        validate_ticker(&out)?;
        return Ok(Some(DeribitOptionStreamEvent::Ticker(out)));
    }
    if params.channel == "deribit_price_index.btc_usd" {
        let row: IndexRow = serde_json::from_value(params.data)?;
        validate_clock(row.timestamp, received_time_ms)?;
        ensure!(
            row.index_name == "btc_usd" && row.price.is_finite() && row.price > 0.0,
            "invalid Deribit BTC index"
        );
        return Ok(Some(DeribitOptionStreamEvent::Index(DeribitIndexWire {
            exchange_time_ms: row.timestamp,
            received_time_ms,
            index_name: row.index_name,
            price: row.price,
        })));
    }
    if params.channel.starts_with("trades.option.BTC.") {
        let rows: Vec<Value> = serde_json::from_value(params.data)?;
        let wrapped =
            json!({"jsonrpc":"2.0","result":{"has_more":false,"trades":rows}}).to_string();
        let trades =
            crate::deribit_options_rest::parse_trade_history(&wrapped, received_time_ms)?.trades;
        return Ok(Some(DeribitOptionStreamEvent::Trades(trades)));
    }
    if params.channel.starts_with("book.") {
        let row: BookRow = serde_json::from_value(params.data)?;
        validate_clock(row.timestamp, received_time_ms)?;
        ensure!(
            row.instrument_name.starts_with("BTC-"),
            "non-BTC Deribit book"
        );
        let bids = parse_levels(row.bids)?;
        let asks = parse_levels(row.asks)?;
        return Ok(Some(DeribitOptionStreamEvent::Book(
            DeribitOptionBookWire {
                exchange_time_ms: row.timestamp,
                received_time_ms,
                instrument_name: row.instrument_name,
                change_id: row.change_id,
                bids,
                asks,
            },
        )));
    }
    bail!(
        "unsupported Deribit subscription channel {}",
        params.channel
    )
}

pub async fn subscribe_deribit_once(
    url: &str,
    proxy_url: Option<&str>,
    channels: &[String],
    idle_timeout: Duration,
    sender: mpsc::Sender<DeribitOptionStreamEvent>,
) -> anyhow::Result<()> {
    let request = build_public_subscription(1, channels)?;
    let (mut socket, _) = connect_websocket("Deribit", url, proxy_url).await?;
    socket
        .send(Message::Text(request))
        .await
        .context("failed to subscribe Deribit options channels")?;
    loop {
        let message = timeout(idle_timeout, socket.next())
            .await
            .context("Deribit options stream idle timeout")?;
        let Some(message) = message else {
            return Ok(());
        };
        match message.context("Deribit websocket receive failed")? {
            Message::Text(text) => {
                if let Some(event) =
                    parse_subscription_message(&text, chrono::Utc::now().timestamp_millis())?
                {
                    if sender.send(event).await.is_err() {
                        return Ok(());
                    }
                }
            }
            Message::Ping(payload) => socket.send(Message::Pong(payload)).await?,
            Message::Close(_) => return Ok(()),
            _ => {}
        }
    }
}

fn validate_clock(exchange: i64, received: i64) -> anyhow::Result<()> {
    ensure!(
        exchange >= 0 && exchange <= received,
        "invalid Deribit clocks"
    );
    Ok(())
}
fn validate_ticker(row: &DeribitOptionTickerWire) -> anyhow::Result<()> {
    for (name, value) in [
        ("bid", row.bid_price),
        ("bid amount", row.bid_quantity),
        ("ask", row.ask_price),
        ("ask amount", row.ask_quantity),
        ("underlying", row.underlying_price),
        ("mark", row.mark_price),
        ("mark IV", row.mark_iv),
        ("OI", row.open_interest),
        ("volume", row.volume),
    ] {
        if let Some(value) = value {
            ensure!(
                value.is_finite() && value >= 0.0,
                "invalid Deribit ticker {name}"
            );
        }
    }
    if let (Some(bid), Some(ask)) = (row.bid_price, row.ask_price) {
        ensure!(bid <= ask, "crossed Deribit ticker");
    }
    for value in [row.delta, row.gamma, row.theta, row.vega]
        .into_iter()
        .flatten()
    {
        ensure!(value.is_finite(), "invalid Deribit ticker Greek");
    }
    Ok(())
}
fn parse_levels(rows: Vec<Vec<Value>>) -> anyhow::Result<Vec<(f64, f64)>> {
    rows.into_iter()
        .map(|row| {
            ensure!(row.len() >= 3, "invalid Deribit book level");
            let price = row[1].as_f64().context("invalid Deribit book price")?;
            let amount = row[2].as_f64().context("invalid Deribit book amount")?;
            ensure!(
                price.is_finite() && price >= 0.0 && amount.is_finite() && amount >= 0.0,
                "invalid Deribit book values"
            );
            Ok((price, amount))
        })
        .collect()
}
