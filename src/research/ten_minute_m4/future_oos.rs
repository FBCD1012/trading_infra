use std::{
    fs::{self, OpenOptions},
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{M4DualHeadProbabilityModel, validate_m4_dual_head_model};

pub const M4_FUTURE_IDENTITY_FILE: &str = "m4_future_oos_identity_v1.json";
pub const M4_FUTURE_STATE_FILE: &str = "m4_future_oos_state_v1.json";
pub const M4_FUTURE_REPORT_FILE: &str = "m4_future_oos_report_v1.json";
pub const M4_FUTURE_EVENTS_FILE: &str = "m4_future_oos_events_v1.csv";
pub const M4_FUTURE_MODEL_FILE: &str = "model/m4_dual_head_blended_model_v3.json";

const IDENTITY_SCHEMA: &str = "ten-minute-m4-future-oos-identity.v1";
const STATE_SCHEMA: &str = "ten-minute-m4-future-oos-state.v1";
const REPORT_SCHEMA: &str = "ten-minute-m4-future-oos-report.v1";
const TARGET_PROTOCOL: &str = "btc-t0-fixed-t0-plus-600s.v1";
const FEATURE_LEDGER_SCHEMA: &str = "ten-minute-m2-feature-ledger.v3";
const FEATURE_LEDGER_HEADER: &str = "schema_version,event_cluster_id,phase,observation_time_ms,scheduled_phase_time_ms,target_settlement_ms,strike_price,current_price,distance_to_strike_bps,remaining_volatility_bps,remaining_secs,z_remaining,price_change_60s_bps,actual_up,snapshot_age_ms,source_model_versions,actionable";
const EVENTS_HEADER: &str = "schema_version,event_cluster_id,phase,observation_time_ms,target_settlement_ms,up_probability,down_probability,actual_up,settled,actionable";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4FutureOosIdentity {
    pub schema_version: String,
    pub identity_sha256: String,
    pub target_protocol: String,
    pub oos_start_ms: i64,
    pub feature_ledger_path: PathBuf,
    pub feature_ledger_schema_version: String,
    pub feature_ledger_header_sha256: String,
    pub frozen_model_path: PathBuf,
    pub model_artifact_sha256: String,
    pub model_source_sha256: String,
    pub model_training_cutoff_ms: i64,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4FutureOosState {
    pub schema_version: String,
    pub identity_sha256: String,
    pub prediction_rows: usize,
    pub settled_rows: usize,
    pub pending_rows: usize,
    pub latest_observation_ms: Option<i64>,
    pub last_update_ms: Option<i64>,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4FutureOosReport {
    pub schema_version: String,
    pub identity_sha256: String,
    pub prediction_rows: usize,
    pub settled_rows: usize,
    pub pending_rows: usize,
    pub paired_settled_events: usize,
    pub blockers: Vec<String>,
    pub actionable: bool,
}

pub fn initialize_m4_future_oos_at(
    feature_ledger: &Path,
    model_source: &Path,
    output_dir: &Path,
    oos_start_ms: i64,
) -> anyhow::Result<M4FutureOosIdentity> {
    ensure!(oos_start_ms > 0, "M4 future OOS start must be positive");
    ensure!(feature_ledger.is_file(), "M4 future OOS feature ledger is missing");
    ensure!(model_source.is_file(), "M4 future OOS model source is missing");
    ensure!(
        !output_dir.exists()
            || fs::read_dir(output_dir)
                .with_context(|| format!("failed to inspect {}", output_dir.display()))?
                .next()
                .is_none(),
        "M4 future OOS output directory is not empty"
    );

    let ledger_file = fs::File::open(feature_ledger)
        .with_context(|| format!("failed to read {}", feature_ledger.display()))?;
    let mut lines = BufReader::new(ledger_file).lines();
    let header = lines.next().transpose()?.unwrap_or_default();
    ensure!(
        header == FEATURE_LEDGER_HEADER,
        "M4 future OOS feature ledger header mismatch"
    );

    let model_bytes = fs::read(model_source)
        .with_context(|| format!("failed to read {}", model_source.display()))?;
    let model: M4DualHeadProbabilityModel = serde_json::from_slice(&model_bytes)
        .with_context(|| format!("invalid M4 dual-head model {}", model_source.display()))?;
    validate_m4_dual_head_model(&model)?;
    ensure!(
        oos_start_ms > model.training_cutoff_ms,
        "M4 future OOS start must be after model training cutoff"
    );

    let frozen_model_path = PathBuf::from(M4_FUTURE_MODEL_FILE);
    let mut identity = M4FutureOosIdentity {
        schema_version: IDENTITY_SCHEMA.to_string(),
        identity_sha256: String::new(),
        target_protocol: TARGET_PROTOCOL.to_string(),
        oos_start_ms,
        feature_ledger_path: feature_ledger.to_path_buf(),
        feature_ledger_schema_version: FEATURE_LEDGER_SCHEMA.to_string(),
        feature_ledger_header_sha256: sha256(FEATURE_LEDGER_HEADER.as_bytes()),
        frozen_model_path,
        model_artifact_sha256: model.artifact_sha256.clone(),
        model_source_sha256: sha256(&model_bytes),
        model_training_cutoff_ms: model.training_cutoff_ms,
        actionable: false,
    };
    identity.identity_sha256 = identity_hash(&identity)?;

    fs::create_dir_all(output_dir.join("model"))
        .with_context(|| format!("failed to create {}", output_dir.display()))?;
    fs::write(output_dir.join(M4_FUTURE_MODEL_FILE), &model_bytes)?;
    let state = M4FutureOosState {
        schema_version: STATE_SCHEMA.to_string(),
        identity_sha256: identity.identity_sha256.clone(),
        prediction_rows: 0,
        settled_rows: 0,
        pending_rows: 0,
        latest_observation_ms: None,
        last_update_ms: None,
        actionable: false,
    };
    let report = M4FutureOosReport {
        schema_version: REPORT_SCHEMA.to_string(),
        identity_sha256: identity.identity_sha256.clone(),
        prediction_rows: 0,
        settled_rows: 0,
        pending_rows: 0,
        paired_settled_events: 0,
        blockers: vec!["future_oos_events_not_available".to_string()],
        actionable: false,
    };
    crate::storage::atomic_json::write_pretty_durable(
        &output_dir.join(M4_FUTURE_IDENTITY_FILE),
        &identity,
    )?;
    crate::storage::atomic_json::write_pretty_durable(
        &output_dir.join(M4_FUTURE_STATE_FILE),
        &state,
    )?;
    crate::storage::atomic_json::write_pretty_durable(
        &output_dir.join(M4_FUTURE_REPORT_FILE),
        &report,
    )?;
    let mut events = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(output_dir.join(M4_FUTURE_EVENTS_FILE))?;
    writeln!(events, "{EVENTS_HEADER}")?;
    events.sync_all()?;
    Ok(identity)
}

pub fn load_m4_future_identity(output_dir: &Path) -> anyhow::Result<M4FutureOosIdentity> {
    let identity: M4FutureOosIdentity = load_json(&output_dir.join(M4_FUTURE_IDENTITY_FILE))?;
    validate_identity(&identity)?;
    Ok(identity)
}

pub fn load_m4_future_state(output_dir: &Path) -> anyhow::Result<M4FutureOosState> {
    let state: M4FutureOosState = load_json(&output_dir.join(M4_FUTURE_STATE_FILE))?;
    ensure!(state.schema_version == STATE_SCHEMA && !state.actionable, "invalid M4 future OOS state");
    Ok(state)
}

pub fn load_m4_future_report(output_dir: &Path) -> anyhow::Result<M4FutureOosReport> {
    let report: M4FutureOosReport = load_json(&output_dir.join(M4_FUTURE_REPORT_FILE))?;
    ensure!(report.schema_version == REPORT_SCHEMA && !report.actionable, "invalid M4 future OOS report");
    Ok(report)
}

fn validate_identity(identity: &M4FutureOosIdentity) -> anyhow::Result<()> {
    ensure!(
        identity.schema_version == IDENTITY_SCHEMA
            && identity.target_protocol == TARGET_PROTOCOL
            && identity.feature_ledger_schema_version == FEATURE_LEDGER_SCHEMA
            && identity.oos_start_ms > identity.model_training_cutoff_ms
            && identity.model_artifact_sha256.starts_with("sha256:")
            && identity.model_source_sha256.starts_with("sha256:")
            && !identity.actionable
            && identity.identity_sha256 == identity_hash(identity)?,
        "invalid M4 future OOS identity"
    );
    Ok(())
}

fn identity_hash(identity: &M4FutureOosIdentity) -> anyhow::Result<String> {
    let mut canonical = identity.clone();
    canonical.identity_sha256.clear();
    Ok(sha256(&serde_json::to_vec(&canonical)?))
}

fn sha256(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("sha256:{:x}", hasher.finalize())
}

fn load_json<T: for<'de> Deserialize<'de>>(path: &Path) -> anyhow::Result<T> {
    let bytes = fs::read(path).with_context(|| format!("failed to read {}", path.display()))?;
    serde_json::from_slice(&bytes).with_context(|| format!("invalid JSON {}", path.display()))
}
