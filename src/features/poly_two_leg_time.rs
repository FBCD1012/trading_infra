use serde::{Deserialize, Serialize};

pub const FIVE_MINUTES_MS: i64 = 300_000;
pub const TEN_MINUTES_MS: i64 = 600_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimeRangeMs {
    pub start_ms: i64,
    pub end_ms: i64,
}

impl TimeRangeMs {
    pub const fn new(start_ms: i64, end_ms: i64) -> Self {
        Self { start_ms, end_ms }
    }

    pub const fn contains(self, timestamp_ms: i64) -> bool {
        timestamp_ms >= self.start_ms && timestamp_ms < self.end_ms
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum SamplePhase {
    M0,
    M3,
    M5,
    M8,
}

impl SamplePhase {
    pub const fn minute(self) -> i64 {
        match self {
            Self::M0 => 0,
            Self::M3 => 3,
            Self::M5 => 5,
            Self::M8 => 8,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TwoLegTimeProtocol {
    pub window_start_ms: i64,
    pub settlement_ms: i64,
    pub first_leg: TimeRangeMs,
    pub second_leg: TimeRangeMs,
}

impl TwoLegTimeProtocol {
    pub const fn for_window_start(window_start_ms: i64) -> Self {
        let second_leg_start_ms = window_start_ms + FIVE_MINUTES_MS;
        let settlement_ms = window_start_ms + TEN_MINUTES_MS;
        Self {
            window_start_ms,
            settlement_ms,
            first_leg: TimeRangeMs::new(window_start_ms, second_leg_start_ms),
            second_leg: TimeRangeMs::new(second_leg_start_ms, settlement_ms),
        }
    }

    pub const fn phase_at(self, timestamp_ms: i64) -> Option<SamplePhase> {
        let offset_ms = timestamp_ms - self.window_start_ms;
        if offset_ms < 0 || offset_ms >= TEN_MINUTES_MS {
            return None;
        }
        match offset_ms / 60_000 {
            0 => Some(SamplePhase::M0),
            3 => Some(SamplePhase::M3),
            5 => Some(SamplePhase::M5),
            8 => Some(SamplePhase::M8),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{SamplePhase, TimeRangeMs, TwoLegTimeProtocol};

    #[test]
    fn two_leg_protocol_uses_left_closed_right_open_contract_windows() {
        let protocol = TwoLegTimeProtocol::for_window_start(0);

        assert_eq!(protocol.first_leg, TimeRangeMs::new(0, 300_000));
        assert_eq!(protocol.second_leg, TimeRangeMs::new(300_000, 600_000));
        assert!(protocol.first_leg.contains(0));
        assert!(protocol.first_leg.contains(299_999));
        assert!(!protocol.first_leg.contains(300_000));
        assert!(protocol.second_leg.contains(300_000));
        assert!(!protocol.second_leg.contains(600_000));
    }

    #[test]
    fn two_leg_protocol_assigns_only_the_four_research_phases() {
        let protocol = TwoLegTimeProtocol::for_window_start(0);

        assert_eq!(protocol.phase_at(0), Some(SamplePhase::M0));
        assert_eq!(protocol.phase_at(999), Some(SamplePhase::M0));
        assert_eq!(protocol.phase_at(180_000), Some(SamplePhase::M3));
        assert_eq!(protocol.phase_at(180_999), Some(SamplePhase::M3));
        assert_eq!(protocol.phase_at(300_000), Some(SamplePhase::M5));
        assert_eq!(protocol.phase_at(300_999), Some(SamplePhase::M5));
        assert_eq!(protocol.phase_at(480_000), Some(SamplePhase::M8));
        assert_eq!(protocol.phase_at(480_999), Some(SamplePhase::M8));
        assert_eq!(protocol.phase_at(60_000), None);
        assert_eq!(protocol.phase_at(600_000), None);
    }
}
