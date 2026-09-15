use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use axum::{
    Json, Router,
    body::Body,
    extract::State,
    http::{HeaderMap, HeaderValue, StatusCode, header::CONTENT_TYPE},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::{Deserialize, Serialize};

use crate::binance_rest_gateway::{RestRequestClass, SharedBinanceRestGateway};

pub const BINANCE_REST_GATEWAY_PROTOCOL: &str = "binance-rest-gateway-v2";

const ALLOWED_FUTURES_PATHS: &[&str] = &[
    "/fapi/v1/aggTrades",
    "/fapi/v1/continuousKlines",
    "/fapi/v1/depth",
    "/fapi/v1/fundingRate",
    "/fapi/v1/openInterest",
    "/fapi/v1/ticker/bookTicker",
    "/futures/data/openInterestHist",
];
const ALLOWED_SPOT_PATHS: &[&str] = &["/api/v3/klines"];
const ALLOWED_OPTIONS_PATHS: &[&str] = &[
    "/eapi/v1/exchangeInfo",
    "/eapi/v1/mark",
    "/eapi/v1/ticker",
    "/eapi/v1/openInterest",
    "/eapi/v1/blockTrades",
];

#[derive(Debug, Default, Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BinanceRestMarket {
    #[default]
    Futures,
    Spot,
    Options,
}

#[derive(Clone)]
pub struct BinanceRestGatewayService {
    gateway: Arc<SharedBinanceRestGateway>,
    client: reqwest::Client,
    futures_base: String,
    spot_base: String,
    options_base: String,
    degraded: Arc<AtomicBool>,
    failure_epoch: Arc<AtomicU64>,
}

impl BinanceRestGatewayService {
    pub fn new(
        gateway: Arc<SharedBinanceRestGateway>,
        client: reqwest::Client,
        futures_base: impl Into<String>,
    ) -> Self {
        let futures_base = futures_base.into();
        Self::with_all_bases(gateway, client, &futures_base, &futures_base, &futures_base)
    }

    pub fn with_bases(
        gateway: Arc<SharedBinanceRestGateway>,
        client: reqwest::Client,
        futures_base: impl Into<String>,
        spot_base: impl Into<String>,
    ) -> Self {
        let futures_base = futures_base.into();
        let spot_base = spot_base.into();
        Self::with_all_bases(gateway, client, &futures_base, &spot_base, &futures_base)
    }

    pub fn with_all_bases(
        gateway: Arc<SharedBinanceRestGateway>,
        client: reqwest::Client,
        futures_base: impl Into<String>,
        spot_base: impl Into<String>,
        options_base: impl Into<String>,
    ) -> Self {
        Self {
            gateway,
            client,
            futures_base: futures_base.into().trim_end_matches('/').to_string(),
            spot_base: spot_base.into().trim_end_matches('/').to_string(),
            options_base: options_base.into().trim_end_matches('/').to_string(),
            degraded: Arc::new(AtomicBool::new(false)),
            failure_epoch: Arc::new(AtomicU64::new(0)),
        }
    }

    pub fn router(self) -> Router {
        Router::new()
            .route("/v1/health", get(health))
            .route("/v1/status", get(status))
            .route("/v1/request", post(proxy_request))
            .with_state(self)
    }
}

#[derive(Debug, Serialize)]
struct HealthResponse {
    status: &'static str,
    protocol: &'static str,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct LocalGatewayRequest {
    #[serde(default)]
    pub market: BinanceRestMarket,
    #[serde(default = "default_caller_id")]
    pub caller_id: String,
    pub path: String,
    #[serde(default)]
    pub query: BTreeMap<String, String>,
    pub class: RestRequestClass,
    #[serde(default)]
    pub cache_ttl_ms: u64,
    pub timeout_ms: Option<u64>,
}

fn default_caller_id() -> String {
    "legacy".to_string()
}

fn valid_caller_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

async fn health() -> Json<HealthResponse> {
    Json(HealthResponse {
        status: "ok",
        protocol: BINANCE_REST_GATEWAY_PROTOCOL,
    })
}

async fn status(State(state): State<BinanceRestGatewayService>) -> impl IntoResponse {
    Json(state.gateway.status().await)
}

async fn proxy_request(
    State(state): State<BinanceRestGatewayService>,
    headers: HeaderMap,
    Json(request): Json<LocalGatewayRequest>,
) -> Response {
    let started = Instant::now();
    let request_session_id = headers
        .get("x-trading-session-id")
        .and_then(|value| value.to_str().ok())
        .filter(|value| valid_session_id(value))
        .unwrap_or("");
    if !valid_caller_id(&request.caller_id) {
        return error_response(StatusCode::BAD_REQUEST, "invalid caller_id");
    }
    let (base, allowed_paths) = match request.market {
        BinanceRestMarket::Futures => (&state.futures_base, ALLOWED_FUTURES_PATHS),
        BinanceRestMarket::Spot => (&state.spot_base, ALLOWED_SPOT_PATHS),
        BinanceRestMarket::Options => (&state.options_base, ALLOWED_OPTIONS_PATHS),
    };
    if !allowed_paths.contains(&request.path.as_str()) {
        return error_response(StatusCode::BAD_REQUEST, "unsupported Binance REST path");
    }
    if request.timeout_ms == Some(0) || request.cache_ttl_ms > 300_000 {
        return error_response(StatusCode::BAD_REQUEST, "invalid gateway timing policy");
    }
    let expected_class = request_class_for(request.market, &request.path);
    if request.class != expected_class {
        return error_response(StatusCode::BAD_REQUEST, "request class does not match path");
    }
    let query: Vec<_> = request.query.into_iter().collect();
    let request_failure_epoch = state.failure_epoch.load(Ordering::Acquire);
    tracing::debug!(
        event_code = "market.ingest.started",
        module = "binance-rest-gateway",
        source = "binance",
        feed = %request.path,
        caller_id = %request.caller_id,
        request_session_id,
        "upstream REST request started"
    );
    let result = state
        .gateway
        .get_for_caller_with_provenance(
            &state.client,
            &format!("{}{}", base, request.path),
            &query,
            request.class,
            Duration::from_millis(request.cache_ttl_ms),
            request.timeout_ms.map(Duration::from_millis),
            "local Binance REST gateway",
            &request.caller_id,
        )
        .await;
    match result {
        Ok(fetch) => {
            let gateway_status = if fetch.from_upstream {
                Some(state.gateway.status().await)
            } else {
                None
            };
            let upstream_is_healthy = gateway_status.as_ref().is_some_and(|status| {
                status.cooldown_until_ms.is_none() && status.cooldown_persistence_error.is_none()
            });
            if upstream_is_healthy
                && state.failure_epoch.load(Ordering::Acquire) == request_failure_epoch
                && state.degraded.swap(false, Ordering::AcqRel)
            {
                tracing::info!(
                    event_code = "module.recovered",
                    module = "binance-rest-gateway",
                    request_session_id,
                    health_state = "HEALTHY",
                    "Binance REST upstream recovered"
                );
            }
            tracing::debug!(
                event_code = "market.ingest.completed",
                module = "binance-rest-gateway",
                source = "binance",
                feed = %request.path,
                caller_id = %request.caller_id,
                request_session_id,
                latency_ms = started.elapsed().as_millis() as u64,
                "upstream REST request completed"
            );
            let mut response = Response::new(Body::from(fetch.body));
            response
                .headers_mut()
                .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
            response
        }
        Err(error) => {
            state.failure_epoch.fetch_add(1, Ordering::AcqRel);
            let message = format!("{error:#}");
            let status = if message.contains("cooldown") || message.contains("weight budget") {
                StatusCode::SERVICE_UNAVAILABLE
            } else {
                StatusCode::BAD_GATEWAY
            };
            if !state.degraded.swap(true, Ordering::Relaxed) {
                tracing::warn!(
                    event_code = "module.degraded",
                    module = "binance-rest-gateway",
                    request_session_id,
                    health_state = "DEGRADED",
                    error_chain = %message,
                    "Binance REST upstream degraded"
                );
            }
            tracing::warn!(
                event_code = "market.ingest.rejected",
                module = "binance-rest-gateway",
                source = "binance",
                feed = %request.path,
                caller_id = %request.caller_id,
                request_session_id,
                latency_ms = started.elapsed().as_millis() as u64,
                error_chain = %message,
                "upstream REST request failed"
            );
            error_response(status, &message)
        }
    }
}

fn valid_session_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b':'))
}

fn request_class_for(market: BinanceRestMarket, path: &str) -> RestRequestClass {
    match (market, path) {
        (BinanceRestMarket::Futures, "/fapi/v1/aggTrades") => RestRequestClass::AggTradeRecovery,
        (BinanceRestMarket::Futures, "/fapi/v1/depth") => RestRequestClass::DepthResync,
        (BinanceRestMarket::Futures, "/fapi/v1/ticker/bookTicker") => {
            RestRequestClass::CurrentPrice
        }
        (BinanceRestMarket::Futures, "/fapi/v1/openInterest") => RestRequestClass::OpenInterest,
        (BinanceRestMarket::Futures, "/fapi/v1/continuousKlines")
        | (BinanceRestMarket::Spot, "/api/v3/klines") => RestRequestClass::Kline,
        _ => RestRequestClass::HistoricalResearch,
    }
}

fn error_response(status: StatusCode, message: &str) -> Response {
    (status, Json(serde_json::json!({ "error": message }))).into_response()
}
