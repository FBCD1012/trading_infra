use std::{future::Future, time::Duration};

use tracing::warn;

use crate::{
    buffer::rolling::RollingBuffer,
    config::Config,
    exchange::binance_rest::BinanceRestClient,
    types::{Candle, FundingPoint, OiPoint},
};

use super::{App, warmup::closed_recent_seed};

#[derive(Debug)]
pub(super) enum SeedRecoveryUpdate {
    FuturesCandles {
        interval: &'static str,
        candles: Vec<Candle>,
    },
    SpotCandles(Vec<Candle>),
    OpenInterest(Vec<OiPoint>),
    Funding(Vec<FundingPoint>),
}

pub(super) fn seed_retry_delay(attempt: u32) -> Duration {
    Duration::from_secs(match attempt {
        0 => 1,
        1 => 5,
        2 => 15,
        3 => 30,
        _ => 60,
    })
}

async fn fetch_with_retry_using<T, Fetch, FetchFuture, Delay>(
    source: &'static str,
    mut fetch: Fetch,
    delay_for_attempt: Delay,
) -> T
where
    Fetch: FnMut() -> FetchFuture,
    FetchFuture: Future<Output = anyhow::Result<T>>,
    Delay: Fn(u32) -> Duration,
{
    let mut attempt = 0_u32;
    loop {
        match fetch().await {
            Ok(value) => return value,
            Err(error) => {
                let delay = delay_for_attempt(attempt);
                warn!(
                    source,
                    attempt = attempt.saturating_add(1),
                    next_retry_secs = delay.as_secs(),
                    "market seed unavailable: {error:#}"
                );
                tokio::time::sleep(delay).await;
                attempt = attempt.saturating_add(1);
            }
        }
    }
}

pub(super) fn merge_seed_by_key<T, Key>(
    buffer: &mut RollingBuffer<T>,
    seed: Vec<T>,
    key: impl Fn(&T) -> Key,
) where
    T: Clone,
    Key: Ord,
{
    let mut merged = buffer.values();
    merged.extend(seed);
    merged.sort_by_key(|item| key(item));
    merged.dedup_by_key(|item| key(item));
    let keep_from = merged.len().saturating_sub(buffer.cap());
    let mut replacement = RollingBuffer::new(buffer.cap());
    for item in merged.into_iter().skip(keep_from) {
        replacement.push(item);
    }
    *buffer = replacement;
}

pub(super) fn spawn_seed_recovery(
    config: Config,
    rest: BinanceRestClient,
    sender: tokio::sync::mpsc::Sender<SeedRecoveryUpdate>,
) {
    for (source, interval, limit) in [
        ("futures_1m", "1m", config.lookback.kline_1m),
        ("futures_5m", "5m", config.lookback.kline_5m),
        ("futures_15m", "15m", config.lookback.kline_15m),
    ] {
        let task_config = config.clone();
        let task_rest = rest.clone();
        let task_sender = sender.clone();
        tokio::spawn(async move {
            let candles = fetch_with_retry_using(
                source,
                || {
                    let task_rest = task_rest.clone();
                    let task_config = task_config.clone();
                    async move {
                        let candles = task_rest
                            .fetch_continuous_klines(
                                &task_config.futures_pair,
                                &task_config.futures_contract_type,
                                interval,
                                limit.saturating_add(1),
                            )
                            .await?;
                        let candles = closed_recent_seed(candles, limit, chrono::Utc::now());
                        anyhow::ensure!(!candles.is_empty(), "seed returned no closed candles");
                        Ok(candles)
                    }
                },
                seed_retry_delay,
            )
            .await;
            let _ = task_sender
                .send(SeedRecoveryUpdate::FuturesCandles { interval, candles })
                .await;
        });
    }

    {
        let task_config = config.clone();
        let task_rest = rest.clone();
        let task_sender = sender.clone();
        tokio::spawn(async move {
            let candles = fetch_with_retry_using(
                "spot_1m",
                || {
                    let task_rest = task_rest.clone();
                    let task_config = task_config.clone();
                    async move {
                        let limit = task_config.lookback.spot_1m;
                        let candles = task_rest
                            .fetch_spot_klines(
                                &task_config.spot_symbol,
                                "1m",
                                limit.saturating_add(1),
                            )
                            .await?;
                        let candles = closed_recent_seed(candles, limit, chrono::Utc::now());
                        anyhow::ensure!(!candles.is_empty(), "seed returned no closed candles");
                        Ok(candles)
                    }
                },
                seed_retry_delay,
            )
            .await;
            let _ = task_sender
                .send(SeedRecoveryUpdate::SpotCandles(candles))
                .await;
        });
    }

    {
        let task_config = config.clone();
        let task_rest = rest.clone();
        let task_sender = sender.clone();
        tokio::spawn(async move {
            let points = fetch_with_retry_using(
                "open_interest_5m",
                || {
                    let task_rest = task_rest.clone();
                    let task_config = task_config.clone();
                    async move {
                        let points = task_rest
                            .fetch_open_interest_hist(
                                &task_config.futures_pair,
                                "5m",
                                task_config.lookback.oi_5m,
                            )
                            .await?;
                        anyhow::ensure!(!points.is_empty(), "seed returned no OI points");
                        Ok(points)
                    }
                },
                seed_retry_delay,
            )
            .await;
            let _ = task_sender
                .send(SeedRecoveryUpdate::OpenInterest(points))
                .await;
        });
    }

    {
        let task_config = config;
        let task_sender = sender;
        tokio::spawn(async move {
            let points = fetch_with_retry_using(
                "funding",
                || {
                    let task_rest = rest.clone();
                    let task_config = task_config.clone();
                    async move {
                        let points = task_rest
                            .fetch_funding_rate(&task_config.futures_pair, 21)
                            .await?;
                        anyhow::ensure!(!points.is_empty(), "seed returned no funding points");
                        Ok(points)
                    }
                },
                seed_retry_delay,
            )
            .await;
            let _ = task_sender.send(SeedRecoveryUpdate::Funding(points)).await;
        });
    }
}

impl App {
    pub(super) fn apply_seed_recovery(&mut self, update: SeedRecoveryUpdate) {
        match update {
            SeedRecoveryUpdate::FuturesCandles { interval, candles } => {
                let buffer = match interval {
                    "1m" => &mut self.futures_1m,
                    "5m" => &mut self.futures_5m,
                    "15m" => &mut self.futures_15m,
                    _ => return,
                };
                merge_seed_by_key(buffer, candles, |candle| candle.open_time);
                tracing::info!(interval, rows = buffer.len(), "futures seed recovered");
            }
            SeedRecoveryUpdate::SpotCandles(candles) => {
                merge_seed_by_key(&mut self.spot_1m, candles, |candle| candle.open_time);
                tracing::info!(rows = self.spot_1m.len(), "spot seed recovered");
            }
            SeedRecoveryUpdate::OpenInterest(points) => {
                merge_seed_by_key(&mut self.oi_points, points, |point| point.ts);
                self.health.oi_last_update = self
                    .oi_points
                    .last()
                    .and_then(|point| chrono::DateTime::from_timestamp_millis(point.ts));
                tracing::info!(rows = self.oi_points.len(), "open-interest seed recovered");
            }
            SeedRecoveryUpdate::Funding(mut points) => {
                points.sort_by_key(|point| point.ts);
                self.funding_points = points;
                tracing::info!(rows = self.funding_points.len(), "funding seed recovered");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{fetch_with_retry_using, merge_seed_by_key, seed_retry_delay};
    use crate::buffer::rolling::RollingBuffer;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use std::time::Duration;

    #[test]
    fn seed_recovery_uses_continuous_bounded_backoff() {
        assert_eq!(seed_retry_delay(0), Duration::from_secs(1));
        assert_eq!(seed_retry_delay(1), Duration::from_secs(5));
        assert_eq!(seed_retry_delay(2), Duration::from_secs(15));
        assert_eq!(seed_retry_delay(3), Duration::from_secs(30));
        assert_eq!(seed_retry_delay(4), Duration::from_secs(60));
        assert_eq!(seed_retry_delay(100), Duration::from_secs(60));
    }

    #[tokio::test]
    async fn seed_recovery_keeps_retrying_until_source_recovers() {
        let attempts = Arc::new(AtomicUsize::new(0));
        let result = fetch_with_retry_using(
            "test-seed",
            {
                let attempts = Arc::clone(&attempts);
                move || {
                    let attempts = Arc::clone(&attempts);
                    async move {
                        let attempt = attempts.fetch_add(1, Ordering::SeqCst) + 1;
                        if attempt < 3 {
                            anyhow::bail!("temporary seed failure");
                        }
                        Ok(42_u64)
                    }
                }
            },
            |_| Duration::ZERO,
        )
        .await;

        assert_eq!(result, 42);
        assert_eq!(attempts.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn recovered_seed_merges_without_overwriting_newer_live_values() {
        let mut buffer = RollingBuffer::new(3);
        buffer.push((3_i64, "live"));

        merge_seed_by_key(&mut buffer, vec![(1, "seed-1"), (2, "seed-2")], |row| row.0);

        assert_eq!(
            buffer.values(),
            vec![(1, "seed-1"), (2, "seed-2"), (3, "live")]
        );
    }
}
