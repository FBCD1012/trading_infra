use std::{marker::PhantomData, time::Duration};

use anyhow::{Context, ensure};
use reqwest::{Client, Url, header::CONTENT_TYPE};
use serde::de::DeserializeOwned;

use crate::{
    liquidity::service::{LiquidityApiEventV1, LiquidityApiSnapshotV1, LiquidityServiceHealthV1},
    types::OiPoint,
};
use trading_core::liquidity_wall_v2::{LiquidityApiEventV2, LiquidityApiSnapshotV2};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiquidityEndpoints {
    pub snapshot: Url,
    pub health: Url,
    pub events: Url,
    pub wall_v2_snapshot: Url,
    pub wall_v2_health: Url,
    pub wall_v2_events: Url,
}

impl LiquidityEndpoints {
    pub fn from_snapshot_url(snapshot_url: impl AsRef<str>) -> anyhow::Result<Self> {
        let snapshot =
            Url::parse(snapshot_url.as_ref()).context("invalid liquidity snapshot URL")?;
        let path = snapshot.path();
        ensure!(
            path.ends_with("/snapshot"),
            "liquidity URL must end with /snapshot"
        );
        let prefix = &path[..path.len() - "snapshot".len()];
        let health = endpoint_with_path(&snapshot, &format!("{prefix}health"));
        let events = endpoint_with_path(&snapshot, &format!("{prefix}events"));
        let v2_prefix = prefix.replacen("/v1/", "/v2/", 1);
        ensure!(
            v2_prefix != prefix,
            "liquidity URL must use the supported /v1/liquidity/snapshot endpoint"
        );
        let wall_v2_snapshot = endpoint_with_path(&snapshot, &format!("{v2_prefix}snapshot"));
        let wall_v2_health = endpoint_with_path(&snapshot, &format!("{v2_prefix}health"));
        let wall_v2_events = endpoint_with_path(&snapshot, &format!("{v2_prefix}events"));
        Ok(Self {
            snapshot,
            health,
            events,
            wall_v2_snapshot,
            wall_v2_health,
            wall_v2_events,
        })
    }
}

fn endpoint_with_path(source: &Url, path: &str) -> Url {
    let mut endpoint = source.clone();
    endpoint.set_path(path);
    endpoint.set_query(None);
    endpoint.set_fragment(None);
    endpoint
}

#[derive(Debug, Clone)]
pub struct CrowdEntryLiquidityClient {
    endpoints: LiquidityEndpoints,
    client: Client,
}

impl CrowdEntryLiquidityClient {
    pub fn new(snapshot_url: impl AsRef<str>) -> anyhow::Result<Self> {
        let endpoints = LiquidityEndpoints::from_snapshot_url(snapshot_url)?;
        let client = Client::builder()
            .connect_timeout(REQUEST_TIMEOUT)
            .build()
            .context("failed to build crowd-entry liquidity client")?;
        Ok(Self { endpoints, client })
    }

    pub fn endpoints(&self) -> &LiquidityEndpoints {
        &self.endpoints
    }

    pub async fn require_healthy(&self) -> anyhow::Result<LiquidityServiceHealthV1> {
        let response = tokio::time::timeout(
            REQUEST_TIMEOUT,
            self.client.get(self.endpoints.health.clone()).send(),
        )
        .await
        .context("liquidity health request timed out")??
        .error_for_status()
        .context("liquidity health request failed")?;
        let health = response
            .json::<LiquidityServiceHealthV1>()
            .await
            .context("invalid liquidity health response")?;
        ensure!(
            health.high_confidence_ready
                && health.latest_execution_grade
                && health.trade_flow_ready
                && health.depth_pressure_ready,
            "liquidity service is not execution ready: missing={:?}",
            health.missing_feeds
        );
        Ok(health)
    }

    pub async fn wait_until_healthy(
        &self,
        retry_interval: Duration,
    ) -> anyhow::Result<LiquidityServiceHealthV1> {
        let mut last_diagnostic = None;
        loop {
            match self.require_healthy().await {
                Ok(health) => return Ok(health),
                Err(error) => {
                    let diagnostic = format!("{error:#}");
                    if last_diagnostic.as_deref() != Some(diagnostic.as_str()) {
                        eprintln!("[等待] 盘口尚未就绪 · 正在重试 · {diagnostic}");
                        last_diagnostic = Some(diagnostic);
                    }
                }
            }
            tokio::time::sleep(retry_interval).await;
        }
    }

    pub async fn fetch_snapshot(&self) -> anyhow::Result<LiquidityApiSnapshotV1> {
        let response = tokio::time::timeout(
            REQUEST_TIMEOUT,
            self.client.get(self.endpoints.snapshot.clone()).send(),
        )
        .await
        .context("liquidity snapshot request timed out")??
        .error_for_status()
        .context("liquidity snapshot request failed")?;
        response
            .json::<LiquidityApiSnapshotV1>()
            .await
            .context("invalid liquidity snapshot response")
    }

    pub async fn fetch_wall_v2_snapshot(&self) -> anyhow::Result<LiquidityApiSnapshotV2> {
        let response = tokio::time::timeout(
            REQUEST_TIMEOUT,
            self.client
                .get(self.endpoints.wall_v2_snapshot.clone())
                .send(),
        )
        .await
        .context("liquidity wall V2 snapshot request timed out")??
        .error_for_status()
        .context("liquidity wall V2 snapshot request failed")?;
        response
            .json::<LiquidityApiSnapshotV2>()
            .await
            .context("invalid liquidity wall V2 snapshot response")
    }

    pub async fn consume_events<F>(&self, mut on_event: F) -> anyhow::Result<StreamExit>
    where
        F: FnMut(LiquidityApiEventV1) -> anyhow::Result<()>,
    {
        let mut response = self
            .client
            .get(self.endpoints.events.clone())
            .send()
            .await
            .context("failed to connect liquidity event stream")?
            .error_for_status()
            .context("liquidity event stream request failed")?;
        let content_type = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default();
        ensure!(
            content_type.starts_with("application/x-ndjson"),
            "liquidity event stream returned unexpected content type {content_type:?}"
        );

        let mut decoder = NdjsonDecoder::<LiquidityApiEventV1>::default();
        loop {
            match response.chunk().await {
                Ok(Some(chunk)) => {
                    for event in decoder.push(&chunk)? {
                        on_event(event)?;
                    }
                }
                Ok(None) => {
                    for event in decoder.finish()? {
                        on_event(event)?;
                    }
                    return Ok(StreamExit::Disconnected);
                }
                Err(_) => return Ok(StreamExit::Disconnected),
            }
        }
    }

    pub async fn consume_wall_v2_events<F>(&self, mut on_event: F) -> anyhow::Result<StreamExit>
    where
        F: FnMut(LiquidityApiEventV2) -> anyhow::Result<()>,
    {
        let mut response = self
            .client
            .get(self.endpoints.wall_v2_events.clone())
            .send()
            .await
            .context("failed to connect liquidity wall V2 event stream")?
            .error_for_status()
            .context("liquidity wall V2 event stream request failed")?;
        let content_type = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default();
        ensure!(
            content_type.starts_with("application/x-ndjson"),
            "liquidity wall V2 event stream returned unexpected content type {content_type:?}"
        );

        let mut decoder = NdjsonDecoder::<LiquidityApiEventV2>::default();
        loop {
            match response.chunk().await {
                Ok(Some(chunk)) => {
                    for event in decoder.push(&chunk)? {
                        on_event(event)?;
                    }
                }
                Ok(None) => {
                    for event in decoder.finish()? {
                        on_event(event)?;
                    }
                    return Ok(StreamExit::Disconnected);
                }
                Err(_) => return Ok(StreamExit::Disconnected),
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamExit {
    Disconnected,
}

#[derive(Debug)]
pub struct NdjsonDecoder<T> {
    buffer: Vec<u8>,
    marker: PhantomData<T>,
}

impl<T> Default for NdjsonDecoder<T> {
    fn default() -> Self {
        Self {
            buffer: Vec::new(),
            marker: PhantomData,
        }
    }
}

impl<T> NdjsonDecoder<T>
where
    T: DeserializeOwned,
{
    pub fn push(&mut self, chunk: &[u8]) -> anyhow::Result<Vec<T>> {
        self.buffer.extend_from_slice(chunk);
        let mut decoded = Vec::new();
        while let Some(newline) = self.buffer.iter().position(|byte| *byte == b'\n') {
            let mut line = self.buffer.drain(..=newline).collect::<Vec<_>>();
            line.pop();
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            if line.iter().all(u8::is_ascii_whitespace) {
                continue;
            }
            decoded.push(serde_json::from_slice(&line).context("invalid NDJSON liquidity event")?);
        }
        Ok(decoded)
    }

    pub fn finish(&mut self) -> anyhow::Result<Vec<T>> {
        if self.buffer.iter().all(u8::is_ascii_whitespace) {
            self.buffer.clear();
            return Ok(Vec::new());
        }
        let value = serde_json::from_slice(&self.buffer)
            .context("invalid trailing NDJSON liquidity event")?;
        self.buffer.clear();
        Ok(vec![value])
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ClassifiedOpenInterest {
    pub point: OiPoint,
    pub age_ms: i64,
    pub stale: bool,
}

pub fn classify_open_interest(
    point: OiPoint,
    observed_at_ms: i64,
    stale_after_ms: i64,
) -> ClassifiedOpenInterest {
    let age_ms = observed_at_ms.saturating_sub(point.ts).max(0);
    ClassifiedOpenInterest {
        stale: age_ms > stale_after_ms,
        point,
        age_ms,
    }
}

pub fn open_interest_compatibility_warning(health: &LiquidityServiceHealthV1) -> Option<String> {
    match health.open_interest_contract_version {
        0 => Some("盘口服务版本过旧，不支持共享 OI；基础盘口继续运行".to_string()),
        crate::open_interest::OPEN_INTEREST_CONTRACT_VERSION => None,
        version => Some(format!(
            "盘口服务 OI 契约版本不兼容（收到 v{version}，当前支持 v{}）；基础盘口继续运行",
            crate::open_interest::OPEN_INTEREST_CONTRACT_VERSION
        )),
    }
}

#[cfg(test)]
mod tests {
    use std::{
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
        time::Duration,
    };

    use axum::{Json, Router, routing::get};
    use chrono::Utc;
    use serde::Deserialize;

    use crate::{
        crowd_entry::client::{
            CrowdEntryLiquidityClient, LiquidityEndpoints, NdjsonDecoder, StreamExit,
            classify_open_interest, open_interest_compatibility_warning,
        },
        liquidity::{
            domain::types::{DataConfidence, OrderBookStatus},
            service::LiquidityServiceHealthV1,
        },
        types::OiPoint,
    };

    fn health(ready: bool) -> LiquidityServiceHealthV1 {
        LiquidityServiceHealthV1 {
            symbol: "BTCUSDT".to_owned(),
            refresh_ms: 200,
            engine_started_at: Utc::now(),
            feeds_connected: vec!["depth".to_owned(), "agg_trade".to_owned()],
            feed_transports: Default::default(),
            high_confidence_ready: ready,
            missing_feeds: if ready {
                Vec::new()
            } else {
                vec!["agg_trade".to_owned()]
            },
            latest_orderbook_status: OrderBookStatus::Ready,
            latest_data_confidence: if ready {
                DataConfidence::High
            } else {
                DataConfidence::Low
            },
            latest_execution_grade: ready,
            max_total_latency_ms: Some(50),
            max_orderbook_age_ms: Some(100),
            last_depth_age_ms: Some(100),
            last_agg_trade_age_ms: Some(100),
            last_book_ticker_age_ms: Some(100),
            last_closed_kline_age_ms: None,
            closed_kline_gap_count_10m: 0,
            kline_seed_in_flight: false,
            kline_seed_last_success_at: None,
            kline_seed_last_error: None,
            liquidation_feed_observed: false,
            liquidation_feed_fresh: false,
            last_liquidation_age_ms: None,
            liquidation_status_reason: "never_observed".to_owned(),
            trade_flow_ready: ready,
            realized_volatility_ready: ready,
            realized_volatility: if ready {
                crate::liquidity::volatility::RealizedVolatilitySnapshot {
                    window_60s: crate::liquidity::volatility::VolatilityWindowSnapshot {
                        ready: true,
                        ..crate::liquidity::volatility::VolatilityWindowSnapshot::unavailable(60)
                    },
                    window_180s: crate::liquidity::volatility::VolatilityWindowSnapshot {
                        ready: true,
                        ..crate::liquidity::volatility::VolatilityWindowSnapshot::unavailable(180)
                    },
                    window_600s: crate::liquidity::volatility::VolatilityWindowSnapshot {
                        ready: true,
                        ..crate::liquidity::volatility::VolatilityWindowSnapshot::unavailable(600)
                    },
                }
            } else {
                crate::liquidity::volatility::RealizedVolatilitySnapshot::unavailable()
            },
            depth_pressure_ready: ready,
            book_ticker_ready: ready,
            depth_behavior_health: Default::default(),
            open_interest_contract_version: crate::open_interest::OPEN_INTEREST_CONTRACT_VERSION,
            open_interest_availability:
                crate::open_interest::OpenInterestAvailabilityV1::Unavailable,
            open_interest_observed: false,
            open_interest_fresh: false,
            open_interest_age_ms: None,
            open_interest_last_error: None,
            open_interest_last_error_kind: None,
            open_interest_last_attempt_at: None,
            open_interest_last_success_at: None,
            open_interest_last_refresh_latency_ms: None,
            open_interest_last_attempts: 0,
            open_interest_consecutive_failures: 0,
        }
    }

    async fn serve(app: Router) -> (String, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        (format!("http://{address}"), handle)
    }

    #[test]
    fn snapshot_url_derives_matching_health_and_event_urls() {
        let endpoints =
            LiquidityEndpoints::from_snapshot_url("http://127.0.0.1:8787/v1/liquidity/snapshot")
                .unwrap();

        assert_eq!(
            endpoints.health.as_str(),
            "http://127.0.0.1:8787/v1/liquidity/health"
        );
        assert_eq!(
            endpoints.events.as_str(),
            "http://127.0.0.1:8787/v1/liquidity/events"
        );
        assert_eq!(
            endpoints.wall_v2_snapshot.as_str(),
            "http://127.0.0.1:8787/v2/liquidity/snapshot"
        );
        assert_eq!(
            endpoints.wall_v2_health.as_str(),
            "http://127.0.0.1:8787/v2/liquidity/health"
        );
        assert_eq!(
            endpoints.wall_v2_events.as_str(),
            "http://127.0.0.1:8787/v2/liquidity/events"
        );
    }

    #[tokio::test]
    async fn health_must_be_execution_ready_before_startup() {
        let app = Router::new().route(
            "/v1/liquidity/health",
            get(|| async { Json(health(false)) }),
        );
        let (base, server) = serve(app).await;
        let client =
            CrowdEntryLiquidityClient::new(format!("{base}/v1/liquidity/snapshot")).unwrap();

        let error = client
            .require_healthy()
            .await
            .expect_err("degraded liquidity must block startup");
        assert!(error.to_string().contains("not execution ready"));
        server.abort();
    }

    #[tokio::test]
    async fn startup_waits_for_transiently_missing_feeds_instead_of_exiting() {
        let requests = Arc::new(AtomicUsize::new(0));
        let request_counter = Arc::clone(&requests);
        let app = Router::new().route(
            "/v1/liquidity/health",
            get(move || {
                let request_counter = Arc::clone(&request_counter);
                async move {
                    let attempt = request_counter.fetch_add(1, Ordering::SeqCst);
                    Json(health(attempt >= 2))
                }
            }),
        );
        let (base, server) = serve(app).await;
        let client =
            CrowdEntryLiquidityClient::new(format!("{base}/v1/liquidity/snapshot")).unwrap();

        let ready = tokio::time::timeout(
            Duration::from_secs(1),
            client.wait_until_healthy(Duration::from_millis(5)),
        )
        .await
        .expect("startup readiness wait should finish")
        .expect("transiently degraded liquidity should recover");

        assert!(ready.high_confidence_ready);
        assert!(ready.latest_execution_grade);
        assert_eq!(requests.load(Ordering::SeqCst), 3);
        server.abort();
    }

    #[derive(Debug, Deserialize, PartialEq)]
    struct TestEvent {
        id: u32,
    }

    #[test]
    fn ndjson_decoder_emits_complete_lines_across_arbitrary_chunks() {
        let mut decoder = NdjsonDecoder::<TestEvent>::default();
        assert!(decoder.push(br#"{"id":1"#).unwrap().is_empty());
        assert_eq!(decoder.push(b"}\n{\"i").unwrap(), vec![TestEvent { id: 1 }]);
        assert!(decoder.push(b"d\":2}").unwrap().is_empty());
        assert_eq!(decoder.finish().unwrap(), vec![TestEvent { id: 2 }]);
    }

    #[tokio::test]
    async fn clean_stream_disconnect_is_reported_without_local_restart_loop() {
        let requests = Arc::new(AtomicUsize::new(0));
        let request_counter = Arc::clone(&requests);
        let app = Router::new().route(
            "/v1/liquidity/events",
            get(move || {
                let request_counter = Arc::clone(&request_counter);
                async move {
                    request_counter.fetch_add(1, Ordering::SeqCst);
                    ([("content-type", "application/x-ndjson")], "")
                }
            }),
        );
        let (base, server) = serve(app).await;
        let client =
            CrowdEntryLiquidityClient::new(format!("{base}/v1/liquidity/snapshot")).unwrap();

        let exit = client.consume_events(|_| Ok(())).await.unwrap();

        assert_eq!(exit, StreamExit::Disconnected);
        assert_eq!(requests.load(Ordering::SeqCst), 1);
        server.abort();
    }

    #[test]
    fn old_open_interest_timestamp_is_marked_stale() {
        let classified = classify_open_interest(
            OiPoint {
                ts: 1_000_000,
                open_interest: 10_000.0,
            },
            1_130_001,
            120_000,
        );

        assert!(classified.stale);
        assert_eq!(classified.age_ms, 130_001);
    }

    #[test]
    fn legacy_health_payload_reports_old_oi_producer_without_blocking_liquidity() {
        let mut payload = serde_json::to_value(health(true)).expect("health serializes");
        payload
            .as_object_mut()
            .expect("health object")
            .remove("open_interest_contract_version");
        let restored: LiquidityServiceHealthV1 =
            serde_json::from_value(payload).expect("legacy health remains readable");

        assert_eq!(restored.open_interest_contract_version, 0);
        assert!(restored.high_confidence_ready);
        assert_eq!(
            open_interest_compatibility_warning(&restored).as_deref(),
            Some("盘口服务版本过旧，不支持共享 OI；基础盘口继续运行")
        );
    }
}
