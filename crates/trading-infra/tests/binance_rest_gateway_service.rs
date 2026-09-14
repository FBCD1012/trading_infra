use std::{
    fs,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};
use trading_infra::{
    binance_rest_gateway::SharedBinanceRestGateway,
    binance_rest_gateway_service::{BinanceRestGatewayService, LocalGatewayRequest},
};

async fn start_gateway(upstream: String) -> (String, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let service = BinanceRestGatewayService::new(
        Arc::new(SharedBinanceRestGateway::default()),
        reqwest::Client::builder().no_proxy().build().unwrap(),
        upstream,
    );
    let task = tokio::spawn(async move {
        axum::serve(listener, service.router()).await.unwrap();
    });
    (format!("http://{address}"), task)
}

#[tokio::test]
async fn health_and_path_validation_are_explicit() {
    let (base, task) = start_gateway("http://127.0.0.1:9".to_string()).await;
    let client = reqwest::Client::new();
    let health: serde_json::Value = client
        .get(format!("{base}/v1/health"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(health["protocol"], "binance-rest-gateway-v2");

    let response = client
        .post(format!("{base}/v1/request"))
        .json(&LocalGatewayRequest {
            market: Default::default(),
            caller_id: "test-client".to_string(),
            path: "/not-allowed".to_string(),
            query: Default::default(),
            class: trading_infra::binance_rest_gateway::RestRequestClass::HistoricalResearch,
            cache_ttl_ms: 0,
            timeout_ms: None,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), reqwest::StatusCode::BAD_REQUEST);
    task.abort();
}

#[tokio::test]
async fn gateway_rejects_a_caller_supplied_class_that_undercharges_the_path() {
    let upstream = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_address = upstream.local_addr().unwrap();
    let requests = Arc::new(AtomicUsize::new(0));
    let request_count = Arc::clone(&requests);
    let upstream_task = tokio::spawn(async move {
        if let Ok(Ok((_stream, _))) =
            tokio::time::timeout(Duration::from_millis(300), upstream.accept()).await
        {
            request_count.fetch_add(1, Ordering::SeqCst);
        }
    });
    let (base, gateway_task) = start_gateway(format!("http://{upstream_address}")).await;

    let response = reqwest::Client::new()
        .post(format!("{base}/v1/request"))
        .json(&LocalGatewayRequest {
            market: Default::default(),
            caller_id: "class-spoof-test".to_string(),
            path: "/fapi/v1/depth".to_string(),
            query: [("symbol".to_string(), "BTCUSDT".to_string())].into(),
            class: trading_infra::binance_rest_gateway::RestRequestClass::OpenInterest,
            cache_ttl_ms: 0,
            timeout_ms: Some(1_000),
        })
        .send()
        .await
        .unwrap();

    assert_eq!(response.status(), reqwest::StatusCode::BAD_REQUEST);
    upstream_task.await.unwrap();
    assert_eq!(requests.load(Ordering::SeqCst), 0);
    gateway_task.abort();
}

#[tokio::test]
async fn gateway_routes_options_requests_through_the_shared_upstream() {
    let upstream = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_address = upstream.local_addr().unwrap();
    let upstream_task = tokio::spawn(async move {
        let (mut stream, _) = upstream.accept().await.unwrap();
        let mut request = [0_u8; 2_048];
        let size = stream.read(&mut request).await.unwrap();
        assert!(String::from_utf8_lossy(&request[..size]).starts_with("GET /eapi/v1/mark "));
        stream
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n[]",
            )
            .await
            .unwrap();
    });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let service = BinanceRestGatewayService::with_all_bases(
        Arc::new(SharedBinanceRestGateway::default()),
        reqwest::Client::builder().no_proxy().build().unwrap(),
        "http://127.0.0.1:9",
        "http://127.0.0.1:9",
        format!("http://{upstream_address}"),
    );
    let gateway_task = tokio::spawn(async move {
        axum::serve(listener, service.router()).await.unwrap();
    });

    let response = reqwest::Client::new()
        .post(format!("http://{address}/v1/request"))
        .json(&LocalGatewayRequest {
            market: trading_infra::binance_rest_gateway_service::BinanceRestMarket::Options,
            caller_id: "options-service-test".to_string(),
            path: "/eapi/v1/mark".to_string(),
            query: Default::default(),
            class: trading_infra::binance_rest_gateway::RestRequestClass::HistoricalResearch,
            cache_ttl_ms: 0,
            timeout_ms: Some(1_000),
        })
        .send()
        .await
        .unwrap();
    assert!(response.status().is_success());

    upstream_task.await.unwrap();
    gateway_task.abort();
}

#[tokio::test]
async fn cache_and_418_cooldown_are_shared_across_local_clients() {
    let upstream = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_address = upstream.local_addr().unwrap();
    let requests = Arc::new(AtomicUsize::new(0));
    let request_count = Arc::clone(&requests);
    let upstream_task = tokio::spawn(async move {
        while let Ok(Ok((mut stream, _))) =
            tokio::time::timeout(Duration::from_millis(600), upstream.accept()).await
        {
            let current = request_count.fetch_add(1, Ordering::SeqCst);
            let mut request = [0_u8; 2_048];
            let _ = stream.read(&mut request).await;
            let response: &[u8] = if current == 0 {
                b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}"
            } else {
                b"HTTP/1.1 418 I'm a teapot\r\nRetry-After: 60\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            };
            stream.write_all(response).await.unwrap();
        }
    });
    let (base, gateway_task) = start_gateway(format!("http://{upstream_address}")).await;
    let request = LocalGatewayRequest {
        market: Default::default(),
        caller_id: "cache-test".to_string(),
        path: "/fapi/v1/openInterest".to_string(),
        query: [("symbol".to_string(), "BTCUSDT".to_string())].into(),
        class: trading_infra::binance_rest_gateway::RestRequestClass::OpenInterest,
        cache_ttl_ms: 100,
        timeout_ms: Some(1_000),
    };

    let first_client = reqwest::Client::new();
    assert!(
        first_client
            .post(format!("{base}/v1/request"))
            .json(&request)
            .send()
            .await
            .unwrap()
            .status()
            .is_success()
    );
    assert!(
        reqwest::Client::new()
            .post(format!("{base}/v1/request"))
            .json(&request)
            .send()
            .await
            .unwrap()
            .status()
            .is_success()
    );
    assert_eq!(
        requests.load(Ordering::SeqCst),
        1,
        "second client must use shared cache"
    );

    tokio::time::sleep(Duration::from_millis(120)).await;
    assert_eq!(
        first_client
            .post(format!("{base}/v1/request"))
            .json(&request)
            .send()
            .await
            .unwrap()
            .status(),
        reqwest::StatusCode::BAD_GATEWAY
    );
    assert_eq!(
        reqwest::Client::new()
            .post(format!("{base}/v1/request"))
            .json(&request)
            .send()
            .await
            .unwrap()
            .status(),
        reqwest::StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(
        requests.load(Ordering::SeqCst),
        2,
        "cooldown must block the fourth request locally"
    );

    gateway_task.abort();
    upstream_task.await.unwrap();
}

#[tokio::test]
async fn shared_weight_budget_blocks_a_distinct_request_before_upstream() {
    let upstream = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_address = upstream.local_addr().unwrap();
    let requests = Arc::new(AtomicUsize::new(0));
    let request_count = Arc::clone(&requests);
    let upstream_task = tokio::spawn(async move {
        while let Ok(Ok((mut stream, _))) =
            tokio::time::timeout(Duration::from_millis(600), upstream.accept()).await
        {
            request_count.fetch_add(1, Ordering::SeqCst);
            let mut request = [0_u8; 2_048];
            let _ = stream.read(&mut request).await;
            stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
                )
                .await
                .unwrap();
        }
    });

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let service = BinanceRestGatewayService::new(
        Arc::new(SharedBinanceRestGateway::with_weight_limit_per_minute(20)),
        reqwest::Client::builder().no_proxy().build().unwrap(),
        format!("http://{upstream_address}"),
    );
    let gateway_task = tokio::spawn(async move {
        axum::serve(listener, service.router()).await.unwrap();
    });
    let base = format!("http://{address}");
    let client = reqwest::Client::new();

    for (from_id, expected) in [("1", true), ("2", false)] {
        let response = client
            .post(format!("{base}/v1/request"))
            .json(&LocalGatewayRequest {
                market: Default::default(),
                caller_id: "budget-test".to_string(),
                path: "/fapi/v1/aggTrades".to_string(),
                query: [
                    ("symbol".to_string(), "BTCUSDT".to_string()),
                    ("fromId".to_string(), from_id.to_string()),
                ]
                .into(),
                class: trading_infra::binance_rest_gateway::RestRequestClass::AggTradeRecovery,
                cache_ttl_ms: 0,
                timeout_ms: Some(1_000),
            })
            .send()
            .await
            .unwrap();
        assert_eq!(response.status().is_success(), expected);
    }
    assert_eq!(requests.load(Ordering::SeqCst), 1);

    gateway_task.abort();
    upstream_task.await.unwrap();
}

#[tokio::test]
async fn binance_reported_weight_blocks_the_next_request_before_upstream() {
    let upstream = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_address = upstream.local_addr().unwrap();
    let requests = Arc::new(AtomicUsize::new(0));
    let request_count = Arc::clone(&requests);
    let upstream_task = tokio::spawn(async move {
        while let Ok(Ok((mut stream, _))) =
            tokio::time::timeout(Duration::from_millis(600), upstream.accept()).await
        {
            request_count.fetch_add(1, Ordering::SeqCst);
            let mut request = [0_u8; 2_048];
            let _ = stream.read(&mut request).await;
            stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nX-MBX-USED-WEIGHT-1M: 995\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
                )
                .await
                .unwrap();
        }
    });

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let service = BinanceRestGatewayService::new(
        Arc::new(SharedBinanceRestGateway::with_weight_limit_per_minute(
            1_000,
        )),
        reqwest::Client::builder().no_proxy().build().unwrap(),
        format!("http://{upstream_address}"),
    );
    let gateway_task = tokio::spawn(async move {
        axum::serve(listener, service.router()).await.unwrap();
    });
    let base = format!("http://{address}");
    let client = reqwest::Client::new();

    let first = client
        .post(format!("{base}/v1/request"))
        .json(&LocalGatewayRequest {
            market: Default::default(),
            caller_id: "reported-weight-test".to_string(),
            path: "/fapi/v1/openInterest".to_string(),
            query: [("symbol".to_string(), "BTCUSDT".to_string())].into(),
            class: trading_infra::binance_rest_gateway::RestRequestClass::OpenInterest,
            cache_ttl_ms: 0,
            timeout_ms: Some(1_000),
        })
        .send()
        .await
        .unwrap();
    assert!(first.status().is_success());

    let second = client
        .post(format!("{base}/v1/request"))
        .json(&LocalGatewayRequest {
            market: Default::default(),
            caller_id: "reported-weight-test".to_string(),
            path: "/fapi/v1/depth".to_string(),
            query: [
                ("symbol".to_string(), "BTCUSDT".to_string()),
                ("limit".to_string(), "1000".to_string()),
            ]
            .into(),
            class: trading_infra::binance_rest_gateway::RestRequestClass::DepthResync,
            cache_ttl_ms: 0,
            timeout_ms: Some(1_000),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(second.status(), reqwest::StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(requests.load(Ordering::SeqCst), 1);

    let status: serde_json::Value = client
        .get(format!("{base}/v1/status"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(status["reported_weight_1m"], 995);
    assert_eq!(status["effective_weight_1m"], 995);

    gateway_task.abort();
    upstream_task.await.unwrap();
}

#[tokio::test]
async fn gateway_applies_a_hard_timeout_when_the_caller_omits_one() {
    let upstream = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_address = upstream.local_addr().unwrap();
    let upstream_task = tokio::spawn(async move {
        let (_stream, _) = upstream.accept().await.unwrap();
        tokio::time::sleep(Duration::from_secs(1)).await;
    });
    let gateway = SharedBinanceRestGateway::with_policy(1_200, Duration::from_millis(50));

    let result = gateway
        .get(
            &reqwest::Client::builder().no_proxy().build().unwrap(),
            &format!("http://{upstream_address}/fapi/v1/continuousKlines"),
            &[],
            trading_infra::binance_rest_gateway::RestRequestClass::Kline,
            Duration::ZERO,
            None,
            "timeout test",
        )
        .await;

    assert!(result.is_err());
    assert!(format!("{:#}", result.unwrap_err()).contains("timed out"));
    upstream_task.abort();
}

fn unique_state_path(label: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "trading-system-{label}-{}-{}.json",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap()
    ))
}

#[tokio::test]
async fn http_418_cooldown_survives_gateway_restart_without_touching_upstream() {
    let upstream = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_address = upstream.local_addr().unwrap();
    let requests = Arc::new(AtomicUsize::new(0));
    let request_count = Arc::clone(&requests);
    let upstream_task = tokio::spawn(async move {
        while let Ok(Ok((mut stream, _))) =
            tokio::time::timeout(Duration::from_millis(500), upstream.accept()).await
        {
            request_count.fetch_add(1, Ordering::SeqCst);
            let mut request = [0_u8; 2_048];
            let _ = stream.read(&mut request).await;
            stream
                .write_all(
                    b"HTTP/1.1 418 I'm a teapot\r\nRetry-After: 60\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .await
                .unwrap();
        }
    });
    let state_path = unique_state_path("gateway-cooldown-restart");
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let first =
        SharedBinanceRestGateway::with_persistent_state(1_200, Duration::from_secs(1), &state_path);
    assert!(
        first
            .get(
                &client,
                &format!("http://{upstream_address}/fapi/v1/openInterest"),
                &[("symbol".to_string(), "BTCUSDT".to_string())],
                trading_infra::binance_rest_gateway::RestRequestClass::OpenInterest,
                Duration::ZERO,
                None,
                "first gateway",
            )
            .await
            .is_err()
    );
    drop(first);

    let restarted =
        SharedBinanceRestGateway::with_persistent_state(1_200, Duration::from_secs(1), &state_path);
    let error = restarted
        .get(
            &client,
            &format!("http://{upstream_address}/fapi/v1/depth"),
            &[("symbol".to_string(), "BTCUSDT".to_string())],
            trading_infra::binance_rest_gateway::RestRequestClass::DepthResync,
            Duration::ZERO,
            None,
            "restarted gateway",
        )
        .await
        .expect_err("persisted cooldown must fail before an upstream request");

    assert!(format!("{error:#}").contains("cooldown"));
    upstream_task.await.unwrap();
    assert_eq!(requests.load(Ordering::SeqCst), 1);
    let _ = fs::remove_file(state_path);
}

#[tokio::test]
async fn corrupt_cooldown_state_fails_conservatively_and_is_visible() {
    let state_path = unique_state_path("gateway-corrupt-cooldown");
    fs::write(&state_path, b"not-json").unwrap();

    let gateway =
        SharedBinanceRestGateway::with_persistent_state(1_200, Duration::from_secs(1), &state_path);
    let status = gateway.status().await;

    assert_eq!(status.cooldown_reason.as_deref(), Some("http_429"));
    assert!(status.cooldown_until_ms.is_some());
    assert!(status.cooldown_persistence_error.is_some());
    let _ = fs::remove_file(state_path);
}

#[tokio::test]
async fn status_attributes_upstream_requests_and_cache_hits_to_caller() {
    let upstream = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_address = upstream.local_addr().unwrap();
    let upstream_task = tokio::spawn(async move {
        let (mut stream, _) = upstream.accept().await.unwrap();
        let mut request = [0_u8; 2_048];
        let _ = stream.read(&mut request).await;
        stream
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
            )
            .await
            .unwrap();
    });
    let (base, gateway_task) = start_gateway(format!("http://{upstream_address}")).await;
    let client = reqwest::Client::new();
    let request = LocalGatewayRequest {
        market: Default::default(),
        caller_id: "liquidity-live".to_string(),
        path: "/fapi/v1/openInterest".to_string(),
        query: [("symbol".to_string(), "BTCUSDT".to_string())].into(),
        class: trading_infra::binance_rest_gateway::RestRequestClass::OpenInterest,
        cache_ttl_ms: 5_000,
        timeout_ms: Some(1_000),
    };
    for _ in 0..2 {
        assert!(
            client
                .post(format!("{base}/v1/request"))
                .json(&request)
                .send()
                .await
                .unwrap()
                .status()
                .is_success()
        );
    }
    let status: serde_json::Value = client
        .get(format!("{base}/v1/status"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    assert_eq!(status["callers"]["liquidity-live"]["upstream_requests"], 1);
    assert_eq!(status["callers"]["liquidity-live"]["cache_hits"], 1);
    assert_eq!(status["callers"]["liquidity-live"]["estimated_weight"], 1);
    upstream_task.await.unwrap();
    gateway_task.abort();
}
