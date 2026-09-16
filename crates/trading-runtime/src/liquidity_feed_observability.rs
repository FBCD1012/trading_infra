use std::sync::{Arc, Mutex};

use anyhow::Error;
use chrono::Utc;
use trading_infra::observability::{
    HealthState, ModuleContext, ModuleDescriptor, ModuleKind, ObservabilityLayer, ProcessIdentity,
};
use trading_infra::websocket_transport::ConnectionEstablishedHook;

const FEED_OBSERVABILITY_VERSION: &str = "market-feed-observability.v1";
const UNAVAILABLE_AFTER_FAILURES: u32 = 5;
const UNAVAILABLE_AFTER_MS: i64 = 30_000;
const SUMMARY_INTERVAL_MS: i64 = 60_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarketFeed {
    Futures,
    Depth,
    AggTrade,
    BookTicker,
    Liquidation,
}

impl MarketFeed {
    pub const ALL: [Self; 5] = [
        Self::Futures,
        Self::Depth,
        Self::AggTrade,
        Self::BookTicker,
        Self::Liquidation,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Futures => "futures",
            Self::Depth => "depth",
            Self::AggTrade => "agg_trade",
            Self::BookTicker => "book_ticker",
            Self::Liquidation => "liquidation",
        }
    }

    fn module_name(self) -> String {
        format!("market-feed-{}", self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeedHealth {
    Starting,
    Healthy,
    Degraded,
    Unavailable,
    Stopped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeedTransition {
    Healthy,
    Degraded,
    Unavailable,
    Recovered,
    Stopped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FeedLifecycleOutcome {
    pub transition: Option<FeedTransition>,
    pub outage_duration_ms: Option<i64>,
    pub connected_duration_ms: Option<i64>,
    pub consecutive_failures: u32,
    pub backoff_ms: Option<u64>,
    pub summary_due: bool,
}

impl FeedLifecycleOutcome {
    fn quiet(consecutive_failures: u32) -> Self {
        Self {
            transition: None,
            outage_duration_ms: None,
            connected_duration_ms: None,
            consecutive_failures,
            backoff_ms: None,
            summary_due: false,
        }
    }
}

#[derive(Debug)]
pub struct FeedLifecycleState {
    health: FeedHealth,
    started_at_ms: i64,
    connected_once: bool,
    outage_started_ms: Option<i64>,
    connected_at_ms: Option<i64>,
    consecutive_failures: u32,
    last_summary_ms: Option<i64>,
}

impl FeedLifecycleState {
    pub fn new(started_at_ms: i64) -> Self {
        Self {
            health: FeedHealth::Starting,
            started_at_ms,
            connected_once: false,
            outage_started_ms: None,
            connected_at_ms: None,
            consecutive_failures: 0,
            last_summary_ms: None,
        }
    }

    pub const fn health(&self) -> FeedHealth {
        self.health
    }

    pub fn connected(&mut self, now_ms: i64) -> FeedLifecycleOutcome {
        if self.health == FeedHealth::Stopped {
            return FeedLifecycleOutcome::quiet(self.consecutive_failures);
        }
        let failures = self.consecutive_failures;
        let outage_duration_ms = self
            .outage_started_ms
            .map(|started| now_ms.saturating_sub(started).max(0));
        let transition = if self.outage_started_ms.is_some() {
            Some(FeedTransition::Recovered)
        } else if !self.connected_once {
            Some(FeedTransition::Healthy)
        } else {
            None
        };
        self.health = FeedHealth::Healthy;
        self.connected_once = true;
        self.outage_started_ms = None;
        self.connected_at_ms = Some(now_ms);
        self.consecutive_failures = 0;
        self.last_summary_ms = None;
        FeedLifecycleOutcome {
            transition,
            outage_duration_ms,
            connected_duration_ms: None,
            consecutive_failures: failures,
            backoff_ms: None,
            summary_due: false,
        }
    }

    pub fn disconnected(&mut self, now_ms: i64) -> FeedLifecycleOutcome {
        if self.health == FeedHealth::Stopped {
            return FeedLifecycleOutcome::quiet(self.consecutive_failures);
        }
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        let outage_started_ms = *self.outage_started_ms.get_or_insert(now_ms);
        let connected_duration_ms = self
            .connected_at_ms
            .take()
            .map(|connected| now_ms.saturating_sub(connected).max(0));
        self.last_summary_ms.get_or_insert(now_ms);
        let outage_duration_ms = now_ms.saturating_sub(outage_started_ms).max(0);
        let transition =
            if self.health == FeedHealth::Healthy || self.health == FeedHealth::Starting {
                self.health = FeedHealth::Degraded;
                Some(FeedTransition::Degraded)
            } else if self.health != FeedHealth::Unavailable
                && (self.consecutive_failures >= UNAVAILABLE_AFTER_FAILURES
                    || outage_duration_ms >= UNAVAILABLE_AFTER_MS)
            {
                self.health = FeedHealth::Unavailable;
                Some(FeedTransition::Unavailable)
            } else {
                None
            };
        FeedLifecycleOutcome {
            transition,
            outage_duration_ms: Some(outage_duration_ms),
            connected_duration_ms,
            consecutive_failures: self.consecutive_failures,
            backoff_ms: None,
            summary_due: false,
        }
    }

    pub fn reconnect_scheduled(&mut self, now_ms: i64, backoff_ms: u64) -> FeedLifecycleOutcome {
        if self.health == FeedHealth::Stopped {
            return FeedLifecycleOutcome::quiet(self.consecutive_failures);
        }
        let summary_due = self
            .last_summary_ms
            .is_some_and(|last| now_ms.saturating_sub(last) >= SUMMARY_INTERVAL_MS);
        if summary_due {
            self.last_summary_ms = Some(now_ms);
        }
        FeedLifecycleOutcome {
            transition: None,
            outage_duration_ms: self
                .outage_started_ms
                .map(|started| now_ms.saturating_sub(started).max(0)),
            connected_duration_ms: None,
            consecutive_failures: self.consecutive_failures,
            backoff_ms: Some(backoff_ms),
            summary_due,
        }
    }

    pub fn stopped(&mut self, now_ms: i64) -> FeedLifecycleOutcome {
        if self.health == FeedHealth::Stopped {
            return FeedLifecycleOutcome::quiet(self.consecutive_failures);
        }
        self.health = FeedHealth::Stopped;
        FeedLifecycleOutcome {
            transition: Some(FeedTransition::Stopped),
            outage_duration_ms: self
                .outage_started_ms
                .map(|started| now_ms.saturating_sub(started).max(0)),
            connected_duration_ms: self
                .connected_at_ms
                .take()
                .map(|connected| now_ms.saturating_sub(connected).max(0)),
            consecutive_failures: self.consecutive_failures,
            backoff_ms: None,
            summary_due: false,
        }
    }

    pub fn uptime_ms(&self, now_ms: i64) -> i64 {
        now_ms.saturating_sub(self.started_at_ms).max(0)
    }
}

#[derive(Clone)]
pub struct FeedObserver {
    feed: MarketFeed,
    endpoint_id: String,
    context: ModuleContext,
    state: Arc<Mutex<FeedLifecycleState>>,
}

impl FeedObserver {
    pub fn new(
        identity: ProcessIdentity,
        feed: MarketFeed,
        symbol: impl Into<String>,
        endpoint: &str,
    ) -> Self {
        let context = ModuleContext::new(
            identity,
            ModuleDescriptor::new(
                feed.module_name(),
                ObservabilityLayer::Market,
                FEED_OBSERVABILITY_VERSION,
                ModuleKind::MarketSource,
            ),
        )
        .with_symbol(symbol);
        context.registered();
        context.started();
        Self {
            feed,
            endpoint_id: sanitized_endpoint_id(endpoint),
            context,
            state: Arc::new(Mutex::new(FeedLifecycleState::new(now_ms()))),
        }
    }

    pub fn connected(&self) {
        let now_ms = now_ms();
        let outcome = self.with_state(|state| state.connected(now_ms));
        match outcome.transition {
            Some(FeedTransition::Healthy) => {
                self.emit(
                    tracing::Level::INFO,
                    "feed.connected",
                    "market feed connected",
                    outcome,
                    None,
                );
            }
            Some(FeedTransition::Recovered) => {
                self.emit(
                    tracing::Level::INFO,
                    "feed.recovered",
                    "market feed recovered",
                    outcome,
                    None,
                );
            }
            _ => {}
        }
    }

    pub fn connection_established_hook(&self) -> ConnectionEstablishedHook {
        let observer = self.clone();
        ConnectionEstablishedHook::new(move || observer.connected())
    }

    pub fn disconnected(&self, error: &Error) {
        let outcome = self.with_state(|state| state.disconnected(now_ms()));
        match outcome.transition {
            Some(FeedTransition::Degraded) => self.emit(
                tracing::Level::WARN,
                "feed.degraded",
                "market feed disconnected",
                outcome,
                Some(error),
            ),
            Some(FeedTransition::Unavailable) => self.emit(
                tracing::Level::ERROR,
                "feed.unavailable",
                "market feed unavailable",
                outcome,
                Some(error),
            ),
            _ => {}
        }
    }

    pub fn reconnect_scheduled(&self, backoff_ms: u64, error: &Error) {
        let outcome = self.with_state(|state| state.reconnect_scheduled(now_ms(), backoff_ms));
        if outcome.consecutive_failures <= 3 || outcome.summary_due {
            self.emit(
                tracing::Level::WARN,
                "feed.reconnect_scheduled",
                "market feed reconnect scheduled",
                outcome,
                Some(error),
            );
        }
    }

    pub fn stopped(&self) {
        let now = now_ms();
        let uptime_ms = self.with_state(|state| state.uptime_ms(now));
        let outcome = self.with_state(|state| state.stopped(now));
        if outcome.transition == Some(FeedTransition::Stopped) {
            let mut event =
                self.base_event(tracing::Level::INFO, "feed.stopped", "market feed stopped");
            event.fields.insert("uptime_ms".into(), uptime_ms.into());
            event.fields.insert(
                "health_state".into(),
                serde_json::to_value(HealthState::Stopped).unwrap_or(serde_json::Value::Null),
            );
            self.context.emit(event);
        }
    }

    fn with_state<T>(&self, operation: impl FnOnce(&mut FeedLifecycleState) -> T) -> T {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        operation(&mut state)
    }

    fn emit(
        &self,
        level: tracing::Level,
        event_code: &str,
        message: &str,
        outcome: FeedLifecycleOutcome,
        failure: Option<&Error>,
    ) {
        let mut event = self.base_event(level, event_code, message);
        event.fields.insert(
            "attempt".into(),
            u64::from(outcome.consecutive_failures).into(),
        );
        if let Some(value) = outcome.outage_duration_ms {
            event
                .fields
                .insert("outage_duration_ms".into(), value.into());
        }
        if let Some(value) = outcome.backoff_ms {
            event.fields.insert("backoff_ms".into(), value.into());
        }
        if let Some(connected_duration_ms) = outcome.connected_duration_ms {
            event
                .fields
                .insert("connected_duration_ms".into(), connected_duration_ms.into());
        }
        if let Some(state) = outcome.transition.map(health_state_for_transition) {
            event.fields.insert(
                "health_state".into(),
                serde_json::to_value(state).unwrap_or(serde_json::Value::Null),
            );
        }
        if let Some(error) = failure {
            event
                .fields
                .insert("error_class".into(), classify_feed_error(error).into());
            event
                .fields
                .insert("error_chain".into(), format!("{error:#}").into());
        }
        self.context.emit(event);
    }

    fn base_event(
        &self,
        level: tracing::Level,
        event_code: &str,
        message: &str,
    ) -> trading_infra::observability::ObservabilityEvent {
        let mut event = self.context.event(level, event_code, message);
        event
            .fields
            .insert("feed".into(), self.feed.as_str().into());
        event
            .fields
            .insert("source".into(), "binance-public-ws".into());
        event.fields.insert("market".into(), "futures".into());
        event
            .fields
            .insert("endpoint_id".into(), self.endpoint_id.clone().into());
        event
    }
}

fn health_state_for_transition(transition: FeedTransition) -> HealthState {
    match transition {
        FeedTransition::Healthy | FeedTransition::Recovered => HealthState::Healthy,
        FeedTransition::Degraded => HealthState::Degraded,
        FeedTransition::Unavailable => HealthState::Unavailable,
        FeedTransition::Stopped => HealthState::Stopped,
    }
}

pub fn classify_feed_error(error: &Error) -> &'static str {
    let rendered = format!("{error:#}").to_ascii_lowercase();
    if rendered.contains("timed out") || rendered.contains("timeout") {
        "timeout"
    } else if rendered.contains("tls") || rendered.contains("close_notify") {
        "tls_eof"
    } else if rendered.contains("closed") || rendered.contains("peer close") {
        "peer_closed"
    } else if rendered.contains("dispatch") || rendered.contains("channel") {
        "downstream_closed"
    } else if rendered.contains("parse") || rendered.contains("protocol") {
        "protocol"
    } else {
        "unknown"
    }
}

fn sanitized_endpoint_id(endpoint: &str) -> String {
    reqwest::Url::parse(endpoint).map_or_else(
        |_| "invalid-endpoint".to_owned(),
        |url| {
            let host = url.host_str().unwrap_or("unknown-host");
            format!("{host}{}", url.path())
        },
    )
}

fn now_ms() -> i64 {
    Utc::now().timestamp_millis()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_handshake_becomes_healthy() {
        let mut state = FeedLifecycleState::new(1_000);

        let outcome = state.connected(1_100);

        assert_eq!(outcome.transition, Some(FeedTransition::Healthy));
        assert_eq!(outcome.outage_duration_ms, None);
        assert_eq!(state.health(), FeedHealth::Healthy);
    }

    #[test]
    fn first_disconnect_degrades_and_fifth_failure_becomes_unavailable() {
        let mut state = FeedLifecycleState::new(1_000);
        state.connected(1_100);

        let first = state.disconnected(2_000);
        assert_eq!(first.transition, Some(FeedTransition::Degraded));
        assert_eq!(first.connected_duration_ms, Some(900));
        for timestamp_ms in [3_000, 4_000, 5_000] {
            assert_eq!(state.disconnected(timestamp_ms).transition, None);
        }
        let fifth = state.disconnected(6_000);

        assert_eq!(fifth.transition, Some(FeedTransition::Unavailable));
        assert_eq!(fifth.consecutive_failures, 5);
        assert_eq!(state.health(), FeedHealth::Unavailable);
    }

    #[test]
    fn thirty_second_outage_becomes_unavailable_before_fifth_failure() {
        let mut state = FeedLifecycleState::new(1_000);
        state.connected(1_000);
        state.disconnected(2_000);

        let outcome = state.disconnected(32_000);

        assert_eq!(outcome.transition, Some(FeedTransition::Unavailable));
        assert_eq!(outcome.consecutive_failures, 2);
    }

    #[test]
    fn successful_handshake_recovers_with_outage_duration() {
        let mut state = FeedLifecycleState::new(1_000);
        state.connected(1_000);
        state.disconnected(2_000);

        let recovered = state.connected(7_000);

        assert_eq!(recovered.transition, Some(FeedTransition::Recovered));
        assert_eq!(recovered.outage_duration_ms, Some(5_000));
        assert_eq!(recovered.consecutive_failures, 1);
        assert_eq!(state.health(), FeedHealth::Healthy);
    }

    #[test]
    fn retry_summary_is_rate_limited_to_sixty_seconds() {
        let mut state = FeedLifecycleState::new(1_000);
        state.connected(1_000);
        state.disconnected(2_000);

        assert!(!state.reconnect_scheduled(3_000, 1_000).summary_due);
        assert!(state.reconnect_scheduled(62_000, 30_000).summary_due);
        assert!(!state.reconnect_scheduled(90_000, 30_000).summary_due);
        assert!(state.reconnect_scheduled(122_000, 30_000).summary_due);
    }

    #[test]
    fn quiet_connected_feed_stays_healthy_until_transport_reports_failure() {
        let mut state = FeedLifecycleState::new(1_000);
        state.connected(1_100);

        assert_eq!(state.health(), FeedHealth::Healthy);
        assert_eq!(state.health(), FeedHealth::Healthy);
    }

    #[test]
    fn stop_transition_is_emitted_once() {
        let mut state = FeedLifecycleState::new(1_000);
        state.connected(1_100);

        assert_eq!(
            state.stopped(2_000).transition,
            Some(FeedTransition::Stopped)
        );
        assert_eq!(state.stopped(3_000).transition, None);
        assert_eq!(state.health(), FeedHealth::Stopped);
    }

    #[test]
    fn every_liquidity_feed_has_a_stable_tag() {
        assert_eq!(
            MarketFeed::ALL.map(MarketFeed::as_str),
            [
                "futures",
                "depth",
                "agg_trade",
                "book_ticker",
                "liquidation",
            ]
        );
    }
}
