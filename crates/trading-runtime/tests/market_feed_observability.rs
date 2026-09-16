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
