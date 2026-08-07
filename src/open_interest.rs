use std::{future::Future, time::Instant};

use chrono::{DateTime, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use tokio::{
    sync::mpsc,
    time::{Duration, sleep, timeout},
};

use crate::{config::Config, exchange::binance_rest::BinanceRestClient, types::OiPoint};

pub const OPEN_INTEREST_CONTRACT_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum OpenInterestAvailabilityV1 {
    Healthy,
    DegradedUsable,
    #[default]
    Unavailable,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OpenInterestErrorKindV1 {
    Timeout,
    RateLimited,
    IpBanned,
    Upstream,
    Request,
    Decode,
    InvalidValue,
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct OpenInterestSnapshotV1 {
    #[serde(default)]
    pub contract_version: u32,
    #[serde(default)]
    pub availability: OpenInterestAvailabilityV1,
    #[serde(default)]
    pub value: Option<f64>,
    #[serde(default)]
    pub observed_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub age_ms: Option<i64>,
    #[serde(default)]
    pub fresh: bool,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub last_error_kind: Option<OpenInterestErrorKindV1>,
    #[serde(default)]
    pub last_attempt_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub last_success_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub last_refresh_latency_ms: Option<u64>,
    #[serde(default)]
    pub last_attempts: usize,
    #[serde(default)]
    pub consecutive_failures: u64,
}

impl Default for OpenInterestSnapshotV1 {
    fn default() -> Self {
        Self {
            contract_version: OPEN_INTEREST_CONTRACT_VERSION,
            availability: OpenInterestAvailabilityV1::Unavailable,
            value: None,
            observed_at: None,
            age_ms: None,
            fresh: false,
            last_error: None,
            last_error_kind: None,
            last_attempt_at: None,
            last_success_at: None,
            last_refresh_latency_ms: None,
            last_attempts: 0,
            consecutive_failures: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct OiRefreshOutcome {
    pub(crate) point: Option<OiPoint>,
    pub(crate) error: Option<String>,
    pub(crate) error_kind: Option<OpenInterestErrorKindV1>,
    pub(crate) attempts: usize,
    pub(crate) completed_at: DateTime<Utc>,
    pub(crate) latency_ms: u64,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct OpenInterestFeedState {
    latest: Option<OiPoint>,
    last_error: Option<String>,
    last_error_kind: Option<OpenInterestErrorKindV1>,
    last_attempt_at: Option<DateTime<Utc>>,
    last_success_at: Option<DateTime<Utc>>,
    last_refresh_latency_ms: Option<u64>,
    last_attempts: usize,
    consecutive_failures: u64,
}

impl OpenInterestFeedState {
    pub(crate) fn apply(&mut self, outcome: OiRefreshOutcome) {
        self.last_attempt_at = Some(outcome.completed_at);
        self.last_refresh_latency_ms = Some(outcome.latency_ms);
        self.last_attempts = outcome.attempts;
        if let Some(point) = outcome.point {
            if self
                .latest
                .as_ref()
                .is_none_or(|latest| point.ts > latest.ts)
            {
                self.latest = Some(point);
            }
            self.last_error = None;
            self.last_error_kind = None;
            self.last_success_at = Some(outcome.completed_at);
            self.consecutive_failures = 0;
        } else {
            self.last_error = outcome.error;
            self.last_error_kind = outcome.error_kind;
            self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        }
    }

    pub(crate) fn snapshot(
        &self,
        now: DateTime<Utc>,
        stale_after_secs: i64,
    ) -> OpenInterestSnapshotV1 {
        let observed_at = self
            .latest
            .as_ref()
            .and_then(|point| Utc.timestamp_millis_opt(point.ts).single());
        let age_ms = observed_at.map(|timestamp| (now - timestamp).num_milliseconds().max(0));
        let fresh = age_ms.is_some_and(|age| age <= stale_after_secs.max(0).saturating_mul(1_000));
        let availability = match (fresh, self.last_error.is_some()) {
            (true, false) => OpenInterestAvailabilityV1::Healthy,
            (true, true) => OpenInterestAvailabilityV1::DegradedUsable,
            (false, _) => OpenInterestAvailabilityV1::Unavailable,
        };
        OpenInterestSnapshotV1 {
            contract_version: OPEN_INTEREST_CONTRACT_VERSION,
            availability,
            value: self.latest.as_ref().map(|point| point.open_interest),
            observed_at,
            age_ms,
            fresh,
            last_error: self.last_error.clone(),
            last_error_kind: self.last_error_kind,
            last_attempt_at: self.last_attempt_at,
            last_success_at: self.last_success_at,
            last_refresh_latency_ms: self.last_refresh_latency_ms,
            last_attempts: self.last_attempts,
            consecutive_failures: self.consecutive_failures,
        }
    }
}

pub(crate) fn spawn_open_interest_refresh(
    rest: BinanceRestClient,
    symbol: String,
    request_timeout: Duration,
    retry_delays: Vec<Duration>,
    sender: mpsc::Sender<OiRefreshOutcome>,
) {
    tokio::spawn(async move {
        let outcome = fetch_open_interest_with_retries(request_timeout, &retry_delays, || {
            let rest = rest.clone();
            let symbol = symbol.clone();
            async move {
                rest.fetch_open_interest_once(&symbol, request_timeout)
                    .await
            }
        })
        .await;
        let _ = sender.send(outcome).await;
    });
}

pub(crate) async fn fetch_open_interest_with_retries<F, Fut>(
    request_timeout: Duration,
    retry_delays: &[Duration],
    mut fetch: F,
) -> OiRefreshOutcome
where
    F: FnMut() -> Fut + Send,
    Fut: Future<Output = anyhow::Result<OiPoint>> + Send,
{
    let started_at = Instant::now();
    let mut last_error = "unknown open interest refresh error".to_string();
    let mut last_error_kind = OpenInterestErrorKindV1::Unknown;
    let max_attempts = retry_delays.len() + 1;

    for attempt_index in 0..max_attempts {
        let attempts = attempt_index + 1;
        match timeout(request_timeout, fetch()).await {
            Ok(Ok(point)) => {
                return OiRefreshOutcome {
                    point: Some(point),
                    error: None,
                    error_kind: None,
                    attempts,
                    completed_at: Utc::now(),
                    latency_ms: elapsed_millis(started_at),
                };
            }
            Ok(Err(err)) => {
                last_error = format!("{err:#}");
                last_error_kind = classify_open_interest_error_message(&last_error);
            }
            Err(_) => {
                last_error = format!(
                    "open interest request timed out after {}ms",
                    request_timeout.as_millis()
                );
                last_error_kind = OpenInterestErrorKindV1::Timeout;
            }
        }

        if let Some(delay) = retry_delays.get(attempt_index) {
            sleep(*delay).await;
        }
    }

    OiRefreshOutcome {
        point: None,
        error: Some(last_error),
        error_kind: Some(last_error_kind),
        attempts: max_attempts,
        completed_at: Utc::now(),
        latency_ms: elapsed_millis(started_at),
    }
}

fn elapsed_millis(started_at: Instant) -> u64 {
    u64::try_from(started_at.elapsed().as_millis()).unwrap_or(u64::MAX)
}

pub(crate) fn classify_open_interest_error_message(message: &str) -> OpenInterestErrorKindV1 {
    let message = message.to_ascii_lowercase();
    if message.contains("timed out") || message.contains("timeout") {
        OpenInterestErrorKindV1::Timeout
    } else if message.contains("429") || message.contains("too many requests") {
        OpenInterestErrorKindV1::RateLimited
    } else if message.contains("418") || message.contains("ip banned") {
        OpenInterestErrorKindV1::IpBanned
    } else if (500..=599).any(|status| message.contains(&status.to_string())) {
        OpenInterestErrorKindV1::Upstream
    } else if message.contains("failed to parse open interest")
        || message.contains("decode")
        || message.contains("invalid json")
    {
        OpenInterestErrorKindV1::Decode
    } else if message.contains("invalid open interest") {
        OpenInterestErrorKindV1::InvalidValue
    } else if message.contains("connect")
        || message.contains("tls")
        || message.contains("dns")
        || message.contains("request")
    {
        OpenInterestErrorKindV1::Request
    } else {
        OpenInterestErrorKindV1::Unknown
    }
}

pub(crate) fn oi_refresh_timeout(config: &Config) -> Duration {
    Duration::from_millis(config.oi.refresh_timeout_ms)
}

pub(crate) fn oi_refresh_retry_delays(config: &Config) -> Vec<Duration> {
    config
        .oi
        .refresh_retry_delays_ms
        .iter()
        .copied()
        .map(Duration::from_millis)
        .collect()
}

pub(crate) fn format_oi_age(last_update: Option<DateTime<Utc>>, now: DateTime<Utc>) -> String {
    last_update
        .map(|ts| format!("{}s", (now - ts).num_seconds().max(0)))
        .unwrap_or_else(|| "unknown".to_string())
}

#[cfg(test)]
mod tests {
    use chrono::{Duration as ChronoDuration, TimeZone, Utc};

    use super::{
        OPEN_INTEREST_CONTRACT_VERSION, OiRefreshOutcome, OpenInterestAvailabilityV1,
        OpenInterestErrorKindV1, OpenInterestFeedState, classify_open_interest_error_message,
    };
    use crate::types::OiPoint;

    #[test]
    fn failed_refresh_retains_last_good_point_and_exposes_error() {
        let observed_at = Utc.timestamp_millis_opt(1_800_000).single().unwrap();
        let mut state = OpenInterestFeedState::default();
        state.apply(OiRefreshOutcome {
            point: Some(OiPoint {
                ts: observed_at.timestamp_millis(),
                open_interest: 12_345.0,
            }),
            error: None,
            error_kind: None,
            attempts: 2,
            completed_at: observed_at,
            latency_ms: 100,
        });
        state.apply(OiRefreshOutcome {
            point: None,
            error: Some("upstream timeout".to_string()),
            error_kind: Some(OpenInterestErrorKindV1::Timeout),
            attempts: 4,
            completed_at: observed_at + ChronoDuration::seconds(1),
            latency_ms: 8_125,
        });

        let snapshot = state.snapshot(observed_at + ChronoDuration::seconds(5), 120);
        assert_eq!(snapshot.value, Some(12_345.0));
        assert_eq!(snapshot.observed_at, Some(observed_at));
        assert_eq!(snapshot.age_ms, Some(5_000));
        assert!(snapshot.fresh);
        assert_eq!(snapshot.contract_version, OPEN_INTEREST_CONTRACT_VERSION);
        assert_eq!(
            snapshot.availability,
            OpenInterestAvailabilityV1::DegradedUsable
        );
        assert_eq!(snapshot.last_error.as_deref(), Some("upstream timeout"));
    }

    #[test]
    fn successful_fresh_point_is_healthy() {
        let observed_at = Utc.timestamp_millis_opt(1_800_000).single().unwrap();
        let mut state = OpenInterestFeedState::default();
        state.apply(OiRefreshOutcome {
            point: Some(OiPoint {
                ts: observed_at.timestamp_millis(),
                open_interest: 12_345.0,
            }),
            error: None,
            error_kind: None,
            attempts: 1,
            completed_at: observed_at,
            latency_ms: 95,
        });

        let snapshot = state.snapshot(observed_at + ChronoDuration::seconds(5), 120);
        assert_eq!(snapshot.availability, OpenInterestAvailabilityV1::Healthy);
    }

    #[test]
    fn freshness_depends_on_last_good_point_age_not_latest_request_result() {
        let observed_at = Utc.timestamp_millis_opt(1_800_000).single().unwrap();
        let mut state = OpenInterestFeedState::default();
        state.apply(OiRefreshOutcome {
            point: Some(OiPoint {
                ts: observed_at.timestamp_millis(),
                open_interest: 12_345.0,
            }),
            error: None,
            error_kind: None,
            attempts: 1,
            completed_at: observed_at,
            latency_ms: 95,
        });

        assert!(
            state
                .snapshot(observed_at + ChronoDuration::seconds(120), 120)
                .fresh
        );
        assert!(
            !state
                .snapshot(observed_at + ChronoDuration::seconds(121), 120)
                .fresh
        );
        assert_eq!(
            state
                .snapshot(observed_at + ChronoDuration::seconds(121), 120)
                .availability,
            OpenInterestAvailabilityV1::Unavailable
        );
    }

    #[test]
    fn missing_point_is_unavailable() {
        let now = Utc.timestamp_millis_opt(1_800_000).single().unwrap();
        let snapshot = OpenInterestFeedState::default().snapshot(now, 120);

        assert_eq!(
            snapshot.availability,
            OpenInterestAvailabilityV1::Unavailable
        );
    }

    #[test]
    fn binance_http_failures_have_stable_error_kinds() {
        assert_eq!(
            classify_open_interest_error_message("HTTP status 429 Too Many Requests"),
            OpenInterestErrorKindV1::RateLimited
        );
        assert_eq!(
            classify_open_interest_error_message("HTTP status 418 I'm a teapot"),
            OpenInterestErrorKindV1::IpBanned
        );
        assert_eq!(
            classify_open_interest_error_message("HTTP status 503 Service Unavailable"),
            OpenInterestErrorKindV1::Upstream
        );
        assert_eq!(
            classify_open_interest_error_message("request timed out after 8000ms"),
            OpenInterestErrorKindV1::Timeout
        );
    }

    #[test]
    fn failures_accumulate_diagnostics_and_success_resets_them() {
        let observed_at = Utc.timestamp_millis_opt(1_800_000).single().unwrap();
        let mut state = OpenInterestFeedState::default();
        state.apply(OiRefreshOutcome {
            point: None,
            error: Some("request timed out".to_string()),
            error_kind: Some(OpenInterestErrorKindV1::Timeout),
            attempts: 4,
            completed_at: observed_at,
            latency_ms: 8_125,
        });
        let failed = state.snapshot(observed_at, 120);
        assert_eq!(failed.consecutive_failures, 1);
        assert_eq!(failed.last_attempts, 4);
        assert_eq!(failed.last_refresh_latency_ms, Some(8_125));
        assert_eq!(
            failed.last_error_kind,
            Some(OpenInterestErrorKindV1::Timeout)
        );

        state.apply(OiRefreshOutcome {
            point: Some(OiPoint {
                ts: observed_at.timestamp_millis(),
                open_interest: 12_345.0,
            }),
            error: None,
            error_kind: None,
            attempts: 1,
            completed_at: observed_at + ChronoDuration::seconds(1),
            latency_ms: 95,
        });
        let recovered = state.snapshot(observed_at + ChronoDuration::seconds(1), 120);
        assert_eq!(recovered.consecutive_failures, 0);
        assert_eq!(recovered.last_attempts, 1);
        assert_eq!(recovered.last_refresh_latency_ms, Some(95));
        assert_eq!(recovered.last_error_kind, None);
        assert_eq!(recovered.last_success_at, recovered.last_attempt_at);
    }
}
