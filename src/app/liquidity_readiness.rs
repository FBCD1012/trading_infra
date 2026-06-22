use std::{future::Future, time::Instant};

use chrono::Utc;
use tokio::time::{Duration, timeout};

use super::display::is_liquidity_execution_wait_reason;
use crate::{
    config::Config,
    liquidity::{
        domain::types::{DataConfidence, OrderBookStatus},
        service::contracts::LiquidityApiSnapshotV1,
    },
    types::{
        AlertSeverity, DataHealth, LiquidityReadinessDiagnostics, MarketAdvice, MarketDecision,
    },
};

#[derive(Debug, Clone)]
pub(super) struct HighConfidenceWaitResult {
    pub(super) snapshot: Option<LiquidityApiSnapshotV1>,
    pub(super) last_snapshot: Option<LiquidityApiSnapshotV1>,
    pub(super) diagnostics: LiquidityReadinessDiagnostics,
}

const LIQUIDITY_FETCH_TIMEOUT: Duration = Duration::from_millis(800);

pub(super) fn liquidity_readiness_diagnostics_with_decision(
    mut diagnostics: LiquidityReadinessDiagnostics,
    decision: &MarketDecision,
) -> LiquidityReadinessDiagnostics {
    diagnostics.scan_minute = Some(decision.scan_minute);
    diagnostics.grade = Some(decision.grade);
    diagnostics.market_state = Some(decision.state);
    diagnostics.direction = Some(decision.direction);
    diagnostics.advice = Some(decision.advice);
    diagnostics.score = Some(decision.score);
    diagnostics.decision_reasons = decision.reasons.clone();
    diagnostics
}

pub(super) async fn wait_for_high_confidence_snapshot<F, Fut>(
    config: &Config,
    health: DataHealth,
    max_wait: Duration,
    poll_interval: Duration,
    mut fetch: F,
) -> anyhow::Result<HighConfidenceWaitResult>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = anyhow::Result<Option<LiquidityApiSnapshotV1>>>,
{
    let started = Instant::now();
    let mut poll_count = 0_u32;
    let mut last_snapshot = None;
    loop {
        let elapsed = started.elapsed();
        if elapsed >= max_wait {
            let diagnostics = liquidity_readiness_diagnostics(
                config,
                health,
                elapsed,
                poll_count,
                last_snapshot.as_ref(),
                None,
            );
            return Ok(HighConfidenceWaitResult {
                snapshot: None,
                last_snapshot,
                diagnostics,
            });
        }

        let fetch_timeout = LIQUIDITY_FETCH_TIMEOUT.min(max_wait.saturating_sub(elapsed));
        let fetch_result = timeout(fetch_timeout, fetch()).await;
        let maybe_snapshot = match fetch_result {
            Ok(result) => result?,
            Err(_) => {
                let waited = started.elapsed();
                let diagnostics = liquidity_readiness_diagnostics(
                    config,
                    health,
                    waited,
                    poll_count,
                    last_snapshot.as_ref(),
                    Some(format!(
                        "liquidity_fetch_timeout:{}ms",
                        fetch_timeout.as_millis()
                    )),
                );
                return Ok(HighConfidenceWaitResult {
                    snapshot: None,
                    last_snapshot,
                    diagnostics,
                });
            }
        };

        if let Some(snapshot) = maybe_snapshot {
            poll_count = poll_count.saturating_add(1);
            if high_confidence_liquidity_ready(config, &snapshot) {
                let diagnostics = liquidity_readiness_diagnostics(
                    config,
                    health,
                    started.elapsed(),
                    poll_count,
                    Some(&snapshot),
                    None,
                );
                return Ok(HighConfidenceWaitResult {
                    snapshot: Some(snapshot.clone()),
                    last_snapshot: Some(snapshot),
                    diagnostics,
                });
            }
            last_snapshot = Some(snapshot);
        }
        let elapsed = started.elapsed();
        if elapsed >= max_wait {
            let diagnostics = liquidity_readiness_diagnostics(
                config,
                health,
                elapsed,
                poll_count,
                last_snapshot.as_ref(),
                None,
            );
            return Ok(HighConfidenceWaitResult {
                snapshot: None,
                last_snapshot,
                diagnostics,
            });
        }
        let delay = poll_interval.min(max_wait.saturating_sub(elapsed));
        if delay.is_zero() {
            tokio::task::yield_now().await;
        } else {
            tokio::time::sleep(delay).await;
        }
    }
}

pub(super) fn liquidity_readiness_diagnostics(
    config: &Config,
    health: DataHealth,
    waited: Duration,
    poll_count: u32,
    snapshot: Option<&LiquidityApiSnapshotV1>,
    extra_blocker: Option<String>,
) -> LiquidityReadinessDiagnostics {
    let high_confidence_ready =
        snapshot.is_some_and(|snapshot| high_confidence_liquidity_ready(config, snapshot));
    let mut blockers = liquidity_readiness_blockers(config, health, snapshot);
    if let Some(extra_blocker) = extra_blocker {
        blockers.push(extra_blocker);
    }
    blockers.sort();
    blockers.dedup();
    let latency = snapshot.map(|snapshot| &snapshot.snapshot.latency);
    let waited_ms = waited.as_millis().min(u128::from(u64::MAX)) as u64;
    LiquidityReadinessDiagnostics {
        checked_at: Utc::now(),
        high_confidence_ready,
        waited_ms,
        poll_count,
        scan_minute: None,
        grade: None,
        market_state: None,
        direction: None,
        advice: None,
        score: None,
        decision_reasons: Vec::new(),
        snapshot_seen: snapshot.is_some(),
        blockers,
        data_health: health,
        data_confidence: snapshot.map(|snapshot| snapshot.snapshot.data_confidence),
        orderbook_status: snapshot.map(|snapshot| snapshot.snapshot.orderbook_status),
        snapshot_execution_grade: snapshot.map(|snapshot| snapshot.snapshot.is_execution_grade),
        latency_execution_grade: latency.map(|latency| latency.is_execution_grade),
        missing_feeds: missing_liquidity_feeds(config, snapshot),
        max_total_latency_ms: latency.and_then(|latency| latency.max_total_latency_ms),
        max_orderbook_age_ms: latency.and_then(|latency| latency.max_orderbook_age_ms),
        max_signal_latency_ms: config.liquidity.max_signal_latency_ms,
        max_allowed_orderbook_age_ms: config.liquidity.max_orderbook_age_ms,
        depth_total_latency_ms: latency
            .and_then(|latency| latency.depth.as_ref())
            .and_then(|feed| feed.total_latency_ms),
        agg_trade_total_latency_ms: latency
            .and_then(|latency| latency.agg_trade.as_ref())
            .and_then(|feed| feed.total_latency_ms),
        book_ticker_total_latency_ms: latency
            .and_then(|latency| latency.book_ticker.as_ref())
            .and_then(|feed| feed.total_latency_ms),
        snapshot_generated_at: snapshot.map(|snapshot| snapshot.generated_at),
    }
}

fn liquidity_readiness_blockers(
    config: &Config,
    health: DataHealth,
    snapshot: Option<&LiquidityApiSnapshotV1>,
) -> Vec<String> {
    let Some(snapshot) = snapshot else {
        return vec!["snapshot_unavailable".to_string()];
    };
    let mut blockers = Vec::new();
    if health != DataHealth::Ready {
        blockers.push(format!("data_health_not_ready:{health:?}"));
    }
    if snapshot.snapshot.data_confidence != DataConfidence::High {
        blockers.push(format!(
            "data_confidence_not_high:{:?}",
            snapshot.snapshot.data_confidence
        ));
    }
    if snapshot.snapshot.orderbook_status != OrderBookStatus::Ready {
        blockers.push(format!(
            "orderbook_not_ready:{:?}",
            snapshot.snapshot.orderbook_status
        ));
    }
    if !snapshot.snapshot.is_execution_grade {
        blockers.push("snapshot_not_execution_grade".to_string());
    }
    let latency = &snapshot.snapshot.latency;
    if !latency.is_execution_grade {
        blockers.push("latency_not_execution_grade".to_string());
    }
    for feed in missing_liquidity_feeds(config, Some(snapshot)) {
        blockers.push(format!("missing_feed:{feed}"));
    }
    match latency.max_total_latency_ms {
        Some(value) if value > config.liquidity.max_signal_latency_ms => blockers.push(format!(
            "max_total_latency_exceeded:{value}>{}",
            config.liquidity.max_signal_latency_ms
        )),
        Some(_) => {}
        None => blockers.push("max_total_latency_missing".to_string()),
    }
    match latency.max_orderbook_age_ms {
        Some(value) if value > config.liquidity.max_orderbook_age_ms => blockers.push(format!(
            "max_orderbook_age_exceeded:{value}>{}",
            config.liquidity.max_orderbook_age_ms
        )),
        Some(_) => {}
        None => blockers.push("max_orderbook_age_missing".to_string()),
    }
    blockers
}

pub(super) fn missing_liquidity_feeds(
    config: &Config,
    snapshot: Option<&LiquidityApiSnapshotV1>,
) -> Vec<String> {
    let Some(snapshot) = snapshot else {
        return vec![
            "depth".to_string(),
            "agg_trade".to_string(),
            "book_ticker".to_string(),
        ];
    };
    [
        (
            "depth",
            !feed_latency_is_fresh(config, snapshot.snapshot.latency.depth.as_ref()),
        ),
        (
            "agg_trade",
            !feed_latency_is_fresh(config, snapshot.snapshot.latency.agg_trade.as_ref()),
        ),
        (
            "book_ticker",
            !feed_latency_is_fresh(config, snapshot.snapshot.latency.book_ticker.as_ref()),
        ),
    ]
    .into_iter()
    .filter_map(|(feed, missing)| missing.then(|| feed.to_string()))
    .collect()
}

fn feed_latency_is_fresh(
    config: &Config,
    feed: Option<&crate::liquidity::service::contracts::FeedLatencySnapshot>,
) -> bool {
    feed.and_then(|feed| feed.total_latency_ms)
        .is_some_and(|value| value <= config.liquidity.max_signal_latency_ms)
}

#[cfg(test)]
#[allow(dead_code)]
pub(super) fn high_confidence_snapshot_can_feed_strategy(
    config: &Config,
    liquidity_snapshot: &LiquidityApiSnapshotV1,
    health: DataHealth,
) -> bool {
    liquidity_snapshot.snapshot.data_confidence == DataConfidence::High
        && liquidity_snapshot.snapshot.orderbook_status == OrderBookStatus::Ready
        && liquidity_snapshot.snapshot.is_execution_grade
        && health == DataHealth::Ready
        && high_confidence_liquidity_ready(config, liquidity_snapshot)
}

pub(super) fn high_confidence_liquidity_ready(
    config: &Config,
    liquidity_snapshot: &LiquidityApiSnapshotV1,
) -> bool {
    let latency = &liquidity_snapshot.snapshot.latency;
    liquidity_snapshot.snapshot.data_confidence == DataConfidence::High
        && liquidity_snapshot.snapshot.orderbook_status == OrderBookStatus::Ready
        && liquidity_snapshot.snapshot.is_execution_grade
        && feed_latency_is_fresh(config, latency.depth.as_ref())
        && feed_latency_is_fresh(config, latency.agg_trade.as_ref())
        && feed_latency_is_fresh(config, latency.book_ticker.as_ref())
        && latency.is_execution_grade
        && latency
            .max_total_latency_ms
            .is_some_and(|value| value <= config.liquidity.max_signal_latency_ms)
        && latency
            .max_orderbook_age_ms
            .is_some_and(|value| value <= config.liquidity.max_orderbook_age_ms)
}

pub(super) fn mark_waiting_for_high_confidence(decision: &mut MarketDecision) {
    if !decision.grade.shows_key_levels() {
        decision.market_structure_context = None;
        decision
            .reasons
            .retain(|reason| !is_liquidity_execution_wait_reason(reason));
        return;
    }
    decision.advice = MarketAdvice::NoTrade;
    if matches!(decision.severity, AlertSeverity::Info) {
        decision.severity = AlertSeverity::Warning;
    }
    decision.market_structure_context = None;
    let reason = "高可信盘口未就绪，跳过执行级分析".to_string();
    if !decision.reasons.iter().any(|existing| existing == &reason) {
        decision.reasons.push(reason);
    }
}

#[cfg(test)]
#[allow(dead_code)]
pub(super) fn mark_waiting_for_strategy_data(decision: &mut MarketDecision, health: DataHealth) {
    decision.advice = MarketAdvice::NoTrade;
    if matches!(decision.severity, AlertSeverity::Info) {
        decision.severity = AlertSeverity::Warning;
    }
    decision.market_structure_context = None;
    let stale_high_confidence_reason = "高可信盘口未就绪，跳过执行级分析";
    decision
        .reasons
        .retain(|reason| !reason.contains(stale_high_confidence_reason));
    let reason = match health {
        DataHealth::WarmingUp => "盘口已高可信，但策略仍在预热，跳过执行级分析",
        DataHealth::Stale => "盘口已高可信，但策略行情过期，跳过执行级分析",
        DataHealth::Degraded => "盘口已高可信，但策略行情连接降级/重连中，跳过执行级分析",
        DataHealth::Ready => "盘口已高可信，但策略数据未就绪，跳过执行级分析",
    }
    .to_string();
    if !decision.reasons.iter().any(|existing| existing == &reason) {
        decision.reasons.push(reason);
    }
}
