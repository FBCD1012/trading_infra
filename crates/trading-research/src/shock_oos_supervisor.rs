//! Deterministic quality supervision for Shock Future OOS.
//!
//! This module decides whether derived research may run. It never changes raw
//! ingestion, model math, trigger thresholds, or settlement labels.

use serde::{Deserialize, Serialize};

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
        if quality.session_id != self.session_id {
            self.enter_paused(now_ms, vec!["SESSION_ID_MISMATCH".into()], policy);
            return;
        }

        let full_grade = quality.full_grade();
        let blockers = quality.effective_blockers();
        match self.phase {
            SupervisorPhase::WarmingUp
            | SupervisorPhase::Paused
            | SupervisorPhase::Cooldown => {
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
            SupervisorPhase::Paused | SupervisorPhase::Cooldown => {
                self.retry_at_ms.map(|deadline| deadline.saturating_sub(now_ms))
            }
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

    fn enter_paused(
        &mut self,
        now_ms: i64,
        blockers: Vec<String>,
        policy: &SupervisorPolicy,
    ) {
        let index = self
            .retry_attempt
            .min(policy.retry_backoff_ms.len().saturating_sub(1));
        let delay = policy.retry_backoff_ms.get(index).copied().unwrap_or(60_000);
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
}
