use std::path::PathBuf;

use anyhow::Context;
use tokio::time::Duration;
use tracing::{debug, info, warn};

use super::{
    App, append_warmup_progress_reason, concise_error,
    display::{format_scan_decision_cn, should_emit_realtime_display},
    liquidity_apply::{
        apply_liquidity_snapshot_to_decision_with_blockers,
        apply_realtime_fallback_snapshot_to_decision_with_blockers,
        update_live_window_realtime_price,
    },
    liquidity_readiness::{
        liquidity_readiness_diagnostics, liquidity_readiness_diagnostics_with_decision,
        mark_waiting_for_high_confidence, wait_for_high_confidence_snapshot,
    },
    logging::{append_liquidity_readiness_log_if_enabled, should_write_decision_log},
    market_data::{due_scan_key, quiet_ticks_enabled},
};
use crate::{
    alert::telegram::{append_decision_log, format_alert, send_telegram_message},
    features::engine::build_feature_snapshot,
    state::classifier::{
        data_health, evaluate_market, oi_health_notes, realtime_alpha_data_health,
        realtime_alpha_data_health_blockers,
    },
    types::{DataHealth, MarketDecision},
};

impl App {
    fn apply_realtime_price_from_liquidity(
        &mut self,
        snapshot: &crate::liquidity::service::contracts::LiquidityApiSnapshotV1,
    ) {
        update_live_window_realtime_price(&mut self.live_window, snapshot);
    }

    pub(super) async fn maybe_scan(&mut self) -> anyhow::Result<()> {
        let now = self.live_window.last_update;
        let scan_minute = self.live_window.minute_in_window;
        let Some(key) = due_scan_key(&self.config, self.last_scan_key, now, scan_minute) else {
            self.refresh_realtime_price_from_liquidity().await;
            self.settle_due_alpha_paper_samples()?;
            if !self.quiet_startup && !quiet_ticks_enabled() {
                println!(
                    "[tick] minute_in_window={} current_price={:.2} background_window_minutes={:?}",
                    scan_minute, self.live_window.current_price, self.config.scan_minutes
                );
            }
            return Ok(());
        };
        self.last_scan_key = Some(key);

        let warmup_status = self.current_warmup_status();
        self.health.warming_up = false;
        let health = data_health(&self.config, &self.health, now);
        let snapshot = build_feature_snapshot(
            &self.config,
            &self.futures_1m,
            &self.futures_5m,
            &self.spot_1m,
            &self.oi_points,
            &self.live_window,
        );
        let mut decision = evaluate_market(&self.config, snapshot, health, &self.live_window);
        append_warmup_progress_reason(&mut decision, Some(&warmup_status));
        let alpha_health = realtime_alpha_data_health(&self.config, &self.health, now);
        self.attach_market_structure_context(&mut decision, health, alpha_health)
            .await;
        let decision = self.hysteresis.apply(decision);
        if should_write_decision_log(&self.config) {
            append_decision_log(
                PathBuf::from(&self.config.alert.decision_log_path),
                &decision,
            )?;
        }
        let should_emit_display =
            should_emit_realtime_display(&decision, &mut self.last_idle_display_minute);
        if should_emit_display {
            self.register_alpha_paper_sample(&decision);
        }
        let text = format_alert(&decision);
        if should_emit_display {
            if self.quiet_startup {
                println!("{}", format_scan_decision_cn(&decision));
            } else {
                info!("{text}");
            }
        }
        if !self.config.dry_run && should_emit_display {
            let token =
                std::env::var("TELEGRAM_BOT_TOKEN").context("missing TELEGRAM_BOT_TOKEN")?;
            let chat_id = std::env::var("TELEGRAM_CHAT_ID").context("missing TELEGRAM_CHAT_ID")?;
            send_telegram_message(&token, &chat_id, &text).await?;
        }
        if health != DataHealth::Ready {
            debug!("scan emitted with non-ready health: {:?}", health);
        }
        Ok(())
    }

    async fn refresh_realtime_price_from_liquidity(&mut self) {
        match self.liquidity_link.latest_snapshot().await {
            Ok(Some(snapshot)) => self.apply_realtime_price_from_liquidity(&snapshot),
            Ok(None) => {}
            Err(err) => debug!("failed to refresh realtime price from liquidity snapshot: {err:#}"),
        }
    }

    async fn attach_market_structure_context(
        &mut self,
        decision: &mut MarketDecision,
        health: DataHealth,
        alpha_health: DataHealth,
    ) {
        if decision
            .alpha_candidates
            .iter()
            .all(|candidate| !candidate.matched)
        {
            decision.market_structure_context = None;
            decision.liquidity_context = None;
            return;
        }
        let strategy_blockers = if alpha_health == DataHealth::Ready {
            Vec::new()
        } else {
            realtime_alpha_data_health_blockers(
                &self.config,
                &self.health,
                self.live_window.last_update,
            )
        };
        for note in oi_health_notes(&self.config, &self.health, self.live_window.last_update) {
            if !decision.reasons.contains(&note) {
                decision.reasons.push(note);
            }
        }
        let wait_result = match wait_for_high_confidence_snapshot(
            &self.config,
            alpha_health,
            Duration::from_secs(5),
            Duration::from_millis(100),
            || self.liquidity_link.latest_snapshot(),
        )
        .await
        {
            Ok(result) => result,
            Err(err) => {
                warn!("liquidity snapshot link unavailable: {err:#}");
                mark_waiting_for_high_confidence(decision);
                let diagnostics = liquidity_readiness_diagnostics_with_decision(
                    liquidity_readiness_diagnostics(
                        &self.config,
                        health,
                        Duration::ZERO,
                        0,
                        None,
                        Some(format!("liquidity_link_error:{}", concise_error(&err))),
                    ),
                    decision,
                );
                if let Err(log_err) =
                    append_liquidity_readiness_log_if_enabled(&self.config, &diagnostics)
                {
                    warn!("failed to append liquidity readiness log: {log_err:#}");
                }
                return;
            }
        };
        let mut diagnostics = wait_result.diagnostics;
        let liquidity_snapshot = match wait_result.snapshot {
            Some(snapshot) => snapshot,
            None => {
                if apply_realtime_fallback_snapshot_to_decision_with_blockers(
                    &self.config,
                    &self.live_window,
                    decision,
                    alpha_health,
                    &strategy_blockers,
                    wait_result.last_snapshot.clone(),
                ) {
                    diagnostics =
                        liquidity_readiness_diagnostics_with_decision(diagnostics, decision);
                    if let Err(err) =
                        append_liquidity_readiness_log_if_enabled(&self.config, &diagnostics)
                    {
                        warn!("failed to append liquidity readiness log: {err:#}");
                    }
                    return;
                }
                mark_waiting_for_high_confidence(decision);
                decision.liquidity_context = wait_result.last_snapshot;
                diagnostics = liquidity_readiness_diagnostics_with_decision(diagnostics, decision);
                if let Err(err) =
                    append_liquidity_readiness_log_if_enabled(&self.config, &diagnostics)
                {
                    warn!("failed to append liquidity readiness log: {err:#}");
                }
                return;
            }
        };
        self.apply_realtime_price_from_liquidity(&liquidity_snapshot);
        apply_liquidity_snapshot_to_decision_with_blockers(
            &self.config,
            &self.live_window,
            decision,
            alpha_health,
            &strategy_blockers,
            liquidity_snapshot,
        );
        diagnostics = liquidity_readiness_diagnostics_with_decision(diagnostics, decision);
        if let Err(err) = append_liquidity_readiness_log_if_enabled(&self.config, &diagnostics) {
            warn!("failed to append liquidity readiness log: {err:#}");
        }
    }
}
