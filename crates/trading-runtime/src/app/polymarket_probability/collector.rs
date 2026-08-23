use super::*;
pub async fn run_polymarket_probability_collector(
    mut config: Config,
    asset_id_overrides: Vec<String>,
    output_override: Option<PathBuf>,
) -> anyhow::Result<()> {
    if !asset_id_overrides.is_empty() {
        let configured_labels = config
            .polymarket
            .assets
            .iter()
            .map(|asset| (asset.asset_id.clone(), asset.label.clone()))
            .collect::<HashMap<_, _>>();
        config.polymarket.assets = asset_id_overrides
            .into_iter()
            .map(|asset_id| PolymarketAssetConfig {
                label: configured_labels
                    .get(&asset_id)
                    .cloned()
                    .unwrap_or_default(),
                asset_id,
                ..PolymarketAssetConfig::default()
            })
            .collect();
        config.polymarket.auto_markets.clear();
    }
    let mut reconnect_delay = config.polymarket.reconnect_initial_secs.max(1);
    let gamma_client = build_gamma_client(config.polymarket.proxy_url.as_deref())?;
    let mut assets = loop {
        match resolve_runtime_assets(&config, &gamma_client).await {
            Ok(assets) => break assets,
            Err(error) => {
                warn!(
                    "Polymarket market discovery failed: {error:#}; retrying in {reconnect_delay}s"
                );
                tokio::time::sleep(Duration::from_secs(reconnect_delay)).await;
                reconnect_delay = reconnect_delay
                    .saturating_mul(2)
                    .min(config.polymarket.reconnect_max_secs.max(1));
            }
        }
    };
    let mut asset_ids = subscription_asset_ids(&assets, Utc::now().timestamp_millis());
    let output_path =
        output_override.unwrap_or_else(|| PathBuf::from(&config.polymarket.output_csv_path));
    let latest_quotes_path = PathBuf::from(&config.polymarket.latest_quotes_path);
    let resolved_assets_path = PathBuf::from(&config.polymarket.resolved_assets_path);
    let budget_root = output_path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    let retention = StorageRetention {
        max_file_bytes: config.storage.max_file_bytes,
        max_archives: config.storage.max_archives,
    };
    let (maintenance, maintenance_worker) = StorageMaintenance::start(8);
    let mut tape = ProbabilityTape::new_with_snapshot_interval(
        asset_labels(&assets),
        config.polymarket.record_depth_levels,
        config.polymarket.latest_snapshot_interval_ms,
    );
    let mut last_snapshot_publish_ms = None;
    let mut pending_csv_rows = Vec::new();
    let mut dropped_stale_events = 0_u64;
    write_resolved_assets(
        &resolved_assets_path,
        &assets,
        Utc::now().timestamp_millis(),
    )?;
    reconnect_delay = config.polymarket.reconnect_initial_secs.max(1);
    let auto_discovery_enabled =
        !config.polymarket.auto_markets.is_empty() || config.polymarket.target_discovery_enabled;
    let (discovery_sender, mut discovery_receiver) = tokio::sync::mpsc::channel(1);
    let discovery_worker = auto_discovery_enabled.then(|| {
        tokio::spawn(run_discovery_worker(
            config.clone(),
            gamma_client.clone(),
            discovery_sender,
        ))
    });
    let shutdown = crate::shutdown::wait_for_shutdown();
    tokio::pin!(shutdown);
    let mut rest_client_builder = reqwest::Client::builder().timeout(Duration::from_millis(
        config.polymarket.rest_timeout_ms.max(250),
    ));
    if let Some(proxy_url) = config
        .polymarket
        .proxy_url
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        rest_client_builder = rest_client_builder.proxy(reqwest::Proxy::all(proxy_url)?);
    }
    let rest_client = rest_client_builder
        .build()
        .context("failed to build Polymarket CLOB REST client")?;
    let (rest_sender, mut rest_receiver) = tokio::sync::mpsc::channel(
        config
            .polymarket
            .rest_max_concurrency
            .max(1)
            .saturating_mul(2),
    );
    let mut rest_tick = tokio::time::interval(Duration::from_millis(
        config.polymarket.rest_midpoint_interval_ms.max(250),
    ));
    rest_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    rest_tick.tick().await;
    let mut rest_scheduler = RestRefreshScheduler::new(&config.polymarket);
    let mut rest_refresh_failures = 0_u64;
    let mut rest_failure_reasons = HashMap::<String, u64>::new();
    let mut rest_request_count = 0_u64;
    let mut rest_requested_assets = 0_u64;
    let mut rest_returned_assets = 0_u64;
    let mut rest_retry_count = 0_u64;
    let mut rest_batch_latencies = Vec::<u64>::new();

    info!(
        "Polymarket public probability collector started: assets={} output={}",
        asset_ids.len(),
        output_path.display()
    );
    let mut consecutive_ws_startup_failures = 0_u32;
    loop {
        let (sender, mut receiver) = tokio::sync::mpsc::channel(4_096);
        let websocket_url = config.polymarket.websocket_url.clone();
        let session_asset_ids = asset_ids.clone();
        let idle_timeout = Duration::from_millis(config.polymarket.idle_timeout_ms.max(1_000));
        let proxy_url = config.polymarket.proxy_url.clone();
        let mut session = tokio::spawn(async move {
            run_market_session(
                &websocket_url,
                &session_asset_ids,
                sender,
                idle_timeout,
                proxy_url.as_deref(),
            )
            .await
        });
        let mut received_event = false;
        let mut assets_rotated = false;
        let mut flush_tick = tokio::time::interval(Duration::from_millis(100));
        flush_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        flush_tick.tick().await;
        let mut maintenance_tick = tokio::time::interval(Duration::from_secs(30));
        maintenance_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        maintenance_tick.tick().await;

        let disconnect = loop {
            tokio::select! {
                signal = &mut shutdown => {
                    let reason = signal?;
                    info!(?reason, "Polymarket shutdown signal received");
                    session.abort();
                    let _ = session.await;
                    if let Some(worker) = &discovery_worker {
                        worker.abort();
                    }
                    drain_probability_storage(
                        &output_path,
                        &mut pending_csv_rows,
                        maintenance,
                        maintenance_worker,
                    )
                    .await?;
                    println!("[完成] Polymarket 数据服务已安全退出");
                    return Ok(());
                }
                result = &mut session => {
                    break match result {
                        Ok(result) => result,
                        Err(error) => Err(anyhow::anyhow!("Polymarket session task failed: {error}")),
                    };
                }
                event = receiver.recv() => {
                    let Some(event) = event else {
                        break await_session_disconnect(&mut session).await;
                    };
                    received_event = true;
                    let received_at_ms = Utc::now().timestamp_millis();
                    if !event_is_timely(
                        market_event_timestamp_ms(&event),
                        received_at_ms,
                        config.polymarket.max_event_lag_ms,
                    ) {
                        dropped_stale_events = dropped_stale_events.saturating_add(1);
                        continue;
                    }
                    let rows = tape.observe(event, received_at_ms);
                    pending_csv_rows.extend(rows.iter().map(ProbabilityTapeRow::fields));
                    if !rows.is_empty()
                        && snapshot_publish_due(
                            last_snapshot_publish_ms,
                            received_at_ms,
                            config.polymarket.latest_snapshot_interval_ms,
                        )
                    {
                        last_snapshot_publish_ms = Some(received_at_ms);
                        if let Err(error) = write_latest_snapshot(
                            &latest_quotes_path,
                            &tape.latest_snapshot(received_at_ms),
                        ) {
                            warn!(
                                "failed to write Polymarket latest quote snapshot {}: {error:#}",
                                latest_quotes_path.display()
                            );
                            if let Err(slo_error) = crate::slo::append_feed_observation_jsonl(
                                std::path::Path::new(&config.slo.artifacts_dir),
                                "polymarket_latest_snapshot",
                                crate::slo::FeedObservation::dropped(1),
                            ) {
                                warn!("failed to record Polymarket snapshot SLO: {slo_error:#}");
                            }
                        }
                    }
                }
                _ = flush_tick.tick() => {
                    flush_probability_rows(&output_path, &mut pending_csv_rows)?;
                }
                _ = maintenance_tick.tick() => {
                    flush_probability_rows(&output_path, &mut pending_csv_rows)?;
                    if dropped_stale_events > 0 {
                        if let Err(error) = crate::slo::append_feed_observation_jsonl(
                            std::path::Path::new(&config.slo.artifacts_dir),
                            "polymarket_stale_events",
                            crate::slo::FeedObservation::dropped(dropped_stale_events),
                        ) {
                            warn!("failed to record stale Polymarket event SLO: {error:#}");
                        }
                        tracing::debug!(
                            "discarded {} stale Polymarket replay events in the last interval",
                            dropped_stale_events
                        );
                        dropped_stale_events = 0;
                    }
                    if rest_request_count > 0 {
                        let observation = crate::slo::FeedObservation::batch_summary(
                            p95_rest_latency_ms(&rest_batch_latencies),
                            rest_request_count,
                            rest_requested_assets,
                            rest_returned_assets,
                            u64::try_from(rest_scheduler.batch_size).unwrap_or(u64::MAX),
                            rest_retry_count,
                        );
                        if let Err(error) = crate::slo::append_feed_observation_jsonl(
                            std::path::Path::new(&config.slo.artifacts_dir),
                            "polymarket_rest_midpoint_batches",
                            observation,
                        ) {
                            warn!("failed to record Polymarket REST batch SLO: {error:#}");
                        }
                        rest_request_count = 0;
                        rest_requested_assets = 0;
                        rest_returned_assets = 0;
                        rest_retry_count = 0;
                        rest_batch_latencies.clear();
                    }
                    if rest_refresh_failures > 0 {
                        let dominant_reason = rest_failure_reasons
                            .iter()
                            .max_by_key(|(_, count)| **count)
                            .map(|(reason, count)| format!("{reason}:{count}"))
                            .unwrap_or_else(|| "unknown".into());
                        warn!(
                            "Polymarket REST midpoint fallback failed {} times in the last interval (dominant={})",
                            rest_refresh_failures,
                            dominant_reason
                        );
                        rest_refresh_failures = 0;
                        rest_failure_reasons.clear();
                    }
                    maintenance.enqueue(
                        output_path.clone(),
                        retention,
                        budget_root.clone(),
                        config.storage.research_budget_bytes,
                        vec![output_path.clone()],
                        PathBuf::from(&config.slo.artifacts_dir),
                    );
                }
                refreshed = discovery_receiver.recv(), if auto_discovery_enabled => {
                    match refreshed {
                        Some(Ok(mut discovered)) => {
                            let generated_at_ms = Utc::now().timestamp_millis();
                            preserve_active_assets_when_refresh_is_partial(
                                &mut discovered,
                                &assets,
                                generated_at_ms,
                            );
                            if asset_id_set(&discovered) != asset_id_set(&assets) {
                                match write_resolved_assets(
                                    &resolved_assets_path,
                                    &discovered,
                                    generated_at_ms,
                                ) {
                                    Ok(()) => {
                                        assets = discovered;
                                        asset_ids = subscription_asset_ids(&assets, generated_at_ms);
                                        tape.replace_assets(&assets);
                                        rest_scheduler.replace_assets(&assets);
                                        assets_rotated = true;
                                        session.abort();
                                        break Ok(());
                                    }
                                    Err(error) => record_registry_failure(&config, &error),
                                }
                            }
                        }
                        Some(Err(error)) => warn!("Polymarket market refresh failed: {error:#}"),
                        None => warn!("Polymarket discovery worker stopped"),
                    }
                }
                _ = rest_tick.tick() => {
                    let now_ms = Utc::now().timestamp_millis();
                    for plan in rest_scheduler.plan_batches(&assets, &tape.quotes, now_ms) {
                        let client = rest_client.clone();
                        let clob_api_url = config.polymarket.clob_api_url.clone();
                        let sender = rest_sender.clone();
                        tokio::spawn(async move {
                            let result = fetch_rest_midpoints(
                                &client,
                                &clob_api_url,
                                &plan.asset_ids,
                            )
                            .await;
                            let _ = sender
                                .send(RestBatchResult {
                                    asset_ids: plan.asset_ids,
                                    request_started_at_ms: plan.requested_at_ms,
                                    completed_at_ms: Utc::now().timestamp_millis(),
                                    result,
                                })
                                .await;
                        });
                    }
                }
                refreshed = rest_receiver.recv() => {
                    match refreshed {
                        Some(batch) => {
                            let requested_asset_count =
                                u64::try_from(batch.asset_ids.len()).unwrap_or(u64::MAX);
                            let batch_latency_ms = batch
                                .completed_at_ms
                                .saturating_sub(batch.request_started_at_ms)
                                .try_into()
                                .unwrap_or(u64::MAX);
                            rest_request_count = rest_request_count.saturating_add(1);
                            rest_requested_assets = rest_requested_assets
                                .saturating_add(requested_asset_count);
                            rest_batch_latencies.push(batch_latency_ms);
                            let completed_at_ms = batch.completed_at_ms;
                            match handle_rest_batch_result(&mut rest_scheduler, &mut tape, batch) {
                                Ok(outcome) => {
                                    rest_returned_assets = rest_returned_assets.saturating_add(
                                        u64::try_from(outcome.returned_asset_count)
                                            .unwrap_or(u64::MAX),
                                    );
                                    if outcome.missing_asset_count > 0 {
                                        rest_refresh_failures =
                                            rest_refresh_failures.saturating_add(1);
                                        rest_retry_count = rest_retry_count.saturating_add(
                                            u64::try_from(outcome.missing_asset_count)
                                                .unwrap_or(u64::MAX),
                                        );
                                        *rest_failure_reasons
                                            .entry("partial_response".into())
                                            .or_default() += 1;
                                    }
                                    debug_assert_eq!(
                                        outcome.requested_asset_count,
                                        usize::try_from(requested_asset_count).unwrap_or(usize::MAX)
                                    );
                                    debug_assert_eq!(outcome.latency_ms, batch_latency_ms);
                                    pending_csv_rows.extend(
                                        outcome.rows.iter().map(ProbabilityTapeRow::fields),
                                    );
                                    if !outcome.rows.is_empty()
                                        && snapshot_publish_due(
                                            last_snapshot_publish_ms,
                                            completed_at_ms,
                                            config.polymarket.latest_snapshot_interval_ms,
                                        )
                                    {
                                        last_snapshot_publish_ms = Some(completed_at_ms);
                                        if let Err(error) = write_latest_snapshot(
                                            &latest_quotes_path,
                                            &tape.latest_snapshot(completed_at_ms),
                                        ) {
                                            warn!(
                                                "failed to write Polymarket REST-backed quote snapshot {}: {error:#}",
                                                latest_quotes_path.display()
                                            );
                                        }
                                    }
                                }
                                Err(error) => {
                                    rest_refresh_failures = rest_refresh_failures.saturating_add(1);
                                    rest_retry_count =
                                        rest_retry_count.saturating_add(requested_asset_count);
                                    let reason = rest_failure_class(&error).to_string();
                                    *rest_failure_reasons.entry(reason).or_default() += 1;
                                    tracing::debug!(
                                        "Polymarket REST midpoint refresh failed: {error:#}"
                                    );
                                }
                            }
                        }
                        None => warn!("Polymarket REST midpoint worker channel stopped"),
                    }
                }
            }
        };
        flush_probability_rows(&output_path, &mut pending_csv_rows)?;

        if assets_rotated {
            info!(
                "Polymarket contracts rotated: assets={} next websocket subscription ready",
                asset_ids.len()
            );
            reconnect_delay = config.polymarket.reconnect_initial_secs.max(1);
            continue;
        }

        let disconnect = disconnect
            .err()
            .unwrap_or_else(|| anyhow::anyhow!("Polymarket probability stream ended"));
        if received_event {
            reconnect_delay = config.polymarket.reconnect_initial_secs.max(1);
        }
        let reason = format_disconnect_reason(&disconnect);
        let recoverable = is_recoverable_websocket_disconnect(&disconnect);
        record_stream_disconnect(&config);
        if received_event {
            consecutive_ws_startup_failures = 0;
            if recoverable {
                debug!(
                    "Polymarket websocket peer disconnected cleanly enough for recovery: {reason}; reconnecting in {reconnect_delay}s"
                );
            } else {
                warn!(
                    "Polymarket probability stream disconnected: {reason}; reconnecting in {reconnect_delay}s"
                );
            }
        } else if recoverable {
            consecutive_ws_startup_failures = consecutive_ws_startup_failures.saturating_add(1);
            if websocket_disconnect_should_warn(recoverable, consecutive_ws_startup_failures) {
                warn!(
                    "Polymarket probability stream failed before first event {} consecutive times: {reason}; reconnecting in {reconnect_delay}s",
                    consecutive_ws_startup_failures
                );
            } else {
                debug!(
                    "Polymarket websocket startup transient {}/2: {reason}; reconnecting in {reconnect_delay}s",
                    consecutive_ws_startup_failures
                );
            }
        } else {
            consecutive_ws_startup_failures = 0;
            warn!(
                "Polymarket probability stream disconnected: {reason}; reconnecting in {reconnect_delay}s"
            );
        }
        tokio::time::sleep(Duration::from_secs(reconnect_delay)).await;
        reconnect_delay = reconnect_delay
            .saturating_mul(2)
            .min(config.polymarket.reconnect_max_secs.max(1));
    }
}
