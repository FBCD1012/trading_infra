use std::{convert::Infallible, future::Future, net::SocketAddr, pin::Pin, sync::Arc};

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
use tokio::sync::{broadcast, watch};
use tokio_stream::wrappers::BroadcastStream;
use trading_core::{
    liquidity_engine::LiquidityServiceHealthV1,
    liquidity_service::{LiquidityApiEventV1, LiquidityApiSnapshotV1},
    liquidity_wall_v2::{LiquidityApiEventV2, LiquidityApiSnapshotV2, LiquidityHealthV2},
};

pub trait LiquidityServiceHandle: Clone + Send + Sync + 'static {
    fn latest_snapshot(&self) -> LiquidityApiSnapshotV1;
    fn health(&self) -> LiquidityServiceHealthV1;
    fn subscribe_events(&self) -> broadcast::Receiver<LiquidityApiEventV1>;
    fn latest_wall_v2_snapshot(&self) -> LiquidityApiSnapshotV2;
    fn subscribe_wall_v2_events(&self) -> broadcast::Receiver<LiquidityApiEventV2>;
    fn shutdown(&self) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + '_>>;
}

#[derive(Clone)]
struct HttpState<H> {
    handle: Arc<H>,
    shutdown_rx: watch::Receiver<bool>,
}

pub async fn serve<H>(handle: H, bind: SocketAddr) -> anyhow::Result<()>
where
    H: LiquidityServiceHandle,
{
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

#[doc(hidden)]
pub async fn serve_on_listener_until<H, F>(
    handle: H,
    listener: tokio::net::TcpListener,
    shutdown: F,
) -> anyhow::Result<()>
where
    H: LiquidityServiceHandle,
    F: Future<Output = ()> + Send + 'static,
{
    let shutdown_handle = handle.clone();
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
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

#[doc(hidden)]
pub fn app<H>(handle: H) -> Router
where
    H: LiquidityServiceHandle,
{
    let (_shutdown_tx, shutdown_rx) = watch::channel(false);
    app_with_shutdown(handle, shutdown_rx)
}

fn app_with_shutdown<H>(handle: H, shutdown_rx: watch::Receiver<bool>) -> Router
where
    H: LiquidityServiceHandle,
{
    let state = HttpState {
        handle: Arc::new(handle),
        shutdown_rx,
    };
    Router::new()
        .route("/v1/liquidity/snapshot", get(snapshot::<H>))
        .route("/v1/liquidity/events", get(events::<H>))
        .route("/v1/liquidity/health", get(health::<H>))
        .route("/v2/liquidity/snapshot", get(snapshot_v2::<H>))
        .route("/v2/liquidity/events", get(events_v2::<H>))
        .route("/v2/liquidity/health", get(health_v2::<H>))
        .with_state(state)
}

async fn snapshot<H>(State(state): State<HttpState<H>>) -> Json<LiquidityApiSnapshotV1>
where
    H: LiquidityServiceHandle,
{
    Json(state.handle.latest_snapshot())
}

async fn health<H>(State(state): State<HttpState<H>>) -> Json<LiquidityServiceHealthV1>
where
    H: LiquidityServiceHandle,
{
    Json(state.handle.health())
}

async fn snapshot_v2<H>(State(state): State<HttpState<H>>) -> Json<LiquidityApiSnapshotV2>
where
    H: LiquidityServiceHandle,
{
    Json(state.handle.latest_wall_v2_snapshot())
}

async fn health_v2<H>(State(state): State<HttpState<H>>) -> Json<LiquidityHealthV2>
where
    H: LiquidityServiceHandle,
{
    let snapshot = state.handle.latest_wall_v2_snapshot();
    Json(LiquidityHealthV2::from(&snapshot))
}

async fn events_v2<H>(State(state): State<HttpState<H>>) -> impl IntoResponse
where
    H: LiquidityServiceHandle,
{
    let stream = BroadcastStream::new(state.handle.subscribe_wall_v2_events()).filter_map(
        |result| async move {
            result
                .ok()
                .map(|event| Ok::<Bytes, Infallible>(serialize_line(&event)))
        },
    );
    let stream = stream.take_until(wait_for_http_shutdown(state.shutdown_rx.clone()));
    (
        StatusCode::OK,
        [("content-type", "application/x-ndjson")],
        Body::from_stream(stream),
    )
}

async fn events<H>(State(state): State<HttpState<H>>) -> impl IntoResponse
where
    H: LiquidityServiceHandle,
{
    let stream =
        BroadcastStream::new(state.handle.subscribe_events()).filter_map(|result| async move {
            result
                .ok()
                .map(|event| Ok::<Bytes, Infallible>(serialize_event_line(&event)))
        });
    let stream = stream.take_until(wait_for_http_shutdown(state.shutdown_rx.clone()));
    (
        StatusCode::OK,
        [("content-type", "application/x-ndjson")],
        Body::from_stream(stream),
    )
}

async fn wait_for_http_shutdown(mut shutdown_rx: watch::Receiver<bool>) {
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
    serialize_line(event)
}

fn serialize_line<T: serde::Serialize>(event: &T) -> Bytes {
    let mut line = serde_json::to_vec(event).unwrap_or_else(|_| b"{}".to_vec());
    line.push(b'\n');
    Bytes::from(line)
}
