use serde::{Deserialize, Serialize};

use super::{PathRiskV2Phase, VolatilityRegimeV1};

pub const PATH_RISK_V2_RAW_PREDICTION_SCHEMA: &str = "ten_minute_path_risk_v2_live_prediction.v2";

/// Raw model quantiles only. V1 records must use their historical reader, not
/// silently drop calibrated fields into this protocol.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PathRiskV2LivePredictionV2 {
    pub schema_version: String,
    pub event_cluster_id: String,
    pub phase: PathRiskV2Phase,
    pub window_start_ms: i64,
    pub observation_time_ms: i64,
    pub target_settlement_ms: i64,
    pub predicted_scale_bps: f64,
    pub regime: VolatilityRegimeV1,
    /// P50, P80, P95 maximum upward excursion, relative to the observation price.
    pub upper_bps: [f64; 3],
    /// P50, P80, P95 maximum downward excursion, relative to the observation price.
    pub lower_bps: [f64; 3],
    pub actionable: bool,
}
