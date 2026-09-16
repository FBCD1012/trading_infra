use anyhow::Context;
use chrono::Utc;
use futures_util::SinkExt;
use serde::Deserialize;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;
use tracing::{debug, warn};

use std::time::Duration;

use crate::{
    binance_ws::next_message_with_timeout,
    orderbook::{DepthSnapshot, DepthUpdate, OrderBookLevel},
    websocket_transport::{
        ConnectionEstablishedHook, connect_binance_websocket, notify_connection_established,
    },
};

#[derive(Debug, Deserialize)]
struct RestDepthSnapshot {
    #[serde(rename = "lastUpdateId")]
    last_update_id: u64,
    bids: Vec<[String; 2]>,
    asks: Vec<[String; 2]>,
}

#[derive(Debug, Deserialize)]
struct DepthEnvelope {
    data: DepthEvent,
}

#[derive(Debug, Deserialize)]
struct DepthEvent {
    #[serde(rename = "E")]
    event_time: i64,
    #[serde(rename = "T")]
    transaction_time: Option<i64>,
    #[serde(rename = "U")]
    first_update_id: u64,
    #[serde(rename = "u")]
    final_update_id: u64,
    #[serde(rename = "pu")]
    previous_final_update_id: Option<u64>,
    #[serde(rename = "b")]
    bids: Vec<[String; 2]>,
    #[serde(rename = "a")]
    asks: Vec<[String; 2]>,
}

pub fn depth_stream_name(symbol: &str, speed: &str) -> String {
    let symbol = symbol.to_lowercase();
    match speed {
        "100ms" => format!("{symbol}@depth@100ms"),
        "500ms" => format!("{symbol}@depth@500ms"),
        "250ms" | "" => format!("{symbol}@depth"),
        other => {
            if other.ends_with("ms") {
                format!("{symbol}@depth@{other}")
            } else {
                format!("{symbol}@depth@100ms")
            }
        }
    }
}

pub fn parse_depth_snapshot(text: &str) -> anyhow::Result<DepthSnapshot> {
    let snapshot: RestDepthSnapshot =
        serde_json::from_str(text).context("failed to parse depth snapshot")?;
    Ok(DepthSnapshot {
        last_update_id: snapshot.last_update_id,
        bids: parse_levels(snapshot.bids)?,
        asks: parse_levels(snapshot.asks)?,
    })
}

pub fn parse_depth_stream_event(text: &str) -> anyhow::Result<DepthUpdate> {
    let envelope: DepthEnvelope =
        serde_json::from_str(text).context("failed to parse depth stream event")?;
    Ok(DepthUpdate {
        event_time: envelope.data.event_time,
        transaction_time: envelope.data.transaction_time,
        local_received_at: Utc::now(),
        first_update_id: envelope.data.first_update_id,
        final_update_id: envelope.data.final_update_id,
        previous_final_update_id: envelope.data.previous_final_update_id,
        bids: parse_levels(envelope.data.bids)?,
        asks: parse_levels(envelope.data.asks)?,
    })
}

pub async fn subscribe_depth_stream(
    url: String,
    sender: mpsc::Sender<DepthUpdate>,
    idle_timeout: Duration,
    proxy_url: Option<&str>,
) -> anyhow::Result<()> {
    subscribe_depth_stream_observed(url, sender, idle_timeout, proxy_url, None).await
}

pub async fn subscribe_depth_stream_observed(
    url: String,
    sender: mpsc::Sender<DepthUpdate>,
    idle_timeout: Duration,
    proxy_url: Option<&str>,
    connected_hook: Option<&ConnectionEstablishedHook>,
) -> anyhow::Result<()> {
    let (mut socket, _) = connect_binance_websocket(&url, proxy_url)
        .await
        .context("failed to connect depth websocket")?;
    notify_connection_established(connected_hook);
    while let Some(message) = next_message_with_timeout(&mut socket, "depth", idle_timeout).await? {
        match message {
            Message::Text(text) => {
                let mut update = parse_depth_stream_event(&text)?;
                update.local_received_at = Utc::now();
                sender
                    .send(update)
                    .await
                    .context("failed to dispatch depth update")?;
            }
            Message::Ping(payload) => {
                socket
                    .send(Message::Pong(payload))
                    .await
                    .context("failed to respond depth pong")?;
            }
            Message::Close(frame) => {
                warn!("depth websocket closed: {:?}", frame);
                break;
            }
            other => debug!("ignored depth websocket message: {:?}", other),
        }
    }
    Ok(())
}

fn parse_levels(raw: Vec<[String; 2]>) -> anyhow::Result<Vec<OrderBookLevel>> {
    raw.into_iter()
        .map(|[price, quantity]| {
            Ok(OrderBookLevel {
                price: price.parse().context("invalid depth price")?,
                quantity: quantity.parse().context("invalid depth quantity")?,
            })
        })
        .collect()
}
