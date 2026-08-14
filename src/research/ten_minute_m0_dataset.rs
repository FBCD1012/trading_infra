use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, OpenOptions},
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

use anyhow::{Context, ensure};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::alpha::TenMinutePricingContextV1;
use crate::features::ten_minute_m0_probability::{
    M0FeatureValue, M0InternalFeature, build_m0_internal_input,
};
use crate::liquidity::depth_compact_archive::{DEPTH_COMPACT_SCHEMA_V1, DepthCompactSecondV1};

const TEN_MINUTE_MS: i64 = 600_000;
const ONE_MINUTE_MS: i64 = 60_000;
static DATASET_STAGING_SEQUENCE: AtomicU64 = AtomicU64::new(0);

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

pub fn write_m0_dataset_artifacts(
    output_parent: &Path,
    input: &M0DatasetArtifactsInputV1,
) -> anyhow::Result<M0DatasetBuildResultV1> {
    ensure!(valid_dataset_id(&input.dataset_id), "invalid M0 dataset id");
    ensure!(
        input
            .core_snapshot
            .accepted
            .windows(2)
            .all(|rows| canonical_core_key(&rows[0]) <= canonical_core_key(&rows[1])),
        "M0 core rows are not canonically sorted"
    );
    let mut microstructure = input.microstructure.clone();
    microstructure.sort_by(|left, right| {
        left.sample_time_ms
            .cmp(&right.sample_time_ms)
            .then_with(|| left.event_cluster_id.cmp(&right.event_cluster_id))
    });
    let microstructure_source_protocols = microstructure
        .iter()
        .map(|row| row.source_protocol.clone())
        .collect::<BTreeSet<_>>();
    ensure!(
        microstructure_source_protocols.len() <= 1,
        "M0 dataset cannot mix microstructure source protocols"
    );
    fs::create_dir_all(output_parent).with_context(|| {
        format!(
            "failed to create M0 dataset parent {}",
            output_parent.display()
        )
    })?;
    let sequence = DATASET_STAGING_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let staging = output_parent.join(format!(
        ".{}.tmp.{}.{}",
        input.dataset_id,
        std::process::id(),
        sequence
    ));
    fs::create_dir(&staging)
        .with_context(|| format!("failed to create M0 staging {}", staging.display()))?;
    let final_dir = output_parent.join(&input.dataset_id);
    let result = (|| -> anyhow::Result<M0DatasetBuildResultV1> {
        let core_bytes = render_core_csv(&input.core_snapshot.accepted)?;
        let micro_bytes = render_microstructure_csv(&microstructure)?;
        let joined_bytes = render_joined_csv(&input.core_snapshot.accepted, &microstructure)?;
        let rejected_bytes = render_rejected_csv(&input.core_snapshot.rejected)?;
        let audit = M0DatasetAuditArtifactV1 {
            schema_version: "ten_minute_m0_dataset_audit.v1".to_string(),
            dataset_id: input.dataset_id.clone(),
            cutoff_ms: input.core_snapshot.cutoff_ms,
            accepted_core: input.core_snapshot.accepted.len(),
            rejected_core: input.core_snapshot.rejected.len(),
            enhanced_rows: microstructure.len(),
            microstructure_source_protocols,
            feature_audit: input.feature_audit.clone(),
            reconciliation: input.reconciliation.clone(),
        };
        let audit_bytes = pretty_json_bytes(&audit)?;
        let files = [
            ("core.csv", core_bytes),
            ("microstructure.csv", micro_bytes),
            ("joined.csv", joined_bytes),
            ("rejected.csv", rejected_bytes),
            ("audit.json", audit_bytes),
        ];
        let mut hashes = BTreeMap::new();
        for (name, bytes) in &files {
            write_new_synced(&staging.join(name), bytes)?;
            hashes.insert((*name).to_string(), sha256_hex(bytes));
        }
        let manifest = M0DatasetManifestV1 {
            schema_version: "ten_minute_m0_dataset_manifest.v1".to_string(),
            dataset_id: input.dataset_id.clone(),
            cutoff_ms: input.core_snapshot.cutoff_ms,
            high_water: input.core_snapshot.high_water,
            core_rows: input.core_snapshot.accepted.len(),
            rejected_rows: input.core_snapshot.rejected.len(),
            microstructure_rows: microstructure.len(),
            files_sha256: hashes,
        };
        let manifest_bytes = pretty_json_bytes(&manifest)?;
        write_new_synced(&staging.join("manifest.json"), &manifest_bytes)?;
        verify_dataset_directory(&staging, &manifest)?;

        if final_dir.exists() {
            if directories_match(&staging, &final_dir)? {
                fs::remove_dir_all(&staging)?;
                return Ok(M0DatasetBuildResultV1 {
                    output_dir: final_dir,
                    manifest,
                });
            }
            anyhow::bail!(
                "M0 dataset {} already exists with different content",
                final_dir.display()
            );
        }
        fs::rename(&staging, &final_dir).with_context(|| {
            format!(
                "failed to finalize M0 dataset {} -> {}",
                staging.display(),
                final_dir.display()
            )
        })?;
        verify_dataset_directory(&final_dir, &manifest)?;
        Ok(M0DatasetBuildResultV1 {
            output_dir: final_dir,
            manifest,
        })
    })();
    if result.is_err() && staging.exists() {
        let _ = fs::remove_dir_all(&staging);
    }
    result
}

pub fn load_verified_m0_dataset(path: &Path) -> anyhow::Result<M0VerifiedDatasetV1> {
    let manifest_path = path.join("manifest.json");
    let manifest: M0DatasetManifestV1 = serde_json::from_slice(
        &fs::read(&manifest_path)
            .with_context(|| format!("failed to read M0 manifest {}", manifest_path.display()))?,
    )
    .with_context(|| format!("failed to decode M0 manifest {}", manifest_path.display()))?;
    ensure!(
        manifest.schema_version == "ten_minute_m0_dataset_manifest.v1",
        "unsupported M0 dataset manifest schema"
    );
    ensure!(
        path.file_name().and_then(|value| value.to_str()) == Some(manifest.dataset_id.as_str()),
        "M0 dataset directory does not match manifest identity"
    );
    verify_dataset_directory(path, &manifest)?;

    let audit_path = path.join("audit.json");
    let audit: M0DatasetAuditArtifactV1 = serde_json::from_slice(
        &fs::read(&audit_path)
            .with_context(|| format!("failed to read M0 audit {}", audit_path.display()))?,
    )
    .with_context(|| format!("failed to decode M0 audit {}", audit_path.display()))?;
    ensure!(
        audit.schema_version == "ten_minute_m0_dataset_audit.v1"
            && audit.dataset_id == manifest.dataset_id
            && audit.cutoff_ms == manifest.cutoff_ms,
        "M0 dataset audit identity mismatch"
    );
    ensure!(
        audit.accepted_core == manifest.core_rows
            && audit.rejected_core == manifest.rejected_rows
            && audit.enhanced_rows == manifest.microstructure_rows
            && audit.feature_audit.observations == (manifest.core_rows * 60 / 100).max(1),
        "M0 dataset audit counts do not match manifest"
    );
    ensure!(
        audit.microstructure_source_protocols.len() <= 1,
        "M0 dataset audit mixes microstructure source protocols"
    );
    ensure!(
        audit.reconciliation.conflicts.is_empty()
            && audit.reconciliation.csv_only == 0
            && audit.reconciliation.sqlite_only == 0,
        "M0 dataset label reconciliation is not clean"
    );

    let mut core = Vec::with_capacity(manifest.core_rows);
    visit_csv(&path.join("core.csv"), |indexes, fields| {
        let get = |name: &str| {
            indexes
                .get(name)
                .and_then(|index| fields.get(*index))
                .map(String::as_str)
        };
        let context_json = required_csv(get("context_json"))?;
        core.push(M0CoreRowV1 {
            schema_version: required_csv(get("schema_version"))?.to_string(),
            settlement_id: required_csv(get("settlement_id"))?.to_string(),
            event_cluster_id: required_csv(get("event_cluster_id"))?.to_string(),
            sample_id: required_csv(get("sample_id"))?.to_string(),
            window_start_ms: parse_required(get("window_start_ms"), "window_start_ms")?,
            sample_time_ms: parse_required(get("sample_time_ms"), "sample_time_ms")?,
            target_ms: parse_required(get("target_ms"), "target_ms")?,
            evidence_ts_ms: parse_required(get("evidence_ts_ms"), "evidence_ts_ms")?,
            settlement_lag_ms: parse_required(get("settlement_lag_ms"), "settlement_lag_ms")?,
            settlement_source: required_csv(get("settlement_source"))?.to_string(),
            entry_price: parse_required(get("entry_price"), "entry_price")?,
            strike_price: parse_required(get("strike_price"), "strike_price")?,
            settlement_price: parse_required(get("settlement_price"), "settlement_price")?,
            actual_up: parse_required(get("actual_up"), "actual_up")?,
            flat: parse_required(get("flat"), "flat")?,
            raw_structural_up_probability: parse_required(
                get("raw_structural_up_probability"),
                "raw_structural_up_probability",
            )?,
            feature_version: required_csv(get("feature_version"))?.to_string(),
            protocol_hash: required_csv(get("protocol_hash"))?.to_string(),
            feature_context: serde_json::from_str(context_json)
                .context("invalid M0 core context JSON")?,
        });
        Ok(())
    })?;
    ensure!(
        core.len() == manifest.core_rows,
        "M0 core row count mismatch"
    );
    ensure!(
        core.windows(2)
            .all(|rows| canonical_core_key(&rows[0]) < canonical_core_key(&rows[1])),
        "M0 core rows are not strictly canonical"
    );
    for row in &core {
        ensure!(
            row.schema_version == "ten_minute_m0_core.v1"
                && row.target_ms.saturating_sub(row.window_start_ms) == TEN_MINUTE_MS
                && (0..ONE_MINUTE_MS)
                    .contains(&row.sample_time_ms.saturating_sub(row.window_start_ms))
                && row.feature_context.generated_at_ms == row.sample_time_ms
                && row.actual_up.is_finite()
                && (row.actual_up == 0.0 || row.actual_up == 1.0)
                && row.raw_structural_up_probability.is_finite()
                && (0.0..=1.0).contains(&row.raw_structural_up_probability),
            "invalid canonical M0 core row {}",
            row.event_cluster_id
        );
        build_m0_internal_input(&row.feature_context)
            .with_context(|| format!("invalid M0 feature context {}", row.event_cluster_id))?;
    }

    let mut eligible_internal_features = BTreeSet::new();
    for feature in M0InternalFeature::ALL {
        match audit.feature_audit.features.get(feature.name()) {
            Some(quality) if quality.eligible => {
                eligible_internal_features.insert(feature);
            }
            Some(_) if !feature.is_categorical() => {}
            None if feature.is_categorical() => {}
            None => anyhow::bail!("M0 feature audit is missing {}", feature.name()),
            _ => {}
        }
    }

    Ok(M0VerifiedDatasetV1 {
        core,
        audit,
        manifest,
        eligible_internal_features,
    })
}

fn render_core_csv(rows: &[M0CoreRowV1]) -> anyhow::Result<Vec<u8>> {
    const HEADER: &str = "schema_version,settlement_id,event_cluster_id,sample_id,window_start_ms,sample_time_ms,target_ms,evidence_ts_ms,settlement_lag_ms,settlement_source,entry_price,strike_price,settlement_price,actual_up,flat,raw_structural_up_probability,feature_version,protocol_hash,context_json";
    let mut output = String::from(HEADER);
    output.push('\n');
    for row in rows {
        let context = serde_json::to_string(&row.feature_context)?;
        let fields = vec![
            row.schema_version.clone(),
            row.settlement_id.clone(),
            row.event_cluster_id.clone(),
            row.sample_id.clone(),
            row.window_start_ms.to_string(),
            row.sample_time_ms.to_string(),
            row.target_ms.to_string(),
            row.evidence_ts_ms.to_string(),
            row.settlement_lag_ms.to_string(),
            row.settlement_source.clone(),
            row.entry_price.to_string(),
            row.strike_price.to_string(),
            row.settlement_price.to_string(),
            row.actual_up.to_string(),
            row.flat.to_string(),
            row.raw_structural_up_probability.to_string(),
            row.feature_version.clone(),
            row.protocol_hash.clone(),
            context,
        ];
        push_csv_row(&mut output, &fields);
    }
    Ok(output.into_bytes())
}

fn render_microstructure_csv(rows: &[M0MicrostructureRowV1]) -> anyhow::Result<Vec<u8>> {
    let mut output = String::from(
        "schema_version,source_protocol,event_cluster_id,sample_time_ms,future_rows_excluded,windows_json\n",
    );
    for row in rows {
        push_csv_row(
            &mut output,
            &[
                row.schema_version.clone(),
                row.source_protocol.clone(),
                row.event_cluster_id.clone(),
                row.sample_time_ms.to_string(),
                row.future_rows_excluded.to_string(),
                serde_json::to_string(&row.windows)?,
            ],
        );
    }
    Ok(output.into_bytes())
}

fn render_joined_csv(
    core: &[M0CoreRowV1],
    microstructure: &[M0MicrostructureRowV1],
) -> anyhow::Result<Vec<u8>> {
    let micro_by_event = microstructure
        .iter()
        .map(|row| (row.event_cluster_id.as_str(), row))
        .collect::<BTreeMap<_, _>>();
    let mut output = String::from(
        "schema_version,event_cluster_id,sample_time_ms,target_ms,actual_up,raw_structural_up_probability,microstructure_available,microstructure_source_protocol,microstructure_windows_json\n",
    );
    for row in core {
        let micro = micro_by_event.get(row.event_cluster_id.as_str());
        push_csv_row(
            &mut output,
            &[
                "ten_minute_m0_joined.v1".to_string(),
                row.event_cluster_id.clone(),
                row.sample_time_ms.to_string(),
                row.target_ms.to_string(),
                row.actual_up.to_string(),
                row.raw_structural_up_probability.to_string(),
                micro.is_some().to_string(),
                micro
                    .map(|value| value.source_protocol.clone())
                    .unwrap_or_default(),
                micro
                    .map(|value| serde_json::to_string(&value.windows))
                    .transpose()?
                    .unwrap_or_default(),
            ],
        );
    }
    Ok(output.into_bytes())
}

fn render_rejected_csv(rows: &[M0RejectedRowV1]) -> anyhow::Result<Vec<u8>> {
    let mut rows = rows.to_vec();
    rows.sort_by(|left, right| left.settlement_id.cmp(&right.settlement_id));
    let mut output = String::from("settlement_id,event_cluster_id,reason,detail\n");
    for row in rows {
        let reason = serde_json::to_value(row.reason)?
            .as_str()
            .unwrap_or("unknown")
            .to_string();
        push_csv_row(
            &mut output,
            &[
                row.settlement_id,
                row.event_cluster_id.unwrap_or_default(),
                reason,
                row.detail,
            ],
        );
    }
    Ok(output.into_bytes())
}

fn push_csv_row(output: &mut String, fields: &[String]) {
    output.push_str(
        &fields
            .iter()
            .map(|field| crate::storage::csv::escape_field(field))
            .collect::<Vec<_>>()
            .join(","),
    );
    output.push('\n');
}

fn pretty_json_bytes<T: Serialize>(value: &T) -> anyhow::Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec_pretty(value)?;
    bytes.push(b'\n');
    Ok(bytes)
}

fn write_new_synced(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

fn verify_dataset_directory(path: &Path, manifest: &M0DatasetManifestV1) -> anyhow::Result<()> {
    for (name, expected) in &manifest.files_sha256 {
        let bytes = fs::read(path.join(name))?;
        ensure!(
            sha256_hex(&bytes) == *expected,
            "M0 dataset hash mismatch for {name}"
        );
    }
    ensure!(
        path.join("manifest.json").is_file(),
        "M0 manifest is absent"
    );
    Ok(())
}

fn directories_match(left: &Path, right: &Path) -> anyhow::Result<bool> {
    for name in [
        "core.csv",
        "microstructure.csv",
        "joined.csv",
        "rejected.csv",
        "audit.json",
        "manifest.json",
    ] {
        if fs::read(left.join(name))? != fs::read(right.join(name))? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn valid_dataset_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "-_.".contains(character))
        && value != "."
        && value != ".."
}

fn canonical_core_key(row: &M0CoreRowV1) -> (i64, &str, i64, &str) {
    (
        row.target_ms,
        row.event_cluster_id.as_str(),
        row.sample_time_ms,
        row.sample_id.as_str(),
    )
}

pub fn audit_feature_eligibility(
    observations: &[M0FeatureObservationV1],
    config: &M0DatasetQualityConfigV1,
) -> anyhow::Result<M0FeatureAuditV1> {
    validate_quality_config(config)?;
    ensure!(!observations.is_empty(), "M0 feature audit is empty");
    let mut feature_names = BTreeSet::new();
    for observation in observations {
        ensure!(
            !observation.event_id.trim().is_empty() && observation.timestamp_ms >= 0,
            "invalid M0 feature observation identity"
        );
        feature_names.extend(observation.values.keys().cloned());
    }
    let mut features = BTreeMap::new();
    for feature in feature_names {
        features.insert(
            feature.clone(),
            audit_one_feature(&feature, observations, config),
        );
    }
    Ok(M0FeatureAuditV1 {
        observations: observations.len(),
        features,
    })
}

fn audit_one_feature(
    feature: &str,
    observations: &[M0FeatureObservationV1],
    config: &M0DatasetQualityConfigV1,
) -> M0FeatureQualityV1 {
    let mut finite_values = Vec::new();
    let mut non_finite = 0_usize;
    let mut session_total = BTreeMap::<String, usize>::new();
    let mut session_present = BTreeMap::<String, usize>::new();
    let mut daily_total = BTreeMap::<i64, usize>::new();
    let mut daily_present = BTreeMap::<i64, usize>::new();
    for observation in observations {
        let session = dataset_session(observation.timestamp_ms).to_string();
        let day = observation.timestamp_ms.div_euclid(86_400_000);
        *session_total.entry(session.clone()).or_default() += 1;
        *daily_total.entry(day).or_default() += 1;
        if let Some(value) = observation.values.get(feature).copied().flatten() {
            if value.is_finite() {
                finite_values.push(value);
                *session_present.entry(session).or_default() += 1;
                *daily_present.entry(day).or_default() += 1;
            } else {
                non_finite += 1;
            }
        }
    }
    let present = finite_values.len();
    let total = observations.len();
    let coverage = present as f64 / total as f64;
    let session_coverage = session_total
        .iter()
        .map(|(session, total)| {
            (
                session.clone(),
                session_present.get(session).copied().unwrap_or(0) as f64 / *total as f64,
            )
        })
        .collect::<BTreeMap<_, _>>();
    let daily_coverage = daily_total
        .iter()
        .map(|(day, total)| {
            (
                *day,
                daily_present.get(day).copied().unwrap_or(0) as f64 / *total as f64,
            )
        })
        .collect::<BTreeMap<_, _>>();
    let minimum = finite_values.iter().copied().reduce(f64::min);
    let maximum = finite_values.iter().copied().reduce(f64::max);
    let mut blockers = Vec::new();
    if present == 0 {
        blockers.push(M0FeatureQualityBlockerV1::CompletelyMissing);
    } else {
        if minimum == maximum {
            blockers.push(M0FeatureQualityBlockerV1::Constant);
        }
        if coverage < config.min_overall_coverage {
            blockers.push(M0FeatureQualityBlockerV1::OverallCoverage);
        }
        if session_coverage
            .values()
            .any(|coverage| *coverage < config.min_session_coverage)
        {
            blockers.push(M0FeatureQualityBlockerV1::SessionCoverage);
        }
        if daily_coverage
            .values()
            .any(|coverage| *coverage < config.min_daily_coverage)
        {
            blockers.push(M0FeatureQualityBlockerV1::DailyCoverage);
        }
        if let (Some(low), Some(high)) = (
            daily_coverage.values().copied().reduce(f64::min),
            daily_coverage.values().copied().reduce(f64::max),
        ) && high - low > config.max_daily_coverage_spread
        {
            blockers.push(M0FeatureQualityBlockerV1::DailyCoverageSpread);
        }
    }
    if non_finite > 0 {
        blockers.push(M0FeatureQualityBlockerV1::NonFinite);
    }
    blockers.sort();
    blockers.dedup();
    M0FeatureQualityV1 {
        eligible: blockers.is_empty(),
        total,
        present,
        coverage,
        minimum,
        maximum,
        session_coverage,
        daily_coverage,
        blockers,
    }
}

fn dataset_session(timestamp_ms: i64) -> &'static str {
    match timestamp_ms.div_euclid(3_600_000).rem_euclid(24) {
        0..=7 => "asia",
        8..=15 => "europe",
        _ => "us",
    }
}

fn validate_quality_config(config: &M0DatasetQualityConfigV1) -> anyhow::Result<()> {
    for (name, value) in [
        ("min_overall_coverage", config.min_overall_coverage),
        ("min_session_coverage", config.min_session_coverage),
        ("min_daily_coverage", config.min_daily_coverage),
        (
            "max_daily_coverage_spread",
            config.max_daily_coverage_spread,
        ),
    ] {
        ensure!(
            value.is_finite() && (0.0..=1.0).contains(&value),
            "M0 quality threshold {name} is invalid"
        );
    }
    ensure!(
        config.min_enhanced_events > 0
            && config.min_enhanced_span_hours > 0
            && config.min_enhanced_events_per_session > 0,
        "M0 enhancement quality minimums must be positive"
    );
    Ok(())
}

pub fn aggregate_causal_microstructure(
    core: &M0CoreRowV1,
    source: &M0MicrostructureSourceV1,
) -> anyhow::Result<M0MicrostructureRowV1> {
    validate_microstructure_source(source)?;
    let mut windows = BTreeMap::new();
    for lookback_secs in [5_u32, 15, 30, 60, 120] {
        windows.insert(
            lookback_secs,
            aggregate_causal_window(core.sample_time_ms, lookback_secs, source),
        );
    }
    let future_rows_excluded = source.depth_deltas.len()
        - source
            .depth_deltas
            .partition_point(|row| row.ts_ms <= core.sample_time_ms)
        + source.behavior_windows.len()
        - source
            .behavior_windows
            .partition_point(|row| row.observed_at_ms <= core.sample_time_ms)
        + source.state_samples.len()
        - source
            .state_samples
            .partition_point(|row| row.emitted_at_ms <= core.sample_time_ms);
    Ok(M0MicrostructureRowV1 {
        schema_version: "ten_minute_m0_microstructure.v1".to_string(),
        source_protocol: default_legacy_microstructure_source_protocol(),
        event_cluster_id: core.event_cluster_id.clone(),
        sample_time_ms: core.sample_time_ms,
        windows,
        future_rows_excluded,
    })
}

pub fn aggregate_compact_causal_microstructure(
    core: &M0CoreRowV1,
    source: &[DepthCompactSecondV1],
) -> anyhow::Result<M0MicrostructureRowV1> {
    ensure!(
        source
            .windows(2)
            .all(|rows| rows[0].bucket_start_ms < rows[1].bucket_start_ms),
        "compact microstructure rows are not strictly chronological"
    );
    ensure!(
        source.iter().all(|row| {
            row.schema_version == DEPTH_COMPACT_SCHEMA_V1
                && row.bucket_end_ms == row.bucket_start_ms.saturating_add(1_000)
                && row.last_received_time_ms <= row.bucket_end_ms
        }),
        "compact microstructure source is invalid"
    );
    if let Some(first) = source.first() {
        ensure!(
            source.iter().all(|row| row.symbol == first.symbol),
            "compact microstructure symbols are mixed"
        );
    }
    let windows = [5_u32, 15, 30, 60, 120]
        .into_iter()
        .map(|lookback_secs| {
            (
                lookback_secs,
                aggregate_compact_causal_window(core.sample_time_ms, lookback_secs, source),
            )
        })
        .collect();
    Ok(M0MicrostructureRowV1 {
        schema_version: "ten_minute_m0_microstructure.depth_compact.v1".into(),
        source_protocol: DEPTH_COMPACT_SCHEMA_V1.into(),
        event_cluster_id: core.event_cluster_id.clone(),
        sample_time_ms: core.sample_time_ms,
        windows,
        future_rows_excluded: source.len()
            - source.partition_point(|row| row.bucket_end_ms <= core.sample_time_ms),
    })
}

fn aggregate_compact_causal_window(
    sample_time_ms: i64,
    lookback_secs: u32,
    source: &[DepthCompactSecondV1],
) -> CausalWindowAggregateV1 {
    let lower_ms = sample_time_ms.saturating_sub(i64::from(lookback_secs) * 1_000);
    let mut aggregate = CausalWindowAggregateV1 {
        lookback_secs,
        ..Default::default()
    };
    let start = source.partition_point(|row| row.bucket_end_ms <= lower_ms);
    let end = source.partition_point(|row| row.bucket_end_ms <= sample_time_ms);
    for row in &source[start..end] {
        observe_source_time(&mut aggregate, row.bucket_end_ms);
        aggregate.depth_row_count = aggregate
            .depth_row_count
            .saturating_add(row.input_row_count);
        aggregate.behavior_row_count = aggregate.behavior_row_count.saturating_add(1);
        aggregate.state_row_count = aggregate.state_row_count.saturating_add(1);
        aggregate.bid_add_qty += row.bid_add_qty;
        aggregate.ask_add_qty += row.ask_add_qty;
        aggregate.bid_cancel_qty += row.bid_cancel_qty;
        aggregate.ask_cancel_qty += row.ask_cancel_qty;
        aggregate.bid_execute_qty += row.bid_execute_qty;
        aggregate.ask_execute_qty += row.ask_execute_qty;
        aggregate.bid_pulling_count = aggregate
            .bid_pulling_count
            .saturating_add(row.bid_pulling_count);
        aggregate.ask_pulling_count = aggregate
            .ask_pulling_count
            .saturating_add(row.ask_pulling_count);
        aggregate.bid_refill_count = aggregate
            .bid_refill_count
            .saturating_add(row.bid_refill_count);
        aggregate.ask_refill_count = aggregate
            .ask_refill_count
            .saturating_add(row.ask_refill_count);
        aggregate.execute_count = aggregate
            .execute_count
            .saturating_add(row.rapid_execution_count);
        aggregate.behavior_cancel_qty += row.bid_cancel_qty + row.ask_cancel_qty;
        aggregate.behavior_add_qty += row.bid_add_qty + row.ask_add_qty;
        aggregate.behavior_execute_qty += row.bid_execute_qty + row.ask_execute_qty;
        aggregate.max_churn_score = aggregate.max_churn_score.max(row.max_churn_score);
        aggregate.max_vacuum_score = aggregate.max_vacuum_score.max(row.max_vacuum_score);
        aggregate.bid_add_then_cancel_qty += row.bid_add_then_cancel_qty;
        aggregate.ask_add_then_cancel_qty += row.ask_add_then_cancel_qty;
        aggregate.bid_cancel_then_refill_qty += row.bid_cancel_then_refill_qty;
        aggregate.ask_cancel_then_refill_qty += row.ask_cancel_then_refill_qty;
        aggregate.rapid_execution_count = aggregate
            .rapid_execution_count
            .saturating_add(row.rapid_execution_count);
        aggregate.suspected_spoof_count = aggregate
            .suspected_spoof_count
            .saturating_add(row.suspected_spoof_count);
    }
    aggregate.cancel_execute_ratio = (aggregate.behavior_execute_qty > 0.0)
        .then_some(aggregate.behavior_cancel_qty / aggregate.behavior_execute_qty);
    let total_side_cancel = aggregate.bid_cancel_qty + aggregate.ask_cancel_qty;
    aggregate.side_cancel_asymmetry = (total_side_cancel > 0.0)
        .then_some((aggregate.bid_cancel_qty - aggregate.ask_cancel_qty) / total_side_cancel);
    if let (Some(first), Some(last)) = (aggregate.first_source_ts_ms, aggregate.last_source_ts_ms) {
        aggregate.covered_ms = last.saturating_sub(first);
        aggregate.last_source_age_ms = Some(sample_time_ms.saturating_sub(last));
    }
    aggregate
}

fn default_legacy_microstructure_source_protocol() -> String {
    "depth.v3+depth_behavior_windows.v3+microstructure.v3".into()
}

pub fn core_feature_observations(
    core: &[M0CoreRowV1],
) -> anyhow::Result<Vec<M0FeatureObservationV1>> {
    core.iter()
        .map(|row| {
            let input = build_m0_internal_input(&row.feature_context)?;
            let values = M0InternalFeature::ALL
                .into_iter()
                .map(|feature| {
                    let value = match input.values.get(&feature) {
                        Some(M0FeatureValue::Numeric(value)) => Some(*value),
                        Some(M0FeatureValue::Category(value)) => Some(category_audit_code(value)),
                        None => None,
                    };
                    (feature.name().to_string(), value)
                })
                .collect();
            Ok(M0FeatureObservationV1 {
                event_id: row.event_cluster_id.clone(),
                timestamp_ms: row.sample_time_ms,
                values,
            })
        })
        .collect()
}

fn category_audit_code(value: &str) -> f64 {
    let digest = Sha256::digest(value.as_bytes());
    u64::from_be_bytes([
        0, 0, digest[0], digest[1], digest[2], digest[3], digest[4], digest[5],
    ]) as f64
}

pub fn load_microstructure_source_files(
    depth_delta_path: &Path,
    behavior_path: &Path,
    state_samples_path: &Path,
    lower_ms: i64,
    cutoff_ms: i64,
) -> anyhow::Result<M0MicrostructureSourceV1> {
    ensure!(lower_ms <= cutoff_ms, "invalid microstructure source range");
    let mut source = M0MicrostructureSourceV1::default();
    visit_csv(depth_delta_path, |indexes, fields| {
        let get = |name: &str| {
            indexes
                .get(name)
                .and_then(|index| fields.get(*index))
                .map(String::as_str)
        };
        if get("schema_version") != Some("depth.v3") {
            anyhow::bail!("unsupported depth-delta schema");
        }
        let ts_ms = parse_required::<i64>(get("ts_ms"), "ts_ms")?;
        if (lower_ms..=cutoff_ms).contains(&ts_ms) {
            source.depth_deltas.push(M0DepthDeltaV1 {
                ts_ms,
                side: required_csv(get("side"))?.to_string(),
                add_qty: parse_required(get("add_qty"), "add_qty")?,
                cancel_qty: parse_required(get("cancel_qty_est"), "cancel_qty_est")?,
                execute_qty: parse_required(get("execute_qty_est"), "execute_qty_est")?,
                churn_score: parse_required(get("churn_score"), "churn_score")?,
                vacuum_score: parse_required(get("vacuum_score"), "vacuum_score")?,
                behavior: required_csv(get("behavior"))?.to_string(),
            });
        }
        Ok(())
    })?;
    visit_csv(behavior_path, |indexes, fields| {
        let get = |name: &str| {
            indexes
                .get(name)
                .and_then(|index| fields.get(*index))
                .map(String::as_str)
        };
        let start_ms = parse_required::<i64>(get("window_start_ms"), "window_start_ms")?;
        let window_secs = parse_required::<i64>(get("window_secs"), "window_secs")?;
        let observed_at_ms = start_ms.saturating_add(window_secs.saturating_mul(1_000));
        if (lower_ms..=cutoff_ms).contains(&observed_at_ms) {
            source.behavior_windows.push(M0BehaviorWindowV1 {
                observed_at_ms,
                bid_pulling_count: parse_required(get("bid_pulling_count"), "bid_pulling_count")?,
                ask_pulling_count: parse_required(get("ask_pulling_count"), "ask_pulling_count")?,
                bid_refill_count: parse_required(get("bid_refill_count"), "bid_refill_count")?,
                ask_refill_count: parse_required(get("ask_refill_count"), "ask_refill_count")?,
                execute_count: parse_required(get("execute_count"), "execute_count")?,
                cancel_qty: parse_required(get("cancel_qty_est"), "cancel_qty_est")?,
                add_qty: parse_required(get("add_qty"), "add_qty")?,
                execute_qty: parse_required(get("execute_qty_est"), "execute_qty_est")?,
                max_churn_score: parse_required(get("max_churn_score"), "max_churn_score")?,
                max_vacuum_score: parse_required(get("max_vacuum_score"), "max_vacuum_score")?,
                bid_add_then_cancel_qty: parse_required(
                    get("bid_add_then_cancel_qty"),
                    "bid_add_then_cancel_qty",
                )?,
                ask_add_then_cancel_qty: parse_required(
                    get("ask_add_then_cancel_qty"),
                    "ask_add_then_cancel_qty",
                )?,
                bid_cancel_then_refill_qty: parse_required(
                    get("bid_cancel_then_refill_qty"),
                    "bid_cancel_then_refill_qty",
                )?,
                ask_cancel_then_refill_qty: parse_required(
                    get("ask_cancel_then_refill_qty"),
                    "ask_cancel_then_refill_qty",
                )?,
            });
        }
        Ok(())
    })?;
    let mut seen_state = BTreeSet::new();
    visit_csv(state_samples_path, |indexes, fields| {
        let get = |name: &str| {
            indexes
                .get(name)
                .and_then(|index| fields.get(*index))
                .map(String::as_str)
        };
        if get("schema_version") != Some("microstructure.v3") {
            anyhow::bail!("unsupported microstructure-state schema");
        }
        let emitted_at_ms = parse_required::<i64>(get("emitted_time_ms"), "emitted_time_ms")?;
        let observation_id = required_csv(get("observation_id"))?;
        if (lower_ms..=cutoff_ms).contains(&emitted_at_ms)
            && seen_state.insert(observation_id.to_string())
        {
            source.state_samples.push(M0StateSampleV1 {
                emitted_at_ms,
                rapid_execution: parse_optional_bool(get("rapid_execution"))?,
                suspected_spoof_liquidity: parse_optional_bool(get("suspected_spoof_liquidity"))?,
            });
        }
        Ok(())
    })?;
    source.depth_deltas.sort_by_key(|row| row.ts_ms);
    source
        .behavior_windows
        .sort_by_key(|row| row.observed_at_ms);
    source.state_samples.sort_by_key(|row| row.emitted_at_ms);
    validate_microstructure_source(&source)?;
    Ok(source)
}

fn visit_csv(
    path: &Path,
    mut visitor: impl FnMut(&BTreeMap<&str, usize>, &[String]) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    let file =
        fs::File::open(path).with_context(|| format!("failed to open {}", path.display()))?;
    let mut lines = BufReader::new(file).lines();
    let header = lines.next().transpose()?.context("CSV source is empty")?;
    let columns = crate::storage::csv::parse_line(&header);
    let indexes = columns
        .iter()
        .enumerate()
        .map(|(index, name)| (name.as_str(), index))
        .collect::<BTreeMap<_, _>>();
    for line in lines {
        let fields = crate::storage::csv::parse_line(&line?);
        if fields.iter().all(|field| field.trim().is_empty()) {
            continue;
        }
        visitor(&indexes, &fields)?;
    }
    Ok(())
}

fn parse_required<T: std::str::FromStr>(value: Option<&str>, name: &str) -> anyhow::Result<T>
where
    T::Err: std::error::Error + Send + Sync + 'static,
{
    required_csv(value)?
        .parse()
        .with_context(|| format!("invalid CSV field {name}"))
}

fn parse_optional_bool(value: Option<&str>) -> anyhow::Result<Option<bool>> {
    match value.map(str::trim).filter(|value| !value.is_empty()) {
        None => Ok(None),
        Some("true" | "1") => Ok(Some(true)),
        Some("false" | "0") => Ok(Some(false)),
        Some(value) => anyhow::bail!("invalid optional boolean {value}"),
    }
}

fn aggregate_causal_window(
    sample_time_ms: i64,
    lookback_secs: u32,
    source: &M0MicrostructureSourceV1,
) -> CausalWindowAggregateV1 {
    let lower = sample_time_ms.saturating_sub(i64::from(lookback_secs) * 1_000);
    let mut aggregate = CausalWindowAggregateV1 {
        lookback_secs,
        ..Default::default()
    };
    let depth_start = source.depth_deltas.partition_point(|row| row.ts_ms < lower);
    let depth_end = source
        .depth_deltas
        .partition_point(|row| row.ts_ms <= sample_time_ms);
    for row in &source.depth_deltas[depth_start..depth_end] {
        observe_source_time(&mut aggregate, row.ts_ms);
        aggregate.depth_row_count += 1;
        let bid = row.side.eq_ignore_ascii_case("bid");
        if bid {
            aggregate.bid_add_qty += row.add_qty;
            aggregate.bid_cancel_qty += row.cancel_qty;
            aggregate.bid_execute_qty += row.execute_qty;
        } else {
            aggregate.ask_add_qty += row.add_qty;
            aggregate.ask_cancel_qty += row.cancel_qty;
            aggregate.ask_execute_qty += row.execute_qty;
        }
        aggregate.max_churn_score = aggregate.max_churn_score.max(row.churn_score);
        aggregate.max_vacuum_score = aggregate.max_vacuum_score.max(row.vacuum_score);
    }
    let behavior_start = source
        .behavior_windows
        .partition_point(|row| row.observed_at_ms < lower);
    let behavior_end = source
        .behavior_windows
        .partition_point(|row| row.observed_at_ms <= sample_time_ms);
    for row in &source.behavior_windows[behavior_start..behavior_end] {
        observe_source_time(&mut aggregate, row.observed_at_ms);
        aggregate.behavior_row_count += 1;
        aggregate.bid_pulling_count += row.bid_pulling_count;
        aggregate.ask_pulling_count += row.ask_pulling_count;
        aggregate.bid_refill_count += row.bid_refill_count;
        aggregate.ask_refill_count += row.ask_refill_count;
        aggregate.execute_count += row.execute_count;
        aggregate.behavior_cancel_qty += row.cancel_qty;
        aggregate.behavior_add_qty += row.add_qty;
        aggregate.behavior_execute_qty += row.execute_qty;
        aggregate.max_churn_score = aggregate.max_churn_score.max(row.max_churn_score);
        aggregate.max_vacuum_score = aggregate.max_vacuum_score.max(row.max_vacuum_score);
        aggregate.bid_add_then_cancel_qty += row.bid_add_then_cancel_qty;
        aggregate.ask_add_then_cancel_qty += row.ask_add_then_cancel_qty;
        aggregate.bid_cancel_then_refill_qty += row.bid_cancel_then_refill_qty;
        aggregate.ask_cancel_then_refill_qty += row.ask_cancel_then_refill_qty;
    }
    let state_start = source
        .state_samples
        .partition_point(|row| row.emitted_at_ms < lower);
    let state_end = source
        .state_samples
        .partition_point(|row| row.emitted_at_ms <= sample_time_ms);
    for row in &source.state_samples[state_start..state_end] {
        observe_source_time(&mut aggregate, row.emitted_at_ms);
        aggregate.state_row_count += 1;
        aggregate.rapid_execution_count += u64::from(row.rapid_execution == Some(true));
        aggregate.suspected_spoof_count += u64::from(row.suspected_spoof_liquidity == Some(true));
    }
    aggregate.cancel_execute_ratio = (aggregate.behavior_execute_qty > 0.0)
        .then_some(aggregate.behavior_cancel_qty / aggregate.behavior_execute_qty);
    let total_side_cancel = aggregate.bid_cancel_qty + aggregate.ask_cancel_qty;
    aggregate.side_cancel_asymmetry = (total_side_cancel > 0.0)
        .then_some((aggregate.bid_cancel_qty - aggregate.ask_cancel_qty) / total_side_cancel);
    if let (Some(first), Some(last)) = (aggregate.first_source_ts_ms, aggregate.last_source_ts_ms) {
        aggregate.covered_ms = last.saturating_sub(first);
        aggregate.last_source_age_ms = Some(sample_time_ms.saturating_sub(last));
    }
    aggregate
}

fn observe_source_time(aggregate: &mut CausalWindowAggregateV1, timestamp: i64) {
    aggregate.first_source_ts_ms = Some(
        aggregate
            .first_source_ts_ms
            .map_or(timestamp, |value| value.min(timestamp)),
    );
    aggregate.last_source_ts_ms = Some(
        aggregate
            .last_source_ts_ms
            .map_or(timestamp, |value| value.max(timestamp)),
    );
}

fn validate_microstructure_source(source: &M0MicrostructureSourceV1) -> anyhow::Result<()> {
    for row in &source.depth_deltas {
        ensure!(row.ts_ms >= 0, "depth timestamp is negative");
        ensure!(
            row.side.eq_ignore_ascii_case("bid") || row.side.eq_ignore_ascii_case("ask"),
            "depth side is unsupported"
        );
        for value in [
            row.add_qty,
            row.cancel_qty,
            row.execute_qty,
            row.churn_score,
            row.vacuum_score,
        ] {
            ensure!(value.is_finite() && value >= 0.0, "invalid depth value");
        }
    }
    for row in &source.behavior_windows {
        ensure!(row.observed_at_ms >= 0, "behavior timestamp is negative");
        for value in [
            row.cancel_qty,
            row.add_qty,
            row.execute_qty,
            row.max_churn_score,
            row.max_vacuum_score,
            row.bid_add_then_cancel_qty,
            row.ask_add_then_cancel_qty,
            row.bid_cancel_then_refill_qty,
            row.ask_cancel_then_refill_qty,
        ] {
            ensure!(value.is_finite() && value >= 0.0, "invalid behavior value");
        }
    }
    ensure!(
        source
            .state_samples
            .iter()
            .all(|row| row.emitted_at_ms >= 0),
        "state-sample timestamp is negative"
    );
    Ok(())
}

pub struct M0SqliteSnapshotReader {
    connection: Connection,
    cutoff_ms: i64,
    high_water: M0SqliteHighWaterV1,
    config: M0CoreAdmissionConfigV1,
    finished: bool,
}

impl M0SqliteSnapshotReader {
    pub fn open(
        path: &Path,
        cutoff_ms: i64,
        config: M0CoreAdmissionConfigV1,
    ) -> anyhow::Result<Self> {
        ensure!(cutoff_ms >= 0, "M0 SQLite cutoff must be non-negative");
        config.validate()?;
        let connection = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .with_context(|| format!("failed to open M0 settlement SQLite {}", path.display()))?;
        connection.busy_timeout(Duration::from_secs(30))?;
        validate_sqlite_schema(&connection)?;
        connection.execute_batch("BEGIN DEFERRED TRANSACTION")?;
        let high_water = M0SqliteHighWaterV1 {
            task_rowid: high_water_before(&connection, "settlement_tasks", cutoff_ms)?,
            evidence_rowid: high_water(&connection, "settlement_evidence")?,
            result_rowid: high_water_before(&connection, "settlement_results", cutoff_ms)?,
        };
        Ok(Self {
            connection,
            cutoff_ms,
            high_water,
            config,
            finished: false,
        })
    }

    pub fn load(&mut self) -> anyhow::Result<M0CoreSqliteSnapshotV1> {
        ensure!(
            !self.finished,
            "M0 SQLite snapshot reader is already closed"
        );
        let result = self.load_inner();
        self.finished = true;
        let rollback = self.connection.execute_batch("ROLLBACK");
        match (result, rollback) {
            (Ok(snapshot), Ok(())) => Ok(snapshot),
            (Err(error), _) => Err(error),
            (Ok(_), Err(error)) => Err(error).context("failed to close M0 SQLite snapshot"),
        }
    }

    fn load_inner(&self) -> anyhow::Result<M0CoreSqliteSnapshotV1> {
        let mut statement = self.connection.prepare(
            "SELECT
                t.settlement_id, t.state, t.adapter_version, t.payload_version,
                t.target_ts_ms, t.price_protocol, t.payload_json,
                e.source, e.target_ts_ms, e.actual_ts_ms, e.price, e.lag_ms, e.timely,
                r.result_version
             FROM settlement_tasks t
             LEFT JOIN settlement_evidence e
               ON e.settlement_id = t.settlement_id AND e.rowid <= ?2
             LEFT JOIN settlement_results r
               ON r.settlement_id = t.settlement_id
              AND r.rowid <= ?3 AND r.created_at_ms <= ?4
             WHERE t.rowid <= ?1
               AND t.created_at_ms <= ?4
               AND t.settlement_id GLOB 'ten_minute_pricing:*'",
        )?;
        let rows = statement.query_map(
            params![
                self.high_water.task_rowid,
                self.high_water.evidence_rowid,
                self.high_water.result_rowid,
                self.cutoff_ms
            ],
            |row| {
                Ok(SqliteM0JoinedRow {
                    settlement_id: row.get(0)?,
                    state: row.get(1)?,
                    adapter_version: row.get(2)?,
                    payload_version: row.get(3)?,
                    target_ts_ms: row.get(4)?,
                    price_protocol: row.get(5)?,
                    payload_json: row.get(6)?,
                    evidence: row
                        .get::<_, Option<String>>(7)?
                        .map(|source| -> rusqlite::Result<M0CoreEvidenceV1> {
                            Ok(M0CoreEvidenceV1 {
                                source,
                                target_ts_ms: required_joined(row.get(8)?)?,
                                actual_ts_ms: required_joined(row.get(9)?)?,
                                price: required_joined(row.get(10)?)?,
                                lag_ms: required_joined(row.get(11)?)?,
                                timely: required_joined::<i64>(row.get(12)?)? != 0,
                            })
                        })
                        .transpose()?,
                    result: row
                        .get::<_, Option<String>>(13)?
                        .map(|result_version| M0CoreResultIdentityV1 { result_version }),
                })
            },
        )?;

        let mut admitted = Vec::new();
        let mut rejected = Vec::new();
        for row in rows {
            let row = row?;
            let task = match row.decode_task() {
                Ok(task) => task,
                Err(error) => {
                    rejected.push(M0RejectedRowV1 {
                        settlement_id: row.settlement_id,
                        event_cluster_id: None,
                        reason: M0RejectionReasonV1::ContextMismatch,
                        detail: format!("invalid ten-minute payload: {error:#}"),
                    });
                    continue;
                }
            };
            match admit_m0_core_row(task, row.evidence, row.result, &self.config) {
                Ok(core) => admitted.push(core),
                Err(rejection) => rejected.push(rejection),
            }
        }
        admitted.sort_by(|left, right| {
            left.target_ms
                .cmp(&right.target_ms)
                .then_with(|| left.event_cluster_id.cmp(&right.event_cluster_id))
                .then_with(|| left.sample_time_ms.cmp(&right.sample_time_ms))
                .then_with(|| left.sample_id.cmp(&right.sample_id))
        });
        let mut seen_events = BTreeSet::new();
        admitted.retain(|row| {
            if seen_events.insert(row.event_cluster_id.clone()) {
                true
            } else {
                rejected.push(M0RejectedRowV1 {
                    settlement_id: row.settlement_id.clone(),
                    event_cluster_id: Some(row.event_cluster_id.clone()),
                    reason: M0RejectionReasonV1::DuplicateEvent,
                    detail: "duplicate eligible M0 event".to_string(),
                });
                false
            }
        });
        rejected.sort_by(|left, right| {
            left.settlement_id
                .cmp(&right.settlement_id)
                .then_with(|| left.reason.cmp(&right.reason))
        });

        Ok(M0CoreSqliteSnapshotV1 {
            cutoff_ms: self.cutoff_ms,
            high_water: self.high_water,
            accepted: admitted,
            rejected,
        })
    }
}

impl Drop for M0SqliteSnapshotReader {
    fn drop(&mut self) {
        if !self.finished {
            let _ = self.connection.execute_batch("ROLLBACK");
        }
    }
}

pub fn load_core_sqlite_snapshot(
    path: &Path,
    cutoff_ms: i64,
    config: &M0CoreAdmissionConfigV1,
) -> anyhow::Result<M0CoreSqliteSnapshotV1> {
    M0SqliteSnapshotReader::open(path, cutoff_ms, config.clone())?.load()
}

pub fn reconcile_m0_core_with_markouts(
    core: &[M0CoreRowV1],
    markouts_path: &Path,
    csv_source_cutoff_ms: i64,
    config: &M0CoreAdmissionConfigV1,
) -> anyhow::Result<M0ReconciliationV1> {
    ensure!(
        csv_source_cutoff_ms >= 0,
        "M0 CSV source cutoff must be non-negative"
    );
    config.validate()?;
    let csv_rows = load_reconciliation_markouts(markouts_path, csv_source_cutoff_ms, config)?;
    let mut core_by_id = BTreeMap::new();
    for row in core {
        ensure!(
            core_by_id.insert(row.settlement_id.clone(), row).is_none(),
            "duplicate M0 core settlement id {}",
            row.settlement_id
        );
    }

    let mut report = M0ReconciliationV1::default();
    for (settlement_id, row) in &core_by_id {
        let Some(csv) = csv_rows.get(settlement_id) else {
            if row.evidence_ts_ms > csv_source_cutoff_ms {
                report.pending += 1;
            } else {
                report.sqlite_only += 1;
                report.conflicts.push(M0ReconciliationConflictV1 {
                    settlement_id: settlement_id.clone(),
                    fields: vec!["missing_csv".to_string()],
                });
            }
            continue;
        };
        let fields = reconciliation_differences(row, csv);
        if fields.is_empty() {
            report.matched += 1;
        } else {
            report.conflicts.push(M0ReconciliationConflictV1 {
                settlement_id: settlement_id.clone(),
                fields,
            });
        }
    }
    for settlement_id in csv_rows.keys() {
        if !core_by_id.contains_key(settlement_id) {
            report.csv_only += 1;
            report.conflicts.push(M0ReconciliationConflictV1 {
                settlement_id: settlement_id.clone(),
                fields: vec!["missing_sqlite".to_string()],
            });
        }
    }
    report
        .conflicts
        .sort_by(|left, right| left.settlement_id.cmp(&right.settlement_id));
    Ok(report)
}

#[derive(Debug, Clone)]
struct ReconciliationMarkoutV1 {
    settlement_id: String,
    sample_id: String,
    event_cluster_id: String,
    sample_time_ms: i64,
    target_ms: i64,
    evidence_ts_ms: i64,
    source: String,
    lag_ms: i64,
    strike_price: f64,
    settlement_price: f64,
    actual_up: f64,
    flat: bool,
    raw_structural_up_probability: f64,
    feature_version: String,
    protocol_hash: String,
}

fn load_reconciliation_markouts(
    path: &Path,
    cutoff_ms: i64,
    config: &M0CoreAdmissionConfigV1,
) -> anyhow::Result<BTreeMap<String, ReconciliationMarkoutV1>> {
    let file = fs::File::open(path)
        .with_context(|| format!("failed to open M0 markout CSV {}", path.display()))?;
    let mut lines = BufReader::new(file).lines();
    let header = lines
        .next()
        .transpose()?
        .context("M0 markout CSV is empty")?;
    let columns = crate::storage::csv::parse_line(&header);
    let indexes = columns
        .iter()
        .enumerate()
        .map(|(index, name)| (name.as_str(), index))
        .collect::<BTreeMap<_, _>>();
    let required = [
        "schema_version",
        "feature_version",
        "protocol_hash",
        "settlement_id",
        "sample_id",
        "event_cluster_id",
        "sample_time",
        "target_markout_time",
        "actual_markout_time",
        "settlement_price_source",
        "lag_ms",
        "timely",
        "strike_price",
        "settlement_price",
        "outcome",
        "raw_structural_up_probability",
        "context_json",
    ];
    ensure!(
        required.iter().all(|name| indexes.contains_key(name)),
        "M0 markout CSV is missing reconciliation columns"
    );

    let mut rows = BTreeMap::new();
    for line in lines {
        let fields = crate::storage::csv::parse_line(&line?);
        if fields.iter().all(|field| field.trim().is_empty()) {
            continue;
        }
        let get = |name: &str| {
            indexes
                .get(name)
                .and_then(|index| fields.get(*index))
                .map(String::as_str)
        };
        if get("schema_version") != Some("ten_minute_pricing_markout.v4")
            || get("feature_version") != Some(config.expected_feature_version.as_str())
            || get("protocol_hash") != Some(config.expected_protocol_hash.as_str())
            || get("settlement_price_source") != Some("AggTradeLast")
            || get("timely") != Some("true")
        {
            continue;
        }
        let sample_time_ms = parse_dataset_timestamp(required_csv(get("sample_time"))?)?;
        let target_ms = parse_dataset_timestamp(required_csv(get("target_markout_time"))?)?;
        let evidence_ts_ms = parse_dataset_timestamp(required_csv(get("actual_markout_time"))?)?;
        if evidence_ts_ms > cutoff_ms {
            continue;
        }
        let context: TenMinutePricingContextV1 =
            serde_json::from_str(required_csv(get("context_json"))?)?;
        let elapsed_ms = sample_time_ms.saturating_sub(context.base.window_start_ms);
        if !(0..ONE_MINUTE_MS).contains(&elapsed_ms)
            || elapsed_ms > config.sample_capture_max_delay_ms
        {
            continue;
        }
        let outcome = required_csv(get("outcome"))?;
        let (actual_up, flat) = match outcome {
            "WIN" => (1.0, false),
            "LOSS" => (0.0, false),
            "FLAT" => (0.0, true),
            _ => continue,
        };
        let external_id = required_csv(get("settlement_id"))?;
        let settlement_id = if external_id.starts_with("ten_minute_pricing:") {
            external_id.to_string()
        } else {
            format!("ten_minute_pricing:{external_id}")
        };
        let row = ReconciliationMarkoutV1 {
            settlement_id: settlement_id.clone(),
            sample_id: required_csv(get("sample_id"))?.to_string(),
            event_cluster_id: required_csv(get("event_cluster_id"))?.to_string(),
            sample_time_ms,
            target_ms,
            evidence_ts_ms,
            source: required_csv(get("settlement_price_source"))?.to_string(),
            lag_ms: required_csv(get("lag_ms"))?.parse()?,
            strike_price: required_csv(get("strike_price"))?.parse()?,
            settlement_price: required_csv(get("settlement_price"))?.parse()?,
            actual_up,
            flat,
            raw_structural_up_probability: required_csv(get("raw_structural_up_probability"))?
                .parse()?,
            feature_version: required_csv(get("feature_version"))?.to_string(),
            protocol_hash: required_csv(get("protocol_hash"))?.to_string(),
        };
        ensure!(
            rows.insert(settlement_id.clone(), row).is_none(),
            "duplicate M0 markout settlement id {settlement_id}"
        );
    }
    Ok(rows)
}

fn reconciliation_differences(core: &M0CoreRowV1, csv: &ReconciliationMarkoutV1) -> Vec<String> {
    let mut fields = Vec::new();
    compare_field(
        &mut fields,
        "settlement_id",
        core.settlement_id == csv.settlement_id,
    );
    compare_field(&mut fields, "sample_id", core.sample_id == csv.sample_id);
    compare_field(
        &mut fields,
        "event_cluster_id",
        core.event_cluster_id == csv.event_cluster_id,
    );
    compare_field(
        &mut fields,
        "sample_time_ms",
        core.sample_time_ms == csv.sample_time_ms,
    );
    compare_field(&mut fields, "target_ms", core.target_ms == csv.target_ms);
    compare_field(
        &mut fields,
        "evidence_ts_ms",
        core.evidence_ts_ms == csv.evidence_ts_ms,
    );
    compare_field(
        &mut fields,
        "settlement_source",
        core.settlement_source == csv.source,
    );
    compare_field(
        &mut fields,
        "settlement_lag_ms",
        core.settlement_lag_ms == csv.lag_ms,
    );
    compare_field(
        &mut fields,
        "strike_price",
        same_contract_price(core.strike_price, csv.strike_price),
    );
    compare_field(
        &mut fields,
        "settlement_price",
        same_contract_price(core.settlement_price, csv.settlement_price),
    );
    compare_field(&mut fields, "actual_up", core.actual_up == csv.actual_up);
    compare_field(&mut fields, "flat", core.flat == csv.flat);
    compare_field(
        &mut fields,
        "raw_structural_up_probability",
        (core.raw_structural_up_probability - csv.raw_structural_up_probability).abs() <= 1e-8,
    );
    compare_field(
        &mut fields,
        "feature_version",
        core.feature_version == csv.feature_version,
    );
    compare_field(
        &mut fields,
        "protocol_hash",
        core.protocol_hash == csv.protocol_hash,
    );
    fields
}

fn compare_field(fields: &mut Vec<String>, name: &str, matches: bool) {
    if !matches {
        fields.push(name.to_string());
    }
}

fn required_csv(value: Option<&str>) -> anyhow::Result<&str> {
    value
        .filter(|value| !value.trim().is_empty())
        .context("M0 reconciliation CSV field is missing")
}

fn parse_dataset_timestamp(value: &str) -> anyhow::Result<i64> {
    value.parse::<i64>().or_else(|_| {
        chrono::DateTime::parse_from_rfc3339(value)
            .map(|timestamp| timestamp.timestamp_millis())
            .map_err(|error| anyhow::anyhow!(error))
    })
}

#[derive(Debug)]
struct SqliteM0JoinedRow {
    settlement_id: String,
    state: String,
    adapter_version: String,
    payload_version: String,
    target_ts_ms: i64,
    price_protocol: String,
    payload_json: String,
    evidence: Option<M0CoreEvidenceV1>,
    result: Option<M0CoreResultIdentityV1>,
}

impl SqliteM0JoinedRow {
    fn decode_task(&self) -> anyhow::Result<M0CoreTaskV1> {
        let payload: SqliteTenMinutePayloadV1 = serde_json::from_str(&self.payload_json)?;
        Ok(M0CoreTaskV1 {
            settlement_id: self.settlement_id.clone(),
            state: self.state.clone(),
            adapter_version: self.adapter_version.clone(),
            payload_version: self.payload_version.clone(),
            target_ts_ms: self.target_ts_ms,
            price_protocol: self.price_protocol.clone(),
            payload: M0CorePayloadV1 {
                feature_version: payload.feature_version,
                protocol_hash: payload.protocol_hash,
                sample_id: payload.sample_id,
                event_cluster_id: payload.event_cluster_id,
                sample_time_ms: payload.sample_time_ms,
                target_settlement_ms: payload.target_settlement_ms,
                entry_price: payload.entry_price,
                strike_price: payload.strike_price,
                raw_structural_up_probability: payload
                    .estimate
                    .raw_structural_up_probability
                    .unwrap_or(f64::NAN),
                context: payload.context,
            },
        })
    }
}

#[derive(Debug, Deserialize)]
struct SqliteTenMinutePayloadV1 {
    #[serde(default)]
    feature_version: String,
    #[serde(default)]
    protocol_hash: String,
    sample_id: String,
    event_cluster_id: String,
    sample_time_ms: i64,
    target_settlement_ms: i64,
    entry_price: f64,
    strike_price: f64,
    context: TenMinutePricingContextV1,
    estimate: SqliteTenMinuteEstimateV1,
}

#[derive(Debug, Deserialize)]
struct SqliteTenMinuteEstimateV1 {
    raw_structural_up_probability: Option<f64>,
}

fn validate_sqlite_schema(connection: &Connection) -> anyhow::Result<()> {
    for table in [
        "settlement_tasks",
        "settlement_evidence",
        "settlement_results",
    ] {
        let present = connection
            .query_row(
                "SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1",
                [table],
                |_| Ok(()),
            )
            .optional()?;
        ensure!(present.is_some(), "M0 SQLite is missing table {table}");
    }
    Ok(())
}

fn high_water(connection: &Connection, table: &str) -> anyhow::Result<i64> {
    let sql = format!("SELECT COALESCE(MAX(rowid), 0) FROM {table}");
    connection
        .query_row(&sql, [], |row| row.get(0))
        .map_err(Into::into)
}

fn high_water_before(connection: &Connection, table: &str, cutoff_ms: i64) -> anyhow::Result<i64> {
    let sql = format!("SELECT COALESCE(MAX(rowid), 0) FROM {table} WHERE created_at_ms <= ?1");
    connection
        .query_row(&sql, [cutoff_ms], |row| row.get(0))
        .map_err(Into::into)
}

fn required_joined<T>(value: Option<T>) -> rusqlite::Result<T> {
    value.ok_or_else(|| {
        rusqlite::Error::InvalidColumnType(
            0,
            "joined settlement field".to_string(),
            rusqlite::types::Type::Null,
        )
    })
}

pub fn admit_m0_core_row(
    task: M0CoreTaskV1,
    evidence: Option<M0CoreEvidenceV1>,
    result: Option<M0CoreResultIdentityV1>,
    config: &M0CoreAdmissionConfigV1,
) -> Result<M0CoreRowV1, M0RejectedRowV1> {
    if let Err(error) = config.validate() {
        return Err(reject(
            &task,
            M0RejectionReasonV1::ProtocolMismatch,
            error.to_string(),
        ));
    }
    if task.adapter_version != config.expected_adapter_version
        || task.payload_version != config.expected_payload_version
        || task.price_protocol != config.expected_price_protocol
        || task.payload.feature_version != config.expected_feature_version
        || task.payload.protocol_hash != config.expected_protocol_hash
    {
        return Err(reject(
            &task,
            M0RejectionReasonV1::ProtocolMismatch,
            "M0 task protocol identity does not match the declared dataset protocol",
        ));
    }
    if task.state != "acknowledged" {
        return Err(reject(
            &task,
            M0RejectionReasonV1::Unsettled,
            "M0 settlement task is not acknowledged",
        ));
    }
    let Some(result) = result else {
        return Err(reject(
            &task,
            M0RejectionReasonV1::Unsettled,
            "M0 settlement result is absent",
        ));
    };
    if result.result_version != config.expected_result_version {
        return Err(reject(
            &task,
            M0RejectionReasonV1::ResultMismatch,
            "M0 settlement result version is incompatible",
        ));
    }

    let payload = &task.payload;
    let context = &payload.context;
    let window_start_ms = context.base.window_start_ms;
    let elapsed_ms = payload.sample_time_ms.saturating_sub(window_start_ms);
    if !(0..ONE_MINUTE_MS).contains(&elapsed_ms) {
        return Err(reject(
            &task,
            M0RejectionReasonV1::NonM0,
            "sample is outside the first minute",
        ));
    }
    if elapsed_ms > config.sample_capture_max_delay_ms {
        return Err(reject(
            &task,
            M0RejectionReasonV1::CaptureDelay,
            "M0 sample exceeds the capture-delay limit",
        ));
    }
    if task.target_ts_ms != payload.target_settlement_ms
        || payload.target_settlement_ms != window_start_ms.saturating_add(TEN_MINUTE_MS)
        || context.base.target_settlement_ms != payload.target_settlement_ms
    {
        return Err(reject(
            &task,
            M0RejectionReasonV1::TargetMismatch,
            "M0 task, payload, and context target clocks disagree",
        ));
    }
    if context.schema_version != "ten_minute_pricing_context.v1"
        || context.generated_at_ms != payload.sample_time_ms
        || context.base.generated_at_ms != payload.sample_time_ms
        || context.order_book.generated_at_ms != payload.sample_time_ms
    {
        return Err(reject(
            &task,
            M0RejectionReasonV1::ContextMismatch,
            "M0 context is not aligned to the sample clock",
        ));
    }
    if context.base.strike_price != Some(payload.strike_price)
        || !finite_positive(payload.entry_price)
        || !finite_positive(payload.strike_price)
        || !payload.raw_structural_up_probability.is_finite()
        || !(0.0..=1.0).contains(&payload.raw_structural_up_probability)
    {
        return Err(reject(
            &task,
            M0RejectionReasonV1::ContractConflict,
            "M0 contract or probability fields are invalid",
        ));
    }

    let Some(evidence) = evidence else {
        return Err(reject(
            &task,
            M0RejectionReasonV1::Unsettled,
            "M0 settlement evidence is absent",
        ));
    };
    if !evidence.timely || evidence.lag_ms < 0 || evidence.lag_ms > config.max_settlement_lag_ms {
        return Err(reject(
            &task,
            M0RejectionReasonV1::LateSettlement,
            "M0 settlement evidence exceeds the lag limit",
        ));
    }
    if evidence.source != "AggTradeLast"
        || evidence.target_ts_ms != payload.target_settlement_ms
        || evidence.actual_ts_ms.saturating_sub(evidence.target_ts_ms) != evidence.lag_ms
        || !finite_positive(evidence.price)
    {
        return Err(reject(
            &task,
            M0RejectionReasonV1::EvidenceMismatch,
            "M0 evidence source, clock, or price is inconsistent",
        ));
    }

    let flat = same_contract_price(evidence.price, payload.strike_price);
    let actual_up = if flat || evidence.price < payload.strike_price {
        0.0
    } else {
        1.0
    };
    let mut feature_context = payload.context.clone();
    feature_context.base.mfe_bps = None;
    feature_context.base.mae_bps = None;
    feature_context.base.strike_cross_count = 0;

    Ok(M0CoreRowV1 {
        schema_version: "ten_minute_m0_core.v1".to_string(),
        settlement_id: task.settlement_id,
        event_cluster_id: payload.event_cluster_id.clone(),
        sample_id: payload.sample_id.clone(),
        window_start_ms,
        sample_time_ms: payload.sample_time_ms,
        target_ms: payload.target_settlement_ms,
        evidence_ts_ms: evidence.actual_ts_ms,
        settlement_lag_ms: evidence.lag_ms,
        settlement_source: evidence.source,
        entry_price: payload.entry_price,
        strike_price: payload.strike_price,
        settlement_price: evidence.price,
        actual_up,
        flat,
        raw_structural_up_probability: payload.raw_structural_up_probability,
        feature_version: payload.feature_version.clone(),
        protocol_hash: payload.protocol_hash.clone(),
        feature_context,
    })
}

fn reject(
    task: &M0CoreTaskV1,
    reason: M0RejectionReasonV1,
    detail: impl Into<String>,
) -> M0RejectedRowV1 {
    M0RejectedRowV1 {
        settlement_id: task.settlement_id.clone(),
        event_cluster_id: Some(task.payload.event_cluster_id.clone()),
        reason,
        detail: detail.into(),
    }
}

fn finite_positive(value: f64) -> bool {
    value.is_finite() && value > 0.0
}

fn same_contract_price(left: f64, right: f64) -> bool {
    let tolerance = left.abs().max(right.abs()).max(1.0) * 1e-10;
    (left - right).abs() <= tolerance
}
