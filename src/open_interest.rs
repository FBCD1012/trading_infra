use std::future::Future;

use chrono::{DateTime, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use tokio::{
    sync::mpsc,
    time::{Duration, sleep, timeout},
};

use crate::{config::Config, exchange::binance_rest::BinanceRestClient, types::OiPoint};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct OpenInterestSnapshotV1 {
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
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct OiRefreshOutcome {
    pub(crate) point: Option<OiPoint>,
    pub(crate) error: Option<String>,
    pub(crate) attempts: usize,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct OpenInterestFeedState {
    latest: Option<OiPoint>,
    last_error: Option<String>,
}

impl OpenInterestFeedState {
    pub(crate) fn apply(&mut self, outcome: OiRefreshOutcome) {
        if let Some(point) = outcome.point {
            if self
                .latest
                .as_ref()
                .is_none_or(|latest| point.ts > latest.ts)
            {
                self.latest = Some(point);
            }
            self.last_error = None;
        } else {
            self.last_error = outcome.error;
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
        OpenInterestSnapshotV1 {
            value: self.latest.as_ref().map(|point| point.open_interest),
            observed_at,
            age_ms,
            fresh: age_ms.is_some_and(|age| age <= stale_after_secs.max(0).saturating_mul(1_000)),
            last_error: self.last_error.clone(),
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
            async move { rest.fetch_open_interest_once(&symbol).await }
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
    let mut last_error = "unknown open interest refresh error".to_string();
    let max_attempts = retry_delays.len() + 1;

    for attempt_index in 0..max_attempts {
        let attempts = attempt_index + 1;
        match timeout(request_timeout, fetch()).await {
            Ok(Ok(point)) => {
                return OiRefreshOutcome {
                    point: Some(point),
                    error: None,
                    attempts,
                };
            }
            Ok(Err(err)) => last_error = format!("{err:#}"),
            Err(_) => {
                last_error = format!(
                    "open interest request timed out after {}ms",
                    request_timeout.as_millis()
                );
            }
        }

        if let Some(delay) = retry_delays.get(attempt_index) {
            sleep(*delay).await;
        }
    }

    OiRefreshOutcome {
        point: None,
        error: Some(last_error),
        attempts: max_attempts,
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

    use super::{OiRefreshOutcome, OpenInterestFeedState};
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
            attempts: 2,
        });
        state.apply(OiRefreshOutcome {
            point: None,
            error: Some("upstream timeout".to_string()),
            attempts: 4,
        });

        let snapshot = state.snapshot(observed_at + ChronoDuration::seconds(5), 120);
        assert_eq!(snapshot.value, Some(12_345.0));
        assert_eq!(snapshot.observed_at, Some(observed_at));
        assert_eq!(snapshot.age_ms, Some(5_000));
        assert!(snapshot.fresh);
        assert_eq!(snapshot.last_error.as_deref(), Some("upstream timeout"));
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
            attempts: 1,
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
    }
}
