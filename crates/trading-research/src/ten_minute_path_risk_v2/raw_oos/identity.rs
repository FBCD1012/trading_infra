use super::*;
use crate::oos_kernel::{canonical_serialized_bytes, sha256_prefixed};
use crate::ten_minute_path_risk_v2::{
    future_oos::validate_candidate, V2CoverageTrainingReportV1, V2VolatilityHeadOutput,
    PATH_RISK_V2_RAW_PREDICTION_SCHEMA,
};
use anyhow::{ensure, Context};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};
use trading_infra::storage::{
    atomic_file::{self, Durability, WritePolicy},
    atomic_json,
    directory_publish::publish_new_directory,
};

const IDENTITY_SCHEMA: &str = "ten_minute_path_risk_v2_future_oos_identity.v2";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PathRiskV2FutureOosIdentityV2 {
    pub schema_version: String,
    pub prediction_schema: String,
    pub feature_tape: PathBuf,
    pub settlement_tape: PathBuf,
    pub initialized_at_ms: i64,
    pub oos_start_ms: i64,
    pub frozen_model_sha256: String,
    pub frozen_coverage_sha256: String,
    pub frozen_source_sha256: String,
    pub identity_sha256: String,
    pub actionable: bool,
}

fn next_window(now: i64) -> anyhow::Result<i64> {
    ensure!(now >= 0, "invalid Path Risk OOS start");
    (now / 600_000)
        .checked_add(1)
        .and_then(|n| n.checked_mul(600_000))
        .context("Path Risk OOS start overflow")
}

fn identity_hash(id: &PathRiskV2FutureOosIdentityV2) -> anyhow::Result<String> {
    Ok(sha256_prefixed(&canonical_serialized_bytes(id, |v| {
        v.identity_sha256.clear()
    })?))
}

pub fn initialize_path_risk_v2_raw_oos_at(
    candidate: &Path,
    features: &Path,
    settlements: &Path,
    output: &Path,
    now: i64,
) -> anyhow::Result<PathRiskV2FutureOosIdentityV2> {
    let start = next_window(now)?;
    let model_bytes = fs::read(candidate.join("path_risk_v2_volatility_head_v1.json"))?;
    let coverage_bytes = fs::read(candidate.join("coverage_report_v1.json"))?;
    let source_bytes = fs::read(candidate.join("source_manifest_v2.json"))?;
    let artifact: V2VolatilityHeadOutput = serde_json::from_slice(&model_bytes)?;
    let coverage: V2CoverageTrainingReportV1 = serde_json::from_slice(&coverage_bytes)?;
    validate_candidate(&artifact, &coverage)?;
    let mut identity = PathRiskV2FutureOosIdentityV2 {
        schema_version: IDENTITY_SCHEMA.into(),
        prediction_schema: PATH_RISK_V2_RAW_PREDICTION_SCHEMA.into(),
        feature_tape: fs::canonicalize(features).context("Path Risk feature tape missing")?,
        settlement_tape: fs::canonicalize(settlements)
            .context("Path Risk settlement tape missing")?,
        initialized_at_ms: now,
        oos_start_ms: start,
        frozen_model_sha256: sha256_prefixed(&model_bytes),
        frozen_coverage_sha256: sha256_prefixed(&coverage_bytes),
        frozen_source_sha256: sha256_prefixed(&source_bytes),
        identity_sha256: String::new(),
        actionable: false,
    };
    identity.identity_sha256 = identity_hash(&identity)?;
    publish_new_directory(
        output,
        "Path Risk raw-only OOS",
        "Path Risk raw-only OOS",
        |staging| {
            fs::create_dir(staging.join("frozen"))?;
            for (name, bytes) in [
                (MODEL_FILE, &model_bytes),
                (COVERAGE_FILE, &coverage_bytes),
                (SOURCE_FILE, &source_bytes),
            ] {
                atomic_file::write_bytes(
                    &staging.join(name),
                    bytes,
                    WritePolicy::RejectExisting,
                    Durability::FileSync,
                )?;
            }
            atomic_json::write_pretty_durable(
                &staging.join(PATH_RISK_V2_RAW_IDENTITY_FILE),
                &identity,
            )?;
            let state = PathRiskV2FutureOosStateV2 {
                schema_version: PATH_RISK_V2_RAW_STATE_SCHEMA.into(),
                identity_sha256: identity.identity_sha256.clone(),
                updated_at_ms: now,
                events: Vec::new(),
                actionable: false,
            };
            let report = build_path_risk_v2_raw_oos_report(&state, &coverage)?;
            layout(staging).initialize_csv_set(&[(PATH_RISK_V2_RAW_EVENTS_FILE, EVENTS_HEADER)])?;
            layout(staging).persist_json_pair((&state, "state"), (&report, "report"))
        },
    )?;
    Ok(identity)
}

pub fn load_path_risk_v2_raw_identity(
    output: &Path,
) -> anyhow::Result<PathRiskV2FutureOosIdentityV2> {
    let id: PathRiskV2FutureOosIdentityV2 =
        atomic_json::read(&output.join(PATH_RISK_V2_RAW_IDENTITY_FILE))?;
    ensure!(
        id.schema_version == IDENTITY_SCHEMA
            && id.prediction_schema == PATH_RISK_V2_RAW_PREDICTION_SCHEMA
            && !id.actionable
            && id.oos_start_ms == next_window(id.initialized_at_ms)?
            && id.identity_sha256 == identity_hash(&id)?,
        "invalid raw-only Path Risk identity"
    );
    Ok(id)
}

pub(super) fn load_bundle(
    output: &Path,
) -> anyhow::Result<(PathRiskV2FutureOosIdentityV2, V2VolatilityHeadOutput)> {
    let id = load_path_risk_v2_raw_identity(output)?;
    let model_bytes = fs::read(output.join(MODEL_FILE))?;
    let coverage_bytes = fs::read(output.join(COVERAGE_FILE))?;
    let source_bytes = fs::read(output.join(SOURCE_FILE))?;
    ensure!(
        sha256_prefixed(&model_bytes) == id.frozen_model_sha256
            && sha256_prefixed(&coverage_bytes) == id.frozen_coverage_sha256
            && sha256_prefixed(&source_bytes) == id.frozen_source_sha256,
        "Path Risk frozen artifact hash mismatch"
    );
    let model: V2VolatilityHeadOutput = serde_json::from_slice(&model_bytes)?;
    let coverage = serde_json::from_slice(&coverage_bytes)?;
    validate_candidate(&model, &coverage)?;
    Ok((id, model))
}
