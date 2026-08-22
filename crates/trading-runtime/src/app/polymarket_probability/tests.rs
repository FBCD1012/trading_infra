use std::{collections::HashMap, io};

use crate::exchange::polymarket_ws::{
    BestBidAskEvent, BookEvent, LastTradeEvent, MarketEvent, PriceChangeEvent, PriceLevelChange,
    ProbabilityLevel,
};

use super::{
    ProbabilityQuote, ProbabilityTape, ProbabilityTapeRow, RestBatchResult, RestRefreshScheduler,
    TapeRowKind, await_session_disconnect, discovery_delay_secs, drain_probability_storage,
    format_disconnect_reason, gamma_retry_delay, gamma_status_is_retryable,
    handle_rest_batch_result, is_recoverable_websocket_disconnect, p95_rest_latency_ms,
    preserve_active_assets_when_refresh_is_partial, websocket_disconnect_should_warn,
};

#[tokio::test]
async fn shutdown_drain_flushes_pending_probability_rows_and_maintenance() {
    let path = std::env::temp_dir().join(format!(
        "polymarket-shutdown-drain-{}-{}.csv",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    let mut pending_rows = vec![
        ProbabilityTapeRow {
            received_at_ms: 2,
            event_at_ms: 1,
            lag_ms: 1,
            kind: TapeRowKind::Quote,
            market: "btc".into(),
            asset_id: "asset".into(),
            label: "up".into(),
            side: "buy".into(),
            probability: Some(0.6),
            size: Some(10.0),
            best_bid: Some(0.59),
            best_ask: Some(0.61),
            mid_probability: Some(0.6),
            spread: Some(0.02),
            trade_side: String::new(),
            fee_rate_bps: None,
            book_hash: "book".into(),
        }
        .fields(),
    ];
    let (maintenance, maintenance_worker) = crate::storage::StorageMaintenance::start(2);

    drain_probability_storage(&path, &mut pending_rows, maintenance, maintenance_worker)
        .await
        .unwrap();

    assert!(pending_rows.is_empty());
    let written = std::fs::read_to_string(&path).unwrap();
    assert!(written.contains(ProbabilityTapeRow::HEADER));
    assert!(written.contains(",quote,btc,asset,up,buy,"));
    let _ = std::fs::remove_file(path);
}

fn adaptive_discovery_config() -> crate::config::PolymarketConfig {
    crate::config::PolymarketConfig {
        auto_markets: vec![crate::config::PolymarketAutoMarketConfig {
            event_slug_prefix: "btc-updown-5m".into(),
            contract_horizon_secs: 300,
        }],
        discovery_refresh_secs: 60,
        discovery_rollover_refresh_secs: 5,
        discovery_rollover_lead_secs: 45,
        discovery_rollover_grace_secs: 30,
        ..crate::config::PolymarketConfig::default()
    }
}

#[test]
fn gamma_retry_uses_two_short_backoffs_for_three_attempts() {
    assert_eq!(
        gamma_retry_delay(1),
        Some(std::time::Duration::from_millis(200))
    );
    assert_eq!(
        gamma_retry_delay(2),
        Some(std::time::Duration::from_millis(500))
    );
    assert_eq!(gamma_retry_delay(3), None);
}

#[test]
fn gamma_retry_accepts_rate_limit_and_server_errors_only() {
    assert!(gamma_status_is_retryable(
        reqwest::StatusCode::TOO_MANY_REQUESTS
    ));
    assert!(gamma_status_is_retryable(reqwest::StatusCode::BAD_GATEWAY));
    assert!(!gamma_status_is_retryable(reqwest::StatusCode::NOT_FOUND));
}

#[test]
fn adaptive_discovery_uses_normal_interval_outside_rollover_window() {
    assert_eq!(discovery_delay_secs(&adaptive_discovery_config(), 100), 60);
    assert_eq!(discovery_delay_secs(&adaptive_discovery_config(), 331), 60);
}

#[test]
fn adaptive_discovery_accelerates_before_and_after_rollover() {
    let config = adaptive_discovery_config();

    assert_eq!(discovery_delay_secs(&config, 255), 5);
    assert_eq!(discovery_delay_secs(&config, 300), 5);
    assert_eq!(discovery_delay_secs(&config, 330), 5);
}

#[test]
fn adaptive_discovery_wakes_at_fast_window_without_oversleeping_rollover() {
    let config = adaptive_discovery_config();

    assert_eq!(discovery_delay_secs(&config, 240), 15);
    assert_eq!(discovery_delay_secs(&config, 250), 5);
    assert_eq!(discovery_delay_secs(&config, 254), 1);
}

#[test]
fn adaptive_discovery_checks_every_configured_horizon() {
    let mut config = adaptive_discovery_config();
    config.auto_markets = vec![crate::config::PolymarketAutoMarketConfig {
        event_slug_prefix: "btc-updown-15m".into(),
        contract_horizon_secs: 900,
    }];

    assert_eq!(discovery_delay_secs(&config, 870), 5);
}

#[test]
fn adaptive_discovery_can_disable_rollover_windows_and_clamps_intervals() {
    let mut config = adaptive_discovery_config();
    config.discovery_rollover_lead_secs = 0;
    config.discovery_rollover_grace_secs = 0;
    assert_eq!(discovery_delay_secs(&config, 299), 60);

    config.discovery_refresh_secs = 1;
    assert_eq!(discovery_delay_secs(&config, 100), 5);

    config.discovery_rollover_lead_secs = 45;
    config.discovery_rollover_refresh_secs = 1;
    assert_eq!(discovery_delay_secs(&config, 299), 5);
}

fn rest_test_config() -> crate::config::PolymarketConfig {
    crate::config::PolymarketConfig {
        rest_batch_initial_size: 8,
        rest_batch_min_size: 4,
        rest_batch_max_size: 12,
        rest_max_concurrency: 2,
        rest_midpoint_interval_ms: 1_000,
        rest_next_interval_ms: 3_000,
        rest_target_interval_ms: 7_500,
        rest_ws_fresh_ms: 1_500,
        rest_degraded_latency_ms: 2_000,
        rest_recovery_successes: 5,
        ..crate::config::PolymarketConfig::default()
    }
}

#[test]
fn rest_batch_interval_latency_uses_nearest_rank_p95() {
    assert_eq!(p95_rest_latency_ms(&[]), 0);
    assert_eq!(p95_rest_latency_ms(&[100, 300, 200]), 300);
    assert_eq!(p95_rest_latency_ms(&(1..=20).collect::<Vec<_>>()), 19);
}

fn rest_asset(
    asset_id: &str,
    kind: crate::config::PolymarketContractKind,
    horizon_secs: u64,
    start_ms: i64,
    end_ms: i64,
) -> crate::config::PolymarketAssetConfig {
    crate::config::PolymarketAssetConfig {
        asset_id: asset_id.into(),
        contract_kind: kind,
        contract_horizon_secs: Some(horizon_secs),
        contract_start_time_ms: Some(start_ms),
        contract_end_time_ms: Some(end_ms),
        ..crate::config::PolymarketAssetConfig::default()
    }
}

fn rest_quote(source: &str, received_at_ms: i64) -> ProbabilityQuote {
    ProbabilityQuote {
        source: source.into(),
        received_at_ms,
        ..ProbabilityQuote::default()
    }
}

#[test]
fn rest_scheduler_prioritizes_active_short_contracts_and_batches_them() {
    let now_ms = 100_000;
    let assets = vec![
        rest_asset(
            "target",
            crate::config::PolymarketContractKind::Touch,
            86_400,
            0,
            200_000,
        ),
        rest_asset(
            "next",
            crate::config::PolymarketContractKind::Directional,
            300,
            101_000,
            131_000,
        ),
        rest_asset(
            "active",
            crate::config::PolymarketContractKind::Directional,
            300,
            90_000,
            120_000,
        ),
    ];
    let mut scheduler = RestRefreshScheduler::new(&rest_test_config());

    let plans = scheduler.plan_batches(&assets, &HashMap::new(), now_ms);
    let scheduled = plans
        .iter()
        .flat_map(|plan| plan.asset_ids.iter().map(String::as_str))
        .collect::<Vec<_>>();

    assert_eq!(scheduled, vec!["active", "next"]);
    assert_eq!(plans.len(), 2);
    assert!(plans.iter().all(|plan| plan.asset_ids.len() <= 8));

    for plan in &plans {
        scheduler.mark_success(&plan.asset_ids, 500);
    }
    let next_cycle = scheduler.plan_batches(&assets, &HashMap::new(), now_ms + 1);
    assert_eq!(next_cycle[0].asset_ids, vec!["target"]);
}

#[test]
fn rest_scheduler_skips_assets_with_fresh_websocket_quotes() {
    let now_ms = 100_000;
    let assets = ["fresh", "stale", "rest", "missing"]
        .into_iter()
        .map(|id| {
            rest_asset(
                id,
                crate::config::PolymarketContractKind::Directional,
                300,
                90_000,
                120_000,
            )
        })
        .collect::<Vec<_>>();
    let quotes = HashMap::from([
        ("fresh".into(), rest_quote("websocket", 99_000)),
        ("stale".into(), rest_quote("websocket", 97_000)),
        ("rest".into(), rest_quote("rest_midpoint", 99_000)),
    ]);
    let mut scheduler = RestRefreshScheduler::new(&rest_test_config());

    let scheduled = scheduler
        .plan_batches(&assets, &quotes, now_ms)
        .into_iter()
        .flat_map(|plan| plan.asset_ids)
        .collect::<std::collections::HashSet<_>>();

    assert!(!scheduled.contains("fresh"));
    assert_eq!(scheduled.len(), 3);
    assert!(scheduled.contains("stale"));
    assert!(scheduled.contains("rest"));
    assert!(scheduled.contains("missing"));
}

#[test]
fn rest_scheduler_reserves_capacity_for_active_contract_recovery() {
    let now_ms = 100_000;
    let mut assets = (0..16)
        .map(|index| {
            rest_asset(
                &format!("target-{index}"),
                crate::config::PolymarketContractKind::Touch,
                86_400,
                0,
                200_000,
            )
        })
        .collect::<Vec<_>>();
    assets.push(rest_asset(
        "active",
        crate::config::PolymarketContractKind::Directional,
        300,
        90_000,
        120_000,
    ));
    let mut scheduler = RestRefreshScheduler::new(&rest_test_config());
    let quotes = HashMap::from([("active".into(), rest_quote("websocket", now_ms))]);

    let target_plans = scheduler.plan_batches(&assets, &quotes, now_ms);
    assert_eq!(target_plans.len(), 1);

    let active_plans = scheduler.plan_batches(&assets, &HashMap::new(), now_ms + 1_501);
    assert_eq!(active_plans.len(), 1);
    assert_eq!(active_plans[0].asset_ids, vec!["active"]);
}

#[test]
fn rest_scheduler_uses_full_concurrency_for_target_only_collection() {
    let now_ms = 100_000;
    let targets = (0..16)
        .map(|index| {
            rest_asset(
                &format!("target-{index}"),
                crate::config::PolymarketContractKind::Touch,
                86_400,
                0,
                200_000,
            )
        })
        .collect::<Vec<_>>();
    let mut scheduler = RestRefreshScheduler::new(&rest_test_config());

    let plans = scheduler.plan_batches(&targets, &HashMap::new(), now_ms);

    assert_eq!(plans.len(), 2);
    assert_eq!(
        plans.iter().map(|plan| plan.asset_ids.len()).sum::<usize>(),
        16
    );
}

#[test]
fn unclassified_manual_asset_keeps_fast_fallback_priority() {
    let asset = crate::config::PolymarketAssetConfig {
        asset_id: "manual-token".into(),
        ..crate::config::PolymarketAssetConfig::default()
    };

    assert_eq!(
        super::rest_priority(&asset, 100_000),
        super::RestPriority::ActiveDirectional
    );
}

#[test]
fn manual_directional_asset_without_explicit_kind_keeps_fast_fallback_priority() {
    let asset = crate::config::PolymarketAssetConfig {
        asset_id: "manual-up-token".into(),
        supports_direction: Some(crate::config::PolymarketSignalDirection::Long),
        contract_horizon_secs: Some(300),
        contract_start_time_ms: Some(90_000),
        contract_end_time_ms: Some(120_000),
        ..crate::config::PolymarketAssetConfig::default()
    };

    assert_eq!(
        super::rest_priority(&asset, 100_000),
        super::RestPriority::ActiveDirectional
    );
}

#[test]
fn rest_scheduler_shrinks_after_degraded_result_and_recovers_gradually() {
    let mut scheduler = RestRefreshScheduler::new(&rest_test_config());
    assert_eq!(scheduler.batch_size, 8);

    scheduler.mark_failure(&["failed".into()], 100_000);
    assert_eq!(scheduler.batch_size, 4);

    for _ in 0..5 {
        scheduler.mark_success(&[], 500);
    }
    assert_eq!(scheduler.batch_size, 5);
}

#[test]
fn rest_scheduler_retries_only_failed_batch_after_backoff() {
    let now_ms = 100_000;
    let assets = (0..9)
        .map(|index| {
            rest_asset(
                &format!("asset-{index}"),
                crate::config::PolymarketContractKind::Directional,
                300,
                90_000,
                120_000,
            )
        })
        .collect::<Vec<_>>();
    let mut scheduler = RestRefreshScheduler::new(&rest_test_config());
    let plans = scheduler.plan_batches(&assets, &HashMap::new(), now_ms);
    assert_eq!(plans.len(), 2);

    scheduler.mark_success(&plans[0].asset_ids, 500);
    scheduler.mark_failure(&plans[1].asset_ids, now_ms);

    assert!(
        scheduler
            .plan_batches(&assets, &HashMap::new(), now_ms + 100)
            .is_empty()
    );
    let retry_ids = scheduler
        .plan_batches(&assets, &HashMap::new(), now_ms + 600)
        .into_iter()
        .flat_map(|plan| plan.asset_ids)
        .collect::<Vec<_>>();
    assert_eq!(retry_ids, plans[1].asset_ids);
}

#[test]
fn rest_batch_result_isolates_failure_to_its_requested_assets() {
    let now_ms = 100_000;
    let assets = (0..9)
        .map(|index| {
            rest_asset(
                &format!("asset-{index}"),
                crate::config::PolymarketContractKind::Directional,
                300,
                90_000,
                120_000,
            )
        })
        .collect::<Vec<_>>();
    let labels = assets
        .iter()
        .map(|asset| (asset.asset_id.clone(), asset.asset_id.clone()))
        .collect();
    let mut tape = ProbabilityTape::new(labels, false);
    let mut config = rest_test_config();
    config.rest_midpoint_interval_ms = 3_000;
    let mut scheduler = RestRefreshScheduler::new(&config);
    let plans = scheduler.plan_batches(&assets, &HashMap::new(), now_ms);

    handle_rest_batch_result(
        &mut scheduler,
        &mut tape,
        RestBatchResult {
            asset_ids: plans[0].asset_ids.clone(),
            request_started_at_ms: now_ms,
            completed_at_ms: now_ms + 500,
            result: Ok(plans[0]
                .asset_ids
                .iter()
                .map(|asset_id| super::RestMidpointQuote {
                    asset_id: asset_id.clone(),
                    mid_probability: 0.5,
                })
                .collect()),
        },
    )
    .expect("successful batch");
    assert!(
        handle_rest_batch_result(
            &mut scheduler,
            &mut tape,
            RestBatchResult {
                asset_ids: plans[1].asset_ids.clone(),
                request_started_at_ms: now_ms,
                completed_at_ms: now_ms + 600,
                result: Err(anyhow::anyhow!("timeout")),
            },
        )
        .is_err()
    );

    let retry_ids = scheduler
        .plan_batches(&assets, &HashMap::new(), now_ms + 1_200)
        .into_iter()
        .flat_map(|plan| plan.asset_ids)
        .collect::<Vec<_>>();
    assert_eq!(retry_ids, plans[1].asset_ids);
}

#[test]
fn rest_batch_partial_response_retries_only_missing_assets() {
    let now_ms = 100_000;
    let assets = vec![
        rest_asset(
            "returned",
            crate::config::PolymarketContractKind::Directional,
            300,
            90_000,
            120_000,
        ),
        rest_asset(
            "missing",
            crate::config::PolymarketContractKind::Directional,
            300,
            90_000,
            120_000,
        ),
    ];
    let labels = assets
        .iter()
        .map(|asset| (asset.asset_id.clone(), asset.asset_id.clone()))
        .collect();
    let mut tape = ProbabilityTape::new(labels, false);
    let mut scheduler = RestRefreshScheduler::new(&rest_test_config());
    let plan = scheduler
        .plan_batches(&assets, &HashMap::new(), now_ms)
        .remove(0);

    let outcome = handle_rest_batch_result(
        &mut scheduler,
        &mut tape,
        RestBatchResult {
            asset_ids: plan.asset_ids,
            request_started_at_ms: now_ms,
            completed_at_ms: now_ms + 500,
            result: Ok(vec![super::RestMidpointQuote {
                asset_id: "returned".into(),
                mid_probability: 0.5,
            }]),
        },
    )
    .expect("partial HTTP response remains usable");

    assert_eq!(outcome.requested_asset_count, 2);
    assert_eq!(outcome.returned_asset_count, 1);
    assert_eq!(outcome.missing_asset_count, 1);
    assert!(!scheduler.retry_count.contains_key("returned"));
    assert!(scheduler.retry_count.contains_key("missing"));
    assert_eq!(scheduler.batch_size, scheduler.batch_min_size);
}

#[test]
fn tls_unexpected_eof_is_a_concise_recoverable_disconnect() {
    let error = anyhow::Error::new(tokio_tungstenite::tungstenite::Error::Io(
            io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "peer closed connection without sending TLS close_notify: https://docs.rs/rustls/latest/rustls/manual",
            ),
        ))
        .context("Polymarket market websocket read failed");

    assert!(is_recoverable_websocket_disconnect(&error));
    let reason = format_disconnect_reason(&error);
    assert!(reason.contains("peer closed connection"));
    assert!(!reason.contains("https://docs.rs"));
}

#[test]
fn websocket_protocol_parse_error_is_not_downgraded() {
    let error = anyhow::Error::new(tokio_tungstenite::tungstenite::Error::Utf8)
        .context("Polymarket market websocket read failed");

    assert!(!is_recoverable_websocket_disconnect(&error));
}

#[tokio::test]
async fn closed_event_channel_preserves_the_session_error() {
    let mut session = tokio::spawn(async {
        Err::<(), _>(anyhow::anyhow!(
            "Polymarket market websocket closed by peer"
        ))
    });

    let error = await_session_disconnect(&mut session)
        .await
        .expect_err("session error must be retained");

    assert!(error.to_string().contains("closed by peer"));
    assert!(!error.to_string().contains("event channel closed"));
}

#[test]
fn clean_remote_close_and_idle_timeout_are_recoverable() {
    assert!(is_recoverable_websocket_disconnect(&anyhow::anyhow!(
        "Polymarket market websocket closed"
    )));
    assert!(is_recoverable_websocket_disconnect(&anyhow::anyhow!(
        "Polymarket market websocket idle for 30000ms"
    )));
}

#[test]
fn websocket_timeout_is_recoverable() {
    let error = anyhow::Error::new(tokio_tungstenite::tungstenite::Error::Io(io::Error::new(
        io::ErrorKind::TimedOut,
        "TLS handshake timed out",
    )));

    assert!(is_recoverable_websocket_disconnect(&error));
}

#[test]
fn recoverable_websocket_startup_failures_warn_only_after_repeating() {
    assert!(!websocket_disconnect_should_warn(true, 1));
    assert!(!websocket_disconnect_should_warn(true, 2));
    assert!(websocket_disconnect_should_warn(true, 3));
    assert!(websocket_disconnect_should_warn(false, 1));
}

#[test]
fn partial_refresh_preserves_active_last_known_assets() {
    let now_ms = 100_000;
    let previous = vec![
        crate::config::PolymarketAssetConfig {
            asset_id: "active-target".into(),
            contract_kind: crate::config::PolymarketContractKind::TerminalAbove,
            contract_end_time_ms: Some(200_000),
            ..crate::config::PolymarketAssetConfig::default()
        },
        crate::config::PolymarketAssetConfig {
            asset_id: "expired-target".into(),
            contract_kind: crate::config::PolymarketContractKind::Touch,
            contract_end_time_ms: Some(90_000),
            ..crate::config::PolymarketAssetConfig::default()
        },
    ];
    let mut refreshed = vec![crate::config::PolymarketAssetConfig {
        asset_id: "current-up".into(),
        contract_kind: crate::config::PolymarketContractKind::Directional,
        contract_end_time_ms: Some(200_000),
        ..crate::config::PolymarketAssetConfig::default()
    }];

    preserve_active_assets_when_refresh_is_partial(&mut refreshed, &previous, now_ms);

    assert!(
        refreshed
            .iter()
            .any(|asset| asset.asset_id == "active-target")
    );
    assert!(
        !refreshed
            .iter()
            .any(|asset| asset.asset_id == "expired-target")
    );
}

#[test]
fn partial_refresh_preserves_active_directional_assets_but_drops_expired_ones() {
    let now_ms = 100_000;
    let previous = vec![
        crate::config::PolymarketAssetConfig {
            asset_id: "active-directional".into(),
            contract_kind: crate::config::PolymarketContractKind::Directional,
            contract_end_time_ms: Some(200_000),
            ..crate::config::PolymarketAssetConfig::default()
        },
        crate::config::PolymarketAssetConfig {
            asset_id: "expired-directional".into(),
            contract_kind: crate::config::PolymarketContractKind::Directional,
            contract_end_time_ms: Some(90_000),
            ..crate::config::PolymarketAssetConfig::default()
        },
    ];
    let mut refreshed = Vec::new();

    preserve_active_assets_when_refresh_is_partial(&mut refreshed, &previous, now_ms);

    assert!(
        refreshed
            .iter()
            .any(|asset| asset.asset_id == "active-directional")
    );
    assert!(
        !refreshed
            .iter()
            .any(|asset| asset.asset_id == "expired-directional")
    );
}

#[test]
fn partial_target_refresh_preserves_other_active_target_assets() {
    let now_ms = 100_000;
    let previous = vec![
        crate::config::PolymarketAssetConfig {
            asset_id: "target-a".into(),
            contract_kind: crate::config::PolymarketContractKind::TerminalAbove,
            contract_end_time_ms: Some(200_000),
            ..crate::config::PolymarketAssetConfig::default()
        },
        crate::config::PolymarketAssetConfig {
            asset_id: "target-b".into(),
            contract_kind: crate::config::PolymarketContractKind::Touch,
            contract_end_time_ms: Some(200_000),
            ..crate::config::PolymarketAssetConfig::default()
        },
    ];
    let mut refreshed = vec![previous[0].clone()];

    preserve_active_assets_when_refresh_is_partial(&mut refreshed, &previous, now_ms);

    assert!(refreshed.iter().any(|asset| asset.asset_id == "target-a"));
    assert!(refreshed.iter().any(|asset| asset.asset_id == "target-b"));
}

#[test]
fn partial_target_refresh_keeps_new_metadata_for_rediscovered_asset() {
    let now_ms = 100_000;
    let previous = vec![crate::config::PolymarketAssetConfig {
        asset_id: "target-a".into(),
        label: "old label".into(),
        contract_kind: crate::config::PolymarketContractKind::TerminalAbove,
        contract_end_time_ms: Some(200_000),
        ..crate::config::PolymarketAssetConfig::default()
    }];
    let mut refreshed = vec![crate::config::PolymarketAssetConfig {
        asset_id: "target-a".into(),
        label: "new label".into(),
        contract_kind: crate::config::PolymarketContractKind::TerminalAbove,
        contract_end_time_ms: Some(220_000),
        ..crate::config::PolymarketAssetConfig::default()
    }];

    preserve_active_assets_when_refresh_is_partial(&mut refreshed, &previous, now_ms);

    assert_eq!(refreshed.len(), 1);
    assert_eq!(refreshed[0].label, "new label");
    assert_eq!(refreshed[0].contract_end_time_ms, Some(220_000));
}

#[test]
fn gamma_event_maps_up_down_tokens_and_contract_clock() {
    let raw = r#"{
            "slug":"btc-updown-5m-1784257500",
            "active":true,
            "closed":false,
            "startTime":"2026-07-17T03:05:00Z",
            "endDate":"2026-07-17T03:10:00Z",
            "markets":[{
                "outcomes":"[\"Up\", \"Down\"]",
                "clobTokenIds":"[\"up-token\", \"down-token\"]",
                "eventStartTime":"2026-07-17T03:05:00Z",
                "endDate":"2026-07-17T03:10:00Z"
            }]
        }"#;

    let assets = super::parse_gamma_event_assets(raw, 300).expect("Gamma event assets");

    assert_eq!(assets.len(), 2);
    assert_eq!(assets[0].asset_id, "up-token");
    assert_eq!(
        assets[0].supports_direction,
        Some(crate::config::PolymarketSignalDirection::Long)
    );
    assert_eq!(assets[1].asset_id, "down-token");
    assert_eq!(
        assets[1].supports_direction,
        Some(crate::config::PolymarketSignalDirection::Short)
    );
    assert_eq!(assets[0].contract_horizon_secs, Some(300));
    assert_eq!(assets[0].contract_start_time_ms, Some(1_784_257_500_000));
    assert_eq!(assets[0].contract_end_time_ms, Some(1_784_257_800_000));
}

#[test]
fn gamma_directional_event_rejects_clock_horizon_mismatch() {
    let raw = r#"{
            "slug":"btc-updown-5m-1784257500",
            "active":true,
            "closed":false,
            "startTime":"2026-07-17T03:05:00Z",
            "endDate":"2026-07-17T03:11:00Z",
            "markets":[{
                "outcomes":"[\"Up\", \"Down\"]",
                "clobTokenIds":"[\"up-token\", \"down-token\"]",
                "eventStartTime":"2026-07-17T03:05:00Z",
                "endDate":"2026-07-17T03:11:00Z"
            }]
        }"#;

    let error = super::parse_gamma_event_assets(raw, 300)
        .expect_err("six minute metadata must not masquerade as a five minute contract");

    assert!(error.to_string().contains("horizon mismatch"));
}

#[test]
fn target_terminal_market_keeps_strike_type_and_yes_no_pair() {
    let raw = r#"{
            "events":[{
                "slug":"bitcoin-price-on-july-17",
                "active":true,
                "closed":false,
                "markets":[{
                    "question":"Will Bitcoin be above $64,000 at 4:00 PM ET?",
                    "conditionId":"condition-terminal",
                    "outcomes":"[\"Yes\", \"No\"]",
                    "clobTokenIds":"[\"terminal-yes\", \"terminal-no\"]",
                    "startDate":"2026-07-17T06:00:00Z",
                    "endDate":"2026-07-17T08:00:00Z",
                    "active":true,
                    "closed":false
                }]
            }]
        }"#;

    let assets = super::parse_gamma_target_search(raw).expect("target assets");

    assert_eq!(assets.len(), 2);
    assert_eq!(assets[0].market_key, "condition-terminal");
    assert_eq!(assets[0].target_price, Some(64_000.0));
    assert_eq!(
        assets[0].contract_kind,
        crate::config::PolymarketContractKind::TerminalAbove
    );
    assert_eq!(assets[0].outcome_label, "Yes");
    assert_eq!(assets[1].outcome_label, "No");
    assert_eq!(assets[0].contract_end_time_ms, Some(1_784_275_200_000));
}

#[test]
fn target_touch_and_terminal_below_are_not_mixed() {
    let raw = r#"{
            "events":[{
                "slug":"bitcoin-targets",
                "active":true,
                "closed":false,
                "markets":[
                    {
                        "question":"Will Bitcoin reach $65,500 before 5 PM ET?",
                        "conditionId":"condition-touch",
                        "outcomes":"[\"Yes\", \"No\"]",
                        "clobTokenIds":"[\"touch-yes\", \"touch-no\"]",
                        "startDate":"2026-07-17T06:00:00Z",
                        "endDate":"2026-07-17T09:00:00Z",
                        "active":true,
                        "closed":false
                    },
                    {
                        "question":"Will BTC be below $62,000 at 5 PM ET?",
                        "conditionId":"condition-below",
                        "outcomes":"[\"Yes\", \"No\"]",
                        "clobTokenIds":"[\"below-yes\", \"below-no\"]",
                        "startDate":"2026-07-17T06:00:00Z",
                        "endDate":"2026-07-17T09:00:00Z",
                        "active":true,
                        "closed":false
                    }
                ]
            }]
        }"#;

    let assets = super::parse_gamma_target_search(raw).expect("target assets");

    assert_eq!(assets.len(), 4);
    assert_eq!(assets[0].target_price, Some(65_500.0));
    assert_eq!(
        assets[0].contract_kind,
        crate::config::PolymarketContractKind::Touch
    );
    assert_eq!(assets[2].target_price, Some(62_000.0));
    assert_eq!(
        assets[2].contract_kind,
        crate::config::PolymarketContractKind::TerminalBelow
    );
}

#[test]
fn target_discovery_rejects_inactive_irrelevant_and_non_binary_markets() {
    let raw = r#"{
            "events":[
                {
                    "slug":"ethereum-target",
                    "active":true,
                    "closed":false,
                    "markets":[{
                        "question":"Will Ethereum be above $4,000?",
                        "conditionId":"eth",
                        "outcomes":"[\"Yes\", \"No\"]",
                        "clobTokenIds":"[\"eth-yes\", \"eth-no\"]",
                        "endDate":"2026-07-17T09:00:00Z",
                        "active":true,
                        "closed":false
                    }]
                },
                {
                    "slug":"bitcoin-closed",
                    "active":false,
                    "closed":true,
                    "markets":[]
                },
                {
                    "slug":"bitcoin-range",
                    "active":true,
                    "closed":false,
                    "markets":[{
                        "question":"Where will Bitcoin trade?",
                        "conditionId":"range",
                        "outcomes":"[\"Low\", \"Mid\", \"High\"]",
                        "clobTokenIds":"[\"low\", \"mid\", \"high\"]",
                        "endDate":"2026-07-17T09:00:00Z",
                        "active":true,
                        "closed":false
                    }]
                }
            ]
        }"#;

    assert!(
        super::parse_gamma_target_search(raw)
            .expect("valid search response")
            .is_empty()
    );
}

#[test]
fn discovery_slugs_cover_current_and_next_contract() {
    assert_eq!(
        super::discovery_slugs("btc-updown-5m", 300, 1_784_257_383),
        vec!["btc-updown-5m-1784257200", "btc-updown-5m-1784257500"]
    );
    assert_eq!(
        super::discovery_slugs("btc-updown-15m", 900, 1_784_257_383),
        vec!["btc-updown-15m-1784257200", "btc-updown-15m-1784258100"]
    );
}

fn labels() -> HashMap<String, String> {
    HashMap::from([("yes-token".into(), "BTC-10m-YES".into())])
}

#[test]
fn full_book_expands_levels_and_computes_quote() {
    let mut tape = ProbabilityTape::new(labels(), true);
    let rows = tape.observe(
        MarketEvent::Book(BookEvent {
            asset_id: "yes-token".into(),
            market: "condition-1".into(),
            bids: vec![
                ProbabilityLevel {
                    price: 0.48,
                    size: 30.0,
                },
                ProbabilityLevel {
                    price: 0.49,
                    size: 20.0,
                },
            ],
            asks: vec![ProbabilityLevel {
                price: 0.52,
                size: 25.0,
            }],
            timestamp_ms: 100,
            hash: "book-hash".into(),
        }),
        125,
    );

    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].label, "BTC-10m-YES");
    assert_eq!(rows[0].best_bid, Some(0.49));
    assert_eq!(rows[0].best_ask, Some(0.52));
    assert_eq!(rows[0].mid_probability, Some(0.505));
    assert!((rows[0].spread.expect("spread") - 0.03).abs() < 1e-12);
    assert_eq!(rows[2].kind, TapeRowKind::BookAsk);
}

#[test]
fn compact_mode_records_one_probability_per_target_instead_of_every_depth_level() {
    let mut tape = ProbabilityTape::new(labels(), false);
    let rows = tape.observe(
        MarketEvent::Book(BookEvent {
            asset_id: "yes-token".into(),
            market: "condition-1".into(),
            bids: vec![
                ProbabilityLevel {
                    price: 0.48,
                    size: 30.0,
                },
                ProbabilityLevel {
                    price: 0.49,
                    size: 20.0,
                },
            ],
            asks: vec![ProbabilityLevel {
                price: 0.52,
                size: 25.0,
            }],
            timestamp_ms: 100,
            hash: "book-hash".into(),
        }),
        125,
    );

    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].kind, TapeRowKind::Quote);
    assert_eq!(rows[0].probability, Some(0.505));
    assert_eq!(rows[0].best_bid, Some(0.49));
    assert_eq!(rows[0].best_ask, Some(0.52));
}

#[test]
fn compact_mode_ignores_depth_change_when_best_probability_is_unchanged() {
    let mut tape = ProbabilityTape::new(labels(), false);
    tape.observe(
        MarketEvent::BestBidAsk(BestBidAskEvent {
            asset_id: "yes-token".into(),
            market: "condition-1".into(),
            best_bid: 0.49,
            best_ask: 0.52,
            spread: 0.03,
            timestamp_ms: 100,
        }),
        110,
    );
    let rows = tape.observe(
        MarketEvent::PriceChange(PriceChangeEvent {
            market: "condition-1".into(),
            timestamp_ms: 120,
            changes: vec![PriceLevelChange {
                asset_id: "yes-token".into(),
                price: 0.20,
                size: 50.0,
                side: "BUY".into(),
                hash: "change-hash".into(),
                best_bid: Some(0.49),
                best_ask: Some(0.52),
            }],
        }),
        130,
    );

    assert!(rows.is_empty());
}

#[test]
fn unconfigured_complement_token_is_not_written() {
    let mut tape = ProbabilityTape::new(labels(), false);
    let rows = tape.observe(
        MarketEvent::Book(BookEvent {
            asset_id: "no-token".into(),
            market: "condition-1".into(),
            bids: vec![ProbabilityLevel {
                price: 0.48,
                size: 30.0,
            }],
            asks: vec![ProbabilityLevel {
                price: 0.52,
                size: 25.0,
            }],
            timestamp_ms: 100,
            hash: "book-hash".into(),
        }),
        125,
    );

    assert!(rows.is_empty());
}

#[test]
fn latest_snapshot_preserves_quote_clocks_and_configured_labels() {
    let mut tape = ProbabilityTape::new(labels(), false);
    tape.observe(
        MarketEvent::Book(BookEvent {
            asset_id: "yes-token".into(),
            market: "condition-1".into(),
            bids: vec![ProbabilityLevel {
                price: 0.49,
                size: 20.0,
            }],
            asks: vec![ProbabilityLevel {
                price: 0.52,
                size: 25.0,
            }],
            timestamp_ms: 100,
            hash: "book-hash".into(),
        }),
        125,
    );

    let snapshot = tape.latest_snapshot(200);
    assert_eq!(snapshot.schema_version, "polymarket.latest.v2");
    assert_eq!(snapshot.generated_at_ms, 200);
    assert_eq!(snapshot.quotes.len(), 1);
    assert_eq!(snapshot.quotes[0].label, "BTC-10m-YES");
    assert_eq!(snapshot.quotes[0].event_at_ms, 100);
    assert_eq!(snapshot.quotes[0].received_at_ms, 125);
    assert_eq!(snapshot.quotes[0].mid_probability, Some(0.505));
}

#[test]
fn latest_snapshot_retains_short_quote_history_for_as_of_joining() {
    let mut tape = ProbabilityTape::new(labels(), false);
    for (timestamp_ms, bid, ask) in [(100, 0.49, 0.52), (120, 0.50, 0.53)] {
        tape.observe(
            MarketEvent::BestBidAsk(BestBidAskEvent {
                asset_id: "yes-token".into(),
                market: "condition-1".into(),
                best_bid: bid,
                best_ask: ask,
                spread: ask - bid,
                timestamp_ms,
            }),
            timestamp_ms + 5,
        );
    }

    let snapshot = tape.latest_snapshot(130);
    assert_eq!(snapshot.quotes.len(), 2);
    assert_eq!(snapshot.quotes[0].event_at_ms, 100);
    assert_eq!(snapshot.quotes[1].event_at_ms, 120);
}

#[test]
fn latest_snapshot_downsamples_quotes_into_configured_time_buckets() {
    let mut tape = ProbabilityTape::new_with_snapshot_interval(labels(), false, 250);
    for (timestamp_ms, bid, ask) in [(100, 0.49, 0.52), (200, 0.50, 0.53), (300, 0.51, 0.54)] {
        tape.observe(
            MarketEvent::BestBidAsk(BestBidAskEvent {
                asset_id: "yes-token".into(),
                market: "condition-1".into(),
                best_bid: bid,
                best_ask: ask,
                spread: ask - bid,
                timestamp_ms,
            }),
            timestamp_ms + 5,
        );
    }

    let snapshot = tape.latest_snapshot(310);
    assert_eq!(snapshot.quotes.len(), 2);
    assert_eq!(snapshot.quotes[0].event_at_ms, 200);
    assert_eq!(snapshot.quotes[1].event_at_ms, 300);
}

#[test]
fn latest_snapshot_publish_is_rate_limited() {
    assert!(super::snapshot_publish_due(None, 1_000, 250));
    assert!(!super::snapshot_publish_due(Some(1_000), 1_249, 250));
    assert!(super::snapshot_publish_due(Some(1_000), 1_250, 250));
}

#[test]
fn realtime_tape_rejects_stale_replay_and_large_future_skew() {
    assert!(super::event_is_timely(10_000, 15_000, 5_000));
    assert!(!super::event_is_timely(10_000, 15_001, 5_000));
    assert!(super::event_is_timely(15_500, 15_000, 5_000));
    assert!(!super::event_is_timely(16_001, 15_000, 5_000));
}

#[test]
fn rest_midpoint_parser_keeps_only_requested_valid_probabilities() {
    let requested = vec!["yes-token".to_string(), "no-token".to_string()];
    let quotes = super::parse_rest_midpoints(
        r#"{"yes-token":"0.635","no-token":"0.365","other-token":"0.99"}"#,
        &requested,
    )
    .expect("valid REST midpoints");

    assert_eq!(quotes.len(), 2);
    assert_eq!(quotes[0].asset_id, "no-token");
    assert_eq!(quotes[0].mid_probability, 0.365);
    assert_eq!(quotes[1].asset_id, "yes-token");
    assert_eq!(quotes[1].mid_probability, 0.635);
    assert!(super::parse_rest_midpoints(r#"{"yes-token":"1.2"}"#, &requested).is_err());
}

#[test]
fn rest_midpoint_refresh_publishes_fresh_sourced_quote_without_weakening_ws_gate() {
    let mut tape = ProbabilityTape::new(labels(), false);

    let rows = tape.observe_rest_midpoints(
        vec![super::RestMidpointQuote {
            asset_id: "yes-token".into(),
            mid_probability: 0.635,
        }],
        11_500,
        12_000,
    );

    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].kind, TapeRowKind::RestMidpoint);
    assert_eq!(rows[0].event_at_ms, 12_000);
    assert_eq!(rows[0].lag_ms, 0);
    assert_eq!(rows[0].mid_probability, Some(0.635));
    let snapshot = tape.latest_snapshot(12_010);
    assert_eq!(snapshot.quotes.len(), 1);
    assert_eq!(snapshot.quotes[0].event_at_ms, 12_000);
    assert_eq!(snapshot.quotes[0].received_at_ms, 12_000);
    assert_eq!(snapshot.quotes[0].source, "rest_midpoint");
    assert!(!super::event_is_timely(5_000, 12_000, 5_000));
}

#[test]
fn rest_midpoint_does_not_replace_websocket_quote_newer_than_request() {
    let mut tape = ProbabilityTape::new(labels(), false);
    tape.observe(
        MarketEvent::BestBidAsk(BestBidAskEvent {
            asset_id: "yes-token".into(),
            market: "condition-1".into(),
            best_bid: 0.60,
            best_ask: 0.62,
            spread: 0.02,
            timestamp_ms: 12_050,
        }),
        12_100,
    );

    let rows = tape.observe_rest_midpoints(
        vec![super::RestMidpointQuote {
            asset_id: "yes-token".into(),
            mid_probability: 0.55,
        }],
        12_100,
        12_500,
    );

    assert!(rows.is_empty());
    let quote = tape.quotes.get("yes-token").expect("websocket quote");
    assert_eq!(quote.source, "websocket");
    assert_eq!(quote.best_bid, Some(0.60));
    assert_eq!(quote.best_ask, Some(0.62));
    assert_eq!(super::mid_probability(quote), Some(0.61));
}

#[test]
fn websocket_subscription_only_contains_contracts_active_now() {
    let assets = vec![
        crate::config::PolymarketAssetConfig {
            asset_id: "current".into(),
            contract_start_time_ms: Some(0),
            contract_end_time_ms: Some(300_000),
            ..crate::config::PolymarketAssetConfig::default()
        },
        crate::config::PolymarketAssetConfig {
            asset_id: "next".into(),
            contract_start_time_ms: Some(300_000),
            contract_end_time_ms: Some(600_000),
            ..crate::config::PolymarketAssetConfig::default()
        },
        crate::config::PolymarketAssetConfig {
            asset_id: "static".into(),
            ..crate::config::PolymarketAssetConfig::default()
        },
    ];

    assert_eq!(
        super::subscription_asset_ids(&assets, 100_000),
        vec!["current", "static"]
    );
    assert_eq!(
        super::subscription_asset_ids(&assets, 300_000),
        vec!["next", "static"]
    );
}

#[test]
fn latest_snapshot_retains_thirty_seconds_for_probability_change() {
    let mut tape = ProbabilityTape::new(labels(), false);
    for (timestamp_ms, bid, ask) in [(100, 0.49, 0.52), (30_100, 0.55, 0.58)] {
        tape.observe(
            MarketEvent::BestBidAsk(BestBidAskEvent {
                asset_id: "yes-token".into(),
                market: "condition-1".into(),
                best_bid: bid,
                best_ask: ask,
                spread: ask - bid,
                timestamp_ms,
            }),
            timestamp_ms + 5,
        );
    }

    assert_eq!(tape.latest_snapshot(30_110).quotes.len(), 2);
}

#[test]
fn latest_snapshot_is_written_atomically() {
    let path = std::env::temp_dir().join(format!(
        "polymarket-latest-{}-{}.json",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    let temporary = std::path::PathBuf::from(format!("{}.tmp", path.display()));
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(&temporary);
    let snapshot = super::LatestQuoteSnapshotV1 {
        schema_version: "polymarket.latest.v2".into(),
        generated_at_ms: 200,
        quotes: Vec::new(),
    };

    super::write_latest_snapshot(&path, &snapshot).expect("write latest snapshot");

    let decoded: super::LatestQuoteSnapshotV1 =
        serde_json::from_slice(&std::fs::read(&path).expect("read latest snapshot"))
            .expect("decode latest snapshot");
    assert_eq!(decoded.generated_at_ms, 200);
    assert!(!temporary.exists());
    let _ = std::fs::remove_file(path);
}

#[test]
fn resolved_assets_registry_is_written_atomically() {
    let path = std::env::temp_dir().join(format!(
        "polymarket-assets-{}-{}.json",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    let temporary = std::path::PathBuf::from(format!("{}.tmp", path.display()));
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(&temporary);
    let assets = super::parse_gamma_event_assets(
        r#"{
                "slug":"btc-updown-5m-1784257500",
                "active":true,
                "closed":false,
                "startTime":"2026-07-17T03:05:00Z",
                "endDate":"2026-07-17T03:10:00Z",
                "markets":[{
                    "outcomes":"[\"Up\", \"Down\"]",
                    "clobTokenIds":"[\"up-token\", \"down-token\"]",
                    "eventStartTime":"2026-07-17T03:05:00Z",
                    "endDate":"2026-07-17T03:10:00Z"
                }]
            }"#,
        300,
    )
    .expect("Gamma assets");

    super::write_resolved_assets(&path, &assets, 123).expect("write resolved assets");

    let decoded: super::ResolvedAssetsSnapshotV1 =
        serde_json::from_slice(&std::fs::read(&path).expect("read resolved assets"))
            .expect("decode resolved assets");
    assert_eq!(decoded.schema_version, "polymarket.assets.v1");
    assert_eq!(decoded.generated_at_ms, 123);
    assert_eq!(decoded.assets, assets);
    assert!(!temporary.exists());
    let _ = std::fs::remove_file(path);
}

#[test]
fn quote_updates_state_used_by_following_trade() {
    let mut tape = ProbabilityTape::new(labels(), false);
    tape.observe(
        MarketEvent::BestBidAsk(BestBidAskEvent {
            asset_id: "yes-token".into(),
            market: "condition-1".into(),
            best_bid: 0.55,
            best_ask: 0.57,
            spread: 0.02,
            timestamp_ms: 100,
        }),
        110,
    );
    let rows = tape.observe(
        MarketEvent::LastTrade(LastTradeEvent {
            asset_id: "yes-token".into(),
            market: "condition-1".into(),
            price: 0.56,
            side: "BUY".into(),
            size: 4.0,
            fee_rate_bps: 0.0,
            timestamp_ms: 120,
        }),
        130,
    );

    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].kind, TapeRowKind::Trade);
    assert_eq!(rows[0].probability, Some(0.56));
    assert_eq!(rows[0].best_bid, Some(0.55));
    assert_eq!(rows[0].best_ask, Some(0.57));
    assert_eq!(rows[0].lag_ms, 10);
}

#[test]
fn csv_fields_do_not_emit_binary_float_noise() {
    let row = super::ProbabilityTapeRow {
        received_at_ms: 1,
        event_at_ms: 1,
        lag_ms: 0,
        kind: TapeRowKind::Quote,
        market: "market".into(),
        asset_id: "asset".into(),
        label: "label".into(),
        side: String::new(),
        probability: Some(0.315),
        size: None,
        best_bid: Some(0.31),
        best_ask: Some(0.32),
        mid_probability: Some(0.315),
        spread: Some(0.32 - 0.31),
        trade_side: String::new(),
        fee_rate_bps: None,
        book_hash: String::new(),
    };

    let fields = row.fields();
    assert_eq!(fields[13], "0.315");
    assert_eq!(fields[14], "0.01");
}
