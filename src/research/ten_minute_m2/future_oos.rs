use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, OpenOptions},
    io::{BufWriter, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, ensure};
use chrono::{Timelike, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{
    FrozenM2ProbabilityModel, M2_DATASET_SCHEMA_VERSION, M2Candidate, M2Dataset, M2DatasetConfig,
    M2DatasetRow, build_m2_dataset, load_m2_model, persist_m2_model_atomic, predict_m2_probability,
    validate_m2_model,
};

pub const M2_FUTURE_SCHEMA_VERSION: &str = "ten-minute-m2-future-oos.v2";
pub const M2_FUTURE_STATE_FILE: &str = "m2_future_oos_state_v2.json";
pub const M2_FUTURE_REPORT_FILE: &str = "m2_future_oos_report_v2.json";
pub const M2_FUTURE_EVENTS_FILE: &str = "m2_future_oos_events_v2.csv";
const M2_FUTURE_LOCK_FILE: &str = "m2_future_oos_state_v2.lock";
const EVENT_HEADER: &str = "candidate,model_version,event_cluster_id,observation_time_ms,target_settlement_ms,up_probability,actual_up,session,volatility_regime,actionable";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M2FutureRequirements {
    pub min_events: usize,
    pub min_sessions: usize,
    pub min_volatility_regimes: usize,
    pub min_high_confidence_events: usize,
    pub max_high_confidence_error_rate: f64,
    pub high_confidence_threshold: f64,
    pub bootstrap_samples: usize,
    pub bootstrap_block_events: usize,
}

impl Default for M2FutureRequirements {
    fn default() -> Self {
        Self {
            min_events: 1_000,
            min_sessions: 2,
            min_volatility_regimes: 2,
            min_high_confidence_events: 50,
            max_high_confidence_error_rate: 0.20,
            high_confidence_threshold: 0.70,
            bootstrap_samples: 2_000,
            bootstrap_block_events: 12,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M2FutureConfig {
    pub dataset_config: M2DatasetConfig,
    pub requirements: M2FutureRequirements,
}

impl Default for M2FutureConfig {
    fn default() -> Self {
        Self {
            dataset_config: M2DatasetConfig::default(),
            requirements: M2FutureRequirements::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M2FutureModelIdentity {
    pub candidate: M2Candidate,
    pub model_version: String,
    pub protocol_hash: String,
    pub trained_through_ms: i64,
    pub training_events: usize,
    pub training_up_rate: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M2FutureIdentity {
    pub schema_version: String,
    pub identity_sha256: String,
    pub dataset_schema_version: String,
    pub frozen_cutoff_ms: i64,
    pub markout_path: PathBuf,
    pub microstructure_path: PathBuf,
    pub dataset_config: M2DatasetConfig,
    pub requirements: M2FutureRequirements,
    pub models: Vec<M2FutureModelIdentity>,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M2FutureEvent {
    pub candidate: M2Candidate,
    pub model_version: String,
    pub event_cluster_id: String,
    pub observation_time_ms: i64,
    pub target_settlement_ms: i64,
    pub up_probability: f64,
    pub actual_up: bool,
    pub session: String,
    pub volatility_regime: String,
    pub actionable: bool,
}

impl M2FutureEvent {
    pub fn dedup_key(&self) -> String {
        format!("{}:{}", self.candidate.name(), self.event_cluster_id)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M2FutureState {
    pub schema_version: String,
    pub identity: M2FutureIdentity,
    pub events: Vec<M2FutureEvent>,
    pub last_dataset_rejections: BTreeMap<String, usize>,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M2FutureReport {
    pub schema_version: String,
    pub identity_sha256: String,
    pub generated_at_ms: i64,
    pub total_events: usize,
    pub candidate_events: BTreeMap<String, usize>,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct M2FutureUpdateResult {
    pub added_events: usize,
    pub state: M2FutureState,
    pub report: M2FutureReport,
}

pub fn build_m2_future_identity(
    markout_path: PathBuf,
    microstructure_path: PathBuf,
    models: &[FrozenM2ProbabilityModel],
    config: &M2FutureConfig,
) -> anyhow::Result<M2FutureIdentity> {
    ensure!(
        models.len() == M2Candidate::ALL.len(),
        "M2 future OOS requires three frozen models"
    );
    ensure!(
        markout_path != microstructure_path,
        "M2 future OOS source paths must differ"
    );
    ensure!(
        config.dataset_config == M2DatasetConfig::default(),
        "M2 future OOS v2 requires the frozen corrected dataset tolerances"
    );
    let mut candidates = BTreeSet::new();
    let mut protocol_hashes = BTreeSet::new();
    let mut model_identities = Vec::with_capacity(models.len());
    for model in models {
        validate_m2_model(model)?;
        ensure!(
            candidates.insert(model.candidate),
            "duplicate M2 future candidate"
        );
        protocol_hashes.insert(model.protocol_hash.clone());
        ensure!(
            model.training_summary.up_rate.is_finite()
                && (0.0..=1.0).contains(&model.training_summary.up_rate),
            "M2 frozen training rate is invalid"
        );
        model_identities.push(M2FutureModelIdentity {
            candidate: model.candidate,
            model_version: model.model_version.clone(),
            protocol_hash: model.protocol_hash.clone(),
            trained_through_ms: model.trained_through_ms,
            training_events: model.training_summary.independent_events,
            training_up_rate: model.training_summary.up_rate,
        });
    }
    ensure!(
        candidates == M2Candidate::ALL.into_iter().collect(),
        "M2 future OOS candidate set is incomplete"
    );
    ensure!(
        protocol_hashes.len() == 1,
        "M2 future OOS model protocol mismatch"
    );
    model_identities.sort_by_key(|model| model.candidate);
    let frozen_cutoff_ms = model_identities
        .iter()
        .map(|model| model.trained_through_ms)
        .max()
        .context("M2 future OOS has no model cutoff")?;
    let mut identity = M2FutureIdentity {
        schema_version: M2_FUTURE_SCHEMA_VERSION.to_string(),
        identity_sha256: String::new(),
        dataset_schema_version: M2_DATASET_SCHEMA_VERSION.to_string(),
        frozen_cutoff_ms,
        markout_path,
        microstructure_path,
        dataset_config: config.dataset_config.clone(),
        requirements: config.requirements.clone(),
        models: model_identities,
        actionable: false,
    };
    identity.identity_sha256 = identity_hash(&identity)?;
    Ok(identity)
}

pub fn score_m2_future_rows(
    identity: &M2FutureIdentity,
    models: &[FrozenM2ProbabilityModel],
    rows: &[M2DatasetRow],
    existing_keys: &BTreeSet<String>,
) -> anyhow::Result<Vec<M2FutureEvent>> {
    validate_identity(identity)?;
    let by_candidate = models
        .iter()
        .map(|model| (model.candidate, model))
        .collect::<BTreeMap<_, _>>();
    ensure!(
        by_candidate.len() == identity.models.len(),
        "M2 future model set mismatch"
    );
    let mut staged_keys = existing_keys.clone();
    let mut events = Vec::new();
    for row in rows.iter().filter(|row| {
        row.observation_time_ms > identity.frozen_cutoff_ms
            && row.target_settlement_ms > identity.frozen_cutoff_ms
    }) {
        for model_identity in identity
            .models
            .iter()
            .filter(|model| model.candidate.phase() == row.phase)
        {
            let model = by_candidate
                .get(&model_identity.candidate)
                .context("M2 future model is missing")?;
            ensure!(
                model.model_version == model_identity.model_version,
                "M2 future model identity mismatch"
            );
            ensure!(
                model.protocol_hash == model_identity.protocol_hash,
                "M2 future model protocol mismatch"
            );
            let key = format!("{}:{}", model.candidate.name(), row.event_cluster_id);
            if !staged_keys.insert(key) {
                continue;
            }
            let prediction = predict_m2_probability(model, row)?;
            events.push(M2FutureEvent {
                candidate: model.candidate,
                model_version: model.model_version.clone(),
                event_cluster_id: row.event_cluster_id.clone(),
                observation_time_ms: row.observation_time_ms,
                target_settlement_ms: row.target_settlement_ms,
                up_probability: prediction.up_probability,
                actual_up: row.actual_up,
                session: session(row.observation_time_ms)?.to_string(),
                volatility_regime: volatility_regime(row.m0_remaining_volatility_bps).to_string(),
                actionable: false,
            });
        }
    }
    events.sort_by(|left, right| {
        left.target_settlement_ms
            .cmp(&right.target_settlement_ms)
            .then_with(|| left.event_cluster_id.cmp(&right.event_cluster_id))
            .then_with(|| left.candidate.cmp(&right.candidate))
    });
    Ok(events)
}

pub fn initialize_m2_future_oos(
    output_dir: &Path,
    identity: &M2FutureIdentity,
    models: &[FrozenM2ProbabilityModel],
) -> anyhow::Result<M2FutureUpdateResult> {
    validate_identity(identity)?;
    ensure!(
        !output_dir.exists()
            || fs::read_dir(output_dir)
                .with_context(|| format!("failed to inspect {}", output_dir.display()))?
                .next()
                .is_none(),
        "M2 future OOS output directory is not empty"
    );
    fs::create_dir_all(output_dir)
        .with_context(|| format!("failed to create {}", output_dir.display()))?;
    let model_dir = output_dir.join("models");
    fs::create_dir_all(&model_dir)
        .with_context(|| format!("failed to create {}", model_dir.display()))?;
    ensure!(
        models.len() == identity.models.len(),
        "M2 future OOS model count mismatch"
    );
    for model_identity in &identity.models {
        let model = models
            .iter()
            .find(|model| model.candidate == model_identity.candidate)
            .context("M2 future OOS model is missing")?;
        ensure!(
            model.model_version == model_identity.model_version
                && model.protocol_hash == model_identity.protocol_hash,
            "M2 future OOS model identity mismatch"
        );
        persist_m2_model_atomic(&model_path(output_dir, model.candidate), model)?;
    }
    let events_path = output_dir.join(M2_FUTURE_EVENTS_FILE);
    let mut events = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&events_path)
        .with_context(|| format!("failed to create {}", events_path.display()))?;
    writeln!(events, "{EVENT_HEADER}")?;
    events.sync_all()?;
    let state = M2FutureState {
        schema_version: M2_FUTURE_SCHEMA_VERSION.to_string(),
        identity: identity.clone(),
        events: Vec::new(),
        last_dataset_rejections: BTreeMap::new(),
        actionable: false,
    };
    let report = build_report(&state);
    persist_state_and_report(output_dir, &state, &report)?;
    Ok(M2FutureUpdateResult {
        added_events: 0,
        state,
        report,
    })
}

pub fn load_m2_future_state(output_dir: &Path) -> anyhow::Result<M2FutureState> {
    let path = output_dir.join(M2_FUTURE_STATE_FILE);
    let bytes = fs::read(&path).with_context(|| format!("failed to read {}", path.display()))?;
    let state: M2FutureState = serde_json::from_slice(&bytes)
        .with_context(|| format!("invalid M2 future OOS state {}", path.display()))?;
    ensure!(
        state.schema_version == M2_FUTURE_SCHEMA_VERSION && !state.actionable,
        "unsupported or actionable M2 future OOS state"
    );
    validate_identity(&state.identity)?;
    Ok(state)
}

pub fn update_m2_future_oos(output_dir: &Path) -> anyhow::Result<M2FutureUpdateResult> {
    let state = load_m2_future_state(output_dir)?;
    let dataset = build_m2_dataset(
        &state.identity.markout_path,
        &state.identity.microstructure_path,
        &state.identity.dataset_config,
    )?;
    update_m2_future_oos_with_dataset(output_dir, &dataset)
}

pub fn update_m2_future_oos_with_dataset(
    output_dir: &Path,
    dataset: &M2Dataset,
) -> anyhow::Result<M2FutureUpdateResult> {
    let _lock = UpdateLock::acquire(&output_dir.join(M2_FUTURE_LOCK_FILE))?;
    let mut state = load_m2_future_state(output_dir)?;
    ensure!(
        dataset.manifest.schema_version == state.identity.dataset_schema_version,
        "M2 future OOS dataset schema mismatch"
    );
    ensure!(
        dataset.manifest.max_markout_lag_ms == state.identity.dataset_config.max_markout_lag_ms
            && dataset.manifest.max_snapshot_age_ms
                == state.identity.dataset_config.max_snapshot_age_ms
            && dataset.manifest.max_m0_anchor_delay_ms
                == state.identity.dataset_config.max_m0_anchor_delay_ms,
        "M2 future OOS dataset tolerance mismatch"
    );
    let models = load_frozen_models(output_dir, &state.identity)?;
    let existing_keys = state
        .events
        .iter()
        .map(M2FutureEvent::dedup_key)
        .collect::<BTreeSet<_>>();
    let new_events = score_m2_future_rows(&state.identity, &models, &dataset.rows, &existing_keys)?;
    append_events(output_dir, &new_events)?;
    let added_events = new_events.len();
    state.events.extend(new_events);
    state.events.sort_by(|left, right| {
        left.target_settlement_ms
            .cmp(&right.target_settlement_ms)
            .then_with(|| left.event_cluster_id.cmp(&right.event_cluster_id))
            .then_with(|| left.candidate.cmp(&right.candidate))
    });
    state.last_dataset_rejections = dataset.manifest.rejection_counts.clone();
    let report = build_report(&state);
    persist_state_and_report(output_dir, &state, &report)?;
    Ok(M2FutureUpdateResult {
        added_events,
        state,
        report,
    })
}

fn load_frozen_models(
    output_dir: &Path,
    identity: &M2FutureIdentity,
) -> anyhow::Result<Vec<FrozenM2ProbabilityModel>> {
    identity
        .models
        .iter()
        .map(|expected| {
            let model = load_m2_model(&model_path(output_dir, expected.candidate))?;
            ensure!(
                model.model_version == expected.model_version
                    && model.protocol_hash == expected.protocol_hash,
                "M2 future OOS stored model identity mismatch"
            );
            Ok(model)
        })
        .collect()
}

fn model_path(output_dir: &Path, candidate: M2Candidate) -> PathBuf {
    output_dir
        .join("models")
        .join(format!("{}.json", candidate.name()))
}

fn append_events(output_dir: &Path, events: &[M2FutureEvent]) -> anyhow::Result<()> {
    if events.is_empty() {
        return Ok(());
    }
    let path = output_dir.join(M2_FUTURE_EVENTS_FILE);
    let file = OpenOptions::new()
        .append(true)
        .open(&path)
        .with_context(|| format!("failed to append {}", path.display()))?;
    let mut writer = BufWriter::new(file);
    for event in events {
        writeln!(
            writer,
            "{},{},{},{},{},{:.12},{},{},{},{}",
            event.candidate.name(),
            event.model_version,
            event.event_cluster_id,
            event.observation_time_ms,
            event.target_settlement_ms,
            event.up_probability,
            event.actual_up,
            event.session,
            event.volatility_regime,
            event.actionable,
        )?;
    }
    writer.flush()?;
    writer.get_ref().sync_all()?;
    Ok(())
}

fn build_report(state: &M2FutureState) -> M2FutureReport {
    let mut candidate_events = BTreeMap::new();
    for event in &state.events {
        *candidate_events
            .entry(event.candidate.name().to_string())
            .or_insert(0) += 1;
    }
    M2FutureReport {
        schema_version: M2_FUTURE_SCHEMA_VERSION.to_string(),
        identity_sha256: state.identity.identity_sha256.clone(),
        generated_at_ms: Utc::now().timestamp_millis(),
        total_events: state.events.len(),
        candidate_events,
        actionable: false,
    }
}

fn persist_state_and_report(
    output_dir: &Path,
    state: &M2FutureState,
    report: &M2FutureReport,
) -> anyhow::Result<()> {
    crate::storage::atomic_json::write_pretty_durable(
        &output_dir.join(M2_FUTURE_STATE_FILE),
        state,
    )?;
    crate::storage::atomic_json::write_pretty_durable(
        &output_dir.join(M2_FUTURE_REPORT_FILE),
        report,
    )
}

struct UpdateLock {
    path: PathBuf,
}

impl UpdateLock {
    fn acquire(path: &Path) -> anyhow::Result<Self> {
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .with_context(|| {
                format!(
                    "M2 future OOS update is already running: {}",
                    path.display()
                )
            })?;
        Ok(Self {
            path: path.to_path_buf(),
        })
    }
}

impl Drop for UpdateLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn validate_identity(identity: &M2FutureIdentity) -> anyhow::Result<()> {
    ensure!(
        identity.schema_version == M2_FUTURE_SCHEMA_VERSION,
        "unsupported M2 future OOS schema"
    );
    ensure!(
        identity.dataset_schema_version == M2_DATASET_SCHEMA_VERSION,
        "M2 future dataset protocol mismatch"
    );
    ensure!(
        !identity.actionable,
        "M2 future OOS identity must be non-actionable"
    );
    ensure!(
        identity.identity_sha256 == identity_hash(identity)?,
        "M2 future OOS identity hash mismatch"
    );
    Ok(())
}

fn identity_hash(identity: &M2FutureIdentity) -> anyhow::Result<String> {
    let mut unsigned = identity.clone();
    unsigned.identity_sha256.clear();
    let bytes = serde_json::to_vec(&unsigned)?;
    Ok(format!("sha256:{:x}", Sha256::digest(bytes)))
}

fn session(timestamp_ms: i64) -> anyhow::Result<&'static str> {
    let time = chrono::DateTime::<Utc>::from_timestamp_millis(timestamp_ms)
        .context("M2 future observation timestamp is invalid")?;
    Ok(match time.hour() {
        0..=7 => "asia",
        8..=15 => "eu",
        _ => "us",
    })
}

fn volatility_regime(remaining_volatility_bps: f64) -> &'static str {
    if remaining_volatility_bps < 15.0 {
        "low"
    } else if remaining_volatility_bps < 30.0 {
        "medium"
    } else {
        "high"
    }
}
