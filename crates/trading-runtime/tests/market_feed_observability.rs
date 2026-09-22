use std::{fs, time::Duration};

use anyhow::anyhow;
use trading_infra::observability::{
    OBSERVABILITY_EVENT_SCHEMA_V1, ObservabilitySettings, ProcessIdentity, init_observability,
    read_events,
};
use trading_runtime::liquidity_feed_observability::{FeedObserver, MarketFeed};

#[test]
fn feed_fault_recovery_chain_is_persisted_with_safe_correlation_tags() {
    let directory = std::env::temp_dir().join(format!(
        "market-feed-observability-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    fs::create_dir_all(&directory).unwrap();
    let settings = ObservabilitySettings {
        directory: directory.clone(),
        terminal_enabled: false,
        minimum_free_bytes: 0,
        duplicate_error_window: Duration::from_secs(60),
        ..ObservabilitySettings::default()
    };
    let identity = ProcessIdentity::with_ids("liquidity-test", "session-test", "run-test");
    let guard = init_observability(settings, identity.clone()).unwrap();
    let observer = FeedObserver::new(
        identity,
        MarketFeed::Depth,
        "BTCUSDT",
        "wss://fstream.binance.com/ws/btcusdt@depth?token=endpoint-secret",
    );

    observer.connected();
    let hook = observer.connection_established_hook();
    hook.observe_transport(
        &trading_infra::websocket_transport::WebSocketTransportEvent::PingSent { ping_id: 7 },
    );
    hook.observe_transport(
        &trading_infra::websocket_transport::WebSocketTransportEvent::PongReceived {
            ping_id: 7,
            rtt_us: 1234,
        },
    );
    for attempt in 1_u64..=5 {
        let error = anyhow!(
            "websocket timed out at wss://fstream.binance.com/ws?token=error-secret attempt={attempt}"
        );
        observer.disconnected(&error);
        observer.reconnect_scheduled(attempt * 1_000, &error);
    }
    observer.connected();
    observer.stopped();
    drop(observer);
    drop(guard);

    let events = read_events(&directory).unwrap();
    let feed_events = events
        .iter()
        .filter(|event| event.module == "market-feed-depth")
        .collect::<Vec<_>>();
    let codes = feed_events
        .iter()
        .map(|event| event.event_code.as_str())
        .collect::<Vec<_>>();

    assert!(contains_ordered(
        &codes,
        &[
            "module.registered",
            "module.started",
            "feed.connected",
            "feed.degraded",
            "feed.unavailable",
            "feed.recovered",
            "feed.stopped",
        ]
    ));
    assert!(feed_events.iter().all(|event| {
        event.schema == OBSERVABILITY_EVENT_SCHEMA_V1
            && event.service == "liquidity-test"
            && event.session_id == "session-test"
            && event.run_id == "run-test"
            && event.symbol.as_deref() == Some("BTCUSDT")
    }));
    for (event_code, expected_state) in [
        ("feed.connected", "HEALTHY"),
        ("feed.degraded", "DEGRADED"),
        ("feed.unavailable", "UNAVAILABLE"),
        ("feed.recovered", "HEALTHY"),
        ("feed.stopped", "STOPPED"),
    ] {
        let event = feed_events
            .iter()
            .find(|event| event.event_code == event_code)
            .unwrap();
        assert_eq!(event.fields["health_state"], expected_state);
    }

    let unavailable = feed_events
        .iter()
        .find(|event| event.event_code == "feed.unavailable")
        .unwrap();
    assert_eq!(unavailable.fields["source"], "binance-public-ws");
    assert_eq!(unavailable.fields["feed"], "depth");
    assert_eq!(unavailable.fields["market"], "futures");
    assert_eq!(unavailable.fields["attempt"], 5);
    assert_eq!(unavailable.fields["error_class"], "timeout");
    assert_eq!(
        unavailable.fields["endpoint_id"],
        "fstream.binance.com/ws/btcusdt@depth"
    );

    let serialized = serde_json::to_string(&events).unwrap();
    let pong = feed_events
        .iter()
        .find(|event| event.event_code == "feed.heartbeat.pong_received")
        .expect("measured Pong must be persisted under the existing feed identity");
    assert_eq!(pong.fields["ping_id"], 7);
    assert_eq!(pong.fields["rtt_us"], 1234);
    assert!(!serialized.contains("endpoint-secret"));
    assert!(!serialized.contains("error-secret"));

    fs::remove_dir_all(directory).unwrap();
}

fn contains_ordered(haystack: &[&str], needle: &[&str]) -> bool {
    let mut next = 0;
    for value in haystack {
        if needle.get(next).is_some_and(|expected| value == expected) {
            next += 1;
        }
    }
    next == needle.len()
}

/// Opt-in verification of the actual Rust subscriber; never starts production
/// liquidity, RAW, models, a REST gateway or a reconnect loop.
#[tokio::test]
#[ignore = "requires explicit Binance public WS access and TRADING_LIVE_WS_TEST_ROOT"]
async fn live_liquidation_heartbeat_trace_smoke() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    use tokio::{
        sync::mpsc,
        time::{Instant, sleep, sleep_until},
    };
    use trading_infra::{
        binance_ws::subscribe_liquidation_order_stream_observed,
        websocket_transport::ConnectionEstablishedHook,
    };
    let directory = std::path::PathBuf::from(
        std::env::var("TRADING_LIVE_WS_TEST_ROOT")
            .expect("explicit isolated diagnostic output required"),
    );
    fs::create_dir_all(&directory).unwrap();
    let settings = ObservabilitySettings {
        directory: directory.join("observability"),
        terminal_enabled: false,
        minimum_free_bytes: 0,
        ..Default::default()
    };
    let identity = ProcessIdentity::with_ids(
        "ws-transport-diagnostic",
        directory.file_name().unwrap().to_string_lossy(),
        "live-ws-test",
    );
    let guard = init_observability(settings.clone(), identity.clone()).unwrap();
    let url = "wss://fstream.binance.com/market/stream?streams=btcusdt@forceOrder";
    let observer = FeedObserver::new(identity, MarketFeed::Liquidation, "BTCUSDT", url);
    let connected = Arc::new(AtomicBool::new(false));
    let notify = observer.connection_established_hook();
    let observed = notify.clone();
    let signal = connected.clone();
    let hook = ConnectionEstablishedHook::new(move || {
        notify.notify();
        signal.store(true, Ordering::Release);
    })
    .with_transport_observer(move |event| observed.observe_transport(event));
    let (sender, mut receiver) = mpsc::channel(1024);
    let mut client = tokio::spawn(async move {
        subscribe_liquidation_order_stream_observed(
            url.to_string(),
            sender,
            Duration::from_secs(600),
            Some("http://127.0.0.1:7897"),
            Some(&hook),
        )
        .await
    });
    let startup_deadline = Instant::now() + Duration::from_secs(15);
    let mut failure = None;
    while !connected.load(Ordering::Acquire) {
        tokio::select! {
            value = &mut client => { failure = Some(format!("subscriber ended during startup: {value:?}")); break; }
            _ = sleep_until(startup_deadline) => { failure = Some("diagnostic connection startup timeout".to_string()); break; }
            _ = sleep(Duration::from_millis(50)) => {}
        }
    }
    let started = Instant::now();
    let deadline = started + Duration::from_secs(120);
    let mut business_events = 0_u64;
    if failure.is_none() {
        loop {
            tokio::select! {
                biased;
                value = &mut client => {
                    let error = anyhow!("subscriber ended before diagnostic deadline: {value:?}");
                    observer.disconnected(&error);
                    failure = Some(format!("{error:#}"));
                    break;
                }
                _ = sleep_until(deadline) => break,
                event = receiver.recv() => {
                    if event.is_some() { business_events += 1; }
                    else { failure = Some("business receiver ended early".to_string()); break; }
                }
            }
        }
    }
    client.abort();
    if !client.is_finished() {
        let _ = client.await;
    }
    observer.stopped();
    drop(observer);
    drop(guard);
    let events = read_events(&settings.directory).unwrap();
    let pings = events
        .iter()
        .filter(|e| e.event_code == "feed.heartbeat.ping_sent")
        .count();
    let pongs = events
        .iter()
        .filter(|e| e.event_code == "feed.heartbeat.pong_received")
        .count();
    let timeouts = events
        .iter()
        .filter(|e| e.event_code == "feed.heartbeat.timeout")
        .count();
    fs::write(
        directory.join("report.json"),
        serde_json::to_vec_pretty(&serde_json::json!({
            "duration_seconds": started.elapsed().as_secs_f64(), "business_events": business_events,
            "ping_events": pings, "matched_pong_events": pongs, "heartbeat_timeouts": timeouts,
            "failure": failure, "formal_collection_started": false,
            "test_subscriber_stopped": true,
        }))
        .unwrap(),
    )
    .unwrap();
    assert!(failure.is_none(), "{failure:?}");
    assert!(
        pings >= 5 && pongs >= 5,
        "active heartbeats must be acknowledged throughout the diagnostic: {pings}/{pongs}"
    );
    assert_eq!(timeouts, 0);
}
