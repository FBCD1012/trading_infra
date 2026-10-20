use std::time::Duration;

use anyhow::{Context, ensure};
use reqwest::blocking::Client;
use trading_core::liquidity_wall_v2::LiquidityApiSnapshotV2;

#[derive(Debug, Clone)]
pub struct LiquidityWallV2Client {
    endpoint: String,
    client: Client,
}

/// Transport provenance is distinct from the wall engine's body `run_id`.
#[derive(Debug, Clone)]
pub struct SourcedWallSnapshot {
    pub snapshot: LiquidityApiSnapshotV2,
    pub source_run_id: Option<String>,
}

impl LiquidityWallV2Client {
    pub fn new(endpoint: impl Into<String>, timeout: Duration) -> anyhow::Result<Self> {
        let endpoint = endpoint.into();
        ensure!(
            !endpoint.trim().is_empty(),
            "wall V2 endpoint must not be empty"
        );
        ensure!(!timeout.is_zero(), "wall V2 timeout must be positive");
        let client = Client::builder().timeout(timeout).build()?;
        Ok(Self { endpoint, client })
    }

    pub fn fetch_snapshot(&self) -> anyhow::Result<LiquidityApiSnapshotV2> {
        Ok(self.fetch_snapshot_with_source()?.snapshot)
    }

    pub fn fetch_snapshot_with_source(&self) -> anyhow::Result<SourcedWallSnapshot> {
        let response =
            self.client.get(&self.endpoint).send().with_context(|| {
                format!("failed to fetch wall V2 snapshot from {}", self.endpoint)
            })?;
        ensure!(
            response.status().is_success(),
            "wall V2 snapshot returned HTTP {}",
            response.status()
        );
        let source_run_id = response
            .headers()
            .get("x-trading-source-run-id")
            .and_then(|v| v.to_str().ok())
            .filter(|s| !s.trim().is_empty() && s.len() <= 128)
            .map(str::to_owned);
        let snapshot = response
            .json()
            .context("failed to decode wall V2 snapshot response")?;
        Ok(SourcedWallSnapshot {
            snapshot,
            source_run_id,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        thread,
        time::Duration,
    };

    use chrono::{TimeZone, Utc};
    use trading_core::liquidity_wall_v2::LiquidityApiSnapshotV2;

    #[test]
    fn sourced_snapshot_keeps_http_producer_separate_from_wall_and_missing_unknown() {
        for header in ["producer-run", "", "   "] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            let expected = snapshot();
            let body = serde_json::to_string(&expected).unwrap();
            let server = thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = [0_u8; 1024];
                let _ = stream.read(&mut request).unwrap();
                let identity = if header.is_empty() {
                    String::new()
                } else {
                    format!("x-trading-source-run-id: {header}\r\n")
                };
                write!(stream, "HTTP/1.1 200 OK\r\n{identity}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            });
            let client = super::LiquidityWallV2Client::new(
                format!("http://{address}/v2/liquidity/snapshot"),
                Duration::from_secs(1),
            )
            .unwrap();
            let received = client.fetch_snapshot_with_source().unwrap();
            assert_eq!(received.snapshot, expected);
            assert_eq!(
                received.source_run_id.as_deref(),
                (!header.trim().is_empty()).then_some(header)
            );
            server.join().unwrap();
        }
    }

    #[test]
    fn fetches_v2_snapshot_from_configured_endpoint() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let expected = snapshot();
        let body = serde_json::to_string(&expected).unwrap();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0_u8; 1024];
            let read = stream.read(&mut request).unwrap();
            assert!(
                String::from_utf8_lossy(&request[..read])
                    .starts_with("GET /v2/liquidity/snapshot ")
            );
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            )
            .unwrap();
        });
        let client = super::LiquidityWallV2Client::new(
            format!("http://{address}/v2/liquidity/snapshot"),
            Duration::from_secs(1),
        )
        .unwrap();

        assert_eq!(client.fetch_snapshot().unwrap(), expected);
        server.join().unwrap();
    }

    fn snapshot() -> LiquidityApiSnapshotV2 {
        LiquidityApiSnapshotV2 {
            trade_input: None,
            aggregate_depth: None,
            adaptive_depth: None,
            near_book: None,
            schema_version: "liquidity_api_snapshot.v2".into(),
            generated_at: Utc.timestamp_millis_opt(1_000).single().unwrap(),
            symbol: "BTCUSDT".into(),
            run_id: "run".into(),
            config_hash: "config".into(),
            warmed_up: true,
            trustworthy_bid_coverage_bps: 50.0,
            trustworthy_ask_coverage_bps: 50.0,
            topology_observed_at: Some(Utc.timestamp_millis_opt(1_000).single().unwrap()),
            depth_sequence_continuous: true,
            depth_age_ms: Some(10),
            book_ticker_age_ms: Some(10),
            agg_trade_age_ms: Some(10),
            pending_attributions: 0,
            persistence_paused_low_disk: false,
            persistence_worker_running: true,
            persistence_topology_rows_rejected: 0,
            persistence_available_bytes: Some(100),
            persistence_last_error: None,
            persistence_topology_logical_bytes: 0,
            persistence_topology_compressed_bytes: 0,
            persistence_topology_compression_ratio: None,
            persistence_topology_projected_bytes_per_day: None,
            bid_segments: Vec::new(),
            ask_segments: Vec::new(),
            vacuum_regions: Vec::new(),
            walls: Vec::new(),
        }
    }
}
