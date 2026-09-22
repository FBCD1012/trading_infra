use chrono::Utc;
use tokio::{
    sync::mpsc,
    time::{Duration, Instant, interval, interval_at},
};
use tracing::{info, warn};

use super::{
    App,
    display::{
        append_polymarket_status_cn, format_stable_retail_crowding_compact,
        format_strategy_heartbeat_cn, style_terminal_pulse, terminal_effects_enabled,
    },
    liquidity_apply::update_live_window_realtime_price_from_parts,
    liquidity_events::{RealtimeLiquidityUpdate, spawn_liquidity_event_stream},
    market_stream::{
        DEFAULT_FUTURES_WS_BASES, DEFAULT_SPOT_WS_BASES, format_stream_urls_for_log,
        market_stream_urls, run_market_stream_with_reconnect,
    },
    microstructure::enrich_features_with_realtime_microstructure,
    seed_recovery::{SeedRecoveryUpdate, spawn_seed_recovery},
};
use crate::{
    exchange::binance_ws::{build_continuous_stream_name, build_spot_stream_name},
    features::engine::build_feature_snapshot,
    open_interest::{
        OiRefreshOutcome, format_oi_age, oi_refresh_is_due, spawn_open_interest_refresh,
    },
    open_interest_policy::{oi_refresh_retry_delays, oi_refresh_timeout},
};

impl App {
    pub(super) async fn run(&mut self) -> anyhow::Result<()> {
        let (tx, mut rx) = mpsc::channel(512);
        let futures_streams = vec![
            build_continuous_stream_name(
                &self.config.futures_pair,
                &self.config.futures_contract_type,
                "1m",
            ),
            build_continuous_stream_name(
                &self.config.futures_pair,
                &self.config.futures_contract_type,
                "5m",
            ),
            build_continuous_stream_name(
                &self.config.futures_pair,
                &self.config.futures_contract_type,
                "15m",
            ),
        ];
        let spot_streams = vec![build_spot_stream_name(&self.config.spot_symbol, "1m")];
        let futures_urls = market_stream_urls(
            std::env::var("BINANCE_FUTURES_WS").ok(),
            DEFAULT_FUTURES_WS_BASES,
            &futures_streams,
        );
        let spot_urls = market_stream_urls(
            std::env::var("BINANCE_SPOT_WS").ok(),
            DEFAULT_SPOT_WS_BASES,
            &spot_streams,
        );
        if self.quiet_startup {
            let summary = format_quiet_market_startup();
            println!(
                "{}",
                style_terminal_pulse(&summary, terminal_effects_enabled())
            );
        } else {
            println!(
                "[runtime] futures_stream={} spot_stream={} dry_run={} realtime_alpha=true evaluation_interval_ms={} event_window={}m",
                format_stream_urls_for_log(&futures_urls),
                format_stream_urls_for_log(&spot_urls),
                self.config.dry_run,
                self.config.alpha.evaluation_interval_ms,
                crate::event_contract::EVENT_WINDOW_MINUTES
            );
        }
        tokio::spawn({
            let sender = tx.clone();
            let quiet_startup = self.quiet_startup;
            let proxy_url = self.config.liquidity.binance_proxy_url.clone();
            run_market_stream_with_reconnect(futures_urls, sender, true, quiet_startup, proxy_url)
        });
        tokio::spawn({
            let sender = tx.clone();
            let quiet_startup = self.quiet_startup;
            let proxy_url = self.config.liquidity.binance_proxy_url.clone();
            run_market_stream_with_reconnect(spot_urls, sender, false, quiet_startup, proxy_url)
        });

        let (seed_recovery_tx, mut seed_recovery_rx) = mpsc::channel::<SeedRecoveryUpdate>(16);
        spawn_seed_recovery(self.config.clone(), self.rest.clone(), seed_recovery_tx);

        let (oi_refresh_tx, mut oi_refresh_rx) = mpsc::channel::<OiRefreshOutcome>(8);
        let (liquidity_event_tx, mut liquidity_event_rx) =
            mpsc::channel::<RealtimeLiquidityUpdate>(256);
        let shared_oi_enabled = self.liquidity_link.events_endpoint().is_some();
        if let Some(events_endpoint) = self.liquidity_link.events_endpoint() {
            spawn_liquidity_event_stream(events_endpoint, liquidity_event_tx, self.quiet_startup);
        }
        let mut oi_refresh_in_flight = false;
        let mut oi_retry_not_before = None;
        let mut oi_interval = interval(Duration::from_secs(self.config.oi.refresh_interval_secs));
        let mut scan_interval = interval(Duration::from_millis(
            realtime_alpha_fallback_interval_ms(&self.config),
        ));
        let heartbeat_period = Duration::from_secs(quiet_heartbeat_interval_secs());
        let mut heartbeat_interval = interval_at(
            Instant::now() + Duration::from_secs(quiet_heartbeat_first_tick_delay_secs()),
            heartbeat_period,
        );
        let shutdown = crate::shutdown::wait_for_shutdown();
        tokio::pin!(shutdown);
        loop {
            tokio::select! {
                maybe_msg = rx.recv() => {
                    if let Some(msg) = maybe_msg {
                        self.runtime_recorder.record_market_stream(&msg, Utc::now());
                        self.handle_market_stream(msg)?;
                    }
                }
                Some(outcome) = oi_refresh_rx.recv() => {
                    oi_refresh_in_flight = false;
                    if outcome.point.is_some() {
                        oi_retry_not_before = None;
                    } else if let Some(deadline) = outcome.retry_not_before {
                        oi_retry_not_before = Some(deadline);
                    }
                    self.runtime_recorder.record_open_interest_outcome(&outcome, Utc::now());
                    self.handle_open_interest_refresh_outcome(outcome);
                }
                Some(update) = seed_recovery_rx.recv() => {
                    self.apply_seed_recovery(update);
                }
                Some(update) = liquidity_event_rx.recv() => {
                    self.handle_shared_open_interest(&update.snapshot.snapshot.open_interest);
                    let snapshot = self.apply_realtime_price_update(update);
                    self.runtime_recorder.record_liquidity_snapshot(&snapshot, Utc::now());
                    let now = Utc::now();
                    if let Some(crowding) = self.latest_retail_crowding.clone() {
                        self.retail_crowding_display.observe_silently(
                            &crowding,
                            self.live_window.current_price,
                            now,
                        );
                    }
                    self.maybe_scan_with_snapshot(Some(snapshot)).await?;
                    self.alpha_event_tape.flush_completed(Utc::now());
                }
                _ = oi_interval.tick(), if !shared_oi_enabled => {
                    if !oi_refresh_is_due(Utc::now(), oi_retry_not_before) {
                        continue;
                    } else if oi_refresh_in_flight {
                        warn!(
                            "open interest refresh skipped because previous refresh is still running; oi_age={}",
                            format_oi_age(self.health.oi_last_update, Utc::now())
                        );
                    } else {
                        oi_refresh_in_flight = true;
                        spawn_open_interest_refresh(
                            self.rest.clone(),
                            self.config.futures_pair.clone(),
                            oi_refresh_timeout(&self.config),
                            oi_refresh_retry_delays(&self.config),
                            oi_refresh_tx.clone(),
                        );
                    }
                }
                _ = scan_interval.tick() => {
                    self.maybe_scan_with_snapshot(None).await?;
                }
                _ = heartbeat_interval.tick(), if self.quiet_startup => {
                    let now = Utc::now();
                    self.alpha_event_tape.flush_completed(now);
                    let mut heartbeat = format_strategy_heartbeat_cn(
                            &self.config,
                            &self.live_window,
                            &self.health,
                            now,
                            Some(&self.current_warmup_status()),
                            self.latest_estimated_liquidation_map.as_ref(),
                            Some(&self.latest_market_regime),
                            self.latest_heartbeat_decision.as_ref(),
                        );
                    if let Some(poly_status) = self
                        .polymarket_research_context
                        .format_terminal_status_cn(now.timestamp_millis())
                    {
                        heartbeat = append_polymarket_status_cn(heartbeat, &poly_status);
                    }
                    if let Some(crowding) = self.retail_crowding_display.stable() {
                        heartbeat.push('\n');
                        heartbeat.push_str(&format_stable_retail_crowding_compact(
                            crowding,
                            now,
                        ));
                    }
                    println!(
                        "{}",
                        style_terminal_pulse(&heartbeat, terminal_effects_enabled())
                    );
                }
                signal = &mut shutdown => {
                    let reason = signal?;
                    info!(?reason, "shutdown signal received; draining runtime recorders");
                    if self.quiet_startup {
                        println!("[停止] 正在刷新研究数据并关闭后台维护任务...");
                    }
                    break;
                }
            }
        }
        let result = self.shutdown_runtime_services().await;
        if result.is_ok() && self.quiet_startup {
            println!("[完成] 策略服务已安全退出");
        }
        result
    }

    pub(super) async fn shutdown_runtime_services(&mut self) -> anyhow::Result<()> {
        let mut first_error = self.runtime_recorder.shutdown().await.err();

        if let Some(task) = self.settlement_maintenance_task.take() {
            task.abort();
            let _ = task.await;
        }

        if let Some(maintenance) = self.storage_maintenance.take()
            && let Err(err) = maintenance.shutdown().await
        {
            first_error.get_or_insert(err);
        }
        if let Some(worker) = self.storage_maintenance_task.take()
            && let Err(err) = worker.await
        {
            first_error.get_or_insert_with(|| anyhow::Error::from(err));
        }

        if let Some(err) = first_error {
            return Err(err);
        }
        Ok(())
    }

    pub(super) fn apply_realtime_price_update(
        &mut self,
        mut update: RealtimeLiquidityUpdate,
    ) -> crate::liquidity::service::contracts::LiquidityApiSnapshotV1 {
        update_live_window_realtime_price_from_parts(
            &mut self.live_window,
            update.price,
            update.price_source,
            update.generated_at,
        );
        let mut features = build_feature_snapshot(
            &self.config,
            &self.futures_1m,
            &self.futures_5m,
            &self.spot_1m,
            &self.oi_points,
            &self.live_window,
        );
        enrich_features_with_realtime_microstructure(&mut features, &update.snapshot);
        self.latest_market_regime = features.market_regime.clone();
        self.refresh_estimated_liquidation_map(&features, &mut update.snapshot);
        self.observe_liquidity_snapshot(&update.snapshot);
        update.snapshot
    }
}

pub(super) fn format_quiet_market_startup() -> &'static str {
    "[MARKET] STREAMS ARMED · REALTIME ALPHA"
}

pub(super) fn quiet_heartbeat_interval_secs() -> u64 {
    60
}

pub(super) fn quiet_heartbeat_first_tick_delay_secs() -> u64 {
    quiet_heartbeat_interval_secs()
}

pub(super) fn realtime_alpha_fallback_interval_ms(config: &crate::config::Config) -> u64 {
    config.alpha.evaluation_interval_ms.clamp(100, 5_000)
}
