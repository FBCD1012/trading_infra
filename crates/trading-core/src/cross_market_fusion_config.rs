use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct CrossMarketFusionGovernanceConfig {
    pub enabled: bool,
    pub state_path: String,
    pub min_calibration_events: usize,
    pub min_calibration_hours: u64,
    pub min_events_per_utc_session: usize,
    pub min_future_events: usize,
    pub min_future_windows: usize,
    pub max_ece: f64,
    pub min_positive_edge_window_ratio: f64,
    pub require_positive_ev_ci_lower: bool,
    pub require_positive_edge_ci_lower: bool,
    #[serde(default)]
    pub auto_register_paper: bool,
    #[serde(default)]
    pub auto_register_live: bool,
}

impl Default for CrossMarketFusionGovernanceConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            state_path: "logs/cross_market_fusion_state_v3.json".into(),
            min_calibration_events: 300,
            min_calibration_hours: 72,
            min_events_per_utc_session: 50,
            min_future_events: 500,
            min_future_windows: 30,
            max_ece: 0.04,
            min_positive_edge_window_ratio: 0.75,
            require_positive_ev_ci_lower: true,
            require_positive_edge_ci_lower: true,
            auto_register_paper: false,
            auto_register_live: false,
        }
    }
}
