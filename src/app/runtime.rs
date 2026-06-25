use chrono::Utc;
use tokio::{
    sync::mpsc,
    time::{Duration, interval},
};
use tracing::warn;

use super::{
    App,
    display::format_strategy_heartbeat_cn,
    liquidity_apply::update_live_window_realtime_price_from_parts,
    liquidity_events::{RealtimeLiquidityUpdate, spawn_liquidity_event_stream},
    market_stream::{
        DEFAULT_FUTURES_WS_BASES, DEFAULT_SPOT_WS_BASES, format_stream_urls_for_log,
        market_stream_urls, run_market_stream_with_reconnect,
    },
    oi::{
        OiRefreshOutcome, format_oi_age, oi_refresh_retry_delays, oi_refresh_timeout,
        spawn_open_interest_refresh,
    },
};
use crate::exchange::binance_ws::{build_continuous_stream_name, build_spot_stream_name};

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
            println!("行情连接已启动：实时 Alpha 评估中");
        } else {
            println!(
                "[runtime] futures_stream={} spot_stream={} dry_run={} realtime_alpha=true background_window_minutes={:?}",
                format_stream_urls_for_log(&futures_urls),
                format_stream_urls_for_log(&spot_urls),
                self.config.dry_run,
                self.config.scan_minutes
            );
        }
        tokio::spawn({
            let sender = tx.clone();
            let quiet_startup = self.quiet_startup;
            run_market_stream_with_reconnect(futures_urls, sender, true, quiet_startup)
        });
        tokio::spawn({
            let sender = tx.clone();
            let quiet_startup = self.quiet_startup;
            run_market_stream_with_reconnect(spot_urls, sender, false, quiet_startup)
        });

        let (oi_refresh_tx, mut oi_refresh_rx) = mpsc::channel::<OiRefreshOutcome>(8);
        let (liquidity_event_tx, mut liquidity_event_rx) =
            mpsc::channel::<RealtimeLiquidityUpdate>(256);
        if let Some(events_endpoint) = self.liquidity_link.events_endpoint() {
            spawn_liquidity_event_stream(events_endpoint, liquidity_event_tx, self.quiet_startup);
        }
        let mut oi_refresh_in_flight = false;
        let mut oi_interval = interval(Duration::from_secs(self.config.oi.refresh_interval_secs));
        let mut scan_interval =
            interval(Duration::from_secs(if self.quiet_startup { 5 } else { 15 }));
        let mut heartbeat_interval = interval(Duration::from_secs(quiet_heartbeat_interval_secs()));
        loop {
            tokio::select! {
                maybe_msg = rx.recv() => {
                    if let Some(msg) = maybe_msg {
                        self.handle_market_stream(msg)?;
                    }
                }
                Some(outcome) = oi_refresh_rx.recv() => {
                    oi_refresh_in_flight = false;
                    self.handle_open_interest_refresh_outcome(outcome);
                }
                Some(update) = liquidity_event_rx.recv() => {
                    self.apply_realtime_price_update(update);
                    self.settle_due_alpha_paper_samples()?;
                }
                _ = oi_interval.tick() => {
                    if oi_refresh_in_flight {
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
                    self.maybe_scan().await?;
                }
                _ = heartbeat_interval.tick(), if self.quiet_startup => {
                    println!(
                        "{}",
                        format_strategy_heartbeat_cn(
                            &self.config,
                            &self.live_window,
                            &self.health,
                            Utc::now(),
                            Some(&self.current_warmup_status()),
                        )
                    );
                }
            }
        }
    }

    fn apply_realtime_price_update(&mut self, update: RealtimeLiquidityUpdate) {
        update_live_window_realtime_price_from_parts(
            &mut self.live_window,
            update.price,
            update.price_source,
            update.generated_at,
        );
    }
}

pub(super) fn quiet_heartbeat_interval_secs() -> u64 {
    60
}
