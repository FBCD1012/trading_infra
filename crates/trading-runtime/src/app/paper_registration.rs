use chrono::{DateTime, Utc};

use super::{MAX_ALPHA_LIQUIDITY_AGE, MAX_ALPHA_PRICE_AGE, display::format_age_ms};
use crate::{
    alpha::{AlphaExpectancyGrade, AlphaRuleId},
    config::Config,
    types::{LiveWindowState, MarketDecision},
};

pub(super) fn alpha_registration_freshness_blockers(live_window: &LiveWindowState) -> Vec<String> {
    let now = Utc::now();
    let mut blockers = Vec::new();
    let price_age_ms = (now - live_window.price_last_update)
        .num_milliseconds()
        .max(0);
    if price_age_ms > MAX_ALPHA_PRICE_AGE.as_millis() as i64 {
        blockers.push(format!(
            "价格age={} > 2s，跳过Alpha登记",
            format_age_ms(price_age_ms)
        ));
    }
    match live_window.liquidity_last_update {
        Some(updated_at) => {
            let liquidity_age_ms = (now - updated_at).num_milliseconds().max(0);
            if liquidity_age_ms > MAX_ALPHA_LIQUIDITY_AGE.as_millis() as i64 {
                blockers.push(format!(
                    "盘口age={} > 2s，跳过Alpha登记",
                    format_age_ms(liquidity_age_ms)
                ));
            }
        }
        None => blockers.push("盘口age=无，跳过Alpha登记".to_string()),
    }
    blockers
}

pub(super) fn alpha_paper_registration_blockers(
    decision: &MarketDecision,
    live_window: &LiveWindowState,
) -> Vec<String> {
    let mut blockers = alpha_registration_freshness_blockers(live_window);
    let Some(alpha) = decision.alpha_decision.as_ref() else {
        blockers.push("Alpha未命中，跳过纸面登记".to_string());
        return blockers;
    };
    let research_grade_paper_rule = alpha.signal.rule_id == AlphaRuleId::MsrRevLong;
    if !research_grade_paper_rule
        && !matches!(
            alpha.signal.expectancy_grade,
            AlphaExpectancyGrade::S | AlphaExpectancyGrade::A
        )
    {
        blockers.push("纸面登记仅接受A/S Alpha".to_string());
    }
    let liquidity_confirmed = alpha
        .liquidity
        .as_ref()
        .map(|liquidity| liquidity.confirmed)
        .unwrap_or(false);
    if !liquidity_confirmed {
        blockers.push("盘口确认未通过，跳过纸面登记".to_string());
    }
    blockers
}

pub(super) fn alpha_startup_warmup_blockers(
    config: &Config,
    ready_since: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> Vec<String> {
    let required_secs = config.alpha.registration_warmup_secs;
    if required_secs == 0 {
        return Vec::new();
    }
    let Some(ready_since) = ready_since else {
        return vec![format!(
            "盘口预热未完成：depth/agg_trade/book_ticker 尚未连续ready {}s，跳过Alpha登记",
            required_secs
        )];
    };
    let ready_secs = (now - ready_since).num_seconds().max(0) as u64;
    if ready_secs < required_secs {
        return vec![format!(
            "盘口预热中：连续ready {}s < {}s，跳过Alpha登记",
            ready_secs, required_secs
        )];
    }
    Vec::new()
}
