use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, ensure};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use trading_core::{
    oos_kernel::sha256_hex,
    ten_minute_context::TenMinutePricingContextV1,
    ten_minute_m0_probability::{M0FeatureValue, M0InternalFeature, build_m0_internal_input},
};
use trading_infra::depth_compact_contract::{DEPTH_COMPACT_SCHEMA_V1, DepthCompactSecondV1};
use trading_infra::storage::{
    atomic_file::{Durability, WritePolicy, write_bytes},
    atomic_json::pretty_bytes,
    directory_publish::{publish_idempotent_directory, unique_staging_path, valid_artifact_id},
};

mod admission;
mod artifacts;
mod microstructure;
mod quality;
mod sqlite_reconciliation;

pub use admission::*;
pub use artifacts::*;
pub use microstructure::*;
pub use quality::*;
pub use sqlite_reconciliation::*;

use quality::default_legacy_microstructure_source_protocol;

const TEN_MINUTE_MS: i64 = 600_000;
const ONE_MINUTE_MS: i64 = 60_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct M0CoreAdmissionConfigV1 {
    pub expected_adapter_version: String,
    pub expected_payload_version: String,
    pub expected_result_version: String,
    pub expected_feature_version: String,
    pub expected_protocol_hash: String,
    pub expected_price_protocol: String,
    pub sample_capture_max_delay_ms: i64,
    pub max_settlement_lag_ms: i64,
}

impl M0CoreAdmissionConfigV1 {
    fn validate(&self) -> anyhow::Result<()> {
        ensure!(
            !self.expected_adapter_version.trim().is_empty()
                && !self.expected_payload_version.trim().is_empty()
                && !self.expected_result_version.trim().is_empty()
                && !self.expected_feature_version.trim().is_empty()
                && !self.expected_protocol_hash.trim().is_empty()
                && !self.expected_price_protocol.trim().is_empty(),
            "M0 core admission protocol identity must be complete"
        );
        ensure!(
            (0..ONE_MINUTE_MS).contains(&self.sample_capture_max_delay_ms),
            "M0 capture delay must be within one minute"
        );
        ensure!(
            self.max_settlement_lag_ms >= 0,
            "M0 settlement lag must be non-negative"
        );
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M0CorePayloadV1 {
    pub feature_version: String,
    pub protocol_hash: String,
    pub sample_id: String,
    pub event_cluster_id: String,
    pub sample_time_ms: i64,
    pub target_settlement_ms: i64,
    pub entry_price: f64,
    pub strike_price: f64,
    pub raw_structural_up_probability: f64,
    pub context: TenMinutePricingContextV1,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M0CoreTaskV1 {
    pub settlement_id: String,
    pub state: String,
    pub adapter_version: String,
    pub payload_version: String,
    pub target_ts_ms: i64,
    pub price_protocol: String,
    pub payload: M0CorePayloadV1,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M0CoreEvidenceV1 {
    pub source: String,
    pub target_ts_ms: i64,
    pub actual_ts_ms: i64,
    pub price: f64,
    pub lag_ms: i64,
    pub timely: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct M0CoreResultIdentityV1 {
    pub result_version: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum M0RejectionReasonV1 {
    LateSettlement,
    Unsettled,
    NonM0,
    CaptureDelay,
    DuplicateEvent,
    ProtocolMismatch,
    TargetMismatch,
    ContextMismatch,
    EvidenceMismatch,
    ResultMismatch,
    ContractConflict,
    CsvReconciliationMismatch,
    FutureSource,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M0RejectedRowV1 {
    pub settlement_id: String,
    pub event_cluster_id: Option<String>,
    pub reason: M0RejectionReasonV1,
    pub detail: String,
}

impl std::fmt::Display for M0RejectedRowV1 {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}: {}", self.detail, self.settlement_id)
    }
}

impl std::error::Error for M0RejectedRowV1 {}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M0CoreRowV1 {
    pub schema_version: String,
    pub settlement_id: String,
    pub event_cluster_id: String,
    pub sample_id: String,
    pub window_start_ms: i64,
    pub sample_time_ms: i64,
    pub target_ms: i64,
    pub evidence_ts_ms: i64,
    pub settlement_lag_ms: i64,
    pub settlement_source: String,
    pub entry_price: f64,
    pub strike_price: f64,
    pub settlement_price: f64,
    pub actual_up: f64,
    pub flat: bool,
    pub raw_structural_up_probability: f64,
    pub feature_version: String,
    pub protocol_hash: String,
    pub feature_context: TenMinutePricingContextV1,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct M0SqliteHighWaterV1 {
    pub task_rowid: i64,
    pub evidence_rowid: i64,
    pub result_rowid: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M0CoreSqliteSnapshotV1 {
    pub cutoff_ms: i64,
    pub high_water: M0SqliteHighWaterV1,
    pub accepted: Vec<M0CoreRowV1>,
    pub rejected: Vec<M0RejectedRowV1>,
}

impl M0CoreSqliteSnapshotV1 {
    pub fn count_rejection(&self, reason: M0RejectionReasonV1) -> usize {
        self.rejected
            .iter()
            .filter(|row| row.reason == reason)
            .count()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct M0ReconciliationConflictV1 {
    pub settlement_id: String,
    pub fields: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct M0ReconciliationV1 {
    pub matched: usize,
    pub pending: usize,
    pub csv_only: usize,
    pub sqlite_only: usize,
    pub conflicts: Vec<M0ReconciliationConflictV1>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct M0DepthDeltaV1 {
    pub ts_ms: i64,
    pub side: String,
    pub add_qty: f64,
    pub cancel_qty: f64,
    pub execute_qty: f64,
    pub churn_score: f64,
    pub vacuum_score: f64,
    pub behavior: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct M0BehaviorWindowV1 {
    pub observed_at_ms: i64,
    pub bid_pulling_count: u64,
    pub ask_pulling_count: u64,
    pub bid_refill_count: u64,
    pub ask_refill_count: u64,
    pub execute_count: u64,
    pub cancel_qty: f64,
    pub add_qty: f64,
    pub execute_qty: f64,
    pub max_churn_score: f64,
    pub max_vacuum_score: f64,
    pub bid_add_then_cancel_qty: f64,
    pub ask_add_then_cancel_qty: f64,
    pub bid_cancel_then_refill_qty: f64,
    pub ask_cancel_then_refill_qty: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct M0StateSampleV1 {
    pub emitted_at_ms: i64,
    pub rapid_execution: Option<bool>,
    pub suspected_spoof_liquidity: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct M0MicrostructureSourceV1 {
    pub depth_deltas: Vec<M0DepthDeltaV1>,
    pub behavior_windows: Vec<M0BehaviorWindowV1>,
    pub state_samples: Vec<M0StateSampleV1>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CausalWindowAggregateV1 {
    pub lookback_secs: u32,
    pub depth_row_count: u64,
    pub behavior_row_count: u64,
    pub state_row_count: u64,
    pub bid_add_qty: f64,
    pub ask_add_qty: f64,
    pub bid_cancel_qty: f64,
    pub ask_cancel_qty: f64,
    pub bid_execute_qty: f64,
    pub ask_execute_qty: f64,
    pub bid_pulling_count: u64,
    pub ask_pulling_count: u64,
    pub bid_refill_count: u64,
    pub ask_refill_count: u64,
    pub execute_count: u64,
    pub behavior_cancel_qty: f64,
    pub behavior_add_qty: f64,
    pub behavior_execute_qty: f64,
    pub cancel_execute_ratio: Option<f64>,
    pub side_cancel_asymmetry: Option<f64>,
    pub max_churn_score: f64,
    pub max_vacuum_score: f64,
    pub bid_add_then_cancel_qty: f64,
    pub ask_add_then_cancel_qty: f64,
    pub bid_cancel_then_refill_qty: f64,
    pub ask_cancel_then_refill_qty: f64,
    pub rapid_execution_count: u64,
    pub suspected_spoof_count: u64,
    pub first_source_ts_ms: Option<i64>,
    pub last_source_ts_ms: Option<i64>,
    pub covered_ms: i64,
    pub last_source_age_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M0MicrostructureRowV1 {
    pub schema_version: String,
    #[serde(default = "default_legacy_microstructure_source_protocol")]
    pub source_protocol: String,
    pub event_cluster_id: String,
    pub sample_time_ms: i64,
    pub windows: BTreeMap<u32, CausalWindowAggregateV1>,
    pub future_rows_excluded: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M0DatasetQualityConfigV1 {
    pub min_overall_coverage: f64,
    pub min_session_coverage: f64,
    pub min_daily_coverage: f64,
    pub max_daily_coverage_spread: f64,
    pub min_enhanced_events: usize,
    pub min_enhanced_span_hours: i64,
    pub min_enhanced_events_per_session: usize,
}

impl Default for M0DatasetQualityConfigV1 {
    fn default() -> Self {
        Self {
            min_overall_coverage: 0.80,
            min_session_coverage: 0.70,
            min_daily_coverage: 0.50,
            max_daily_coverage_spread: 0.40,
            min_enhanced_events: 1_000,
            min_enhanced_span_hours: 168,
            min_enhanced_events_per_session: 100,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M0FeatureObservationV1 {
    pub event_id: String,
    pub timestamp_ms: i64,
    pub values: BTreeMap<String, Option<f64>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum M0FeatureQualityBlockerV1 {
    CompletelyMissing,
    Constant,
    OverallCoverage,
    SessionCoverage,
    DailyCoverage,
    DailyCoverageSpread,
    NonFinite,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M0FeatureQualityV1 {
    pub eligible: bool,
    pub total: usize,
    pub present: usize,
    pub coverage: f64,
    pub minimum: Option<f64>,
    pub maximum: Option<f64>,
    pub session_coverage: BTreeMap<String, f64>,
    pub daily_coverage: BTreeMap<i64, f64>,
    pub blockers: Vec<M0FeatureQualityBlockerV1>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct M0FeatureAuditV1 {
    pub observations: usize,
    pub features: BTreeMap<String, M0FeatureQualityV1>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M0DatasetArtifactsInputV1 {
    pub dataset_id: String,
    pub core_snapshot: M0CoreSqliteSnapshotV1,
    pub microstructure: Vec<M0MicrostructureRowV1>,
    pub feature_audit: M0FeatureAuditV1,
    pub reconciliation: M0ReconciliationV1,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M0DatasetAuditArtifactV1 {
    pub schema_version: String,
    pub dataset_id: String,
    pub cutoff_ms: i64,
    pub accepted_core: usize,
    pub rejected_core: usize,
    pub enhanced_rows: usize,
    #[serde(default)]
    pub microstructure_source_protocols: BTreeSet<String>,
    pub feature_audit: M0FeatureAuditV1,
    pub reconciliation: M0ReconciliationV1,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M0DatasetManifestV1 {
    pub schema_version: String,
    pub dataset_id: String,
    pub cutoff_ms: i64,
    pub high_water: M0SqliteHighWaterV1,
    pub core_rows: usize,
    pub rejected_rows: usize,
    pub microstructure_rows: usize,
    pub files_sha256: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct M0DatasetBuildResultV1 {
    pub output_dir: PathBuf,
    pub manifest: M0DatasetManifestV1,
}

#[derive(Debug, Clone, PartialEq)]
pub struct M0VerifiedDatasetV1 {
    pub core: Vec<M0CoreRowV1>,
    pub audit: M0DatasetAuditArtifactV1,
    pub manifest: M0DatasetManifestV1,
    pub eligible_internal_features: BTreeSet<M0InternalFeature>,
}
