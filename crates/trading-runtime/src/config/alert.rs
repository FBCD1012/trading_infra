use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HealthConfig {
    pub spot_stale_after_secs: i64,
    pub futures_stale_after_secs: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlertConfig {
    pub decision_log_path: String,
    #[serde(default = "default_liquidity_readiness_log_path")]
    pub liquidity_readiness_log_path: String,
    #[serde(default = "default_alpha_shadow_log_path")]
    pub alpha_shadow_log_path: String,
    #[serde(default = "default_alpha_context_markouts_csv_path")]
    pub alpha_context_markouts_csv_path: String,
    #[serde(default = "default_alpha_paper_settlement_csv_path")]
    pub alpha_paper_settlement_csv_path: String,
    #[serde(default = "default_alpha_event_liquidity_tape_csv_path")]
    pub alpha_event_liquidity_tape_csv_path: String,
    #[serde(default = "default_alpha_event_liquidity_summary_csv_path")]
    pub alpha_event_liquidity_summary_csv_path: String,
    #[serde(default = "default_microstructure_time_windows_csv_path")]
    pub microstructure_time_windows_csv_path: String,
    #[serde(default = "default_depth_delta_tape_csv_path")]
    pub depth_delta_tape_csv_path: String,
    #[serde(default = "default_shadow_queue_orders_csv_path")]
    pub shadow_queue_orders_csv_path: String,
    #[serde(default = "default_microstructure_state_samples_csv_path")]
    pub microstructure_state_samples_csv_path: String,
    #[serde(default = "default_depth_behavior_windows_csv_path")]
    pub depth_behavior_windows_csv_path: String,
    #[serde(default = "default_microstructure_markouts_csv_path")]
    pub microstructure_markouts_csv_path: String,
}

pub(super) fn default_liquidity_readiness_log_path() -> String {
    "logs/liquidity_readiness.jsonl".into()
}

pub(super) fn default_alpha_shadow_log_path() -> String {
    "logs/alpha_shadow.jsonl".into()
}

pub(super) fn default_alpha_context_markouts_csv_path() -> String {
    "logs/alpha_context_markouts_v4.csv".into()
}

pub(super) fn default_alpha_paper_settlement_csv_path() -> String {
    "logs/alpha_paper_settlements_microstructure_v4.csv".into()
}

pub(super) fn default_alpha_event_liquidity_tape_csv_path() -> String {
    "logs/alpha_event_liquidity_tape_microstructure_v2.csv".into()
}

pub(super) fn default_alpha_event_liquidity_summary_csv_path() -> String {
    "logs/alpha_event_liquidity_summary_microstructure_v2.csv".into()
}

pub(super) fn default_microstructure_time_windows_csv_path() -> String {
    "logs/microstructure_time_windows_v2.csv".into()
}

pub(super) fn default_depth_delta_tape_csv_path() -> String {
    "logs/depth_delta_tape_v3.csv".into()
}

pub(super) fn default_shadow_queue_orders_csv_path() -> String {
    "logs/shadow_queue_orders_v3.csv".into()
}

pub(super) fn default_microstructure_state_samples_csv_path() -> String {
    "logs/microstructure_state_samples_v4.csv".into()
}

pub(super) fn default_depth_behavior_windows_csv_path() -> String {
    "logs/depth_behavior_windows_v3.csv".into()
}

pub(super) fn default_microstructure_markouts_csv_path() -> String {
    "logs/microstructure_markouts_v4.csv".into()
}
