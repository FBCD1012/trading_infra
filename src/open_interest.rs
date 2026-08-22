pub use trading_runtime::open_interest::*;

use std::time::Duration;

use crate::config::Config;

pub fn oi_refresh_timeout(config: &Config) -> Duration {
    Duration::from_millis(config.oi.refresh_timeout_ms)
}

pub fn oi_refresh_retry_delays(config: &Config) -> Vec<Duration> {
    config
        .oi
        .refresh_retry_delays_ms
        .iter()
        .copied()
        .map(Duration::from_millis)
        .collect()
}
