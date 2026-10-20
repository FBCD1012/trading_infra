use std::sync::{Arc, Mutex};

use anyhow::Error;
use chrono::Utc;
use trading_infra::observability::{
    HealthState, ModuleContext, ModuleDescriptor, ModuleKind, ObservabilityLayer, ProcessIdentity,
};
use trading_infra::websocket_transport::{ConnectionEstablishedHook, WebSocketTransportEvent};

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
    ingestion: Option<trading_core::liquidity_service::AggTradeIngestionV1>,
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
            ingestion: None,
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
        self.ingestion = None;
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
    pub const fn feed(&self) -> MarketFeed {
        self.feed
    }

    pub fn market_transport_snapshot(
        &self,
    ) -> trading_core::liquidity_service::MarketFeedTransportV1 {
        self.with_state(
            |state| trading_core::liquidity_service::MarketFeedTransportV1 {
                schema_version: "market_feed_transport.v1".into(),
                feed: self.feed.as_str().into(),
                observed_at_ms: now_ms(),
                connected: state.health == FeedHealth::Healthy,
                connected_at_ms: state.connected_at_ms,
                outage_started_ms: state.outage_started_ms,
            },
        )
    }

    /// Share the existing connection lifecycle with research consumers, without
    /// creating a second observer or equating socket liveness with data freshness.
    pub fn transport_snapshot(&self) -> trading_core::liquidity_service::AggTradeTransportV1 {
        let transport = self.market_transport_snapshot();
        trading_core::liquidity_service::AggTradeTransportV1 {
            ingestion: self.with_state(|s| s.ingestion.clone()),
            schema_version: "agg_trade_transport.v1".into(),
            observed_at_ms: transport.observed_at_ms,
            connected: transport.connected,
            connected_at_ms: transport.connected_at_ms,
            outage_started_ms: transport.outage_started_ms,
        }
    }

    pub fn record_ingestion(&self, evidence: trading_core::liquidity_service::AggTradeIngestionV1) {
        self.with_state(|s| s.ingestion = Some(evidence));
    }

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
        ConnectionEstablishedHook::new(move || observer.connected()).with_transport_observer({
            let observer = self.clone();
            move |event| observer.transport_event(event)
        })
    }

    fn transport_event(&self, measured: &WebSocketTransportEvent) {
        let (level, code, message) = match measured {
            WebSocketTransportEvent::ReadProgress { .. } => (
                tracing::Level::INFO,
                "feed.transport.read_progress",
                "WebSocket receive scheduling and backpressure evidence",
            ),
            WebSocketTransportEvent::PingSent { .. } => (
                tracing::Level::DEBUG,
                "feed.heartbeat.ping_sent",
                "WebSocket active heartbeat sent",
            ),
            WebSocketTransportEvent::PongReceived { .. } => (
                tracing::Level::DEBUG,
                "feed.heartbeat.pong_received",
                "WebSocket active heartbeat acknowledged",
            ),
            WebSocketTransportEvent::UnmatchedPong => (
                tracing::Level::DEBUG,
                "feed.heartbeat.unmatched_pong",
                "WebSocket Pong did not acknowledge pending heartbeat",
            ),
            WebSocketTransportEvent::ServerPingAnswered => (
                tracing::Level::DEBUG,
                "feed.heartbeat.server_ping_answered",
                "WebSocket server Ping answered",
            ),
            WebSocketTransportEvent::HeartbeatTimeout { .. } => (
                tracing::Level::WARN,
                "feed.heartbeat.timeout",
                "WebSocket active heartbeat timed out",
            ),
            WebSocketTransportEvent::ReceiveQueueOverflow { .. } => (
                tracing::Level::WARN,
                "feed.transport.queue_overflow",
                "WebSocket receive queue overflow; connection generation invalidated",
            ),
            WebSocketTransportEvent::WriteTimeout => (
                tracing::Level::WARN,
                "feed.transport.write_timeout",
                "WebSocket control frame write timed out",
            ),
            WebSocketTransportEvent::IdleTimeout => (
                tracing::Level::WARN,
                "feed.transport.idle_timeout",
                "WebSocket transport idle timeout",
            ),
        };
        let mut event = self.base_event(level, code, message);
        match measured {
            WebSocketTransportEvent::ReadProgress {
                connection_id,
                timer_lateness_us,
                business_frames,
                business_bytes,
                last_frame_age_ms,
                last_business_age_ms,
                max_business_gap_us,
                queue_used,
                queue_high_water,
                queue_capacity,
                backpressure_active,
                backpressure_count,
                backpressure_current_us,
                backpressure_total_us,
            } => {
                let fields = serde_json::json!({
                    "connection_id":connection_id, "timer_lateness_us":timer_lateness_us,
                    "business_frames":business_frames, "business_bytes":business_bytes,
                    "last_frame_age_ms":last_frame_age_ms, "last_business_age_ms":last_business_age_ms,
                    "max_business_gap_us":max_business_gap_us, "queue_used":queue_used,
                    "queue_high_water":queue_high_water, "queue_capacity":queue_capacity,
                    "backpressure_active":backpressure_active, "backpressure_count":backpressure_count,
                    "backpressure_current_us":backpressure_current_us, "backpressure_total_us":backpressure_total_us,
                    "age_clock":"monotonic", "scope":"connection_lifetime",
                });
                event
                    .fields
                    .extend(fields.as_object().expect("diagnostic object").clone());
            }
            WebSocketTransportEvent::PingSent { ping_id } => {
                event.fields.insert("ping_id".into(), (*ping_id).into());
            }
            WebSocketTransportEvent::PongReceived { ping_id, rtt_us } => {
                event.fields.insert("ping_id".into(), (*ping_id).into());
                event.fields.insert("rtt_us".into(), (*rtt_us).into());
            }
            WebSocketTransportEvent::HeartbeatTimeout {
                last_frame_age_ms,
                last_business_age_ms,
            } => {
                event
                    .fields
                    .insert("last_frame_age_ms".into(), (*last_frame_age_ms).into());
                event.fields.insert(
                    "last_business_age_ms".into(),
                    serde_json::to_value(last_business_age_ms).unwrap_or(serde_json::Value::Null),
                );
            }
            WebSocketTransportEvent::ReceiveQueueOverflow { capacity } => {
                event
                    .fields
                    .insert("queue_capacity".into(), (*capacity as u64).into());
            }
            _ => {}
        }
        // Transport activity is evidence only. It never marks the feed recovered
        // or advances any market-data timestamp, window or model input.
        self.context.emit(event);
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
            let classification = feed_error_classification(error);
            event
                .fields
                .insert("error_class".into(), classification.0.into());
            event.fields.insert(
                "error_classification_version".into(),
                "feed-error.v2".into(),
            );
            event
                .fields
                .insert("error_classification_basis".into(), classification.1.into());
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
    feed_error_classification(error).0
}

fn feed_error_classification(error: &Error) -> (&'static str, &'static str) {
    use tokio_tungstenite::tungstenite::Error as WsError;
    // Examine concrete sources before context strings: a TLS wrapper may hide a TCP reset.
    for source in error.chain() {
        if let Some(transport) =
            source.downcast_ref::<trading_infra::websocket_transport::WebSocketTransportError>()
        {
            use trading_infra::websocket_transport::WebSocketTransportError as TransportError;
            let class = match transport {
                TransportError::HeartbeatTimeout => "heartbeat_timeout",
                TransportError::ReceiveQueueOverflow { .. } => "receive_queue_overflow",
                TransportError::WriteTimeout => "control_write_timeout",
                TransportError::IdleTimeout => "idle_timeout",
                TransportError::OwnerStopped => "transport_owner_stopped",
            };
            return (class, "typed_transport");
        }
        if let Some(io) = source.downcast_ref::<std::io::Error>() {
            if let Some(class) = classify_io_kind(io.kind()) {
                // Timeout phase and TLS EOF need message evidence beyond ErrorKind.
                return (class, "typed_io");
            }
        }
        if let Some(ws) = source.downcast_ref::<WsError>() {
            let class = match ws {
                WsError::Io(io) => classify_io_kind(io.kind()),
                WsError::ConnectionClosed | WsError::AlreadyClosed => Some("peer_closed"),
                WsError::Protocol(_) => Some("protocol"),
                WsError::Utf8 => Some("message_parse"),
                WsError::Capacity(_) => Some("message_capacity"),
                _ => None,
            };
            if let Some(class) = class {
                return (class, "typed_websocket");
            }
        }
    }
    let rendered = format!("{error:#}").to_ascii_lowercase();
    let class = if rendered.contains("idle for") || rendered.contains("idle timeout") {
        "idle_timeout"
    } else if rendered.contains("close_notify") {
        "tls_eof"
    } else if rendered.contains("certificate") {
        "tls_certificate"
    } else if rendered.contains("timed out") || rendered.contains("timeout") {
        if rendered.contains("connecting") || rendered.contains("connect timeout") {
            "connect_timeout"
        } else if rendered.contains("writing")
            || rendered.contains("reading")
            || rendered.contains("read timed")
            || rendered.contains("write timed")
        {
            "io_timeout"
        } else {
            "timeout"
        }
    } else if rendered.contains("dns")
        || rendered.contains("lookup address")
        || rendered.contains("name resolution")
    {
        "dns"
    } else if rendered.contains("connection refused") {
        "connection_refused"
    } else if rendered.contains("connection reset") {
        "connection_reset"
    } else if rendered.contains("network is unreachable") || rendered.contains("no route to host") {
        "network_unreachable"
    } else if rendered.contains("dispatch") || rendered.contains("channel") {
        "downstream_closed"
    } else if rendered.contains("stream ended") {
        "stream_ended"
    } else if rendered.contains("closed") || rendered.contains("peer close") {
        "peer_closed"
    } else if rendered.contains("parse") || rendered.contains("deserialize") {
        "message_parse"
    } else if rendered.contains("protocol") {
        "protocol"
    } else if rendered.contains("tls handshake") {
        "tls_handshake"
    } else if rendered.contains("tls") {
        "tls_error"
    } else {
        "unknown"
    };
    (
        class,
        if class == "unknown" {
            "unclassified"
        } else {
            "message_pattern"
        },
    )
}

fn classify_io_kind(kind: std::io::ErrorKind) -> Option<&'static str> {
    use std::io::ErrorKind;
    match kind {
        ErrorKind::ConnectionRefused => Some("connection_refused"),
        ErrorKind::ConnectionReset => Some("connection_reset"),
        ErrorKind::ConnectionAborted => Some("connection_aborted"),
        ErrorKind::BrokenPipe => Some("broken_pipe"),
        ErrorKind::UnexpectedEof => Some("unexpected_eof"),
        ErrorKind::NotConnected => Some("not_connected"),
        ErrorKind::NetworkUnreachable | ErrorKind::HostUnreachable => Some("network_unreachable"),
        _ => None,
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
    fn classifies_public_transport_failures_without_message_guessing() {
        use trading_infra::websocket_transport::WebSocketTransportError as TransportError;
        for (error, expected) in [
            (TransportError::HeartbeatTimeout, "heartbeat_timeout"),
            (
                TransportError::ReceiveQueueOverflow { capacity: 1024 },
                "receive_queue_overflow",
            ),
            (TransportError::WriteTimeout, "control_write_timeout"),
            (TransportError::IdleTimeout, "idle_timeout"),
            (TransportError::OwnerStopped, "transport_owner_stopped"),
        ] {
            assert_eq!(
                feed_error_classification(&Error::new(error)),
                (expected, "typed_transport")
            );
        }
    }

    #[test]
    fn transport_evidence_shares_connection_disconnect_and_recovery_state() {
        let observer = FeedObserver::new(
            ProcessIdentity::with_ids("test", "s", "r"),
            MarketFeed::AggTrade,
            "BTCUSDT",
            "wss://example.invalid/aggTrade",
        );
        assert!(!observer.transport_snapshot().connected);
        let shared = observer.clone();
        observer.with_state(|state| {
            state.connected(1000);
        });
        let connected = shared.transport_snapshot();
        assert!(connected.connected);
        let evidence = trading_core::liquidity_service::AggTradeIngestionV1 {
            schema_version: "agg_trade_ingestion.v1".into(),
            observed_at_ms: 1100,
            received_sequence: 1,
            durable_sequence: 1,
            consumed_sequence: 1,
            runtime_queue_frames: 0,
            applied_trade_id: Some(1),
            gap_count: 0,
            parse_rejections: 0,
            healthy: true,
        };
        observer.record_ingestion(evidence.clone());
        assert_eq!(shared.transport_snapshot().ingestion, Some(evidence));
        assert_eq!(connected.connected_at_ms, Some(1000));
        observer.with_state(|state| {
            state.disconnected(2000);
        });
        let disconnected = shared.transport_snapshot();
        assert!(!disconnected.connected);
        assert_eq!(disconnected.outage_started_ms, Some(2000));
        observer.with_state(|state| {
            state.connected(3000);
        });
        let recovered = shared.transport_snapshot();
        assert!(recovered.connected);
        assert!(recovered.ingestion.is_none());
        assert_eq!(recovered.connected_at_ms, Some(3000));
        assert_eq!(recovered.outage_started_ms, None);
        observer.with_state(|state| {
            state.stopped(4000);
        });
        assert!(!shared.transport_snapshot().connected);
    }

    #[test]
    fn classifies_specific_feed_errors() {
        for (message, expected) in [
            ("market websocket idle for 30000ms", "idle_timeout"),
            (
                "timed out connecting market to HTTP proxy",
                "connect_timeout",
            ),
            ("timed out writing proxy CONNECT request", "io_timeout"),
            (
                "peer closed connection without sending TLS close_notify",
                "tls_eof",
            ),
            (
                "TLS handshake failed: invalid peer certificate",
                "tls_certificate",
            ),
            ("TLS handshake failed", "tls_handshake"),
            ("TLS unspecified failure", "tls_error"),
            ("failed to lookup address information", "dns"),
            ("dispatch channel closed", "downstream_closed"),
            ("depth websocket stream ended", "stream_ended"),
            ("websocket protocol error", "protocol"),
            ("failed to parse message", "message_parse"),
            ("something unexpected", "unknown"),
        ] {
            assert_eq!(
                classify_feed_error(&anyhow::anyhow!(message)),
                expected,
                "{message}"
            );
        }
    }

    #[test]
    fn classification_basis_distinguishes_types_patterns_and_unknown() {
        assert_eq!(
            feed_error_classification(&Error::new(std::io::Error::from(
                std::io::ErrorKind::ConnectionReset
            ))),
            ("connection_reset", "typed_io")
        );
        let websocket = tokio_tungstenite::tungstenite::Error::ConnectionClosed;
        assert_eq!(
            feed_error_classification(&Error::new(websocket).context("TLS connection failed")),
            ("peer_closed", "typed_websocket")
        );
        assert_eq!(
            feed_error_classification(&anyhow::anyhow!("market websocket idle for 30000ms")),
            ("idle_timeout", "message_pattern")
        );
        assert_eq!(
            feed_error_classification(&anyhow::anyhow!("unrecognized")),
            ("unknown", "unclassified")
        );
    }

    #[test]
    fn typed_network_error_overrides_misleading_context() {
        for (kind, expected) in [
            (std::io::ErrorKind::ConnectionRefused, "connection_refused"),
            (std::io::ErrorKind::ConnectionReset, "connection_reset"),
            (std::io::ErrorKind::UnexpectedEof, "unexpected_eof"),
        ] {
            let error = Error::new(std::io::Error::from(kind)).context("TLS websocket read failed");
            assert_eq!(classify_feed_error(&error), expected);
        }
    }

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
