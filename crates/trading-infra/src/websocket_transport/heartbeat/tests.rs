use std::sync::{Arc, Mutex};

use tokio::{io::DuplexStream, time::advance};
use tokio_tungstenite::tungstenite::protocol::Role;

use super::*;

async fn pair(
    capacity: usize,
    bytes: usize,
) -> (
    HeartbeatWebSocket,
    WebSocketStream<DuplexStream>,
    Arc<Mutex<Vec<WebSocketTransportEvent>>>,
) {
    let (client, server) = tokio::io::duplex(bytes);
    let client = WebSocketStream::from_raw_socket(client, Role::Client, None).await;
    let peer = WebSocketStream::from_raw_socket(server, Role::Server, None).await;
    let events = Arc::new(Mutex::new(Vec::new()));
    let observed = events.clone();
    let hook = ConnectionEstablishedHook::new(|| {})
        .with_transport_observer(move |e| observed.lock().unwrap().push(e.clone()));
    let socket = HeartbeatWebSocket::new(
        client,
        Duration::from_secs(600),
        HeartbeatSettings {
            message_queue_capacity: capacity,
            ..Default::default()
        },
        Some(hook),
    )
    .unwrap();
    tokio::task::yield_now().await;
    (socket, peer, events)
}

async fn tick(seconds: u64) {
    advance(Duration::from_secs(seconds)).await;
    for _ in 0..4 {
        tokio::task::yield_now().await;
    }
}

#[tokio::test(start_paused = true)]
async fn matching_pong_emits_rtt_and_controls_never_become_business_events() {
    let (mut socket, mut peer, events) = pair(8, 4096).await;
    tick(20).await;
    let Message::Ping(payload) = peer.next().await.unwrap().unwrap() else {
        panic!("expected Ping")
    };
    peer.send(Message::Pong(payload)).await.unwrap();
    tick(1).await;
    assert!(
        events
            .lock()
            .unwrap()
            .iter()
            .any(|e| matches!(e, WebSocketTransportEvent::PongReceived { ping_id: 1, .. }))
    );
    assert!(socket.messages.try_recv().is_err());
    peer.send(Message::Text("business".into())).await.unwrap();
    assert!(matches!(
        socket.next_message().await.unwrap().unwrap().message,
        Message::Text(_)
    ));
}

#[tokio::test(start_paused = true)]
async fn business_traffic_does_not_acknowledge_missing_pong() {
    let (mut socket, mut peer, events) = pair(128, 4096).await;
    tick(20).await;
    for _ in 0..10 {
        peer.send(Message::Text("business".into())).await.unwrap();
        tick(1).await;
    }
    let error = socket.next_message().await.unwrap_err();
    assert!(matches!(
        error.downcast_ref::<WebSocketTransportError>(),
        Some(WebSocketTransportError::HeartbeatTimeout)
    ));
    assert!(
        events
            .lock()
            .unwrap()
            .iter()
            .any(|e| matches!(e, WebSocketTransportEvent::HeartbeatTimeout { .. }))
    );
}

#[tokio::test(start_paused = true)]
async fn unsolicited_pong_cannot_clear_pending_heartbeat() {
    let (mut socket, mut peer, events) = pair(8, 4096).await;
    tick(20).await;
    peer.send(Message::Pong(b"wrong".to_vec())).await.unwrap();
    tick(10).await;
    assert!(matches!(
        socket
            .next_message()
            .await
            .unwrap_err()
            .downcast_ref::<WebSocketTransportError>(),
        Some(WebSocketTransportError::HeartbeatTimeout)
    ));
    assert!(
        events
            .lock()
            .unwrap()
            .iter()
            .any(|e| matches!(e, WebSocketTransportEvent::UnmatchedPong))
    );
}

#[tokio::test(start_paused = true)]
async fn server_ping_is_answered_without_downstream_polling() {
    let (_socket, mut peer, events) = pair(8, 4096).await;
    peer.send(Message::Ping(b"server".to_vec())).await.unwrap();
    let message = peer.next().await.unwrap().unwrap();
    assert_eq!(message, Message::Pong(b"server".to_vec()));
    assert!(
        events
            .lock()
            .unwrap()
            .iter()
            .any(|e| matches!(e, WebSocketTransportEvent::ServerPingAnswered))
    );
}

#[tokio::test(start_paused = true)]
async fn queue_overflow_invalidates_generation_and_unblocks_business_dispatch() {
    let (mut socket, mut peer, events) = pair(2, 4096).await;
    let (sender, _receiver) = mpsc::channel(1);
    sender.send(1).await.unwrap();
    for _ in 0..3 {
        peer.send(Message::Text("business".into())).await.unwrap();
    }
    let error = socket.dispatch(&sender, 2).await.unwrap_err();
    assert!(matches!(
        error.downcast_ref::<WebSocketTransportError>(),
        Some(WebSocketTransportError::ReceiveQueueOverflow { capacity: 2 })
    ));
    assert!(events.lock().unwrap().iter().any(|e| matches!(
        e,
        WebSocketTransportEvent::ReceiveQueueOverflow { capacity: 2 }
    )));
}

#[tokio::test(start_paused = true)]
async fn control_write_cannot_block_owner_forever() {
    let (mut socket, _peer, events) = pair(8, 1).await;
    tick(20).await;
    tick(3).await;
    assert!(matches!(
        socket
            .next_message()
            .await
            .unwrap_err()
            .downcast_ref::<WebSocketTransportError>(),
        Some(WebSocketTransportError::WriteTimeout)
    ));
    assert!(
        events
            .lock()
            .unwrap()
            .iter()
            .any(|e| matches!(e, WebSocketTransportEvent::WriteTimeout))
    );
}

#[tokio::test(start_paused = true)]
async fn dropping_transport_stops_its_socket_owner() {
    let (socket, mut peer, _) = pair(8, 4096).await;
    drop(socket);
    let message = peer.next().await;
    assert!(!matches!(message, Some(Ok(Message::Ping(_)))));
}

#[tokio::test(start_paused = true)]
async fn socket_received_time_survives_business_queue_wait() {
    let (mut socket, mut peer, _) = pair(8, 4096).await;
    let before = Utc::now();
    peer.send(Message::Text("business".into())).await.unwrap();
    for _ in 0..4 {
        tokio::task::yield_now().await;
    }
    let queued_at = socket.messages.try_recv().unwrap();
    assert!(queued_at.received_at >= before);
    assert_eq!(queued_at.message, Message::Text("business".into()));
}

#[test]
fn invalid_settings_fail_closed() {
    for settings in [
        HeartbeatSettings {
            interval: Duration::ZERO,
            ..Default::default()
        },
        HeartbeatSettings {
            pong_timeout: Duration::from_secs(20),
            ..Default::default()
        },
        HeartbeatSettings {
            write_timeout: Duration::from_secs(11),
            ..Default::default()
        },
        HeartbeatSettings {
            message_queue_capacity: 0,
            ..Default::default()
        },
        HeartbeatSettings {
            message_queue_capacity: 65537,
            ..Default::default()
        },
    ] {
        assert!(settings.validate(Duration::from_secs(600)).is_err());
    }
}

#[tokio::test(start_paused = true)]
async fn heartbeat_keeps_running_during_business_backpressure() {
    let (mut socket, mut peer, events) = pair(8, 4096).await;
    let (sender, mut receiver) = mpsc::channel(1);
    sender.send(1).await.unwrap();
    let waiting = tokio::spawn(async move { socket.dispatch(&sender, 2).await });
    for _ in 0..2 {
        tick(20).await;
        let Message::Ping(payload) = peer.next().await.unwrap().unwrap() else {
            panic!("expected autonomous Ping")
        };
        peer.send(Message::Pong(payload)).await.unwrap();
        for _ in 0..4 {
            tokio::task::yield_now().await;
        }
        assert!(
            !waiting.is_finished(),
            "business sender should still be waiting"
        );
    }
    assert_eq!(
        events
            .lock()
            .unwrap()
            .iter()
            .filter(|e| matches!(e, WebSocketTransportEvent::PongReceived { .. }))
            .count(),
        2
    );
    assert_eq!(receiver.recv().await, Some(1));
    waiting.await.unwrap().unwrap();
    assert_eq!(receiver.recv().await, Some(2));
}

#[tokio::test(start_paused = true)]
async fn continuous_messages_cannot_starve_heartbeat_deadline() {
    let (mut socket, mut peer, events) = pair(4096, 8192).await;
    for second in 0..30 {
        for _ in 0..32 {
            peer.send(Message::Text("traffic".into())).await.unwrap();
        }
        tick(1).await;
        if second == 19 {
            assert!(
                events
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|e| matches!(e, WebSocketTransportEvent::PingSent { .. }))
            );
        }
    }
    assert!(matches!(
        socket
            .next_message()
            .await
            .unwrap_err()
            .downcast_ref::<WebSocketTransportError>(),
        Some(WebSocketTransportError::HeartbeatTimeout)
    ));
}

#[tokio::test(start_paused = true)]
async fn idle_timeout_remains_independent_of_heartbeat_schedule() {
    let (client, _peer) = tokio::io::duplex(4096);
    let raw = WebSocketStream::from_raw_socket(client, Role::Client, None).await;
    let mut socket = HeartbeatWebSocket::new(
        raw,
        Duration::from_secs(1),
        HeartbeatSettings::default(),
        None,
    )
    .unwrap();
    tokio::task::yield_now().await;
    tick(1).await;
    assert!(matches!(
        socket
            .next_message()
            .await
            .unwrap_err()
            .downcast_ref::<WebSocketTransportError>(),
        Some(WebSocketTransportError::IdleTimeout)
    ));
}

#[tokio::test(start_paused = true)]
async fn raw_websocket_error_is_preserved_in_error_chain() {
    let (mut socket, peer, _) = pair(8, 4096).await;
    drop(peer);
    let error = socket.next_message().await.unwrap_err();
    assert!(error.chain().any(|e| {
        e.downcast_ref::<tokio_tungstenite::tungstenite::Error>()
            .is_some()
    }));
}

#[tokio::test(start_paused = true)]
async fn normal_close_drains_already_received_business_frames() {
    let (mut socket, mut peer, _) = pair(8, 4096).await;
    peer.send(Message::Text("tail".into())).await.unwrap();
    peer.send(Message::Close(None)).await.unwrap();
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
    let received = socket
        .next_message()
        .await
        .unwrap()
        .expect("normal completion must drain its queued tail");
    assert_eq!(received.message, Message::Text("tail".into()));
    let (sender, mut receiver) = mpsc::channel(1);
    socket.dispatch(&sender, received.message).await.unwrap();
    assert_eq!(receiver.recv().await, Some(Message::Text("tail".into())));
    assert!(socket.next_message().await.unwrap().is_none());
}

#[tokio::test(start_paused = true)]
async fn normal_close_preserves_dispatch_under_business_backpressure() {
    let (mut socket, mut peer, _) = pair(8, 4096).await;
    let (sender, mut receiver) = mpsc::channel(1);
    sender.send(1).await.unwrap();
    let waiting = tokio::spawn(async move { socket.dispatch(&sender, 2).await });
    peer.send(Message::Close(None)).await.unwrap();
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
    assert!(
        !waiting.is_finished(),
        "normal Close must preserve the pending business event"
    );
    assert_eq!(receiver.recv().await, Some(1));
    waiting.await.unwrap().unwrap();
    assert_eq!(receiver.recv().await, Some(2));
}
