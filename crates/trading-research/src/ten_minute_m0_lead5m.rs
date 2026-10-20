use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

use anyhow::{ensure, Context};
use serde::{Deserialize, Serialize};
use trading_core::probability_metrics::optional_binary_auc;
use trading_core::{
    event_contract::SETTLEMENT_PRICE_PROTOCOL,
    oos_kernel::{sha256_hex, sha256_prefixed},
    ten_minute_m0_model::{
        predict_m0_probability, validate_m0_model, FrozenM0ProbabilityModelV1, M0ModelKind,
        M0ProbabilityInput,
    },
    ten_minute_m0_probability::{build_m0_internal_input, M0Lead5mInput},
};
use trading_infra::storage::{
    atomic_file::{write_bytes, Durability, WritePolicy},
    atomic_json::pretty_bytes,
    directory_publish::{publish_idempotent_directory, unique_staging_path, valid_artifact_id},
};

use crate::{
    poly_two_leg_report::{load_poly_two_leg_markouts, PolyTwoLegReportRow},
    ten_minute_m0_dataset::{load_verified_m0_dataset, M0CoreRowV1},
    ten_minute_m0_probability::{
        persist_m0_model_atomic, train_m0_fixed_channel, M0CandidateAudit, M0ScoredEvent,
        M0TrainingConfig, M0TrainingRow,
    },
    ten_minute_m0_validation::{
        evaluate_m0_probability_quality, M0MetricSummary, M0ValidationRequirements,
    },
};

const LEAD5M_DATASET_CONTENT_FILES: &[&str] = &["lead5m.csv", "audit.json", "manifest.json"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lead5mCohortV1 {
    Training,
    Selection,
    HistoricalHoldout,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lead5mRejectionReasonV1 {
    NonM0,
    Untimely,
    Unresolved,
    DuplicateEvent,
    UnknownCoreEvent,
    MissingPolyRow,
    ProtocolMismatch,
    TargetMismatch,
    OutcomeMismatch,
    CaptureDelay,
    FutureSource,
    MissingProbability,
    InvalidProbability,
    MissingQuoteAge,
    InvalidQuoteAge,
    StaleQuote,
    MissingSpread,
    InvalidSpread,
    InvalidProbabilityChange,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lead5mDatasetBuildConfigV1 {
    pub dataset_id: String,
    pub max_capture_delay_ms: i64,
    pub max_quote_age_ms: i64,
}

impl Lead5mDatasetBuildConfigV1 {
    fn validate(&self) -> anyhow::Result<()> {
        ensure!(
            valid_artifact_id(&self.dataset_id),
            "invalid Lead5m dataset id"
        );
        ensure!(
            self.max_capture_delay_ms >= 0 && self.max_capture_delay_ms < 60_000,
            "Lead5m capture delay must be inside one minute"
        );
        ensure!(
            self.max_quote_age_ms >= 0,
            "Lead5m quote age limit must be non-negative"
        );
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Lead5mDatasetRowV1 {
    pub schema_version: String,
    pub event_cluster_id: String,
    pub core_sample_id: String,
    pub core_order_index: usize,
    pub cohort: Lead5mCohortV1,
    pub window_start_ms: i64,
    pub core_sample_time_ms: i64,
    pub quote_sample_time_ms: i64,
    pub target_ms: i64,
    pub actual_up: f64,
    pub raw_structural_up_probability: f64,
    pub active_leg_up_probability: f64,
    pub active_leg_quote_age_ms: i64,
    pub active_leg_spread: f64,
    pub probability_change_10s: Option<f64>,
    pub probability_change_30s: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Lead5mDatasetAuditV1 {
    pub schema_version: String,
    pub dataset_id: String,
    pub core_dataset_id: String,
    pub core_rows: usize,
    pub source_rows: usize,
    pub source_parser_rejected_rows: usize,
    pub admitted_rows: usize,
    pub rejected_events: usize,
    pub rejection_counts: BTreeMap<Lead5mRejectionReasonV1, usize>,
    pub cohort_core_counts: BTreeMap<Lead5mCohortV1, usize>,
    pub cohort_admitted_counts: BTreeMap<Lead5mCohortV1, usize>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Lead5mDatasetManifestV1 {
    pub schema_version: String,
    pub dataset_id: String,
    pub core_dataset_id: String,
    pub core_csv_sha256: String,
    pub core_cutoff_ms: i64,
    pub poly_source_sha256: BTreeMap<String, String>,
    pub poly_source_cutoff_ms: i64,
    pub build_config: Lead5mDatasetBuildConfigV1,
    pub row_count: usize,
    pub first_event_id: Option<String>,
    pub last_event_id: Option<String>,
    pub first_quote_sample_time_ms: Option<i64>,
    pub last_quote_sample_time_ms: Option<i64>,
    pub files_sha256: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Lead5mDatasetBuildResultV1 {
    pub output_dir: PathBuf,
    pub manifest: Lead5mDatasetManifestV1,
    pub audit: Lead5mDatasetAuditV1,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Lead5mVerifiedDatasetV1 {
    pub rows: Vec<Lead5mDatasetRowV1>,
    pub audit: Lead5mDatasetAuditV1,
    pub manifest: Lead5mDatasetManifestV1,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Lead5mTrainingConfigV1 {
    pub m0: M0TrainingConfig,
    pub min_brier_improvement: f64,
    pub min_log_loss_improvement: f64,
    pub quality: M0ValidationRequirements,
}

impl Default for Lead5mTrainingConfigV1 {
    fn default() -> Self {
        Self {
            m0: M0TrainingConfig::default(),
            min_brier_improvement: 0.0,
            min_log_loss_improvement: 0.0,
            quality: M0ValidationRequirements::default(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Lead5mBenchmarkMetricsV1 {
    pub events: usize,
    pub brier: f64,
    pub log_loss: f64,
    pub auc: Option<f64>,
    pub high_confidence_events: usize,
    pub high_confidence_wrong_rate: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Lead5mTrainingAuditV1 {
    pub schema_version: String,
    pub dataset_id: String,
    pub core_dataset_id: String,
    pub core_csv_sha256: String,
    pub protocol_hash: String,
    pub canonical_cohort_counts: BTreeMap<Lead5mCohortV1, usize>,
    pub admitted_cohort_counts: BTreeMap<Lead5mCohortV1, usize>,
    pub paired_selection_events: usize,
    pub paired_historical_holdout_events: usize,
    pub candidate_audits: Vec<M0CandidateAudit>,
    pub selection_benchmarks: BTreeMap<String, Lead5mBenchmarkMetricsV1>,
    pub historical_holdout_benchmarks: BTreeMap<String, Lead5mBenchmarkMetricsV1>,
    pub probability_quality: M0MetricSummary,
    pub blockers: Vec<String>,
    pub selected_model_version: Option<String>,
    pub promoted: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Lead5mTrainingResultV1 {
    pub model: Option<FrozenM0ProbabilityModelV1>,
    pub audit: Lead5mTrainingAuditV1,
}

mod dataset;
mod training;

pub use dataset::{build_lead5m_dataset, load_verified_lead5m_dataset};
pub use training::{train_and_publish_lead5m, train_and_publish_lead5m_with_optional_internal};
