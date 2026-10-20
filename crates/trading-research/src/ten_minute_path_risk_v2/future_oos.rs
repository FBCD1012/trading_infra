pub(super) mod persistence;
mod report;

use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::{ensure, Context};
use serde::{Deserialize, Serialize};
use trading_infra::storage::{
    atomic_file::{self, Durability, WritePolicy},
    atomic_json,
    managed_csv::{CsvHeaderPolicy, IdempotentCsvLedger},
};

use crate::{
    oos_kernel::{canonical_serialized_bytes, sha256_prefixed},
    oos_lifecycle::OosRuntimeLayout,
};

use super::{PathRiskV2LivePredictionV1, V2VolatilityHeadOutput, VolatilityRegimeV1};

pub const PATH_RISK_V2_FUTURE_IDENTITY_FILE: &str = "path_risk_v2_future_oos_identity_v1.json";
pub const PATH_RISK_V2_FUTURE_STATE_FILE: &str = "path_risk_v2_future_oos_state_v1.json";
pub const PATH_RISK_V2_FUTURE_REPORT_FILE: &str = "path_risk_v2_future_oos_report_v1.json";
pub const PATH_RISK_V2_FUTURE_EVENTS_FILE: &str = "path_risk_v2_future_oos_events_v1.csv";
const PATH_RISK_V2_FUTURE_LOCK_FILE: &str = "path_risk_v2_future_oos_state_v1.lock";
const FROZEN_MODEL_FILE: &str = "frozen/path_risk_v2_volatility_head_v1.json";
const FROZEN_COVERAGE_FILE: &str = "frozen/coverage_report_v1.json";
const FROZEN_SOURCE_FILE: &str = "frozen/source_manifest_v2.json";
const EVENTS_HEADER: &str = "record_id,predicted_at_ms,phase,window_start_ms,observation_time_ms,target_settlement_ms,regime,prediction_json,actionable";
const MAX_LIVE_PREDICTION_LAG_MS: i64 = 30_000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathRiskV2FutureOosIdentityV1 {
    pub schema_version: String,
    pub feature_tape: PathBuf,
    pub settlement_tape: PathBuf,
    pub oos_start_ms: i64,
    pub frozen_model_sha256: String,
    pub frozen_coverage_sha256: String,
    pub frozen_source_sha256: String,
    pub identity_sha256: String,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathRiskV2FutureSettlementV1 {
    pub settlement_time_ms: i64,
    pub settlement_lag_ms: i64,
    pub max_up_bps: f64,
    pub max_down_bps: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathRiskV2FutureOosEventV1 {
    pub record_id: String,
    pub predicted_at_ms: i64,
    pub prediction: PathRiskV2LivePredictionV1,
    pub settlement: Option<PathRiskV2FutureSettlementV1>,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathRiskV2FutureOosStateV1 {
    pub schema_version: String,
    pub identity_sha256: String,
    pub updated_at_ms: i64,
    pub events: Vec<PathRiskV2FutureOosEventV1>,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathRiskV2FutureMetricV1 {
    pub phase: super::PathRiskV2Phase,
    pub side: super::PathSideV1,
    pub quantile: f64,
    pub calibrated: bool,
    pub regime: Option<VolatilityRegimeV1>,
    pub sample_count: usize,
    pub empirical_coverage: f64,
    pub coverage_error: f64,
    pub pinball_loss: f64,
    pub mean_prediction: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathRiskV2FutureOosReportV1 {
    pub schema_version: String,
    pub identity_sha256: String,
    pub prediction_rows: usize,
    pub complete_rows: usize,
    pub complete_windows: usize,
    pub metrics: Vec<PathRiskV2FutureMetricV1>,
    pub calibrated_pinball_improvement_vs_historical_baseline: Option<f64>,
    pub blockers: Vec<String>,
    pub release_ready: bool,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathRiskV2FutureOosUpdateV1 {
    pub state: PathRiskV2FutureOosStateV1,
    pub report: PathRiskV2FutureOosReportV1,
    pub added_predictions: usize,
    pub added_settlements: usize,
}

fn layout(output_dir: &Path) -> OosRuntimeLayout {
    OosRuntimeLayout::new(
        output_dir,
        PATH_RISK_V2_FUTURE_STATE_FILE,
        PATH_RISK_V2_FUTURE_REPORT_FILE,
    )
}

pub fn initialize_path_risk_v2_future_oos_at(
    candidate_dir: &Path,
    feature_tape: &Path,
    settlement_tape: &Path,
    output_dir: &Path,
    now_ms: i64,
) -> anyhow::Result<PathRiskV2FutureOosIdentityV1> {
    ensure!(now_ms >= 0, "Path Risk V2 Future OOS start is invalid");
    let model_source = candidate_dir.join("path_risk_v2_volatility_head_v1.json");
    let coverage_source = candidate_dir.join("coverage_report_v1.json");
    let source_manifest = candidate_dir.join("source_manifest_v2.json");
    let model_bytes = fs::read(&model_source)
        .with_context(|| format!("failed to read {}", model_source.display()))?;
    let coverage_bytes = fs::read(&coverage_source)
        .with_context(|| format!("failed to read {}", coverage_source.display()))?;
    let source_bytes = fs::read(&source_manifest)
        .with_context(|| format!("failed to read {}", source_manifest.display()))?;
    let artifact: V2VolatilityHeadOutput =
        serde_json::from_slice(&model_bytes).context("invalid Path Risk V2 candidate model")?;
    let coverage: super::V2CoverageTrainingReportV1 = serde_json::from_slice(&coverage_bytes)
        .context("invalid Path Risk V2 candidate coverage report")?;
    validate_candidate(&artifact, &coverage)?;
    ensure!(
        feature_tape.is_file(),
        "Path Risk V2 feature tape is missing"
    );
    ensure!(
        settlement_tape.is_file(),
        "Path Risk V2 settlement tape is missing"
    );

    let mut identity = PathRiskV2FutureOosIdentityV1 {
        schema_version: "ten_minute_path_risk_v2_future_oos_identity.v1".to_string(),
        feature_tape: feature_tape.to_path_buf(),
        settlement_tape: settlement_tape.to_path_buf(),
        oos_start_ms: now_ms,
        frozen_model_sha256: sha256_prefixed(&model_bytes),
        frozen_coverage_sha256: sha256_prefixed(&coverage_bytes),
        frozen_source_sha256: sha256_prefixed(&source_bytes),
        identity_sha256: String::new(),
        actionable: false,
    };
    identity.identity_sha256 = identity_hash(&identity)?;

    let parent = output_dir.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    ensure!(
        !output_dir.exists(),
        "Path Risk V2 Future OOS output already exists"
    );
    let name = output_dir
        .file_name()
        .and_then(|name| name.to_str())
        .context("Path Risk V2 Future OOS output name is invalid")?;
    let staging = parent.join(format!(".{name}.staging-{}", std::process::id()));
    ensure!(!staging.exists(), "Path Risk V2 Future OOS staging exists");
    fs::create_dir_all(staging.join("frozen"))?;
    let initialize = (|| -> anyhow::Result<()> {
        for (relative, bytes) in [
            (FROZEN_MODEL_FILE, model_bytes.as_slice()),
            (FROZEN_COVERAGE_FILE, coverage_bytes.as_slice()),
            (FROZEN_SOURCE_FILE, source_bytes.as_slice()),
        ] {
            atomic_file::write_bytes(
                &staging.join(relative),
                bytes,
                WritePolicy::RejectExisting,
                Durability::FileSync,
            )?;
        }
        atomic_json::write_pretty_durable(
            &staging.join(PATH_RISK_V2_FUTURE_IDENTITY_FILE),
            &identity,
        )?;
        let state = PathRiskV2FutureOosStateV1 {
            schema_version: "ten_minute_path_risk_v2_future_oos_state.v1".to_string(),
            identity_sha256: identity.identity_sha256.clone(),
            updated_at_ms: now_ms,
            events: Vec::new(),
            actionable: false,
        };
        let report = report::build_report(&state, &artifact.coverage_report)?;
        let staging_layout = layout(&staging);
        staging_layout.initialize_csv_set(&[(PATH_RISK_V2_FUTURE_EVENTS_FILE, EVENTS_HEADER)])?;
        staging_layout.persist_json_pair((&state, "state"), (&report, "report"))?;
        fs::rename(&staging, output_dir)?;
        Ok(())
    })();
    if initialize.is_err() {
        let _ = fs::remove_dir_all(&staging);
    }
    initialize?;
    Ok(identity)
}

pub fn initialize_path_risk_v2_future_oos(
    candidate_dir: &Path,
    feature_tape: &Path,
    settlement_tape: &Path,
    output_dir: &Path,
) -> anyhow::Result<PathRiskV2FutureOosIdentityV1> {
    initialize_path_risk_v2_future_oos_at(
        candidate_dir,
        feature_tape,
        settlement_tape,
        output_dir,
        chrono::Utc::now().timestamp_millis(),
    )
}

pub fn update_path_risk_v2_future_oos_at(
    output_dir: &Path,
    now_ms: i64,
) -> anyhow::Result<PathRiskV2FutureOosUpdateV1> {
    let layout = layout(output_dir);
    let _lock = layout.acquire_update_lock(
        PATH_RISK_V2_FUTURE_LOCK_FILE,
        "Path Risk V2 Future OOS update is already running",
    )?;
    let identity = load_path_risk_v2_future_identity(output_dir)?;
    validate_identity(&identity)?;
    let model_bytes = fs::read(layout.path(FROZEN_MODEL_FILE))?;
    let coverage_bytes = fs::read(layout.path(FROZEN_COVERAGE_FILE))?;
    let source_bytes = fs::read(layout.path(FROZEN_SOURCE_FILE))?;
    ensure!(
        sha256_prefixed(&model_bytes) == identity.frozen_model_sha256
            && sha256_prefixed(&coverage_bytes) == identity.frozen_coverage_sha256
            && sha256_prefixed(&source_bytes) == identity.frozen_source_sha256,
        "Path Risk V2 frozen artifact hash mismatch"
    );
    let artifact: V2VolatilityHeadOutput = serde_json::from_slice(&model_bytes)?;
    let coverage: super::V2CoverageTrainingReportV1 = serde_json::from_slice(&coverage_bytes)?;
    validate_candidate(&artifact, &coverage)?;
    let mut state = load_path_risk_v2_future_state(output_dir)?;
    ensure!(
        state.identity_sha256 == identity.identity_sha256 && !state.actionable,
        "Path Risk V2 Future OOS state identity mismatch"
    );

    let mut ledger = IdempotentCsvLedger::open(
        layout.path(PATH_RISK_V2_FUTURE_EVENTS_FILE),
        EVENTS_HEADER,
        CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
        "record_id",
    )?;
    let mut added_predictions = 0;
    for feature in persistence::load_features(&identity.feature_tape)? {
        if feature.scheduled_observation_ms < identity.oos_start_ms
            || state
                .events
                .iter()
                .any(|event| event.record_id == feature.record_id)
        {
            continue;
        }
        ensure!(
            now_ms >= feature.scheduled_observation_ms
                && now_ms - feature.scheduled_observation_ms <= MAX_LIVE_PREDICTION_LAG_MS,
            "Path Risk V2 feature {} is not a live prediction (lag={}ms)",
            feature.record_id,
            now_ms - feature.scheduled_observation_ms
        );
        let prediction = super::predict_path_risk_v2_live(&artifact, &feature.live_input()?)?;
        let event = PathRiskV2FutureOosEventV1 {
            record_id: feature.record_id.clone(),
            predicted_at_ms: now_ms,
            prediction,
            settlement: None,
            actionable: false,
        };
        ensure!(
            ledger.append_if_new(&event.record_id, &event_fields(&event)?)?,
            "Path Risk V2 event ledger/state mismatch"
        );
        state.events.push(event);
        added_predictions += 1;
    }
    // Persist predictions before reading labels, so a crash cannot create a label-only event.
    state.updated_at_ms = now_ms;
    let interim_report = report::build_report(&state, &coverage)?;
    layout.persist_json_pair((&state, "state"), (&interim_report, "report"))?;

    let settlements = persistence::load_settlements(&identity.settlement_tape)?;
    let mut added_settlements = 0;
    for event in &mut state.events {
        if event.settlement.is_some() {
            continue;
        }
        if let Some(settlement) = settlements
            .iter()
            .find(|settlement| settlement.record_id == event.record_id)
        {
            ensure!(
                settlement.window_start_ms == event.prediction.window_start_ms
                    && settlement.phase == event.prediction.phase
                    && settlement.observation_time_ms == event.prediction.observation_time_ms
                    && settlement.target_settlement_ms == event.prediction.target_settlement_ms,
                "Path Risk V2 settlement identity mismatch for {}",
                event.record_id
            );
            event.settlement = Some(settlement.value.clone());
            added_settlements += 1;
        }
    }
    state.events.sort_by_key(|event| {
        (
            event.prediction.window_start_ms,
            event.prediction.observation_time_ms,
            event.record_id.clone(),
        )
    });
    state.updated_at_ms = now_ms;
    let report = report::build_report(&state, &coverage)?;
    layout.persist_json_pair((&state, "state"), (&report, "report"))?;
    Ok(PathRiskV2FutureOosUpdateV1 {
        state,
        report,
        added_predictions,
        added_settlements,
    })
}

pub fn update_path_risk_v2_future_oos(
    output_dir: &Path,
) -> anyhow::Result<PathRiskV2FutureOosUpdateV1> {
    update_path_risk_v2_future_oos_at(output_dir, chrono::Utc::now().timestamp_millis())
}

pub fn load_path_risk_v2_future_identity(
    output_dir: &Path,
) -> anyhow::Result<PathRiskV2FutureOosIdentityV1> {
    atomic_json::read(&output_dir.join(PATH_RISK_V2_FUTURE_IDENTITY_FILE))
}

pub fn load_path_risk_v2_future_state(
    output_dir: &Path,
) -> anyhow::Result<PathRiskV2FutureOosStateV1> {
    layout(output_dir).load_json(
        PATH_RISK_V2_FUTURE_STATE_FILE,
        "Path Risk V2 Future OOS state",
    )
}

pub fn load_path_risk_v2_future_report(
    output_dir: &Path,
) -> anyhow::Result<PathRiskV2FutureOosReportV1> {
    layout(output_dir).load_json(
        PATH_RISK_V2_FUTURE_REPORT_FILE,
        "Path Risk V2 Future OOS report",
    )
}

pub(super) fn validate_candidate(
    artifact: &V2VolatilityHeadOutput,
    coverage: &super::V2CoverageTrainingReportV1,
) -> anyhow::Result<()> {
    ensure!(
        artifact.schema_version == "ten_minute_path_risk_v2_volatility_head.v1"
            && !artifact.actionable
            && !coverage.actionable,
        "unsupported or actionable Path Risk V2 candidate"
    );
    ensure!(
        artifact.coverage_report == *coverage,
        "Path Risk V2 model/coverage report mismatch"
    );
    ensure!(
        coverage.historically_eligible_for_future_oos && coverage.blockers.is_empty(),
        "Path Risk V2 candidate is not historically eligible for Future OOS"
    );
    Ok(())
}

fn validate_identity(identity: &PathRiskV2FutureOosIdentityV1) -> anyhow::Result<()> {
    ensure!(
        identity.schema_version == "ten_minute_path_risk_v2_future_oos_identity.v1"
            && !identity.actionable
            && identity.identity_sha256 == identity_hash(identity)?,
        "invalid Path Risk V2 Future OOS identity"
    );
    Ok(())
}

fn identity_hash(identity: &PathRiskV2FutureOosIdentityV1) -> anyhow::Result<String> {
    Ok(sha256_prefixed(&canonical_serialized_bytes(
        identity,
        |identity| identity.identity_sha256.clear(),
    )?))
}

fn event_fields(event: &PathRiskV2FutureOosEventV1) -> anyhow::Result<Vec<String>> {
    Ok(vec![
        event.record_id.clone(),
        event.predicted_at_ms.to_string(),
        format!("{:?}", event.prediction.phase).to_lowercase(),
        event.prediction.window_start_ms.to_string(),
        event.prediction.observation_time_ms.to_string(),
        event.prediction.target_settlement_ms.to_string(),
        format!("{:?}", event.prediction.regime).to_lowercase(),
        serde_json::to_string(&event.prediction)?,
        event.actionable.to_string(),
    ])
}
