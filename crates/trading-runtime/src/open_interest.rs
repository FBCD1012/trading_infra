use std::{future::Future, time::Instant};

use chrono::{DateTime, TimeZone, Utc};
use tokio::{
    sync::mpsc,
    time::{Duration, sleep, timeout},
};

use trading_core::market_data::OiPoint;
pub use trading_core::open_interest::{
    OPEN_INTEREST_CONTRACT_VERSION, OpenInterestAvailabilityV1, OpenInterestErrorKindV1,
    OpenInterestSnapshotV1,
};
use trading_infra::binance_rest::BinanceRestClient;
use trading_infra::binance_rest_gateway::SharedGatewayStatus;

#[derive(Debug, Clone, PartialEq)]
pub struct OiRefreshOutcome {
    pub point: Option<OiPoint>,
    pub error: Option<String>,
    pub error_kind: Option<OpenInterestErrorKindV1>,
    pub attempts: usize,
    pub completed_at: DateTime<Utc>,
    pub latency_ms: u64,
    pub retry_not_before: Option<DateTime<Utc>>,
    pub cooldown: bool,
}

#[derive(Debug, Clone, Default)]
pub struct OpenInterestFeedState {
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
    pub fn apply(&mut self, outcome: OiRefreshOutcome) {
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
            if !outcome.cooldown {
                self.consecutive_failures = self.consecutive_failures.saturating_add(1);
            }
        }
    }

    pub fn snapshot(&self, now: DateTime<Utc>, stale_after_secs: i64) -> OpenInterestSnapshotV1 {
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

pub fn spawn_open_interest_refresh(
    rest: BinanceRestClient,
    symbol: String,
    request_timeout: Duration,
    _retry_delays: Vec<Duration>,
    sender: mpsc::Sender<OiRefreshOutcome>,
) {
    tokio::spawn(async move {
        // The shared gateway owns rate-limit cooldown and request scheduling. A runtime-local
        // retry loop would bypass its timing policy and amplify 429/418 incidents.
        let outcome = refresh_open_interest_with_gateway_status(
            request_timeout,
            {
                let rest = rest.clone();
                move || {
                    let rest = rest.clone();
                    async move { rest.gateway_status(request_timeout).await }
                }
            },
            move || {
                let rest = rest.clone();
                let symbol = symbol.clone();
                async move {
                    rest.fetch_open_interest_once(&symbol, request_timeout)
                        .await
                }
            },
        )
        .await;
        let _ = sender.send(outcome).await;
    });
}

async fn refresh_open_interest_with_gateway_status<S, SFut, F, FFut>(
    request_timeout: Duration,
    status: S,
    fetch: F,
) -> OiRefreshOutcome
where
    S: FnOnce() -> SFut,
    SFut: Future<Output = anyhow::Result<SharedGatewayStatus>>,
    F: FnMut() -> FFut + Send,
    FFut: Future<Output = anyhow::Result<OiPoint>> + Send,
{
    let started_at = Instant::now();
    if let Ok(Ok(status)) = timeout(request_timeout, status()).await {
        let now = Utc::now();
        let deadline = status
            .cooldown_until_ms
            .and_then(|value| Utc.timestamp_millis_opt(value).single());
        if let Some(deadline) = deadline.filter(|deadline| *deadline > now) {
            let reason = status.cooldown_reason.as_deref().unwrap_or("unknown");
            let error_kind = match reason {
                "http_418" => OpenInterestErrorKindV1::IpBanned,
                "http_429" => OpenInterestErrorKindV1::RateLimited,
                _ => OpenInterestErrorKindV1::Unknown,
            };
            return OiRefreshOutcome {
                point: None,
                error: Some(format!(
                    "Binance REST shared cooldown active until {} after {reason}",
                    deadline.to_rfc3339()
                )),
                error_kind: Some(error_kind),
                attempts: 0,
                completed_at: now,
                latency_ms: elapsed_millis(started_at),
                retry_not_before: Some(deadline),
                cooldown: true,
            };
        }
    }
    fetch_open_interest_with_retries(request_timeout, &[], fetch).await
}

pub async fn fetch_open_interest_with_retries<F, Fut>(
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
                    retry_not_before: None,
                    cooldown: false,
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
        retry_not_before: None,
        cooldown: false,
    }
}

pub fn oi_refresh_is_due(now: DateTime<Utc>, retry_not_before: Option<DateTime<Utc>>) -> bool {
    retry_not_before.is_none_or(|deadline| now >= deadline + chrono::Duration::seconds(1))
}

fn elapsed_millis(started_at: Instant) -> u64 {
    u64::try_from(started_at.elapsed().as_millis()).unwrap_or(u64::MAX)
}

pub fn classify_open_interest_error_message(message: &str) -> OpenInterestErrorKindV1 {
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

pub fn format_oi_age(last_update: Option<DateTime<Utc>>, now: DateTime<Utc>) -> String {
    last_update
        .map(|ts| format!("{}s", (now - ts).num_seconds().max(0)))
        .unwrap_or_else(|| "unknown".to_string())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use chrono::{Duration as ChronoDuration, TimeZone, Utc};

    use super::{
        OPEN_INTEREST_CONTRACT_VERSION, OiRefreshOutcome, OpenInterestAvailabilityV1,
        OpenInterestErrorKindV1, OpenInterestFeedState, classify_open_interest_error_message,
        oi_refresh_is_due, refresh_open_interest_with_gateway_status,
    };
    use trading_core::market_data::OiPoint;
    use trading_infra::binance_rest_gateway::SharedGatewayStatus;

    #[tokio::test]
    async fn active_gateway_418_cooldown_skips_open_interest_request() {
        let deadline_ms = (Utc::now() + ChronoDuration::minutes(2)).timestamp_millis();
        let deadline = Utc.timestamp_millis_opt(deadline_ms).single().unwrap();
        let fetches = Arc::new(AtomicUsize::new(0));
        let fetch_count = Arc::clone(&fetches);
        let outcome = refresh_open_interest_with_gateway_status(
            tokio::time::Duration::from_millis(100),
            || async {
                Ok(SharedGatewayStatus {
                    cooldown_until_ms: Some(deadline.timestamp_millis()),
                    cooldown_reason: Some("http_418".to_string()),
                    cooldown_first_observed_ms: Some(Utc::now().timestamp_millis()),
                    cooldown_persistence_error: None,
                    cached_responses: 0,
                    active_request_keys: 0,
                    queued_requests: 0,
                    consumed_weight: 0,
                    reported_weight_1m: 0,
                    reported_weight_observed_ms: None,
                    effective_weight_1m: 0,
                    weight_limit_per_minute: 1_200,
                    budget_window_started_ms: None,
                    callers: BTreeMap::new(),
                })
            },
            move || {
                let fetch_count = Arc::clone(&fetch_count);
                async move {
                    fetch_count.fetch_add(1, Ordering::SeqCst);
                    Ok(OiPoint {
                        ts: Utc::now().timestamp_millis(),
                        open_interest: 1.0,
                    })
                }
            },
        )
        .await;

        assert_eq!(fetches.load(Ordering::SeqCst), 0);
        assert_eq!(outcome.attempts, 0);
        assert_eq!(outcome.error_kind, Some(OpenInterestErrorKindV1::IpBanned));
        assert_eq!(outcome.retry_not_before, Some(deadline));
        assert!(outcome.cooldown);
    }

    #[test]
    fn cooldown_observation_does_not_increment_failure_counter() {
        let now = Utc.timestamp_millis_opt(1_800_000).single().unwrap();
        let deadline = now + ChronoDuration::minutes(2);
        let mut state = OpenInterestFeedState::default();

        for second in 0..3 {
            state.apply(OiRefreshOutcome {
                point: None,
                error: Some("Binance REST shared cooldown active after http_418".to_string()),
                error_kind: Some(OpenInterestErrorKindV1::IpBanned),
                attempts: 0,
                completed_at: now + ChronoDuration::seconds(second),
                latency_ms: 1,
                retry_not_before: Some(deadline),
                cooldown: true,
            });
        }

        let snapshot = state.snapshot(now + ChronoDuration::seconds(3), 120);
        assert_eq!(snapshot.consecutive_failures, 0);
        assert_eq!(snapshot.last_attempts, 0);
        assert_eq!(
            snapshot.last_error_kind,
            Some(OpenInterestErrorKindV1::IpBanned)
        );
    }

    #[test]
    fn cooldown_scheduler_allows_one_probe_only_after_safety_margin() {
        let deadline = Utc.timestamp_millis_opt(1_800_000).single().unwrap();
        for offset_ms in [-60_000, -1, 0, 999] {
            assert!(!oi_refresh_is_due(
                deadline + ChronoDuration::milliseconds(offset_ms),
                Some(deadline)
            ));
        }
        assert!(oi_refresh_is_due(
            deadline + ChronoDuration::seconds(1),
            Some(deadline)
        ));
    }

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
            retry_not_before: None,
            cooldown: false,
        });
        state.apply(OiRefreshOutcome {
            point: None,
            error: Some("upstream timeout".to_string()),
            error_kind: Some(OpenInterestErrorKindV1::Timeout),
            attempts: 4,
            completed_at: observed_at + ChronoDuration::seconds(1),
            latency_ms: 8_125,
            retry_not_before: None,
            cooldown: false,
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
            retry_not_before: None,
            cooldown: false,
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
            retry_not_before: None,
            cooldown: false,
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
            retry_not_before: None,
            cooldown: false,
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
            retry_not_before: None,
            cooldown: false,
        });
        let recovered = state.snapshot(observed_at + ChronoDuration::seconds(1), 120);
        assert_eq!(recovered.consecutive_failures, 0);
        assert_eq!(recovered.last_attempts, 1);
        assert_eq!(recovered.last_refresh_latency_ms, Some(95));
        assert_eq!(recovered.last_error_kind, None);
        assert_eq!(recovered.last_success_at, recovered.last_attempt_at);
    }
}
