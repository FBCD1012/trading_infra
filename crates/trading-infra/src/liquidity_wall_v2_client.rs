use std::time::Duration;

use anyhow::{Context, ensure};
use reqwest::blocking::Client;
use trading_core::liquidity_wall_v2::LiquidityApiSnapshotV2;

#[derive(Debug, Clone)]
pub struct LiquidityWallV2Client {
    endpoint: String,
    client: Client,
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
        let response =
            self.client.get(&self.endpoint).send().with_context(|| {
                format!("failed to fetch wall V2 snapshot from {}", self.endpoint)
            })?;
        ensure!(
            response.status().is_success(),
            "wall V2 snapshot returned HTTP {}",
            response.status()
        );
        response
            .json()
            .context("failed to decode wall V2 snapshot response")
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
