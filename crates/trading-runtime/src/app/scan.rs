use std::path::PathBuf;

use anyhow::Context;
use chrono::Utc;
use tokio::time::Duration;
use tracing::{debug, info, warn};

use super::{
    App, append_warmup_progress_reason, concise_error,
    display::{
        HeartbeatDecisionSnapshot, format_scan_decision_cn, should_emit_realtime_display,
        style_terminal_pulse, terminal_effects_enabled,
    },
    liquidity_apply::{
        apply_liquidity_snapshot_to_decision_with_blockers,
        apply_realtime_fallback_snapshot_to_decision_with_blockers,
        update_live_window_realtime_price,
    },
    liquidity_readiness::{
        high_confidence_liquidity_ready, liquidity_readiness_diagnostics,
        liquidity_readiness_diagnostics_with_decision, mark_waiting_for_high_confidence,
        wait_for_high_confidence_snapshot,
    },
    logging::{append_liquidity_readiness_log_if_enabled, should_write_decision_log},
    market_data::{due_scan_key, quiet_ticks_enabled},
    microstructure::enrich_features_with_realtime_microstructure,
    pre_strategy::classify_pre_strategy_market_state,
};
use crate::{
    alert::telegram::{append_decision_log, format_alert, send_telegram_message},
    alpha::{TenMinutePricingContextV1, project_order_book_features},
    features::{
        engine::build_feature_snapshot, poly_two_leg_time::TwoLegTimeProtocol,
        ten_minute_pricing::build_ten_minute_base_features,
    },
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

    pub(super) async fn maybe_scan_with_snapshot(
        &mut self,
        triggering_snapshot: Option<crate::liquidity::service::contracts::LiquidityApiSnapshotV1>,
    ) -> anyhow::Result<()> {
        let now = triggering_snapshot
            .as_ref()
            .map(|snapshot| snapshot.generated_at)
            .unwrap_or_else(Utc::now);
        if let Some(snapshot) = triggering_snapshot.as_ref() {
            self.apply_realtime_price_from_liquidity(snapshot);
            let pricing_context = self.build_ten_minute_pricing_context(snapshot);
            self.observe_ten_minute_pricing_context(pricing_context.clone());
            self.observe_poly_two_leg_sample(snapshot, &pricing_context);
        }
        let scan_minute = self.live_window.minute_in_window;
        let Some(key) = due_scan_key(&self.config, self.last_scan_key, now, scan_minute) else {
            if triggering_snapshot.is_none() {
                self.refresh_realtime_price_from_liquidity().await;
            }
            if !self.quiet_startup && !quiet_ticks_enabled() {
                println!(
                    "[tick] minute_in_window={} current_price={:.2} background_window_minutes={:?}",
                    scan_minute, self.live_window.current_price, self.config.scan_minutes
                );
            }
            return Ok(());
        };
        self.last_scan_key = Some(key);
        self.refresh_wall_v2_snapshot().await;

        let warmup_status = self.current_warmup_status();
        self.health.warming_up = false;
        let health = data_health(&self.config, &self.health, now);
        let mut prescan_liquidity_snapshot = triggering_snapshot;
        if prescan_liquidity_snapshot.is_none() {
            match self.liquidity_link.latest_snapshot().await {
                Ok(snapshot) => prescan_liquidity_snapshot = snapshot,
                Err(err) => debug!("failed to load prescan liquidity snapshot: {err:#}"),
            }
        }
        if let Some(snapshot) = prescan_liquidity_snapshot.as_ref() {
            self.apply_realtime_price_from_liquidity(snapshot);
        }
        let pre_strategy_context = prescan_liquidity_snapshot.as_ref().map(|snapshot| {
            classify_pre_strategy_market_state(snapshot, self.latest_wall_v2_snapshot.as_ref())
        });

        let mut snapshot = build_feature_snapshot(
            &self.config,
            &self.futures_1m,
            &self.futures_5m,
            &self.spot_1m,
            &self.oi_points,
            &self.live_window,
        );
        if let Some(liquidity_snapshot) = prescan_liquidity_snapshot.as_mut() {
            self.attach_estimated_liquidation_map(&snapshot, liquidity_snapshot);
            enrich_features_with_realtime_microstructure(&mut snapshot, liquidity_snapshot);
        }
        self.latest_market_regime = snapshot.market_regime.clone();
        let mut decision = evaluate_market(&self.config, snapshot, health, &self.live_window);
        if let Some(context) = pre_strategy_context {
            decision.reasons.push(format!(
                "盘口先验：{:?} | {}",
                context.state, context.reason
            ));
        }
        append_warmup_progress_reason(&mut decision, Some(&warmup_status));
        let alpha_health = realtime_alpha_data_health(&self.config, &self.health, now);
        self.attach_market_structure_context(
            &mut decision,
            health,
            alpha_health,
            prescan_liquidity_snapshot,
        )
        .await;
        let mut decision = self.hysteresis.apply(decision);
        self.observe_alpha_window_event(&mut decision);
        self.latest_heartbeat_decision = Some(HeartbeatDecisionSnapshot::from_decision(&decision));
        let registration_strategy_blockers = if alpha_health == DataHealth::Ready {
            Vec::new()
        } else {
            realtime_alpha_data_health_blockers(
                &self.config,
                &self.health,
                self.live_window.last_update,
            )
        };
        self.update_alpha_registration_readiness(now, decision.liquidity_context.as_ref());
        self.register_configured_alpha_paper_samples(
            &decision,
            alpha_health,
            &registration_strategy_blockers,
        );
        let alpha_sample_refs = self.alpha_context_samples.observe_decision_with_kernel(
            &decision,
            pre_strategy_context,
            &mut self.settlement_kernel,
        );
        self.polymarket_research_context
            .observe_samples(&alpha_sample_refs);
        if let Some(xpa_status) = self
            .cross_market_probability
            .observe_decision_with_kernel(&decision, &mut self.settlement_kernel)
        {
            if self.quiet_startup {
                println!(
                    "{}",
                    style_terminal_pulse(&xpa_status, terminal_effects_enabled())
                );
            } else {
                info!("{xpa_status}");
            }
        }
        if should_write_decision_log(&self.config) {
            let decision_path = PathBuf::from(&self.config.alert.decision_log_path);
            append_decision_log(&decision_path, &decision)?;
            let retention = crate::storage::StorageRetention {
                max_file_bytes: self.config.storage.max_file_bytes,
                max_archives: self.config.storage.max_archives,
            };
            let budget_root = decision_path
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("."));
            if let Some(maintenance) = &self.storage_maintenance {
                maintenance.enqueue(
                    decision_path.clone(),
                    retention,
                    budget_root,
                    self.config.storage.research_budget_bytes.saturating_mul(3) / 4,
                    vec![decision_path],
                    PathBuf::from(&self.config.slo.artifacts_dir),
                );
            } else {
                let rotated =
                    crate::storage::rotate_compressed_if_needed(&decision_path, retention)?;
                if rotated.is_some() {
                    crate::storage::enforce_managed_storage_budget(
                        &budget_root,
                        self.config.storage.research_budget_bytes.saturating_mul(3) / 4,
                        std::slice::from_ref(&decision_path),
                    )?;
                }
            }
        }
        let should_emit_display = should_emit_realtime_display(
            &self.config,
            &decision,
            &mut self.last_idle_display_minute,
        );
        let text = format_alert(&decision);
        if should_emit_display {
            if self.quiet_startup {
                let display = format_scan_decision_cn(&decision);
                println!(
                    "{}",
                    style_terminal_pulse(&display, terminal_effects_enabled())
                );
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

    fn build_ten_minute_pricing_context(
        &self,
        liquidity_snapshot: &crate::liquidity::service::contracts::LiquidityApiSnapshotV1,
    ) -> TenMinutePricingContextV1 {
        let generated_at_ms = liquidity_snapshot.generated_at.timestamp_millis();
        let base = build_ten_minute_base_features(
            &self.futures_1m.values(),
            &self.spot_1m.values(),
            &self.oi_points.values(),
            &self.live_window,
            generated_at_ms,
        );
        let cross_market = self
            .polymarket_research_context
            .ten_minute_pricing_features(generated_at_ms, base.target_settlement_ms);
        TenMinutePricingContextV1 {
            schema_version: "ten_minute_pricing_context.v1".to_string(),
            generated_at_ms,
            base,
            order_book: project_order_book_features(liquidity_snapshot),
            cross_market,
        }
    }

    fn observe_ten_minute_pricing_context(&mut self, context: TenMinutePricingContextV1) {
        if !self
            .ten_minute_pricing
            .should_sample(context.base.window_start_ms, context.generated_at_ms)
        {
            return;
        }
        if let Err(error) = self.ten_minute_m0_probability.observe_context(&context) {
            warn!("failed to emit ten-minute M0 probability research snapshot: {error:#}");
        }
        if let Err(error) = self
            .ten_minute_pricing
            .observe_context_with_kernel(context, &mut self.settlement_kernel)
        {
            warn!("failed to record ten-minute pricing research sample: {error:#}");
        }
    }

    fn observe_poly_two_leg_sample(
        &mut self,
        liquidity_snapshot: &crate::liquidity::service::contracts::LiquidityApiSnapshotV1,
        pricing_context: &TenMinutePricingContextV1,
    ) {
        let generated_at_ms = liquidity_snapshot.generated_at.timestamp_millis();
        let window_start_ms = generated_at_ms.div_euclid(600_000) * 600_000;
        if !self
            .poly_two_leg_samples
            .should_sample(window_start_ms, generated_at_ms)
        {
            return;
        }
        let protocol = TwoLegTimeProtocol::for_window_start(window_start_ms);
        let Some(phase) = protocol.phase_at(generated_at_ms) else {
            return;
        };
        if pricing_context.base.window_start_ms != window_start_ms
            || pricing_context.base.target_settlement_ms != protocol.settlement_ms
        {
            return;
        }
        let Some(strike_price) = pricing_context.base.strike_price else {
            return;
        };
        let pair = self
            .polymarket_research_context
            .two_leg_pair(protocol, phase, generated_at_ms);
        let liquidity_map = &liquidity_snapshot.snapshot.liquidity_map;
        if let Err(error) = self.poly_two_leg_samples.observe_pair_with_kernel(
            phase,
            generated_at_ms,
            strike_price,
            liquidity_map.current_price,
            pair,
            Some(pricing_context),
            &self.runtime_recorder,
            &mut self.settlement_kernel,
        ) {
            warn!("failed to record Polymarket two-leg research sample: {error:#}");
        }
    }

    fn update_alpha_registration_readiness(
        &mut self,
        now: chrono::DateTime<Utc>,
        liquidity_snapshot: Option<&crate::liquidity::service::contracts::LiquidityApiSnapshotV1>,
    ) {
        let ready = liquidity_snapshot
            .map(|snapshot| high_confidence_liquidity_ready(&self.config, snapshot))
            .unwrap_or(false);
        if ready {
            self.alpha_registration_ready_since.get_or_insert(now);
        } else {
            self.alpha_registration_ready_since = None;
        }
    }

    async fn refresh_realtime_price_from_liquidity(&mut self) {
        match self.liquidity_link.latest_snapshot().await {
            Ok(Some(snapshot)) => {
                self.apply_realtime_price_from_liquidity(&snapshot);
                self.observe_liquidity_snapshot(&snapshot);
            }
            Ok(None) => {}
            Err(err) => debug!("failed to refresh realtime price from liquidity snapshot: {err:#}"),
        }
        self.alpha_event_tape.flush_completed(Utc::now());
    }

    async fn refresh_wall_v2_snapshot(&mut self) {
        match self.liquidity_link.latest_wall_v2_snapshot().await {
            Ok(Some(snapshot)) if snapshot.symbol == self.config.futures_pair => {
                self.latest_wall_v2_snapshot = Some(snapshot);
            }
            Ok(Some(snapshot)) => {
                debug!(
                    "ignored liquidity wall V2 snapshot for symbol {} (expected {})",
                    snapshot.symbol, self.config.futures_pair
                );
                self.latest_wall_v2_snapshot = None;
            }
            Ok(None) => self.latest_wall_v2_snapshot = None,
            Err(error) => {
                debug!("failed to refresh liquidity wall V2 snapshot: {error:#}");
                self.latest_wall_v2_snapshot = None;
            }
        }
    }

    async fn attach_market_structure_context(
        &mut self,
        decision: &mut MarketDecision,
        health: DataHealth,
        alpha_health: DataHealth,
        triggering_snapshot: Option<crate::liquidity::service::contracts::LiquidityApiSnapshotV1>,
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
        if let Some(mut liquidity_snapshot) = triggering_snapshot {
            self.attach_estimated_liquidation_map(&decision.features, &mut liquidity_snapshot);
            self.apply_realtime_price_from_liquidity(&liquidity_snapshot);
            self.observe_liquidity_snapshot(&liquidity_snapshot);
            apply_liquidity_snapshot_to_decision_with_blockers(
                &self.config,
                &self.live_window,
                decision,
                alpha_health,
                &strategy_blockers,
                self.latest_wall_v2_snapshot.as_ref(),
                liquidity_snapshot,
            );
            return;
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
        let mut last_snapshot = wait_result.last_snapshot;
        if let Some(snapshot) = last_snapshot.as_mut() {
            self.attach_estimated_liquidation_map(&decision.features, snapshot);
        }
        let liquidity_snapshot = match wait_result.snapshot {
            Some(mut snapshot) => {
                self.attach_estimated_liquidation_map(&decision.features, &mut snapshot);
                snapshot
            }
            None => {
                if let Some(snapshot) = last_snapshot.as_ref() {
                    self.observe_liquidity_snapshot(snapshot);
                }
                if apply_realtime_fallback_snapshot_to_decision_with_blockers(
                    &self.config,
                    &self.live_window,
                    decision,
                    alpha_health,
                    &strategy_blockers,
                    self.latest_wall_v2_snapshot.as_ref(),
                    last_snapshot.clone(),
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
                decision.liquidity_context = last_snapshot;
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
        self.observe_liquidity_snapshot(&liquidity_snapshot);
        apply_liquidity_snapshot_to_decision_with_blockers(
            &self.config,
            &self.live_window,
            decision,
            alpha_health,
            &strategy_blockers,
            self.latest_wall_v2_snapshot.as_ref(),
            liquidity_snapshot,
        );
        diagnostics = liquidity_readiness_diagnostics_with_decision(diagnostics, decision);
        if let Err(err) = append_liquidity_readiness_log_if_enabled(&self.config, &diagnostics) {
            warn!("failed to append liquidity readiness log: {err:#}");
        }
    }
}
