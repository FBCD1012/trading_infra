use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct CrowdEntryForecastConfig {
    pub oi_poll_interval_secs: u64,
    pub oi_stale_after_secs: u64,
    pub max_snapshot_age_ms: i64,
    pub max_settlement_lag_ms: i64,
    pub registration_score: u8,
    pub conflict_score_gap: u8,
    pub zone_half_width_bps: f64,
    pub allow_paper: bool,
    pub allow_live: bool,
}

impl Default for CrowdEntryForecastConfig {
    fn default() -> Self {
        Self {
            oi_poll_interval_secs: 5,
            oi_stale_after_secs: 120,
            max_snapshot_age_ms: 2_000,
            max_settlement_lag_ms: 5_000,
            registration_score: 70,
            conflict_score_gap: 8,
            zone_half_width_bps: 5.0,
            allow_paper: false,
            allow_live: false,
        }
    }
}
