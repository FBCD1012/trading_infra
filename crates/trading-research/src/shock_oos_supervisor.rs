//! Deterministic quality supervision for Shock Future OOS.
//!
//! This module decides whether derived research may run. It never changes raw
//! ingestion, model math, trigger thresholds, or settlement labels.

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const SUPERVISOR_PROTOCOL: &str = "shock_oos_supervisor.v1";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum SupervisorPhase {
    WarmingUp,
    FullGradeStabilizing,
    Collecting,
    DegradedGrace,
    Paused,
    Cooldown,
}

impl SupervisorPhase {
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::WarmingUp => "WARMING_UP",
            Self::FullGradeStabilizing => "FULL_GRADE_STABILIZING",
            Self::Collecting => "COLLECTING",
            Self::DegradedGrace => "DEGRADED_GRACE",
            Self::Paused => "PAUSED",
            Self::Cooldown => "COOLDOWN",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RequiredFeedHealth {
    pub depth: bool,
    pub agg_trade: bool,
    pub book_ticker: bool,
    pub futures: bool,
    pub liquidation_transport: bool,
}

impl RequiredFeedHealth {
    pub fn all_ready(&self) -> bool {
        self.depth
            && self.agg_trade
            && self.book_ticker
            && self.futures
            && self.liquidation_transport
    }

    pub fn blockers(&self) -> Vec<String> {
        [
            (!self.depth).then_some("DEPTH_UNAVAILABLE"),
            (!self.agg_trade).then_some("AGG_TRADE_UNAVAILABLE"),
            (!self.book_ticker).then_some("BOOK_TICKER_UNAVAILABLE"),
            (!self.futures).then_some("FUTURES_UNAVAILABLE"),
            (!self.liquidation_transport).then_some("LIQUIDATION_TRANSPORT_UNAVAILABLE"),
        ]
        .into_iter()
        .flatten()
        .map(str::to_owned)
        .collect()
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct MarketQualitySnapshot {
    pub observed_at_ms: i64,
    pub session_id: String,
    pub feeds: RequiredFeedHealth,
    pub liquidity_execution_grade: bool,
    pub wall_ready: bool,
    pub raw_tape_healthy: bool,
    pub raw_tape_lag_frames: u64,
    pub raw_tape_gap_count: u64,
    pub oi_ready: bool,
    pub rest_cooldown_until_ms: Option<i64>,
    #[serde(default)]
    pub blockers: Vec<String>,
}

impl MarketQualitySnapshot {
    pub fn full_grade(&self) -> bool {
        self.feeds.all_ready()
            && self.liquidity_execution_grade
            && self.wall_ready
            && self.raw_tape_healthy
            && self.raw_tape_lag_frames == 0
    }

    pub fn effective_blockers(&self) -> Vec<String> {
        let mut blockers = self.feeds.blockers();
        if !self.liquidity_execution_grade {
            blockers.push("LIQUIDITY_NOT_EXECUTION_GRADE".into());
        }
        if !self.wall_ready {
            blockers.push("WALL_NOT_READY".into());
        }
        if !self.raw_tape_healthy {
            blockers.push("RAW_TAPE_UNHEALTHY".into());
        }
        if self.raw_tape_lag_frames > 0 {
            blockers.push("RAW_TAPE_CONSUMER_LAG".into());
        }
        blockers.extend(self.blockers.iter().cloned());
        blockers.sort();
        blockers.dedup();
        blockers
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SupervisorPolicy {
    pub degraded_grace_ms: i64,
    pub recovery_stable_ms: i64,
    pub retry_backoff_ms: Vec<i64>,
}

impl Default for SupervisorPolicy {
    fn default() -> Self {
        Self {
            degraded_grace_ms: 10_000,
            recovery_stable_ms: 30_000,
            retry_backoff_ms: vec![5_000, 10_000, 30_000, 60_000],
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SupervisorState {
    pub protocol: String,
    pub session_id: String,
    pub phase: SupervisorPhase,
    pub phase_since_ms: i64,
    pub last_observed_at_ms: i64,
    pub stable_since_ms: Option<i64>,
    pub retry_at_ms: Option<i64>,
    pub retry_attempt: usize,
    pub blockers: Vec<String>,
    pub oos_should_run: bool,
    pub accept_new_events: bool,
}

impl SupervisorState {
    pub fn new(session_id: impl Into<String>, now_ms: i64) -> Self {
        Self {
            protocol: SUPERVISOR_PROTOCOL.into(),
            session_id: session_id.into(),
            phase: SupervisorPhase::WarmingUp,
            phase_since_ms: now_ms,
            last_observed_at_ms: now_ms,
            stable_since_ms: None,
            retry_at_ms: None,
            retry_attempt: 0,
            blockers: vec!["SOURCE_WARMING_UP".into()],
            oos_should_run: false,
            accept_new_events: false,
        }
    }

    pub fn advance(
        &mut self,
        quality: &MarketQualitySnapshot,
        now_ms: i64,
        policy: &SupervisorPolicy,
    ) {
        self.last_observed_at_ms = quality.observed_at_ms;
        if quality.session_id != self.session_id {
            self.enter_paused(now_ms, vec!["SESSION_ID_MISMATCH".into()], policy);
            return;
        }

        let full_grade = quality.full_grade();
        let blockers = quality.effective_blockers();
        match self.phase {
            SupervisorPhase::WarmingUp | SupervisorPhase::Paused | SupervisorPhase::Cooldown => {
                if full_grade {
                    self.enter_stabilizing(now_ms);
                } else if let Some(until_ms) = active_cooldown(quality, now_ms) {
                    self.enter_cooldown(now_ms, until_ms, blockers);
                } else if self.phase == SupervisorPhase::Paused
                    && self.retry_at_ms.is_some_and(|retry_at| now_ms < retry_at)
                {
                    self.blockers = blockers;
                } else {
                    self.enter_paused(now_ms, blockers, policy);
                }
            }
            SupervisorPhase::FullGradeStabilizing => {
                if !full_grade {
                    if let Some(until_ms) = active_cooldown(quality, now_ms) {
                        self.enter_cooldown(now_ms, until_ms, blockers);
                    } else {
                        self.enter_paused(now_ms, blockers, policy);
                    }
                } else if now_ms.saturating_sub(self.stable_since_ms.unwrap_or(now_ms))
                    >= policy.recovery_stable_ms
                {
                    self.phase = SupervisorPhase::Collecting;
                    self.phase_since_ms = now_ms;
                    self.stable_since_ms = None;
                    self.retry_at_ms = None;
                    self.retry_attempt = 0;
                    self.blockers.clear();
                    self.oos_should_run = true;
                    self.accept_new_events = true;
                }
            }
            SupervisorPhase::Collecting => {
                if !full_grade {
                    self.phase = SupervisorPhase::DegradedGrace;
                    self.phase_since_ms = now_ms;
                    self.blockers = blockers;
                    self.oos_should_run = true;
                    self.accept_new_events = false;
                }
            }
            SupervisorPhase::DegradedGrace => {
                if full_grade {
                    self.phase = SupervisorPhase::Collecting;
                    self.phase_since_ms = now_ms;
                    self.blockers.clear();
                    self.oos_should_run = true;
                    self.accept_new_events = true;
                } else if now_ms.saturating_sub(self.phase_since_ms) >= policy.degraded_grace_ms {
                    if let Some(until_ms) = active_cooldown(quality, now_ms) {
                        self.enter_cooldown(now_ms, until_ms, blockers);
                    } else {
                        self.enter_paused(now_ms, blockers, policy);
                    }
                } else {
                    self.blockers = blockers;
                    self.accept_new_events = false;
                }
            }
        }
    }

    pub fn recovery_remaining_ms(&self, now_ms: i64, policy: &SupervisorPolicy) -> Option<i64> {
        match self.phase {
            SupervisorPhase::FullGradeStabilizing => Some(
                policy
                    .recovery_stable_ms
                    .saturating_sub(now_ms.saturating_sub(self.stable_since_ms.unwrap_or(now_ms))),
            ),
            SupervisorPhase::Paused | SupervisorPhase::Cooldown => self
                .retry_at_ms
                .map(|deadline| deadline.saturating_sub(now_ms)),
            SupervisorPhase::DegradedGrace => Some(
                policy
                    .degraded_grace_ms
                    .saturating_sub(now_ms.saturating_sub(self.phase_since_ms)),
            ),
            SupervisorPhase::WarmingUp | SupervisorPhase::Collecting => None,
        }
    }

    fn enter_stabilizing(&mut self, now_ms: i64) {
        self.phase = SupervisorPhase::FullGradeStabilizing;
        self.phase_since_ms = now_ms;
        self.stable_since_ms = Some(now_ms);
        self.retry_at_ms = None;
        self.blockers.clear();
        self.oos_should_run = false;
        self.accept_new_events = false;
    }

    fn enter_cooldown(&mut self, now_ms: i64, until_ms: i64, mut blockers: Vec<String>) {
        blockers.push("REST_418_COOLDOWN".into());
        blockers.sort();
        blockers.dedup();
        self.phase = SupervisorPhase::Cooldown;
        self.phase_since_ms = now_ms;
        self.stable_since_ms = None;
        self.retry_at_ms = Some(until_ms);
        self.blockers = blockers;
        self.oos_should_run = false;
        self.accept_new_events = false;
    }

    fn enter_paused(&mut self, now_ms: i64, blockers: Vec<String>, policy: &SupervisorPolicy) {
        let index = self
            .retry_attempt
            .min(policy.retry_backoff_ms.len().saturating_sub(1));
        let delay = policy
            .retry_backoff_ms
            .get(index)
            .copied()
            .unwrap_or(60_000);
        self.phase = SupervisorPhase::Paused;
        self.phase_since_ms = now_ms;
        self.stable_since_ms = None;
        self.retry_at_ms = Some(now_ms.saturating_add(delay));
        self.retry_attempt = self.retry_attempt.saturating_add(1);
        self.blockers = blockers;
        self.oos_should_run = false;
        self.accept_new_events = false;
    }
}

fn active_cooldown(quality: &MarketQualitySnapshot, now_ms: i64) -> Option<i64> {
    quality
        .rest_cooldown_until_ms
        .filter(|until_ms| *until_ms > now_ms)
}

pub fn quality_from_health_documents(
    session_id: impl Into<String>,
    now_ms: i64,
    liquidity: &Value,
    wall: &Value,
    gateway: &Value,
) -> MarketQualitySnapshot {
    let connected = |feed: &str| {
        liquidity
            .pointer(&format!("/feed_transports/{feed}/connected"))
            .and_then(Value::as_bool)
            .unwrap_or_else(|| {
                liquidity
                    .get("feeds_connected")
                    .and_then(Value::as_array)
                    .is_some_and(|feeds| feeds.iter().any(|value| value.as_str() == Some(feed)))
            })
    };
    let fresh = |field: &str| {
        liquidity
            .get(field)
            .and_then(Value::as_i64)
            .is_some_and(|age| (0..=2_000).contains(&age))
    };
    let futures_fallback = liquidity
        .get("last_closed_kline_age_ms")
        .and_then(Value::as_i64)
        .is_some_and(|age| (0..=120_000).contains(&age))
        && liquidity
            .get("closed_kline_gap_count_10m")
            .and_then(Value::as_u64)
            .unwrap_or(1)
            == 0;
    let liquidation_fallback = liquidity
        .get("liquidation_feed_observed")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let feeds = RequiredFeedHealth {
        depth: connected("depth") && fresh("last_depth_age_ms"),
        // A connected aggTrade socket with active transport supervision is
        // healthy even when the market is briefly quiet. Event age describes
        // activity, not transport continuity.
        agg_trade: connected("agg_trade"),
        book_ticker: connected("book_ticker") && fresh("last_book_ticker_age_ms"),
        futures: connected("futures") || futures_fallback,
        liquidation_transport: connected("liquidation") || liquidation_fallback,
    };
    let wall_ready = wall
        .get("wall_engine_warmed_up")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        && wall
            .get("depth_sequence_continuous")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        && !wall
            .get("persistence_paused_low_disk")
            .and_then(Value::as_bool)
            .unwrap_or(true)
        && wall
            .get("persistence_last_error")
            .is_none_or(Value::is_null);
    let aggregate_execution_grade = liquidity
        .get("latest_execution_grade")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        && liquidity
            .get("high_confidence_ready")
            .and_then(Value::as_bool)
            .unwrap_or(false);
    // The generic high-confidence flag includes the age of the last trade.
    // For event OOS, a quiet but connected aggTrade stream is still complete;
    // require fresh order-book facts and structural readiness instead.
    let structural_execution_grade = liquidity
        .get("latest_orderbook_status")
        .and_then(Value::as_str)
        .is_some_and(|status| status.eq_ignore_ascii_case("ready"))
        && liquidity
            .get("latest_data_confidence")
            .and_then(Value::as_str)
            .is_some_and(|confidence| confidence.eq_ignore_ascii_case("high"))
        && feeds.depth
        && feeds.book_ticker;
    let liquidity_execution_grade = aggregate_execution_grade || structural_execution_grade;
    let rest_cooldown_until_ms = gateway
        .get("cooldown_until_ms")
        .and_then(Value::as_i64)
        .filter(|until_ms| *until_ms > now_ms);
    let oi_ready = liquidity
        .get("open_interest_fresh")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    MarketQualitySnapshot {
        observed_at_ms: now_ms,
        session_id: session_id.into(),
        feeds,
        liquidity_execution_grade,
        wall_ready,
        // The Liquidity service only publishes post-journal facts. A tape
        // failure invalidates the affected feed generation and therefore the
        // execution-grade checks above; it is not silently treated as live.
        raw_tape_healthy: true,
        raw_tape_lag_frames: 0,
        raw_tape_gap_count: 0,
        oi_ready,
        rest_cooldown_until_ms,
        blockers: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quality(now_ms: i64, ready: bool) -> MarketQualitySnapshot {
        MarketQualitySnapshot {
            observed_at_ms: now_ms,
            session_id: "session-a".into(),
            feeds: RequiredFeedHealth {
                depth: ready,
                agg_trade: ready,
                book_ticker: ready,
                futures: ready,
                liquidation_transport: ready,
            },
            liquidity_execution_grade: ready,
            wall_ready: ready,
            raw_tape_healthy: true,
            raw_tape_lag_frames: 0,
            raw_tape_gap_count: 0,
            oi_ready: false,
            rest_cooldown_until_ms: None,
            blockers: vec![],
        }
    }

    fn collecting() -> SupervisorState {
        let policy = SupervisorPolicy::default();
        let mut state = SupervisorState::new("session-a", 0);
        state.advance(&quality(0, true), 0, &policy);
        state.advance(&quality(30_000, true), 30_000, &policy);
        assert_eq!(state.phase, SupervisorPhase::Collecting);
        state
    }

    #[test]
    fn healthy_start_requires_thirty_stable_seconds() {
        let policy = SupervisorPolicy::default();
        let mut state = SupervisorState::new("session-a", 0);
        state.advance(&quality(0, true), 0, &policy);
        assert_eq!(state.phase, SupervisorPhase::FullGradeStabilizing);
        assert!(!state.oos_should_run);
        state.advance(&quality(29_999, true), 29_999, &policy);
        assert!(!state.oos_should_run);
        state.advance(&quality(30_000, true), 30_000, &policy);
        assert_eq!(state.phase, SupervisorPhase::Collecting);
        assert!(state.oos_should_run);
        assert!(state.accept_new_events);
    }

    #[test]
    fn degradation_stops_new_events_then_pauses_after_grace() {
        let policy = SupervisorPolicy::default();
        let mut state = collecting();
        let mut degraded = quality(31_000, false);
        degraded.feeds.agg_trade = true;
        state.advance(&degraded, 31_000, &policy);
        assert_eq!(state.phase, SupervisorPhase::DegradedGrace);
        assert!(state.oos_should_run);
        assert!(!state.accept_new_events);
        state.advance(&degraded, 40_999, &policy);
        assert_eq!(state.phase, SupervisorPhase::DegradedGrace);
        state.advance(&degraded, 41_000, &policy);
        assert_eq!(state.phase, SupervisorPhase::Paused);
        assert!(!state.oos_should_run);
    }

    #[test]
    fn rest_cooldown_deadline_overrides_local_backoff() {
        let policy = SupervisorPolicy::default();
        let mut state = collecting();
        let mut degraded = quality(31_000, false);
        degraded.rest_cooldown_until_ms = Some(120_000);
        state.advance(&degraded, 31_000, &policy);
        state.advance(&degraded, 41_000, &policy);
        assert_eq!(state.phase, SupervisorPhase::Cooldown);
        assert_eq!(state.retry_at_ms, Some(120_000));
        assert!(state.blockers.contains(&"REST_418_COOLDOWN".into()));
    }

    #[test]
    fn local_retry_backoff_is_capped_at_sixty_seconds() {
        let policy = SupervisorPolicy::default();
        let mut state = SupervisorState::new("session-a", 0);
        let bad = quality(0, false);
        let expected = [5_000, 10_000, 30_000, 60_000, 60_000];
        let mut now = 0;
        for delay in expected {
            state.advance(&bad, now, &policy);
            assert_eq!(state.retry_at_ms, Some(now + delay));
            now += delay;
        }
    }

    #[test]
    fn recovery_must_be_continuously_full_grade() {
        let policy = SupervisorPolicy::default();
        let mut state = collecting();
        let bad = quality(31_000, false);
        state.advance(&bad, 31_000, &policy);
        state.advance(&bad, 41_000, &policy);
        state.advance(&quality(46_000, true), 46_000, &policy);
        assert_eq!(state.phase, SupervisorPhase::FullGradeStabilizing);
        state.advance(&bad, 60_000, &policy);
        assert_eq!(state.phase, SupervisorPhase::Paused);
        state.advance(&quality(70_000, true), 70_000, &policy);
        state.advance(&quality(99_999, true), 99_999, &policy);
        assert!(!state.oos_should_run);
        state.advance(&quality(100_000, true), 100_000, &policy);
        assert_eq!(state.phase, SupervisorPhase::Collecting);
        assert!(state.oos_should_run);
    }

    #[test]
    fn health_documents_require_all_five_transports_but_not_fresh_liquidations() {
        let transports = serde_json::json!({
            "depth": {"connected": true},
            "agg_trade": {"connected": true},
            "book_ticker": {"connected": true},
            "futures": {"connected": true},
            "liquidation": {"connected": true}
        });
        let liquidity = serde_json::json!({
            "feed_transports": transports,
            "latest_orderbook_status": "Ready",
            "latest_data_confidence": "High",
            "latest_execution_grade": false,
            "high_confidence_ready": false,
            "last_depth_age_ms": 20,
            "last_agg_trade_age_ms": 30,
            "last_book_ticker_age_ms": 40,
            "liquidation_feed_fresh": false,
            "open_interest_fresh": false
        });
        let wall = serde_json::json!({
            "wall_engine_warmed_up": true,
            "depth_sequence_continuous": true,
            "persistence_paused_low_disk": false,
            "persistence_last_error": null
        });
        let quality = quality_from_health_documents(
            "session-a",
            10_000,
            &liquidity,
            &wall,
            &serde_json::json!({"cooldown_until_ms": null}),
        );
        assert!(quality.full_grade());
        assert!(!quality.oi_ready, "OI is diagnostic, not an admission gate");
    }

    #[test]
    fn connected_quiet_agg_trade_transport_remains_available() {
        let liquidity = serde_json::json!({
            "feed_transports": {
                "depth": {"connected": true},
                "agg_trade": {"connected": true},
                "book_ticker": {"connected": true},
                "futures": {"connected": true},
                "liquidation": {"connected": true}
            },
            "latest_orderbook_status": "Ready",
            "latest_data_confidence": "High",
            "latest_execution_grade": false,
            "high_confidence_ready": false,
            "last_depth_age_ms": 20,
            "last_agg_trade_age_ms": 15_000,
            "last_book_ticker_age_ms": 40
        });
        let wall = serde_json::json!({
            "wall_engine_warmed_up": true,
            "depth_sequence_continuous": true,
            "persistence_paused_low_disk": false,
            "persistence_last_error": null
        });

        let quality = quality_from_health_documents(
            "session-a",
            20_000,
            &liquidity,
            &wall,
            &serde_json::json!({"cooldown_until_ms": null}),
        );

        assert!(quality.feeds.agg_trade);
        assert!(quality.full_grade());
    }

    #[test]
    fn health_documents_surface_gateway_cooldown_and_missing_feed() {
        let liquidity = serde_json::json!({
            "feed_transports": {
                "depth": {"connected": false},
                "agg_trade": {"connected": true},
                "book_ticker": {"connected": true},
                "futures": {"connected": true},
                "liquidation": {"connected": true}
            },
            "latest_execution_grade": false,
            "high_confidence_ready": false,
            "last_depth_age_ms": 3000,
            "last_agg_trade_age_ms": 20,
            "last_book_ticker_age_ms": 20
        });
        let quality = quality_from_health_documents(
            "session-a",
            10_000,
            &liquidity,
            &serde_json::json!({}),
            &serde_json::json!({"cooldown_until_ms": 90_000}),
        );
        assert!(!quality.full_grade());
        assert!(!quality.feeds.depth);
        assert_eq!(quality.rest_cooldown_until_ms, Some(90_000));
        assert!(
            quality
                .effective_blockers()
                .contains(&"DEPTH_UNAVAILABLE".into())
        );
    }
}
