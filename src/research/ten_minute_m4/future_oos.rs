use std::{
    collections::BTreeSet,
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::research::ten_minute_m2::{
    M2_LIVE_SCHEMA_VERSION, M2Candidate, M2LiveOutcome, M2Phase, load_m2_live_state,
};

use super::{
    M4DualHeadDatasetRow, M4DualHeadProbabilityModel, M4ProbabilityDiagnostics, M4RecoveryQuality,
    M4ScoredRow, m4_probability_diagnostics, predict_m4_dual_head_probability,
    validate_m4_dual_head_model,
};

pub const M4_FUTURE_IDENTITY_FILE: &str = "m4_future_oos_identity_v1.json";
pub const M4_FUTURE_STATE_FILE: &str = "m4_future_oos_state_v1.json";
pub const M4_FUTURE_REPORT_FILE: &str = "m4_future_oos_report_v1.json";
pub const M4_FUTURE_EVENTS_FILE: &str = "m4_future_oos_events_v1.csv";
pub const M4_FUTURE_MODEL_FILE: &str = "model/m4_dual_head_blended_model_v3.json";
const M4_FUTURE_LOCK_FILE: &str = "m4_future_oos_state_v1.lock";

const IDENTITY_SCHEMA: &str = "ten-minute-m4-future-oos-identity.v1";
const STATE_SCHEMA: &str = "ten-minute-m4-future-oos-state.v1";
const REPORT_SCHEMA: &str = "ten-minute-m4-future-oos-report.v1";
const TARGET_PROTOCOL: &str = "btc-t0-fixed-t0-plus-600s.v1";
const EVENTS_HEADER: &str = "schema_version,event_cluster_id,phase,observation_time_ms,predicted_at_ms,target_settlement_ms,source_candidate,source_model_version,z_remaining,price_change_60s_bps,distance_to_strike_bps,up_probability,down_probability,actual_up,settled,actionable";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4FutureOosEvent {
    pub event_cluster_id: String,
    pub phase: M2Phase,
    pub observation_time_ms: i64,
    pub predicted_at_ms: i64,
    pub target_settlement_ms: i64,
    pub source_candidate: M2Candidate,
    pub source_model_version: String,
    pub z_remaining: Option<f64>,
    pub price_change_60s_bps: Option<f64>,
    pub distance_to_strike_bps: Option<f64>,
    pub up_probability: f64,
    pub down_probability: f64,
    pub actual_up: Option<bool>,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4FutureOosIdentity {
    pub schema_version: String,
    pub identity_sha256: String,
    pub target_protocol: String,
    pub oos_start_ms: i64,
    pub source_dir: PathBuf,
    pub source_schema_version: String,
    pub source_identity_sha256: String,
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
    pub events: Vec<M4FutureOosEvent>,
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
    pub diagnostics: Option<M4ProbabilityDiagnostics>,
    pub blockers: Vec<String>,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct M4FutureOosUpdateResult {
    pub state: M4FutureOosState,
    pub report: M4FutureOosReport,
    pub added_predictions: usize,
    pub newly_settled: usize,
}

pub fn initialize_m4_future_oos_at(
    source_dir: &Path,
    model_source: &Path,
    output_dir: &Path,
    oos_start_ms: i64,
) -> anyhow::Result<M4FutureOosIdentity> {
    ensure!(oos_start_ms > 0, "M4 future OOS start must be positive");
    ensure!(
        source_dir.is_dir(),
        "M4 future OOS live source directory is missing"
    );
    ensure!(
        model_source.is_file(),
        "M4 future OOS model source is missing"
    );
    ensure!(
        !output_dir.exists()
            || fs::read_dir(output_dir)
                .with_context(|| format!("failed to inspect {}", output_dir.display()))?
                .next()
                .is_none(),
        "M4 future OOS output directory is not empty"
    );

    let live_state = load_m2_live_state(source_dir)?;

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
        source_dir: source_dir.to_path_buf(),
        source_schema_version: M2_LIVE_SCHEMA_VERSION.to_string(),
        source_identity_sha256: live_state.identity_sha256,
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
        events: Vec::new(),
        actionable: false,
    };
    let report = report_from_state(&state)?;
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

pub fn initialize_m4_future_oos(
    source_dir: &Path,
    model_source: &Path,
    output_dir: &Path,
) -> anyhow::Result<M4FutureOosIdentity> {
    initialize_m4_future_oos_at(
        source_dir,
        model_source,
        output_dir,
        chrono::Utc::now().timestamp_millis(),
    )
}

pub fn load_m4_future_identity(output_dir: &Path) -> anyhow::Result<M4FutureOosIdentity> {
    let identity: M4FutureOosIdentity = load_json(&output_dir.join(M4_FUTURE_IDENTITY_FILE))?;
    validate_identity(&identity)?;
    Ok(identity)
}

pub fn load_m4_future_state(output_dir: &Path) -> anyhow::Result<M4FutureOosState> {
    let state: M4FutureOosState = load_json(&output_dir.join(M4_FUTURE_STATE_FILE))?;
    ensure!(
        state.schema_version == STATE_SCHEMA
            && !state.actionable
            && state.events.iter().all(|event| !event.actionable)
            && state.prediction_rows == state.events.len(),
        "invalid M4 future OOS state"
    );
    Ok(state)
}

pub fn update_m4_future_oos_at(
    output_dir: &Path,
    now_ms: i64,
) -> anyhow::Result<M4FutureOosUpdateResult> {
    ensure!(now_ms > 0, "M4 future OOS update time is invalid");
    let _lock = UpdateLock::acquire(&output_dir.join(M4_FUTURE_LOCK_FILE))?;
    let identity = load_m4_future_identity(output_dir)?;
    let mut state = load_m4_future_state(output_dir)?;
    ensure!(
        state.identity_sha256 == identity.identity_sha256,
        "M4 future OOS state identity mismatch"
    );
    let source = load_m2_live_state(&identity.source_dir)?;
    ensure!(
        source.identity_sha256 == identity.source_identity_sha256,
        "M4 future OOS source identity changed"
    );
    let model_bytes = fs::read(output_dir.join(&identity.frozen_model_path))?;
    ensure!(
        sha256(&model_bytes) == identity.model_source_sha256,
        "M4 future OOS frozen model bytes changed"
    );
    let model: M4DualHeadProbabilityModel = serde_json::from_slice(&model_bytes)?;
    validate_m4_dual_head_model(&model)?;
    ensure!(
        model.artifact_sha256 == identity.model_artifact_sha256,
        "M4 future OOS frozen model identity changed"
    );

    let existing = state.events.iter().map(event_key).collect::<BTreeSet<_>>();
    let mut additions = Vec::new();
    for source_event in &source.events {
        if source_event.target_settlement_ms <= identity.oos_start_ms || source_event.actionable {
            continue;
        }
        for candidate in [M2Candidate::M2ZMomentum, M2Candidate::M3DistanceShadow] {
            let Some(candidate_state) = source_event.candidates.get(candidate.name()) else {
                continue;
            };
            let Some(prediction) = candidate_state.prediction.as_ref() else {
                continue;
            };
            if prediction.predicted_at_ms <= identity.oos_start_ms
                || prediction.predicted_at_ms > now_ms
            {
                continue;
            }
            ensure!(
                candidate_state.candidate == candidate
                    && prediction.candidate == candidate
                    && !candidate_state.actionable
                    && !prediction.actionable
                    && prediction.snapshot_time_ms <= prediction.scheduled_observation_ms
                    && prediction.predicted_at_ms < source_event.target_settlement_ms,
                "invalid causal M2 live prediction for M4 OOS"
            );
            let phase = candidate.phase();
            let (z_remaining, price_change_60s_bps, distance_to_strike_bps) = match candidate {
                M2Candidate::M2ZMomentum => {
                    ensure!(
                        prediction.feature_values.len() == 2,
                        "M4 OOS M2 features are incomplete"
                    );
                    (
                        Some(prediction.feature_values[0]),
                        Some(prediction.feature_values[1]),
                        None,
                    )
                }
                M2Candidate::M3DistanceShadow => {
                    ensure!(
                        prediction.feature_values.len() == 1,
                        "M4 OOS M3 features are incomplete"
                    );
                    (None, None, Some(prediction.feature_values[0]))
                }
                M2Candidate::M2ZOnly => unreachable!(),
            };
            ensure!(
                prediction
                    .feature_values
                    .iter()
                    .all(|value| value.is_finite()),
                "M4 OOS source features are non-finite"
            );
            let key = (
                source_event.event_cluster_id.clone(),
                phase,
                prediction.snapshot_time_ms,
                source_event.target_settlement_ms,
            );
            if existing.contains(&key) || additions.iter().any(|row| event_key(row) == key) {
                continue;
            }
            let input = M4DualHeadDatasetRow {
                event_cluster_id: source_event.event_cluster_id.clone(),
                phase,
                observation_time_ms: prediction.snapshot_time_ms,
                target_settlement_ms: source_event.target_settlement_ms,
                z_remaining,
                price_change_60s_bps,
                distance_to_strike_bps,
                actual_up: false,
                event_weight: 0.5,
                source_quality: M4RecoveryQuality::Exact,
                actionable: false,
            };
            let scored = predict_m4_dual_head_probability(&model, &input)?;
            additions.push(M4FutureOosEvent {
                event_cluster_id: input.event_cluster_id,
                phase,
                observation_time_ms: input.observation_time_ms,
                predicted_at_ms: prediction.predicted_at_ms,
                target_settlement_ms: input.target_settlement_ms,
                source_candidate: candidate,
                source_model_version: prediction.model_version.clone(),
                z_remaining,
                price_change_60s_bps,
                distance_to_strike_bps,
                up_probability: scored.up_probability,
                down_probability: scored.down_probability,
                actual_up: None,
                actionable: false,
            });
        }
    }
    let added_predictions = additions.len();
    state.events.append(&mut additions);
    state
        .events
        .sort_by(|left, right| event_key(left).cmp(&event_key(right)));
    let newly_settled = apply_settlements(&source, &mut state.events)?;
    state.prediction_rows = state.events.len();
    state.settled_rows = state
        .events
        .iter()
        .filter(|event| event.actual_up.is_some())
        .count();
    state.pending_rows = state.prediction_rows - state.settled_rows;
    state.latest_observation_ms = state
        .events
        .iter()
        .map(|event| event.observation_time_ms)
        .max();
    state.last_update_ms = Some(now_ms);
    let report = report_from_state(&state)?;
    persist_runtime(output_dir, &state, &report)?;
    Ok(M4FutureOosUpdateResult {
        state,
        report,
        added_predictions,
        newly_settled,
    })
}

pub fn update_m4_future_oos(output_dir: &Path) -> anyhow::Result<M4FutureOosUpdateResult> {
    update_m4_future_oos_at(output_dir, chrono::Utc::now().timestamp_millis())
}

fn report_from_state(state: &M4FutureOosState) -> anyhow::Result<M4FutureOosReport> {
    let diagnostics = diagnostics(&state.events)?;
    let paired_settled_events = paired_settled_events(&state.events);
    Ok(M4FutureOosReport {
        schema_version: REPORT_SCHEMA.to_string(),
        identity_sha256: state.identity_sha256.clone(),
        prediction_rows: state.prediction_rows,
        settled_rows: state.settled_rows,
        pending_rows: state.pending_rows,
        paired_settled_events,
        diagnostics,
        blockers: if state.settled_rows == 0 {
            vec!["future_oos_events_not_available".to_string()]
        } else {
            Vec::new()
        },
        actionable: false,
    })
}

fn apply_settlements(
    source: &crate::research::ten_minute_m2::M2LiveState,
    events: &mut [M4FutureOosEvent],
) -> anyhow::Result<usize> {
    let mut newly_settled = 0;
    for event in events {
        let Some(source_event) = source.events.iter().find(|candidate| {
            candidate.event_cluster_id == event.event_cluster_id
                && candidate.target_settlement_ms == event.target_settlement_ms
        }) else {
            continue;
        };
        let Some(settlement) = source_event.settlement.as_ref() else {
            continue;
        };
        ensure!(
            settlement.target_settlement_ms == event.target_settlement_ms
                && settlement.settlement_time_ms >= settlement.target_settlement_ms
                && settlement.lag_ms >= 0
                && settlement.strike_price == source_event.strike_price,
            "invalid M4 OOS source settlement"
        );
        let actual_up = match settlement.outcome {
            M2LiveOutcome::Up => true,
            M2LiveOutcome::Down => false,
            M2LiveOutcome::Flat => continue,
        };
        if let Some(existing) = event.actual_up {
            ensure!(existing == actual_up, "M4 future OOS settled label changed");
        } else {
            event.actual_up = Some(actual_up);
            newly_settled += 1;
        }
    }
    Ok(newly_settled)
}

fn diagnostics(events: &[M4FutureOosEvent]) -> anyhow::Result<Option<M4ProbabilityDiagnostics>> {
    let settled = events
        .iter()
        .filter(|event| event.actual_up.is_some())
        .collect::<Vec<_>>();
    if settled.is_empty() {
        return Ok(None);
    }
    let mut counts = std::collections::BTreeMap::<&str, usize>::new();
    for event in &settled {
        *counts.entry(event.event_cluster_id.as_str()).or_default() += 1;
    }
    let rows = settled
        .into_iter()
        .map(|event| M4ScoredRow {
            event_cluster_id: event.event_cluster_id.clone(),
            phase: event.phase,
            observation_time_ms: event.observation_time_ms,
            target_settlement_ms: event.target_settlement_ms,
            up_probability: event.up_probability,
            actual_up: event.actual_up.expect("settled rows filtered"),
            event_weight: 1.0 / counts[event.event_cluster_id.as_str()] as f64,
            session: "future_oos".to_string(),
            volatility_regime: "unclassified".to_string(),
        })
        .collect::<Vec<_>>();
    Ok(Some(m4_probability_diagnostics(&rows, 0.70)?))
}

fn paired_settled_events(events: &[M4FutureOosEvent]) -> usize {
    let mut phases = std::collections::BTreeMap::<&str, BTreeSet<M2Phase>>::new();
    for event in events.iter().filter(|event| event.actual_up.is_some()) {
        phases
            .entry(event.event_cluster_id.as_str())
            .or_default()
            .insert(event.phase);
    }
    phases.values().filter(|phases| phases.len() == 2).count()
}

fn persist_runtime(
    output_dir: &Path,
    state: &M4FutureOosState,
    report: &M4FutureOosReport,
) -> anyhow::Result<()> {
    write_events_csv(&output_dir.join(M4_FUTURE_EVENTS_FILE), &state.events)?;
    crate::storage::atomic_json::write_pretty_durable(
        &output_dir.join(M4_FUTURE_STATE_FILE),
        state,
    )?;
    crate::storage::atomic_json::write_pretty_durable(
        &output_dir.join(M4_FUTURE_REPORT_FILE),
        report,
    )
}

fn write_events_csv(path: &Path, events: &[M4FutureOosEvent]) -> anyhow::Result<()> {
    let temporary = path.with_extension("csv.pending");
    let mut file = fs::File::create(&temporary)?;
    writeln!(file, "{EVENTS_HEADER}")?;
    for event in events {
        let phase = match event.phase {
            M2Phase::M2 => "m2",
            M2Phase::M3 => "m3",
        };
        writeln!(
            file,
            "ten-minute-m4-future-oos-event.v1,{},{phase},{},{},{},{},{},{},{},{},{:.12},{:.12},{},{},false",
            crate::storage::csv::escape_field(&event.event_cluster_id),
            event.observation_time_ms,
            event.predicted_at_ms,
            event.target_settlement_ms,
            event.source_candidate.name(),
            crate::storage::csv::escape_field(&event.source_model_version),
            option_number(event.z_remaining),
            option_number(event.price_change_60s_bps),
            option_number(event.distance_to_strike_bps),
            event.up_probability,
            event.down_probability,
            event
                .actual_up
                .map_or_else(String::new, |value| value.to_string()),
            event.actual_up.is_some(),
        )?;
    }
    file.sync_all()?;
    fs::rename(temporary, path)?;
    Ok(())
}

fn option_number(value: Option<f64>) -> String {
    value.map_or_else(String::new, |value| value.to_string())
}

fn event_key(event: &M4FutureOosEvent) -> (String, M2Phase, i64, i64) {
    (
        event.event_cluster_id.clone(),
        event.phase,
        event.observation_time_ms,
        event.target_settlement_ms,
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
                    "M4 future OOS update is already running: {}",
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

pub fn load_m4_future_report(output_dir: &Path) -> anyhow::Result<M4FutureOosReport> {
    let report: M4FutureOosReport = load_json(&output_dir.join(M4_FUTURE_REPORT_FILE))?;
    ensure!(
        report.schema_version == REPORT_SCHEMA && !report.actionable,
        "invalid M4 future OOS report"
    );
    Ok(report)
}

fn validate_identity(identity: &M4FutureOosIdentity) -> anyhow::Result<()> {
    ensure!(
        identity.schema_version == IDENTITY_SCHEMA
            && identity.target_protocol == TARGET_PROTOCOL
            && identity.source_schema_version == M2_LIVE_SCHEMA_VERSION
            && identity.source_identity_sha256.starts_with("sha256:")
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
