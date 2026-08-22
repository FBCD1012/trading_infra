use anyhow::ensure;
use serde::{Deserialize, Serialize};

pub const SIGNAL_RELATIVE_HORIZON_MS: i64 = 600_000;
pub const SIGNAL_RELATIVE_HORIZON_PROTOCOL: &str =
    "crowd_entry_signal_plus_600s_first_post_boundary_trade.v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignalHorizonV1 {
    pub signal_ts_ms: i64,
    pub target_ts_ms: i64,
}

impl SignalHorizonV1 {
    pub fn from_signal(signal_ts_ms: i64) -> anyhow::Result<Self> {
        ensure!(
            signal_ts_ms >= 0,
            "Crowd Entry signal timestamp is negative"
        );
        let target_ts_ms = signal_ts_ms
            .checked_add(SIGNAL_RELATIVE_HORIZON_MS)
            .ok_or_else(|| anyhow::anyhow!("Crowd Entry signal horizon overflow"))?;
        Ok(Self {
            signal_ts_ms,
            target_ts_ms,
        })
    }

    pub const fn duration_ms(self) -> i64 {
        self.target_ts_ms - self.signal_ts_ms
    }

    pub fn validate(self) -> anyhow::Result<()> {
        ensure!(
            self.target_ts_ms.checked_sub(self.signal_ts_ms) == Some(SIGNAL_RELATIVE_HORIZON_MS),
            "Crowd Entry horizon is not exactly 600 seconds"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::SignalHorizonV1;

    #[test]
    fn arbitrary_signal_gets_a_full_ten_minute_horizon() {
        let horizon = SignalHorizonV1::from_signal(1_623_456).unwrap();

        assert_eq!(horizon.signal_ts_ms, 1_623_456);
        assert_eq!(horizon.target_ts_ms, 2_223_456);
        assert_eq!(horizon.duration_ms(), 600_000);
        horizon.validate().unwrap();
    }

    #[test]
    fn wall_clock_boundary_does_not_shorten_the_horizon() {
        let horizon = SignalHorizonV1::from_signal(1_800_000).unwrap();

        assert_eq!(horizon.target_ts_ms, 2_400_000);
        assert_eq!(horizon.duration_ms(), 600_000);
    }

    #[test]
    fn invalid_or_overflowing_signal_is_rejected() {
        assert!(SignalHorizonV1::from_signal(-1).is_err());
        assert!(SignalHorizonV1::from_signal(i64::MAX).is_err());
    }
}
