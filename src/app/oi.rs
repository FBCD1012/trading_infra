use std::future::Future;

use chrono::{DateTime, TimeZone, Utc};
use tokio::{
    sync::mpsc,
    time::{Duration, sleep, timeout},
};
use tracing::{info, warn};

use super::App;
use crate::{config::Config, exchange::binance_rest::BinanceRestClient, types::OiPoint};

#[derive(Debug, Clone, PartialEq)]
pub(super) struct OiRefreshOutcome {
    pub(super) point: Option<OiPoint>,
    pub(super) error: Option<String>,
    pub(super) attempts: usize,
}

impl App {
    pub(super) fn handle_open_interest_refresh_outcome(&mut self, outcome: OiRefreshOutcome) {
        if let Some(point) = outcome.point {
            self.health.oi_last_update = Utc.timestamp_millis_opt(point.ts).single();
            self.oi_points.push(point);
            if outcome.attempts > 1 {
                info!(
                    "open interest refresh recovered after {} attempts",
                    outcome.attempts
                );
            }
            return;
        }

        warn!(
            "open interest refresh failed after {} attempts; oi_age={}: {}",
            outcome.attempts,
            format_oi_age(self.health.oi_last_update, Utc::now()),
            outcome
                .error
                .unwrap_or_else(|| "unknown open interest refresh error".to_string())
        );
    }
}

pub(super) fn spawn_open_interest_refresh(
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
            async move { rest.fetch_open_interest(&symbol).await }
        })
        .await;
        let _ = sender.send(outcome).await;
    });
}

pub(super) async fn fetch_open_interest_with_retries<F, Fut>(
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

pub(super) fn oi_refresh_timeout(config: &Config) -> Duration {
    Duration::from_millis(config.oi.refresh_timeout_ms)
}

pub(super) fn oi_refresh_retry_delays(config: &Config) -> Vec<Duration> {
    config
        .oi
        .refresh_retry_delays_ms
        .iter()
        .copied()
        .map(Duration::from_millis)
        .collect()
}

pub(super) fn format_oi_age(last_update: Option<DateTime<Utc>>, now: DateTime<Utc>) -> String {
    last_update
        .map(|ts| format!("{}s", (now - ts).num_seconds().max(0)))
        .unwrap_or_else(|| "unknown".to_string())
}
