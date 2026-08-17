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
    M2DatasetRow, M2Phase, M2ProbabilityMetrics, build_m2_dataset, load_m2_model,
    m2_probability_metrics, persist_m2_model_atomic, predict_m2_probability, validate_m2_model,
};

pub const M2_FUTURE_SCHEMA_VERSION: &str = "ten-minute-m2-future-oos.v2";
pub const M2_FUTURE_STATE_FILE: &str = "m2_future_oos_state_v2.json";
pub const M2_FUTURE_REPORT_FILE: &str = "m2_future_oos_report_v2.json";
pub const M2_FUTURE_EVENTS_FILE: &str = "m2_future_oos_events_v2.csv";
pub const M2_FUTURE_FEATURE_LEDGER_FILE: &str = "m2_future_feature_ledger_v3.csv";
const M2_FUTURE_LOCK_FILE: &str = "m2_future_oos_state_v2.lock";
const EVENT_HEADER: &str = "candidate,model_version,event_cluster_id,observation_time_ms,target_settlement_ms,up_probability,actual_up,session,volatility_regime,actionable";
const FEATURE_LEDGER_SCHEMA_VERSION: &str = "ten-minute-m2-feature-ledger.v3";
const FEATURE_LEDGER_HEADER: &str = "schema_version,event_cluster_id,phase,observation_time_ms,scheduled_phase_time_ms,target_settlement_ms,strike_price,current_price,distance_to_strike_bps,remaining_volatility_bps,remaining_secs,z_remaining,price_change_60s_bps,actual_up,snapshot_age_ms,source_model_versions,actionable";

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
    pub independent_events: usize,
    pub candidates: BTreeMap<String, M2FutureCandidateReport>,
    pub actionable: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum M2FutureReadiness {
    WaitingFutureSamples,
    Accumulating,
    ResearchValidated,
    ResearchRejected,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M2FutureBaselineMetrics {
    pub events: usize,
    pub probability: f64,
    pub brier: f64,
    pub log_loss: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct M2FutureInterval {
    pub lower: f64,
    pub upper: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M2FutureCandidateReport {
    pub candidate: M2Candidate,
    pub readiness: M2FutureReadiness,
    pub events: usize,
    pub metrics: Option<M2ProbabilityMetrics>,
    pub fixed_half: Option<M2FutureBaselineMetrics>,
    pub frozen_training_rate: Option<M2FutureBaselineMetrics>,
    pub brier_improvement_ci95: Option<M2FutureInterval>,
    pub session_counts: BTreeMap<String, usize>,
    pub volatility_counts: BTreeMap<String, usize>,
    pub blockers: Vec<String>,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct M2FutureGateEvidence {
    pub events: usize,
    pub brier: f64,
    pub log_loss: f64,
    pub frozen_baseline_brier: f64,
    pub frozen_baseline_log_loss: f64,
    pub brier_improvement_ci95: (f64, f64),
    pub calibration_intercept: f64,
    pub calibration_slope: f64,
    pub high_confidence_events: usize,
    pub high_confidence_error_rate: Option<f64>,
    pub sessions: usize,
    pub volatility_regimes: usize,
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
    create_feature_ledger(&output_dir.join(M2_FUTURE_FEATURE_LEDGER_FILE))?;
    let state = M2FutureState {
        schema_version: M2_FUTURE_SCHEMA_VERSION.to_string(),
        identity: identity.clone(),
        events: Vec::new(),
        last_dataset_rejections: BTreeMap::new(),
        actionable: false,
    };
    let report = build_m2_future_report(&state)?;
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

pub fn load_m2_future_report(output_dir: &Path) -> anyhow::Result<M2FutureReport> {
    let path = output_dir.join(M2_FUTURE_REPORT_FILE);
    let bytes = fs::read(&path).with_context(|| format!("failed to read {}", path.display()))?;
    let report: M2FutureReport = serde_json::from_slice(&bytes)
        .with_context(|| format!("invalid M2 future OOS report {}", path.display()))?;
    ensure!(
        report.schema_version == M2_FUTURE_SCHEMA_VERSION && !report.actionable,
        "unsupported or actionable M2 future OOS report"
    );
    Ok(report)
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
    let feature_event_ids = state
        .events
        .iter()
        .chain(&new_events)
        .map(|event| event.event_cluster_id.as_str())
        .collect::<BTreeSet<_>>();
    sync_feature_ledger(output_dir, dataset, &state.identity, &feature_event_ids)?;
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
    let report = build_m2_future_report(&state)?;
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

fn create_feature_ledger(path: &Path) -> anyhow::Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .with_context(|| format!("failed to create {}", path.display()))?;
    writeln!(file, "{FEATURE_LEDGER_HEADER}")?;
    file.sync_all()?;
    Ok(())
}

fn sync_feature_ledger(
    output_dir: &Path,
    dataset: &M2Dataset,
    identity: &M2FutureIdentity,
    event_ids: &BTreeSet<&str>,
) -> anyhow::Result<()> {
    let path = output_dir.join(M2_FUTURE_FEATURE_LEDGER_FILE);
    prepare_feature_ledger(&path)?;
    let existing = load_feature_keys(&path)?;
    let mut rows = dataset
        .rows
        .iter()
        .filter(|row| {
            event_ids.contains(row.event_cluster_id.as_str())
                && row.observation_time_ms > identity.frozen_cutoff_ms
                && row.target_settlement_ms > identity.frozen_cutoff_ms
                && !existing.contains(&feature_key(row))
        })
        .collect::<Vec<_>>();
    rows.sort_by(|left, right| {
        left.target_settlement_ms
            .cmp(&right.target_settlement_ms)
            .then_with(|| left.event_cluster_id.cmp(&right.event_cluster_id))
            .then_with(|| left.phase.cmp(&right.phase))
    });
    if rows.is_empty() {
        return Ok(());
    }
    let file = OpenOptions::new()
        .append(true)
        .open(&path)
        .with_context(|| format!("failed to append {}", path.display()))?;
    let mut writer = BufWriter::new(file);
    for row in rows {
        let scheduled_phase_time_ms =
            row.target_settlement_ms - i64::from(row.remaining_secs) * 1_000;
        let snapshot_age_ms = scheduled_phase_time_ms - row.observation_time_ms;
        ensure!(
            snapshot_age_ms >= 0,
            "M2 feature snapshot is after its phase boundary"
        );
        let phase = match row.phase {
            M2Phase::M2 => "m2",
            M2Phase::M3 => "m3",
        };
        let model_versions = identity
            .models
            .iter()
            .filter(|model| model.candidate.phase() == row.phase)
            .map(|model| model.model_version.as_str())
            .collect::<Vec<_>>()
            .join("|");
        writeln!(
            writer,
            "{FEATURE_LEDGER_SCHEMA_VERSION},{},{phase},{},{},{},{},{},{},{},{},{},{},{},{},{},false",
            crate::storage::csv::escape_field(&row.event_cluster_id),
            row.observation_time_ms,
            scheduled_phase_time_ms,
            row.target_settlement_ms,
            row.strike_price,
            row.current_price,
            row.distance_to_strike_bps,
            row.m0_remaining_volatility_bps,
            row.remaining_secs,
            row.z_remaining,
            row.price_change_60s_bps
                .map(|value| value.to_string())
                .unwrap_or_default(),
            row.actual_up,
            snapshot_age_ms,
            crate::storage::csv::escape_field(&model_versions),
        )?;
    }
    writer.flush()?;
    writer.get_ref().sync_all()?;
    Ok(())
}

fn prepare_feature_ledger(path: &Path) -> anyhow::Result<()> {
    if !path.exists() {
        return create_feature_ledger(path);
    }
    let first_line = fs::read_to_string(path)?
        .lines()
        .next()
        .unwrap_or_default()
        .to_string();
    if first_line == FEATURE_LEDGER_HEADER {
        return Ok(());
    }
    let timestamp = Utc::now().timestamp_millis();
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .context("M2 feature ledger file name is invalid")?;
    let mut suffix = 0_u32;
    let legacy = loop {
        let candidate = path.with_file_name(format!("{file_name}.legacy.{timestamp}.{suffix}"));
        if !candidate.exists() {
            break candidate;
        }
        suffix += 1;
    };
    fs::rename(path, &legacy).with_context(|| {
        format!(
            "failed to rotate incompatible M2 feature ledger {} to {}",
            path.display(),
            legacy.display()
        )
    })?;
    create_feature_ledger(path)
}

fn load_feature_keys(path: &Path) -> anyhow::Result<BTreeSet<String>> {
    let content = fs::read_to_string(path)?;
    let mut lines = content.lines();
    ensure!(
        lines.next() == Some(FEATURE_LEDGER_HEADER),
        "M2 feature ledger header mismatch"
    );
    let mut keys = BTreeSet::new();
    for line in lines.filter(|line| !line.trim().is_empty()) {
        let fields = crate::storage::csv::parse_line(line);
        ensure!(fields.len() == 17, "invalid M2 feature ledger row width");
        keys.insert(format!("{}:{}", fields[1], fields[2]));
    }
    Ok(keys)
}

fn feature_key(row: &M2DatasetRow) -> String {
    let phase = match row.phase {
        M2Phase::M2 => "m2",
        M2Phase::M3 => "m3",
    };
    format!("{}:{phase}", row.event_cluster_id)
}

pub fn build_m2_future_report(state: &M2FutureState) -> anyhow::Result<M2FutureReport> {
    validate_identity(&state.identity)?;
    ensure!(
        !state.actionable,
        "M2 future OOS state must be non-actionable"
    );
    let mut candidates = BTreeMap::new();
    for model in &state.identity.models {
        let events = state
            .events
            .iter()
            .filter(|event| event.candidate == model.candidate)
            .collect::<Vec<_>>();
        let mut session_counts = BTreeMap::new();
        let mut volatility_counts = BTreeMap::new();
        for event in &events {
            *session_counts.entry(event.session.clone()).or_insert(0) += 1;
            *volatility_counts
                .entry(event.volatility_regime.clone())
                .or_insert(0) += 1;
        }
        let candidate_report = if events.is_empty() {
            M2FutureCandidateReport {
                candidate: model.candidate,
                readiness: M2FutureReadiness::WaitingFutureSamples,
                events: 0,
                metrics: None,
                fixed_half: None,
                frozen_training_rate: None,
                brier_improvement_ci95: None,
                session_counts,
                volatility_counts,
                blockers: vec![format!(
                    "future_events<{}",
                    state.identity.requirements.min_events
                )],
                actionable: false,
            }
        } else {
            let predictions = events
                .iter()
                .map(|event| {
                    (
                        event.target_settlement_ms,
                        event.up_probability,
                        event.actual_up,
                    )
                })
                .collect::<Vec<_>>();
            let metrics = m2_probability_metrics(
                &predictions,
                state.identity.requirements.high_confidence_threshold,
            )?;
            let fixed_half = baseline_metrics(&events, 0.5);
            let frozen_training_rate = baseline_metrics(&events, model.training_up_rate);
            let interval = bootstrap_brier_improvement_ci(
                &events,
                state.identity.requirements.bootstrap_samples,
                state.identity.requirements.bootstrap_block_events,
                7_341_991_u64.wrapping_add(model.candidate as u64),
            )?;
            let evidence = M2FutureGateEvidence {
                events: events.len(),
                brier: metrics.brier,
                log_loss: metrics.log_loss,
                frozen_baseline_brier: frozen_training_rate.brier,
                frozen_baseline_log_loss: frozen_training_rate.log_loss,
                brier_improvement_ci95: interval,
                calibration_intercept: metrics.calibration_intercept,
                calibration_slope: metrics.calibration_slope,
                high_confidence_events: metrics.high_confidence_events,
                high_confidence_error_rate: metrics.high_confidence_error_rate,
                sessions: session_counts.len(),
                volatility_regimes: volatility_counts.len(),
            };
            let blockers = m2_future_release_blockers(&evidence, &state.identity.requirements);
            let readiness = if blockers.is_empty() {
                M2FutureReadiness::ResearchValidated
            } else if events.len() < state.identity.requirements.min_events {
                M2FutureReadiness::Accumulating
            } else {
                M2FutureReadiness::ResearchRejected
            };
            M2FutureCandidateReport {
                candidate: model.candidate,
                readiness,
                events: events.len(),
                metrics: Some(metrics),
                fixed_half: Some(fixed_half),
                frozen_training_rate: Some(frozen_training_rate),
                brier_improvement_ci95: Some(M2FutureInterval {
                    lower: interval.0,
                    upper: interval.1,
                }),
                session_counts,
                volatility_counts,
                blockers,
                actionable: false,
            }
        };
        candidates.insert(model.candidate.name().to_string(), candidate_report);
    }
    Ok(M2FutureReport {
        schema_version: M2_FUTURE_SCHEMA_VERSION.to_string(),
        identity_sha256: state.identity.identity_sha256.clone(),
        generated_at_ms: Utc::now().timestamp_millis(),
        total_events: state.events.len(),
        independent_events: state
            .events
            .iter()
            .map(|event| event.event_cluster_id.as_str())
            .collect::<BTreeSet<_>>()
            .len(),
        candidates,
        actionable: false,
    })
}

pub fn m2_future_release_blockers(
    evidence: &M2FutureGateEvidence,
    requirements: &M2FutureRequirements,
) -> Vec<String> {
    let mut blockers = Vec::new();
    if evidence.events < requirements.min_events {
        blockers.push(format!("future_events<{}", requirements.min_events));
    }
    if evidence.brier >= 0.25 {
        blockers.push("brier_not_better_than_half".to_string());
    }
    if evidence.log_loss >= std::f64::consts::LN_2 {
        blockers.push("log_loss_not_better_than_half".to_string());
    }
    if evidence.brier >= evidence.frozen_baseline_brier {
        blockers.push("brier_not_better_than_frozen_rate".to_string());
    }
    if evidence.log_loss >= evidence.frozen_baseline_log_loss {
        blockers.push("log_loss_not_better_than_frozen_rate".to_string());
    }
    if evidence.brier_improvement_ci95.0 <= 0.0 {
        blockers.push("brier_improvement_interval_crosses_zero".to_string());
    }
    if evidence.calibration_intercept.abs() > 0.1 {
        blockers.push("calibration_intercept_out_of_range".to_string());
    }
    if !(0.8..=1.2).contains(&evidence.calibration_slope) {
        blockers.push("calibration_slope_out_of_range".to_string());
    }
    if evidence.high_confidence_events < requirements.min_high_confidence_events {
        blockers.push(format!(
            "high_confidence_events<{}",
            requirements.min_high_confidence_events
        ));
    }
    if evidence
        .high_confidence_error_rate
        .is_some_and(|rate| rate > requirements.max_high_confidence_error_rate)
    {
        blockers.push("high_confidence_error_rate_too_high".to_string());
    }
    if evidence.sessions < requirements.min_sessions {
        blockers.push(format!("session_coverage<{}", requirements.min_sessions));
    }
    if evidence.volatility_regimes < requirements.min_volatility_regimes {
        blockers.push(format!(
            "volatility_regime_coverage<{}",
            requirements.min_volatility_regimes
        ));
    }
    blockers
}

fn baseline_metrics(events: &[&M2FutureEvent], probability: f64) -> M2FutureBaselineMetrics {
    let probability = probability.clamp(1e-9, 1.0 - 1e-9);
    let count = events.len() as f64;
    let brier = events
        .iter()
        .map(|event| (probability - f64::from(event.actual_up)).powi(2))
        .sum::<f64>()
        / count;
    let log_loss = events
        .iter()
        .map(|event| {
            if event.actual_up {
                -probability.ln()
            } else {
                -(1.0 - probability).ln()
            }
        })
        .sum::<f64>()
        / count;
    M2FutureBaselineMetrics {
        events: events.len(),
        probability,
        brier,
        log_loss,
    }
}

fn bootstrap_brier_improvement_ci(
    events: &[&M2FutureEvent],
    samples: usize,
    block_events: usize,
    seed: u64,
) -> anyhow::Result<(f64, f64)> {
    ensure!(
        samples >= 20 && block_events > 0,
        "invalid M2 future bootstrap configuration"
    );
    let improvements = events
        .iter()
        .map(|event| 0.25 - (event.up_probability - f64::from(event.actual_up)).powi(2))
        .collect::<Vec<_>>();
    let blocks = improvements.chunks(block_events).collect::<Vec<_>>();
    let mut state = seed;
    let mut means = Vec::with_capacity(samples);
    for _ in 0..samples {
        let mut sum = 0.0;
        let mut count = 0;
        while count < improvements.len() {
            let block = blocks[next_index(&mut state, blocks.len())];
            for value in block {
                if count == improvements.len() {
                    break;
                }
                sum += value;
                count += 1;
            }
        }
        means.push(sum / count as f64);
    }
    means.sort_by(f64::total_cmp);
    Ok((quantile(&means, 0.025), quantile(&means, 0.975)))
}

fn next_index(state: &mut u64, upper: usize) -> usize {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    (*state as usize) % upper
}

fn quantile(values: &[f64], probability: f64) -> f64 {
    let index = ((values.len() - 1) as f64 * probability).round() as usize;
    values[index]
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
