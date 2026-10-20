pub use crate::liquidity_http::{app, serve, serve_on_listener_until};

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
            LiquidityLatencySnapshot, LiquidityServiceHealthV1, MarketClockSnapshot,
        },
    };
    use tokio::sync::{broadcast, watch};
    use trading_core::liquidity_wall_v2::LiquidityApiSnapshotV2;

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
            closed_kline_health: Default::default(),
            signal_age_ms: None,
            is_execution_grade: false,
            book_ticker: None,
            recent_agg_trades: Vec::new(),
            depth_behavior: None,
            depth_behavior_health: Default::default(),
            open_interest: crate::open_interest::OpenInterestSnapshotV1::default(),
            ten_minute_pricing: None,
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
    async fn wall_v2_snapshot_route_returns_explicit_unavailable_contract_before_warmup() {
        let app = app(test_handle());
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/v2/liquidity/snapshot")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");

        assert_eq!(response.status(), axum::http::StatusCode::OK);
        assert_eq!(
            response
                .headers()
                .get("x-trading-depth-capability")
                .and_then(|value| value.to_str().ok()),
            Some("continuous-local-clock-v1")
        );
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body");
        let snapshot: LiquidityApiSnapshotV2 = serde_json::from_slice(&body).expect("json");
        assert_eq!(snapshot.schema_version, "liquidity_api_snapshot.v2");
        assert!(!snapshot.warmed_up);
        assert!(!snapshot.depth_sequence_continuous);
        assert!(snapshot.walls.is_empty());
        let json: serde_json::Value = serde_json::from_slice(&body).expect("json value");
        for field in [
            "depth_age_ms",
            "book_ticker_age_ms",
            "agg_trade_age_ms",
            "pending_attributions",
            "persistence_paused_low_disk",
            "persistence_available_bytes",
            "persistence_last_error",
        ] {
            assert!(json.get(field).is_some(), "V2 snapshot is missing {field}");
        }
    }

    #[tokio::test]
    async fn wall_v2_health_route_exposes_warmup_continuity_and_persistence_state() {
        let app = app(test_handle());
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/v2/liquidity/health")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), axum::http::StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body");
        let health: serde_json::Value = serde_json::from_slice(&body).expect("health json");
        assert_eq!(health["schema_version"], "liquidity_health.v2");
        for field in [
            "wall_engine_warmed_up",
            "depth_sequence_continuous",
            "trustworthy_bid_coverage_bps",
            "trustworthy_ask_coverage_bps",
            "latest_topology_observed_at",
            "depth_age_ms",
            "book_ticker_age_ms",
            "agg_trade_age_ms",
            "pending_attributions",
            "persistence_paused_low_disk",
            "persistence_available_bytes",
            "persistence_last_error",
        ] {
            assert!(health.get(field).is_some(), "V2 health is missing {field}");
        }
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
        let health_json: serde_json::Value = serde_json::from_slice(&body).expect("health json");
        for field in [
            "last_closed_kline_age_ms",
            "closed_kline_gap_count_10m",
            "kline_seed_in_flight",
            "kline_seed_last_success_at",
            "kline_seed_last_error",
            "depth_behavior_health",
        ] {
            assert!(
                health_json.get(field).is_some(),
                "health response is missing {field}"
            );
        }
        let health: LiquidityServiceHealthV1 = serde_json::from_slice(&body).expect("json");
        assert_eq!(health.symbol, "BTCUSDT");
        assert!(!health.latest_execution_grade);
        assert!(!health.high_confidence_ready);
        assert!(health.missing_feeds.contains(&"book_ticker".to_string()));
        assert_eq!(health.max_orderbook_age_ms, Some(1000));
        assert_eq!(
            health.depth_behavior_health.status,
            trading_core::liquidity_microstructure::DepthBehaviorAvailabilityV1::WarmingUp
        );
        assert!(!health.depth_behavior_health.ready);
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
