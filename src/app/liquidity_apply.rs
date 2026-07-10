use std::path::PathBuf;

use chrono::{DateTime, Utc};
use tracing::warn;

use super::{
    MAX_ALPHA_LIQUIDITY_AGE,
    display::format_age_ms,
    logging::{append_alpha_shadow_log, should_write_alpha_shadow_log},
};
use crate::{
    alpha::select_best_alpha_decision_for_stage,
    config::{AlphaRuleStage, Config},
    liquidity::{domain::types::CurrentPriceSource, service::contracts::LiquidityApiSnapshotV1},
    types::{AlertSeverity, DataHealth, LiveWindowState, MarketAdvice, MarketDecision},
};

fn push_unique(items: &mut Vec<String>, value: String) {
    if !items.iter().any(|item| item == &value) {
        items.push(value);
    }
}

fn stale_liquidity_confirmation_blocker(generated_at: DateTime<Utc>) -> Option<String> {
    let age_ms = (Utc::now() - generated_at).num_milliseconds().max(0);
    if age_ms > MAX_ALPHA_LIQUIDITY_AGE.as_millis() as i64 {
        Some(format!(
            "盘口age={} > 2s，禁止盘口确认",
            format_age_ms(age_ms)
        ))
    } else {
        None
    }
}

pub(super) fn update_live_window_realtime_price(
    live_window: &mut LiveWindowState,
    snapshot: &LiquidityApiSnapshotV1,
) {
    let price = snapshot.snapshot.liquidity_map.current_price;
    let price_source = snapshot.snapshot.liquidity_map.current_price_source;
    update_live_window_realtime_price_from_parts(
        live_window,
        price,
        price_source,
        snapshot.generated_at,
    );
}

pub(super) fn update_live_window_realtime_price_from_parts(
    live_window: &mut LiveWindowState,
    price: f64,
    price_source: CurrentPriceSource,
    generated_at: DateTime<Utc>,
) {
    if price <= 0.0 {
        live_window.liquidity_last_update = Some(generated_at);
        return;
    }
    let previous_price = live_window.current_price;
    live_window.current_price = price;
    live_window.price_last_update = generated_at;
    live_window.price_source = price_source;
    live_window.liquidity_last_update = Some(generated_at);
    live_window.window_ret = if live_window.window_open.abs() <= f64::EPSILON {
        0.0
    } else {
        price / live_window.window_open - 1.0
    };
    if (previous_price < live_window.window_open && price >= live_window.window_open)
        || (previous_price > live_window.window_open && price <= live_window.window_open)
    {
        live_window.window_cross_count += 1;
    }
}

#[cfg(test)]
pub(super) fn apply_realtime_fallback_snapshot_to_decision(
    config: &Config,
    live_window: &LiveWindowState,
    decision: &mut MarketDecision,
    health: DataHealth,
    snapshot: Option<LiquidityApiSnapshotV1>,
) -> bool {
    let Some(snapshot) = snapshot else {
        return false;
    };
    apply_alpha_snapshot_to_decision(config, live_window, decision, health, &[], snapshot)
}

pub(super) fn apply_realtime_fallback_snapshot_to_decision_with_blockers(
    config: &Config,
    live_window: &LiveWindowState,
    decision: &mut MarketDecision,
    health: DataHealth,
    strategy_blockers: &[String],
    snapshot: Option<LiquidityApiSnapshotV1>,
) -> bool {
    let Some(snapshot) = snapshot else {
        return false;
    };
    apply_alpha_snapshot_to_decision(
        config,
        live_window,
        decision,
        health,
        strategy_blockers,
        snapshot,
    )
}

#[cfg(test)]
pub(super) fn apply_liquidity_snapshot_to_decision(
    config: &Config,
    live_window: &LiveWindowState,
    decision: &mut MarketDecision,
    health: DataHealth,
    liquidity_snapshot: LiquidityApiSnapshotV1,
) {
    if apply_alpha_snapshot_to_decision(
        config,
        live_window,
        decision,
        health,
        &[],
        liquidity_snapshot.clone(),
    ) {
        return;
    }
    decision.market_structure_context = None;
    decision.liquidity_context = Some(liquidity_snapshot);
}

pub(super) fn apply_liquidity_snapshot_to_decision_with_blockers(
    config: &Config,
    live_window: &LiveWindowState,
    decision: &mut MarketDecision,
    health: DataHealth,
    strategy_blockers: &[String],
    liquidity_snapshot: LiquidityApiSnapshotV1,
) {
    if apply_alpha_snapshot_to_decision(
        config,
        live_window,
        decision,
        health,
        strategy_blockers,
        liquidity_snapshot.clone(),
    ) {
        return;
    }
    decision.market_structure_context = None;
    decision.liquidity_context = Some(liquidity_snapshot);
}

fn apply_alpha_snapshot_to_decision(
    config: &Config,
    live_window: &LiveWindowState,
    decision: &mut MarketDecision,
    health: DataHealth,
    strategy_blockers: &[String],
    liquidity_snapshot: LiquidityApiSnapshotV1,
) -> bool {
    if decision
        .alpha_candidates
        .iter()
        .all(|candidate| !candidate.matched)
    {
        return false;
    }
    let current_price = liquidity_snapshot.snapshot.liquidity_map.current_price;
    let current_price = if current_price > 0.0 {
        current_price
    } else {
        live_window.current_price
    };
    let strategy_ready = health == DataHealth::Ready;
    let Some(alpha) = select_best_alpha_decision_for_stage(
        config,
        AlphaRuleStage::Live,
        &decision.alpha_candidates,
        &liquidity_snapshot,
        current_price,
        strategy_ready,
        &strategy_blockers,
    ) else {
        return false;
    };
    let mut alpha = alpha;
    if let Some(reason) = stale_liquidity_confirmation_blocker(liquidity_snapshot.generated_at) {
        alpha.execution_allowed = false;
        push_unique(&mut alpha.blockers, reason.clone());
        if let Some(liquidity) = alpha.liquidity.as_mut() {
            liquidity.confirmed = false;
            push_unique(&mut liquidity.blockers, reason);
        }
    }
    decision.alpha_decision = Some(alpha);
    decision.liquidity_context = Some(liquidity_snapshot);
    decision.market_structure_context = None;
    decision.advice = MarketAdvice::NoTrade;
    if matches!(decision.severity, AlertSeverity::Info) {
        decision.severity = AlertSeverity::Warning;
    }
    let reason = "alpha shadow matched；新策略观察模式，不接真实开仓".to_string();
    if !decision.reasons.iter().any(|existing| existing == &reason) {
        decision.reasons.push(reason);
    }
    if should_write_alpha_shadow_log(config) {
        if let Err(err) = append_alpha_shadow_log(
            config,
            PathBuf::from(&config.alert.alpha_shadow_log_path),
            decision,
        ) {
            warn!("failed to append alpha shadow log: {err:#}");
        }
    }
    true
}
