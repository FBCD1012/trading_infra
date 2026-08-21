//! Model-neutral realized-volatility facts derived from causal trade prices.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

const BUCKET_SECS: i64 = 5;
const RETENTION_SECS: i64 = 15 * 60;
const MAX_INTERNAL_GAP_SECS: i64 = 15;
const MAX_LATEST_AGE_SECS: i64 = 10;

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum VolatilityReadinessReason {
    #[default]
    WarmingUp,
    Ready,
    LatestTradeStale,
    InternalGap,
    InsufficientPrices,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VolatilityWindowSnapshot {
    pub window_secs: u64,
    pub ready: bool,
    pub value_bps: Option<f64>,
    pub coverage_secs: u64,
    pub bucket_count: usize,
    pub max_gap_secs: Option<u64>,
    pub latest_age_secs: Option<u64>,
    pub warmup_remaining_secs: u64,
    pub reason: VolatilityReadinessReason,
}

impl Default for VolatilityWindowSnapshot {
    fn default() -> Self {
        Self {
            window_secs: 0,
            ready: false,
            value_bps: None,
            coverage_secs: 0,
            bucket_count: 0,
            max_gap_secs: None,
            latest_age_secs: None,
            warmup_remaining_secs: 0,
            reason: VolatilityReadinessReason::WarmingUp,
        }
    }
}

impl VolatilityWindowSnapshot {
    pub fn unavailable(window_secs: u64) -> Self {
        Self {
            window_secs,
            reason: VolatilityReadinessReason::InsufficientPrices,
            ..Self::default()
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct RealizedVolatilitySnapshot {
    pub window_60s: VolatilityWindowSnapshot,
    pub window_180s: VolatilityWindowSnapshot,
    pub window_600s: VolatilityWindowSnapshot,
}

impl RealizedVolatilitySnapshot {
    pub fn unavailable() -> Self {
        Self {
            window_60s: VolatilityWindowSnapshot::unavailable(60),
            window_180s: VolatilityWindowSnapshot::unavailable(180),
            window_600s: VolatilityWindowSnapshot::unavailable(600),
        }
    }

    pub fn all_ready(&self) -> bool {
        self.window_60s.ready && self.window_180s.ready && self.window_600s.ready
    }
}

#[derive(Debug, Clone, Default)]
pub struct RealizedVolatilityTracker {
    closes: BTreeMap<i64, f64>,
    latest_bucket: Option<i64>,
}

impl RealizedVolatilityTracker {
    pub fn observe(&mut self, ts: DateTime<Utc>, price: f64) {
        if !price.is_finite() || price <= 0.0 {
            return;
        }
        let bucket = ts.timestamp().div_euclid(BUCKET_SECS);
        if self.latest_bucket.is_some_and(|latest| bucket < latest) {
            return;
        }
        self.latest_bucket = Some(bucket);
        self.closes.insert(bucket, price);
        let oldest = bucket - RETENTION_SECS.div_euclid(BUCKET_SECS);
        self.closes.retain(|key, _| *key >= oldest);
    }

    pub fn bucket_count(&self) -> usize {
        self.closes.len()
    }

    pub fn all_windows(&self, now: DateTime<Utc>) -> RealizedVolatilitySnapshot {
        RealizedVolatilitySnapshot {
            window_60s: self.snapshot(now, 60),
            window_180s: self.snapshot(now, 180),
            window_600s: self.snapshot(now, 600),
        }
    }

    pub fn snapshot(&self, now: DateTime<Utc>, window_secs: u64) -> VolatilityWindowSnapshot {
        let window_secs = i64::try_from(window_secs).unwrap_or(i64::MAX);
        let now_bucket = now.timestamp().div_euclid(BUCKET_SECS);
        let cutoff_bucket = (now.timestamp() - window_secs).div_euclid(BUCKET_SECS);
        let prices = self
            .closes
            .range(cutoff_bucket..=now_bucket)
            .map(|(bucket, price)| (*bucket, *price))
            .collect::<Vec<_>>();
        let first_bucket = prices.first().map(|(bucket, _)| *bucket);
        let last_bucket = prices.last().map(|(bucket, _)| *bucket);
        let coverage_secs = first_bucket
            .zip(last_bucket)
            .map(|(first, last)| (last - first).max(0) * BUCKET_SECS)
            .unwrap_or(0);
        let latest_age_secs = last_bucket.map(|last| (now.timestamp() - last * BUCKET_SECS).max(0));
        let max_gap_secs = prices
            .windows(2)
            .map(|pair| (pair[1].0 - pair[0].0).max(0) * BUCKET_SECS)
            .max();
        let minimum_coverage_secs = minimum_coverage_secs(window_secs);
        let warmup_remaining_secs = (minimum_coverage_secs - coverage_secs).max(0);

        let reason = if prices.len() < 2 {
            VolatilityReadinessReason::InsufficientPrices
        } else if latest_age_secs.is_some_and(|age| age > MAX_LATEST_AGE_SECS) {
            VolatilityReadinessReason::LatestTradeStale
        } else if coverage_secs < minimum_coverage_secs {
            VolatilityReadinessReason::WarmingUp
        } else if max_gap_secs.is_some_and(|gap| gap > MAX_INTERNAL_GAP_SECS) {
            VolatilityReadinessReason::InternalGap
        } else {
            VolatilityReadinessReason::Ready
        };
        let ready = reason == VolatilityReadinessReason::Ready;
        let value_bps = ready.then(|| {
            prices
                .windows(2)
                .map(|pair| (pair[1].1 / pair[0].1).ln() * 10_000.0)
                .map(|value| value * value)
                .sum::<f64>()
                .sqrt()
        });

        VolatilityWindowSnapshot {
            window_secs: window_secs.max(0) as u64,
            ready,
            value_bps: value_bps.filter(|value| value.is_finite()),
            coverage_secs: coverage_secs as u64,
            bucket_count: prices.len(),
            max_gap_secs: max_gap_secs.map(|value| value as u64),
            latest_age_secs: latest_age_secs.map(|value| value as u64),
            warmup_remaining_secs: warmup_remaining_secs as u64,
            reason,
        }
    }
}

fn minimum_coverage_secs(window_secs: i64) -> i64 {
    match window_secs {
        0..=60 => 50,
        61..=180 => 150,
        _ => window_secs.saturating_sub(60),
    }
}

#[cfg(test)]
mod tests {
    use chrono::{TimeZone, Utc};

    use super::{RealizedVolatilityTracker, VolatilityReadinessReason};

    fn at(seconds: i64) -> chrono::DateTime<Utc> {
        Utc.timestamp_opt(1_700_000_000 + seconds, 0).unwrap()
    }

    #[test]
    fn replaces_close_inside_same_five_second_bucket() {
        let mut tracker = RealizedVolatilityTracker::default();
        tracker.observe(at(1), 100.0);
        tracker.observe(at(4), 102.0);

        let snapshot = tracker.snapshot(at(55), 60);

        assert_eq!(tracker.bucket_count(), 1);
        assert_eq!(
            snapshot.reason,
            VolatilityReadinessReason::InsufficientPrices
        );
    }

    #[test]
    fn retains_by_time_instead_of_trade_count() {
        let mut tracker = RealizedVolatilityTracker::default();
        for second in 0..=600 {
            for trade in 0..100 {
                tracker.observe(
                    at(second),
                    100.0 + second as f64 * 0.01 + trade as f64 * 0.0001,
                );
            }
        }

        let snapshot = tracker.snapshot(at(600), 600);

        assert!(snapshot.ready);
        assert!(snapshot.value_bps.is_some());
        assert!(tracker.bucket_count() <= 181);
    }

    #[test]
    fn shorter_windows_become_ready_before_longer_windows() {
        let mut tracker = RealizedVolatilityTracker::default();
        for second in (0..=155).step_by(5) {
            tracker.observe(at(second), 100.0 + second as f64 * 0.01);
        }

        let v60 = tracker.snapshot(at(155), 60);
        let v180 = tracker.snapshot(at(155), 180);
        let v600 = tracker.snapshot(at(155), 600);

        assert!(v60.ready);
        assert_eq!(v60.warmup_remaining_secs, 0);
        assert!(v180.ready);
        assert_eq!(v180.warmup_remaining_secs, 0);
        assert!(!v600.ready);
        assert_eq!(v600.reason, VolatilityReadinessReason::WarmingUp);
        assert_eq!(v600.warmup_remaining_secs, 385);
    }

    #[test]
    fn rejects_window_with_internal_gap() {
        let mut tracker = RealizedVolatilityTracker::default();
        for second in (0..=60)
            .step_by(5)
            .filter(|second| !(20..=40).contains(second))
        {
            tracker.observe(at(second), 100.0 + second as f64 * 0.01);
        }

        let snapshot = tracker.snapshot(at(60), 60);

        assert!(!snapshot.ready);
        assert_eq!(snapshot.reason, VolatilityReadinessReason::InternalGap);
        assert_eq!(snapshot.max_gap_secs, Some(30));
    }

    #[test]
    fn rejects_stale_latest_bucket() {
        let mut tracker = RealizedVolatilityTracker::default();
        for second in (0..=60).step_by(5) {
            tracker.observe(at(second), 100.0 + second as f64 * 0.01);
        }

        let snapshot = tracker.snapshot(at(75), 60);

        assert!(!snapshot.ready);
        assert_eq!(snapshot.reason, VolatilityReadinessReason::LatestTradeStale);
    }
}
