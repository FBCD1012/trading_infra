use axum::{body::Body, http::Request};
use std::{future::Future, pin::Pin};
use tokio::sync::broadcast;
use tower::ServiceExt;
use trading_core::{
    liquidity_engine::LiquidityServiceHealthV1,
    liquidity_service::{LiquidityApiEventV1, LiquidityApiSnapshotV1},
    liquidity_wall_v2::{LiquidityApiEventV2, LiquidityApiSnapshotV2},
};
use trading_infra::observability::{ObservabilitySettings, ProcessIdentity, init_observability};
use trading_runtime::{
    config::WallV2Config,
    liquidity_http::{LiquidityServiceHandle, app},
    liquidity_wall_v2::engine::{LiquidityWallV2Engine, LiquidityWallV2EnginePolicy},
};

#[derive(Clone)]
struct Fixture(LiquidityApiSnapshotV2);
impl LiquidityServiceHandle for Fixture {
    fn latest_snapshot(&self) -> LiquidityApiSnapshotV1 {
        panic!("unused V1 fixture")
    }
    fn health(&self) -> LiquidityServiceHealthV1 {
        panic!("unused health fixture")
    }
    fn subscribe_events(&self) -> broadcast::Receiver<LiquidityApiEventV1> {
        broadcast::channel(1).1
    }
    fn latest_wall_v2_snapshot(&self) -> LiquidityApiSnapshotV2 {
        self.0.clone()
    }
    fn subscribe_wall_v2_events(&self) -> broadcast::Receiver<LiquidityApiEventV2> {
        broadcast::channel(1).1
    }
    fn shutdown(&self) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + '_>> {
        Box::pin(async { Ok(()) })
    }
}

#[tokio::test]
async fn v2_http_exposes_producer_identity_without_replacing_wall_identity() {
    let dir = std::env::temp_dir().join(format!(
        "v2-source-identity-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap()
    ));
    let guard = init_observability(
        ObservabilitySettings {
            directory: dir.clone(),
            terminal_enabled: false,
            ..Default::default()
        },
        ProcessIdentity::with_ids("fixture", "producer-session", "producer-run"),
    )
    .unwrap();
    let engine = LiquidityWallV2Engine::new(
        LiquidityWallV2EnginePolicy::from_config(&WallV2Config::default()).unwrap(),
    );
    let snapshot =
        engine
            .snapshot(1000)
            .to_api_snapshot("BTCUSDT", "wall-v2-instance", "config", false, 1000);
    let response = app(Fixture(snapshot.clone()))
        .oneshot(
            Request::builder()
                .uri("/v2/liquidity/snapshot")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        response
            .headers()
            .get("x-trading-source-run-id")
            .and_then(|v| v.to_str().ok()),
        Some("producer-run")
    );
    assert_eq!(
        response
            .headers()
            .get("x-trading-source-session-id")
            .and_then(|v| v.to_str().ok()),
        Some("producer-session")
    );
    let body = axum::body::to_bytes(response.into_body(), 1_000_000)
        .await
        .unwrap();
    assert_eq!(
        serde_json::from_slice::<LiquidityApiSnapshotV2>(&body).unwrap(),
        snapshot
    );
    drop(guard);
    std::fs::remove_dir_all(dir).unwrap();
}
