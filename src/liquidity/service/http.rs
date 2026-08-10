use std::{convert::Infallible, future::Future, net::SocketAddr, sync::Arc};

use anyhow::Context;
use axum::{
    Json, Router,
    body::{Body, Bytes},
    extract::State,
    http::StatusCode,
    response::IntoResponse,
    routing::get,
};
use futures_util::StreamExt;
use tokio_stream::wrappers::BroadcastStream;

use super::{
    LiquidityApiEventV1, LiquidityApiSnapshotV1, LiquidityEngineHandle, LiquidityServiceHealthV1,
};

#[derive(Clone)]
struct HttpState {
    handle: Arc<LiquidityEngineHandle>,
    shutdown_rx: tokio::sync::watch::Receiver<bool>,
}

pub async fn serve(handle: LiquidityEngineHandle, bind: SocketAddr) -> anyhow::Result<()> {
    let listener = tokio::net::TcpListener::bind(bind)
        .await
        .with_context(|| format!("failed to bind liquidity service on {bind}"))?;
    let result = serve_on_listener_until(handle, listener, async {
        match crate::shutdown::wait_for_shutdown().await {
            Ok(reason) => {
                tracing::info!(?reason, "liquidity shutdown signal received");
                println!("[停止] 正在排空盘口记录器并关闭行情任务...");
            }
            Err(error) => tracing::warn!("failed to listen for liquidity shutdown: {error}"),
        }
    })
    .await;
    if result.is_ok() {
        println!("[完成] 盘口服务已安全退出");
    }
    result
}

async fn serve_on_listener_until<F>(
    handle: LiquidityEngineHandle,
    listener: tokio::net::TcpListener,
    shutdown: F,
) -> anyhow::Result<()>
where
    F: Future<Output = ()> + Send + 'static,
{
    let shutdown_handle = handle.clone();
    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let coordinated_shutdown = async move {
        shutdown.await;
        let _ = shutdown_tx.send(true);
    };
    let server_result = axum::serve(listener, app_with_shutdown(handle, shutdown_rx))
        .with_graceful_shutdown(coordinated_shutdown)
        .await
        .context("liquidity http service stopped unexpectedly");
    let drain_result = shutdown_handle.shutdown().await;
    server_result?;
    drain_result
}

#[cfg(test)]
pub(crate) fn app(handle: LiquidityEngineHandle) -> Router {
    let (_shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    app_with_shutdown(handle, shutdown_rx)
}

fn app_with_shutdown(
    handle: LiquidityEngineHandle,
    shutdown_rx: tokio::sync::watch::Receiver<bool>,
) -> Router {
    let state = HttpState {
        handle: Arc::new(handle),
        shutdown_rx,
    };
    Router::new()
        .route("/v1/liquidity/snapshot", get(snapshot))
        .route("/v1/liquidity/events", get(events))
        .route("/v1/liquidity/health", get(health))
        .with_state(state)
}

async fn snapshot(State(state): State<HttpState>) -> Json<LiquidityApiSnapshotV1> {
    Json(state.handle.latest_snapshot())
}

async fn health(State(state): State<HttpState>) -> Json<LiquidityServiceHealthV1> {
    Json(state.handle.health())
}

async fn events(State(state): State<HttpState>) -> impl IntoResponse {
    let rx = state.handle.subscribe_events();
    let shutdown_rx = state.shutdown_rx.clone();
    let stream = BroadcastStream::new(rx).filter_map(|result| async move {
        match result {
            Ok(event) => Some(Ok::<Bytes, Infallible>(serialize_event_line(&event))),
            Err(_) => None,
        }
    });
    let stream = stream.take_until(wait_for_http_shutdown(shutdown_rx));

    (
        StatusCode::OK,
        [("content-type", "application/x-ndjson")],
        Body::from_stream(stream),
    )
}

async fn wait_for_http_shutdown(mut shutdown_rx: tokio::sync::watch::Receiver<bool>) {
    if *shutdown_rx.borrow() {
        return;
    }
    while shutdown_rx.changed().await.is_ok() {
        if *shutdown_rx.borrow() {
            return;
        }
    }
    std::future::pending::<()>().await;
}

fn serialize_event_line(event: &LiquidityApiEventV1) -> Bytes {
    let mut line = serde_json::to_vec(event).unwrap_or_else(|_| b"{}".to_vec());
    line.push(b'\n');
    Bytes::from(line)
}

#[cfg(test)]
mod tests {
    use axum::{body::Body, http::Request};
    use chrono::Utc;
    use tower::ServiceExt;

    use crate::liquidity::{
        domain::types::{
            CurrentPriceSource, DataConfidence, DepthPressure, LiquidityMap, LiquidityStatus,
            MonitorSnapshot, OrderBookStatus,
        },
        engine::LiquidityEngineSnapshot,
        service::{
            HighSignalDisplayMode, LiquidityApiSnapshotV1, LiquidityEngineHandle,
            LiquidityLatencySnapshot, MarketClockSnapshot,
        },
    };
    use tokio::sync::{broadcast, watch};

    use super::app;

    fn test_snapshot() -> LiquidityEngineSnapshot {
        let now = Utc::now();
        LiquidityEngineSnapshot {
            generated_at: now,
            symbol: "BTCUSDT".to_string(),
            refresh_ms: 500,
            map: LiquidityMap {
                status: LiquidityStatus::CandleOnly,
                orderbook_status: OrderBookStatus::Unavailable,
                current_price: 100_000.0,
                current_price_source: CurrentPriceSource::AggTradeLast,
                range_high: Some(100_100.0),
                range_low: Some(99_900.0),
                window_open: 100_000.0,
                window_high: Some(100_050.0),
                window_low: Some(99_950.0),
                orderbook_summary: None,
                above: Vec::new(),
                below: Vec::new(),
                structure_profiles: Vec::new(),
                monitor: Some(MonitorSnapshot {
                    data_confidence: DataConfidence::Low,
                    orderbook_age_ms: Some(1000),
                    trade_flow: None,
                    tick_volume_profile: None,
                    volume_profiles: Vec::new(),
                    liquidation_flow: None,
                    estimated_liquidation_map: None,
                    retail_crowding: None,
                    depth_bands: Vec::new(),
                    depth_pressure: DepthPressure::Unavailable,
                    wall_events: Vec::new(),
                }),
            },
            high_signal: None,
            pinned_high_signal: None,
            latency: LiquidityLatencySnapshot {
                depth: None,
                agg_trade: None,
                book_ticker: None,
                freshest: None,
                max_total_latency_ms: None,
                max_orderbook_age_ms: Some(1000),
                is_execution_grade: false,
            },
            market_clock: MarketClockSnapshot {
                latest_exchange_event_time: None,
                latest_transaction_time: None,
                latest_local_received_at: None,
                engine_processed_at: now,
                emitted_at: now,
            },
            signal_age_ms: None,
            is_execution_grade: false,
            book_ticker: None,
            recent_agg_trades: Vec::new(),
            depth_behavior: None,
            open_interest: crate::open_interest::OpenInterestSnapshotV1::default(),
        }
    }

    fn test_handle() -> LiquidityEngineHandle {
        let snapshot = test_snapshot();
        let (snapshot_tx, snapshot_rx) = watch::channel(snapshot);
        let (event_tx, _) = broadcast::channel(16);
        let watch_handle = crate::liquidity::engine::LiquidityWatchHandle::from_parts_for_tests(
            snapshot_rx,
            event_tx,
        );
        drop(snapshot_tx);
        LiquidityEngineHandle::from_engine_watch_handle_for_tests(watch_handle, Utc::now())
    }

    #[tokio::test]
    async fn snapshot_route_returns_structured_json_contract() {
        let app = app(test_handle());
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/v1/liquidity/snapshot")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");

        assert_eq!(response.status(), axum::http::StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body");
        let snapshot: LiquidityApiSnapshotV1 = serde_json::from_slice(&body).expect("json");
        assert_eq!(snapshot.schema_version, "v1");
        assert_eq!(
            snapshot.snapshot.high_signal_display_mode,
            HighSignalDisplayMode::None
        );
        assert!(snapshot.snapshot.pinned_high_signal.is_none());
    }

    #[tokio::test]
    async fn health_route_returns_engine_status() {
        let app = app(test_handle());
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/v1/liquidity/health")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");

        assert_eq!(response.status(), axum::http::StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body");
        let health: super::LiquidityServiceHealthV1 = serde_json::from_slice(&body).expect("json");
        assert_eq!(health.symbol, "BTCUSDT");
        assert!(!health.latest_execution_grade);
        assert!(!health.high_confidence_ready);
        assert!(health.missing_feeds.contains(&"book_ticker".to_string()));
        assert_eq!(health.max_orderbook_age_ms, Some(1000));
        assert_eq!(health.max_total_latency_ms, None);
        assert_eq!(health.last_depth_age_ms, None);
        assert_eq!(health.last_agg_trade_age_ms, None);
        assert_eq!(health.last_book_ticker_age_ms, None);
        assert!(!health.liquidation_feed_observed);
        assert!(!health.liquidation_feed_fresh);
        assert_eq!(health.last_liquidation_age_ms, None);
        assert_eq!(health.liquidation_status_reason, "never_observed");
        assert!(!health.trade_flow_ready);
        assert!(!health.realized_volatility_ready);
        assert_eq!(health.realized_volatility.window_60s.window_secs, 60);
        assert_eq!(health.realized_volatility.window_180s.window_secs, 180);
        assert_eq!(health.realized_volatility.window_600s.window_secs, 600);
        assert_eq!(
            health.realized_volatility.window_600s.reason,
            crate::liquidity::volatility::VolatilityReadinessReason::InsufficientPrices
        );
        assert!(!health.depth_pressure_ready);
        assert!(!health.book_ticker_ready);
        assert_eq!(
            health.open_interest_contract_version,
            crate::open_interest::OPEN_INTEREST_CONTRACT_VERSION
        );
        assert_eq!(
            health.open_interest_availability,
            crate::open_interest::OpenInterestAvailabilityV1::Unavailable
        );
        assert_eq!(health.open_interest_last_error_kind, None);
        assert_eq!(health.open_interest_last_attempt_at, None);
        assert_eq!(health.open_interest_last_success_at, None);
        assert_eq!(health.open_interest_last_refresh_latency_ms, None);
        assert_eq!(health.open_interest_last_attempts, 0);
        assert_eq!(health.open_interest_consecutive_failures, 0);
    }

    #[tokio::test]
    async fn http_server_stops_when_shutdown_future_completes() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind disposable listener");

        tokio::time::timeout(
            std::time::Duration::from_secs(1),
            super::serve_on_listener_until(test_handle(), listener, async {}),
        )
        .await
        .expect("server should honor shutdown")
        .expect("server shutdown should drain the engine");
    }

    #[tokio::test]
    async fn http_server_stops_with_an_active_event_stream() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind disposable listener");
        let address = listener.local_addr().expect("listener address");
        let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(super::serve_on_listener_until(
            test_handle(),
            listener,
            async move {
                let _ = shutdown_rx.await;
            },
        ));

        let response = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            reqwest::get(format!("http://{address}/v1/liquidity/events")),
        )
        .await
        .expect("event stream should return response headers")
        .expect("event stream request");
        assert_eq!(response.status(), reqwest::StatusCode::OK);

        shutdown_tx.send(()).expect("send shutdown");
        tokio::time::timeout(std::time::Duration::from_secs(1), server)
            .await
            .expect("active event stream must not block server shutdown")
            .expect("server task")
            .expect("server shutdown should drain the engine");
        drop(response);
    }
}
