use std::time::Duration;

use futures_util::StreamExt;
use tokio::{net::TcpListener, sync::mpsc, time::timeout};
use tokio_tungstenite::{accept_async, tungstenite::Message};
use trading_infra::binance_ws::subscribe_liquidation_order_stream;

#[tokio::test]
async fn all_five_binance_subscribers_use_public_heartbeat_owner() {
    use trading_infra::{
        binance_depth::subscribe_depth_stream,
        binance_ws::{
            subscribe_agg_trade_stream, subscribe_book_ticker_stream, subscribe_market_stream,
        },
    };
    let mut peers = Vec::new();
    let mut clients = Vec::new();
    for feed in 0..5 {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/stream", listener.local_addr().unwrap());
        let client = tokio::spawn(async move {
            let idle = Duration::from_secs(600);
            match feed {
                0 => {
                    let (sender, receiver) = mpsc::channel(1);
                    let result = subscribe_market_stream(url, sender, true, idle, None).await;
                    drop(receiver);
                    result
                }
                1 => {
                    let (sender, receiver) = mpsc::channel(1);
                    let result = subscribe_depth_stream(url, sender, idle, None).await;
                    drop(receiver);
                    result
                }
                2 => {
                    let (sender, receiver) = mpsc::channel(1);
                    let result = subscribe_agg_trade_stream(url, sender, idle, None).await;
                    drop(receiver);
                    result
                }
                3 => {
                    let (sender, receiver) = mpsc::channel(1);
                    let result = subscribe_book_ticker_stream(url, sender, idle, None).await;
                    drop(receiver);
                    result
                }
                _ => {
                    let (sender, receiver) = mpsc::channel(1);
                    let result = subscribe_liquidation_order_stream(url, sender, idle, None).await;
                    drop(receiver);
                    result
                }
            }
        });
        let (stream, _) = listener.accept().await.unwrap();
        peers.push(accept_async(stream).await.unwrap());
        clients.push(client);
    }
    let mut received = Vec::new();
    for peer in &mut peers {
        received.push(timeout(Duration::from_secs(25), peer.next()).await);
    }
    for client in &clients {
        client.abort();
    }
    for client in clients {
        let _ = client.await;
    }
    for (feed, result) in received.iter().enumerate() {
        assert!(
            matches!(result, Ok(Some(Ok(Message::Ping(_))))),
            "feed {feed} did not use active public transport: {result:?}"
        );
    }
}

#[tokio::test]
async fn liquidation_transport_sends_ping_before_proxy_idle_cutoff() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (sender, _receiver) = mpsc::channel(1);
    let client = tokio::spawn(subscribe_liquidation_order_stream(
        format!("ws://{address}/stream?streams=btcusdt@forceOrder"),
        sender,
        Duration::from_secs(600),
        None,
    ));
    let (stream, _) = listener.accept().await.unwrap();
    let mut peer = accept_async(stream).await.unwrap();
    let first = timeout(Duration::from_secs(25), peer.next()).await;
    client.abort();
    let _ = client.await;
    assert!(
        matches!(first, Ok(Some(Ok(Message::Ping(_))))),
        "quiet liquidation socket must actively send a Ping before the observed 60s cutoff; got {first:?}"
    );
}
