use std::{
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
};

use anyhow::{Context, ensure};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use trading_infra::process_lock::RecoverablePidLock;
use trading_infra::settlement_csv::CsvDeliveryIndex;
use trading_infra::storage::{
    atomic_file::{self, Durability, WritePolicy},
    atomic_json,
    csv::quote_field,
    managed_csv::{self, AppendDurability, append_preformatted_rows},
};

use crate::oos_kernel::{canonical_serialized_bytes, sha256_hex};

use super::dataset::{csv_field, csv_indexes, load_snapshots, parse_timestamp_ms, split_csv_line};
use super::{
    FrozenPathRiskModel, PathDistributionPrediction, PathRiskDatasetConfig, PathRiskDatasetRow,
    PathRiskFeatureRecipe, PathRiskModelState, PathRiskPhase, PathRiskStructuralCandidateOutput,
    PathRiskTrainingOutput, PathRiskVariantKind, build_path_risk_dataset, load_path_risk_artifact,
    load_path_risk_structural_candidate, predict_path_distribution,
    predict_path_risk_structural_candidate, validate_path_risk_model,
};

mod lifecycle;
mod persistence;
mod report;
mod runtime_event;

pub use lifecycle::*;
pub use persistence::*;
pub use report::*;
pub use runtime_event::*;

pub const PATH_RISK_RUNTIME_SCHEMA_VERSION: &str = "ten-minute-path-risk-runtime.v1";
pub const PATH_RISK_IDENTITY_FILE: &str = "path_risk_identity_v1.json";
pub const PATH_RISK_RUNTIME_STATE_FILE: &str = "path_risk_runtime_state_v1.json";
pub const PATH_RISK_PREDICTIONS_FILE: &str = "path_risk_predictions_v1.csv";
pub const PATH_RISK_SETTLEMENTS_FILE: &str = "path_risk_settlements_v1.csv";
pub const PATH_RISK_COVERAGE_SETTLEMENTS_FILE: &str = "path_risk_coverage_settlements_v2.csv";
pub const PATH_RISK_OOS_REPORT_FILE: &str = "path_risk_oos_report_v1.json";
pub const PATH_RISK_RUNTIME_LOCK_FILE: &str = "path_risk_runtime_v1.lock";
pub const PATH_RISK_STRUCTURAL_FROZEN_ARTIFACT_FILE: &str = "path_risk_structural_frozen_v1.json";
const PATH_RISK_FROZEN_ARTIFACT_FILE: &str = "path_risk_frozen_v1.json";
const TEN_MINUTE_SAMPLE_SCHEMA: &str = "ten_minute_pricing_sample.v4";
const PREDICTION_HEADER: &str = "window_id,phase,scheduled_observation_ms,predicted_at_ms,snapshot_time_ms,snapshot_age_ms,observation_id,observation_price,distribution_json,actionable";
const SETTLEMENT_HEADER: &str = "window_id,phase,settled_at_ms,max_up_bps,max_down_bps,max_up_offset_ms,max_down_offset_ms,first_material_side,coverage_json,actionable";
const COVERAGE_SETTLEMENT_SCHEMA_VERSION: &str = "ten-minute-path-risk-coverage-settlement.v2";
const COVERAGE_SETTLEMENT_HEADER: &str = "schema_version,window_id,phase,model_version,scheduled_observation_ms,predicted_at_ms,snapshot_time_ms,snapshot_age_ms,observation_id,observation_price,settled_at_ms,upper_p50_bps,upper_p80_bps,upper_p95_bps,lower_p50_bps,lower_p80_bps,lower_p95_bps,max_up_bps,max_down_bps,max_up_offset_ms,max_down_offset_ms,first_material_side,p80_coverage_status,p80_breach_sides,upper_bucket,lower_bucket,interpretation,actionable";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathRiskFutureConfig {
    pub dataset: PathRiskDatasetConfig,
    pub observation_grace_ms: i64,
}

impl Default for PathRiskFutureConfig {
    fn default() -> Self {
        Self {
            dataset: PathRiskDatasetConfig::default(),
            observation_grace_ms: 5_000,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathRiskRuntimeIdentity {
    pub schema_version: String,
    pub identity_sha256: String,
    pub artifact_sha256: String,
    pub artifact_id: String,
    pub model_version: String,
    pub frozen_cutoff_ms: i64,
    pub samples_path: PathBuf,
    pub markouts_path: PathBuf,
    pub microstructure_path: PathBuf,
    pub config: PathRiskFutureConfig,
    pub created_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structural_candidate_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structural_kind: Option<PathRiskVariantKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structural_recipe: Option<PathRiskFeatureRecipe>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oos_start_window_ms: Option<i64>,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathRiskRuntimeState {
    pub schema_version: String,
    pub identity_sha256: String,
    pub updated_at_ms: i64,
    pub events: Vec<PathRiskRuntimeEvent>,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathRiskPhaseOosReport {
    pub phase: PathRiskPhase,
    pub predictions: usize,
    pub settlements: usize,
    pub upper_p50_coverage: Option<f64>,
    pub upper_p80_coverage: Option<f64>,
    pub upper_p95_coverage: Option<f64>,
    pub lower_p50_coverage: Option<f64>,
    pub lower_p80_coverage: Option<f64>,
    pub lower_p95_coverage: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathRiskOosReport {
    pub schema_version: String,
    pub identity_sha256: String,
    pub independent_windows: usize,
    pub phase_reports: Vec<PathRiskPhaseOosReport>,
    pub rejection_counts: BTreeMap<String, usize>,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PathRiskFutureUpdateResult {
    pub state: PathRiskRuntimeState,
    pub report: PathRiskOosReport,
    pub added_predictions: usize,
    pub added_settlements: usize,
}
