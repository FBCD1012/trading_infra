//! Raw-only OOS contracts. V1 ledgers are never implicitly converted to V2.
mod identity;
mod ledger;
mod report;
mod runtime;

use serde::{Deserialize, Serialize};

use super::{
    PathRiskV2FutureSettlementV1, PathRiskV2LivePredictionV2, PathRiskV2Phase, PathSideV1,
    VolatilityRegimeV1,
};

pub use identity::{
    initialize_path_risk_v2_raw_oos_at, load_path_risk_v2_raw_identity,
    PathRiskV2FutureOosIdentityV2,
};
pub use report::build_path_risk_v2_raw_oos_report;
pub use runtime::{
    load_path_risk_v2_raw_report, load_path_risk_v2_raw_state, update_path_risk_v2_raw_oos_at,
};

pub const PATH_RISK_V2_RAW_IDENTITY_FILE: &str = "path_risk_v2_future_oos_identity_v2.json";
pub const PATH_RISK_V2_RAW_STATE_FILE: &str = "path_risk_v2_future_oos_state_v2.json";
pub const PATH_RISK_V2_RAW_REPORT_FILE: &str = "path_risk_v2_future_oos_report_v2.json";
pub const PATH_RISK_V2_RAW_EVENTS_FILE: &str = "path_risk_v2_future_oos_events_v2.csv";
const LOCK_FILE: &str = "path_risk_v2_future_oos_state_v2.lock";
const MODEL_FILE: &str = "frozen/path_risk_v2_volatility_head_v1.json";
const COVERAGE_FILE: &str = "frozen/coverage_report_v1.json";
const SOURCE_FILE: &str = "frozen/source_manifest_v2.json";
const EVENTS_HEADER: &str = "record_id,predicted_at_ms,phase,window_start_ms,observation_time_ms,target_settlement_ms,regime,prediction_json,actionable";

fn layout(output: &std::path::Path) -> crate::oos_lifecycle::OosRuntimeLayout {
    crate::oos_lifecycle::OosRuntimeLayout::new(
        output,
        PATH_RISK_V2_RAW_STATE_FILE,
        PATH_RISK_V2_RAW_REPORT_FILE,
    )
}

#[derive(Debug)]
pub struct PathRiskV2FutureOosUpdateV2 {
    pub state: PathRiskV2FutureOosStateV2,
    pub report: PathRiskV2FutureOosReportV2,
    pub added_predictions: usize,
    pub added_settlements: usize,
}

pub const PATH_RISK_V2_RAW_STATE_SCHEMA: &str = "ten_minute_path_risk_v2_future_oos_state.v2";
pub const PATH_RISK_V2_RAW_REPORT_SCHEMA: &str = "ten_minute_path_risk_v2_future_oos_report.v2";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PathRiskV2FutureOosEventV2 {
    pub record_id: String,
    pub predicted_at_ms: i64,
    pub prediction: PathRiskV2LivePredictionV2,
    pub settlement: Option<PathRiskV2FutureSettlementV1>,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PathRiskV2FutureOosStateV2 {
    pub schema_version: String,
    pub identity_sha256: String,
    pub updated_at_ms: i64,
    pub events: Vec<PathRiskV2FutureOosEventV2>,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PathRiskV2FutureMetricV2 {
    pub phase: PathRiskV2Phase,
    pub side: PathSideV1,
    pub quantile: f64,
    pub regime: Option<VolatilityRegimeV1>,
    pub sample_count: usize,
    pub empirical_coverage: f64,
    pub coverage_error: f64,
    pub pinball_loss: f64,
    pub mean_prediction: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PathRiskV2FutureOosReportV2 {
    pub schema_version: String,
    pub identity_sha256: String,
    pub prediction_rows: usize,
    pub complete_rows: usize,
    pub complete_windows: usize,
    pub metrics: Vec<PathRiskV2FutureMetricV2>,
    /// Frozen training constants are scored on the same future observations as the model.
    pub pinball_improvement_vs_frozen_baseline: Option<f64>,
    pub blockers: Vec<String>,
    pub release_ready: bool,
    pub actionable: bool,
}
