use std::{
    io::{Read, Write},
    net::TcpListener,
    thread,
    time::Duration,
};

use trading_infra::path_structure_sources::PathStructureLiquidityClient;

#[test]
fn reads_supported_liquidity_facts_and_enforces_freshness() {
    let body = r#"{
      "schema_version":"v1",
      "generated_at":"1970-01-01T00:00:01Z",
      "symbol":"BTCUSDT",
      "refresh_ms":500,
      "snapshot":{
        "recent_agg_trades":[{
          "aggregate_trade_id":7,"first_trade_id":7,"last_trade_id":7,
          "ts":"1970-01-01T00:00:00.900Z","price":100.5,"quantity":2.0,
          "aggressive_buy":true,"exchange_event_time":"1970-01-01T00:00:00.900Z",
          "transaction_time":"1970-01-01T00:00:00.900Z",
          "local_received_at":"1970-01-01T00:00:00.950Z"
        }],
        "is_execution_grade":true
      }
    }"#;
    let (endpoint, server) = serve_once(body);
    let client = PathStructureLiquidityClient::new(endpoint, Duration::from_secs(1)).unwrap();
    let facts = client.fetch_fresh(1_500, 1_000).unwrap();
    assert_eq!(facts.symbol, "BTCUSDT");
    assert_eq!(facts.generated_at_ms, 1_000);
    assert!(
        facts.agg_trade_transport.is_none(),
        "legacy source never implies healthy transport"
    );
    assert_eq!(facts.recent_agg_trades.len(), 1);
    assert_eq!(facts.recent_agg_trades[0].aggregate_trade_id, Some(7));
    server.join().unwrap();
}

#[test]
fn rejects_stale_snapshot_but_accepts_fresh_trades_when_depth_is_degraded() {
    let stale = r#"{
      "schema_version":"v1",
      "generated_at":"1970-01-01T00:00:01Z","symbol":"BTCUSDT","refresh_ms":500,
      "snapshot":{"recent_agg_trades":[],"is_execution_grade":true}
    }"#;
    let (endpoint, server) = serve_once(stale);
    let client = PathStructureLiquidityClient::new(endpoint, Duration::from_secs(1)).unwrap();
    assert!(client.fetch_fresh(3_000, 1_000).is_err());
    server.join().unwrap();

    let degraded = r#"{
      "schema_version":"v1",
      "generated_at":"1970-01-01T00:00:03Z","symbol":"BTCUSDT","refresh_ms":500,
      "agg_trade_transport":{"schema_version":"agg_trade_transport.v1","observed_at_ms":3000,"connected":true,"connected_at_ms":1000,"outage_started_ms":null},
      "snapshot":{
        "recent_agg_trades":[{
          "aggregate_trade_id":8,"first_trade_id":8,"last_trade_id":8,
          "ts":"1970-01-01T00:00:02.950Z","price":100.5,"quantity":2.0,
          "aggressive_buy":true,"exchange_event_time":"1970-01-01T00:00:02.950Z",
          "transaction_time":"1970-01-01T00:00:02.950Z",
          "local_received_at":"1970-01-01T00:00:02.980Z"
        }],
        "is_execution_grade":false
      }
    }"#;
    let (endpoint, server) = serve_once(degraded);
    let client = PathStructureLiquidityClient::new(endpoint, Duration::from_secs(1)).unwrap();
    let facts = client.fetch_fresh(3_100, 1_000).unwrap();
    assert!(!facts.execution_grade);
    assert!(facts.agg_trade_transport.as_ref().unwrap().connected);
    assert_eq!(facts.recent_agg_trades.len(), 1);
    server.join().unwrap();
}

#[test]
fn accepts_fresh_snapshot_when_latest_trade_is_old() {
    let body = r#"{
      "schema_version":"v1",
      "generated_at":"1970-01-01T00:00:05Z","symbol":"BTCUSDT","refresh_ms":500,
      "snapshot":{
        "recent_agg_trades":[{
          "aggregate_trade_id":9,"first_trade_id":9,"last_trade_id":9,
          "ts":"1970-01-01T00:00:01Z","price":100.5,"quantity":2.0,
          "aggressive_buy":true,"exchange_event_time":"1970-01-01T00:00:01Z",
          "transaction_time":"1970-01-01T00:00:01Z",
          "local_received_at":"1970-01-01T00:00:01.050Z"
        }],
        "is_execution_grade":true
      }
    }"#;
    let (endpoint, server) = serve_once(body);
    let client = PathStructureLiquidityClient::new(endpoint, Duration::from_secs(1)).unwrap();
    let facts = client.fetch_fresh(5_100, 1_000).unwrap();
    assert_eq!(facts.generated_at_ms, 5_000);
    assert_eq!(facts.recent_agg_trades.len(), 1);
    server.join().unwrap();
}

#[test]
fn accepts_request_time_skew_but_rejects_far_future_snapshot() {
    let slight_future = r#"{
      "schema_version":"v1",
      "generated_at":"1970-01-01T00:00:01.050Z","symbol":"BTCUSDT","refresh_ms":500,
      "snapshot":{"recent_agg_trades":[],"is_execution_grade":true}
    }"#;
    let (endpoint, server) = serve_once(slight_future);
    let client = PathStructureLiquidityClient::new(endpoint, Duration::from_secs(1)).unwrap();
    client.fetch_fresh(1_000, 1_000).unwrap();
    server.join().unwrap();

    let far_future = r#"{
      "schema_version":"v1",
      "generated_at":"1970-01-01T00:00:03Z","symbol":"BTCUSDT","refresh_ms":500,
      "snapshot":{"recent_agg_trades":[],"is_execution_grade":true}
    }"#;
    let (endpoint, server) = serve_once(far_future);
    let client = PathStructureLiquidityClient::new(endpoint, Duration::from_secs(1)).unwrap();
    assert!(client.fetch_fresh(1_000, 1_000).is_err());
    server.join().unwrap();
}

fn serve_once(body: &'static str) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = [0_u8; 1024];
        let read = stream.read(&mut request).unwrap();
        assert!(
            String::from_utf8_lossy(&request[..read]).starts_with("GET /v1/liquidity/snapshot ")
        );
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        )
        .unwrap();
    });
    (format!("http://{address}/v1/liquidity/snapshot"), server)
}
