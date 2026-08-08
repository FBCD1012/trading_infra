use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use anyhow::{Context, ensure};
use chrono::{TimeZone, Timelike, Utc};
use serde::{Deserialize, Serialize};

use crate::{config::CrossMarketFusionGovernanceConfig, features::poly_two_leg_time::SamplePhase};

pub const CROSS_MARKET_FUSION_STATE_SCHEMA_VERSION: &str = "cross-market-fusion-state.v2";
const TWO_HOURS_MS: i64 = 7_200_000;
const LOCK_STALE_AFTER: Duration = Duration::from_secs(30 * 60);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FusionDataset {
    Calibration,
    FutureValidation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FusionGovernanceStage {
    CollectingCalibration,
    MarkovFrozen,
    FusionTraining,
    FutureValidating,
    QualifiedForReview,
    RejectedByEvidence,
    DriftBlocked,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FusionVersionBinding {
    pub markov_model_version: String,
    pub binance_model_version: String,
    pub fusion_model_version: String,
    pub feature_version: String,
    pub time_protocol_version: String,
    pub payout_version: String,
    pub sample_schema_version: String,
    pub markout_schema_version: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FusionGovernanceObservation {
    pub event_id: String,
    pub sample_time_ms: i64,
    pub phase: SamplePhase,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FusionValidationEvidence {
    pub eligible_fused_events: usize,
    pub eligible_action_events: usize,
    pub eligible_complete_windows: usize,
    pub fused_ece: Option<f64>,
    pub fused_brier: Option<f64>,
    pub benchmark_brier: BTreeMap<String, f64>,
    pub event_payoff_ev_ci_lower_r: Option<f64>,
    pub edge_vs_baseline_ci_lower_r: Option<f64>,
    pub positive_edge_window_ratio: Option<f64>,
    pub drift_detected: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FusionWindowUpdate {
    pub window_id: String,
    pub window_start_ms: i64,
    pub window_end_ms: i64,
    pub finalized_at_ms: i64,
    pub dataset: FusionDataset,
    pub expected_event_ids: BTreeSet<String>,
    pub observations: Vec<FusionGovernanceObservation>,
    pub evidence: Option<FusionValidationEvidence>,
    pub versions: FusionVersionBinding,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessedFusionWindow {
    pub window_start_ms: i64,
    pub window_end_ms: i64,
    pub finalized_at_ms: i64,
    pub dataset: FusionDataset,
    pub update_hash: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CrossMarketFusionState {
    pub schema_version: String,
    pub stage: FusionGovernanceStage,
    pub calibration_events: BTreeMap<String, i64>,
    pub validation_events: BTreeSet<String>,
    pub calibration_utc_sessions: BTreeMap<String, BTreeSet<String>>,
    pub complete_validation_windows: usize,
    pub processed_windows: BTreeMap<String, ProcessedFusionWindow>,
    pub version_binding: Option<FusionVersionBinding>,
    pub state_hash: String,
    pub latest_evidence: Option<FusionValidationEvidence>,
    pub blockers: Vec<String>,
    pub paper_eligible: bool,
    pub live_eligible: bool,
}

impl Default for CrossMarketFusionState {
    fn default() -> Self {
        Self {
            schema_version: CROSS_MARKET_FUSION_STATE_SCHEMA_VERSION.to_string(),
            stage: FusionGovernanceStage::CollectingCalibration,
            calibration_events: BTreeMap::new(),
            validation_events: BTreeSet::new(),
            calibration_utc_sessions: BTreeMap::new(),
            complete_validation_windows: 0,
            processed_windows: BTreeMap::new(),
            version_binding: None,
            state_hash: String::new(),
            latest_evidence: None,
            blockers: Vec::new(),
            paper_eligible: false,
            live_eligible: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FusionGovernanceReport {
    pub stage: FusionGovernanceStage,
    pub calibration_events: usize,
    pub validation_events: usize,
    pub complete_validation_windows: usize,
    pub state_hash: String,
    pub blockers: Vec<String>,
    pub paper_eligible: bool,
    pub live_eligible: bool,
}

pub struct FusionStateLock {
    path: PathBuf,
}

impl Drop for FusionStateLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

pub fn apply_fusion_window(
    state: &mut CrossMarketFusionState,
    config: &CrossMarketFusionGovernanceConfig,
    update: &FusionWindowUpdate,
) -> anyhow::Result<FusionGovernanceReport> {
    ensure!(config.enabled, "cross-market fusion governance is disabled");
    ensure!(
        !config.auto_register_paper && !config.auto_register_live,
        "automatic Paper or Live registration is forbidden"
    );
    validate_window(update)?;
    let update_hash = update_hash(update);
    if let Some(processed) = state.processed_windows.get(&update.window_id) {
        ensure!(
            processed.window_start_ms == update.window_start_ms
                && processed.window_end_ms == update.window_end_ms
                && processed.update_hash == update_hash,
            "processed fusion window `{}` changed after finalization",
            update.window_id
        );
        return Ok(report(state));
    }

    ensure!(
        state.schema_version == CROSS_MARKET_FUSION_STATE_SCHEMA_VERSION,
        "unsupported fusion state schema `{}`",
        state.schema_version
    );
    if let Some(binding) = &state.version_binding {
        if binding != &update.versions {
            state.stage = FusionGovernanceStage::DriftBlocked;
            state.blockers = vec!["version_binding_changed".to_string()];
            return Ok(report(state));
        }
    } else {
        state.state_hash = fusion_state_hash(&update.versions);
        state.version_binding = Some(update.versions.clone());
    }

    for event_id in &update.expected_event_ids {
        ensure!(
            !state.calibration_events.contains_key(event_id)
                && !state.validation_events.contains(event_id),
            "event `{event_id}` was already consumed by another fusion dataset"
        );
    }

    match update.dataset {
        FusionDataset::Calibration => {
            for event_id in &update.expected_event_ids {
                let event_time_ms = update
                    .observations
                    .iter()
                    .filter(|row| &row.event_id == event_id)
                    .map(|row| row.sample_time_ms)
                    .min()
                    .context("calibration event has no observations")?;
                state
                    .calibration_events
                    .insert(event_id.clone(), event_time_ms);
                state
                    .calibration_utc_sessions
                    .entry(utc_session(event_time_ms))
                    .or_default()
                    .insert(event_id.clone());
            }
        }
        FusionDataset::FutureValidation => {
            state
                .validation_events
                .extend(update.expected_event_ids.iter().cloned());
            state.complete_validation_windows += 1;
            state.latest_evidence = update.evidence.clone();
        }
    }
    state.processed_windows.insert(
        update.window_id.clone(),
        ProcessedFusionWindow {
            window_start_ms: update.window_start_ms,
            window_end_ms: update.window_end_ms,
            finalized_at_ms: update.finalized_at_ms,
            dataset: update.dataset,
            update_hash,
        },
    );
    evaluate_stage(state, config, update.dataset);
    Ok(report(state))
}

pub fn fusion_state_hash(binding: &FusionVersionBinding) -> String {
    stable_hash(&format!(
        "{}|{}|{}|{}|{}|{}|{}|{}",
        binding.markov_model_version,
        binding.binance_model_version,
        binding.fusion_model_version,
        binding.feature_version,
        binding.time_protocol_version,
        binding.payout_version,
        binding.sample_schema_version,
        binding.markout_schema_version,
    ))
}

pub fn activate_frozen_fusion_models(
    state: &mut CrossMarketFusionState,
    markov_model_version: String,
    binance_model_version: String,
    fusion_model_version: String,
) -> anyhow::Result<FusionGovernanceReport> {
    ensure!(
        state.stage == FusionGovernanceStage::MarkovFrozen,
        "fusion models can only be activated after calibration gates pass"
    );
    let binding = state
        .version_binding
        .as_mut()
        .context("fusion state has no version binding")?;
    ensure!(
        !markov_model_version.is_empty()
            && !binance_model_version.is_empty()
            && !fusion_model_version.is_empty(),
        "frozen model versions must be non-empty"
    );
    binding.markov_model_version = markov_model_version;
    binding.binance_model_version = binance_model_version;
    binding.fusion_model_version = fusion_model_version;
    state.state_hash = fusion_state_hash(binding);
    state.stage = FusionGovernanceStage::FutureValidating;
    state.blockers = vec!["future_validation_required".to_string()];
    Ok(report(state))
}

pub fn wait_for_fusion_training_inputs(
    state: &mut CrossMarketFusionState,
    blockers: Vec<String>,
) -> anyhow::Result<FusionGovernanceReport> {
    ensure!(
        !blockers.is_empty(),
        "fusion training waiting state requires at least one blocker"
    );
    state.stage = FusionGovernanceStage::FusionTraining;
    state.blockers = blockers;
    state.paper_eligible = false;
    state.live_eligible = false;
    Ok(report(state))
}

pub fn load_fusion_state(path: &Path) -> anyhow::Result<CrossMarketFusionState> {
    if !path.exists() {
        return Ok(CrossMarketFusionState::default());
    }
    let bytes = fs::read(path)
        .with_context(|| format!("failed to read fusion state {}", path.display()))?;
    let state: CrossMarketFusionState = serde_json::from_slice(&bytes)
        .with_context(|| format!("failed to parse fusion state {}", path.display()))?;
    ensure!(
        state.schema_version == CROSS_MARKET_FUSION_STATE_SCHEMA_VERSION,
        "unsupported fusion state schema `{}`",
        state.schema_version
    );
    Ok(state)
}

pub fn persist_fusion_state_atomic(
    path: &Path,
    state: &CrossMarketFusionState,
) -> anyhow::Result<()> {
    ensure!(
        state.schema_version == CROSS_MARKET_FUSION_STATE_SCHEMA_VERSION,
        "refusing to persist unsupported fusion state schema"
    );
    crate::storage::atomic_json::write_pretty_durable(path, state)
}

pub fn persist_fusion_report_atomic(
    path: &Path,
    report: &FusionGovernanceReport,
) -> anyhow::Result<()> {
    crate::storage::atomic_json::write_pretty_durable(path, report)
}

pub fn acquire_fusion_state_lock(state_path: &Path) -> anyhow::Result<FusionStateLock> {
    if let Some(parent) = state_path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)?;
    }
    let lock_path = state_path.with_file_name(format!(
        "{}.lock",
        state_path
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or("cross-market-fusion-state.json")
    ));
    for _ in 0..2 {
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&lock_path)
        {
            Ok(mut file) => {
                writeln!(
                    file,
                    "pid={} acquired_at_ms={}",
                    std::process::id(),
                    Utc::now().timestamp_millis()
                )?;
                file.sync_all()?;
                return Ok(FusionStateLock { path: lock_path });
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                let stale = fs::metadata(&lock_path)
                    .and_then(|metadata| metadata.modified())
                    .ok()
                    .and_then(|modified| SystemTime::now().duration_since(modified).ok())
                    .is_some_and(|age| age > LOCK_STALE_AFTER);
                if stale {
                    fs::remove_file(&lock_path)?;
                    continue;
                }
                anyhow::bail!("fusion state {} is already locked", state_path.display());
            }
            Err(error) => return Err(error.into()),
        }
    }
    anyhow::bail!(
        "failed to acquire fusion state lock {}",
        state_path.display()
    )
}

fn validate_window(update: &FusionWindowUpdate) -> anyhow::Result<()> {
    ensure!(!update.window_id.is_empty(), "fusion window id is empty");
    ensure!(
        update.window_end_ms - update.window_start_ms == TWO_HOURS_MS,
        "fusion validation window must be exactly two hours"
    );
    ensure!(
        update.finalized_at_ms >= update.window_end_ms,
        "fusion window was finalized before its end"
    );
    ensure!(
        !update.expected_event_ids.is_empty(),
        "fusion window has no expected events"
    );
    let expected_phases = BTreeSet::from([
        SamplePhase::M0,
        SamplePhase::M3,
        SamplePhase::M5,
        SamplePhase::M8,
    ]);
    let mut by_event = BTreeMap::<String, BTreeSet<SamplePhase>>::new();
    for row in &update.observations {
        ensure!(
            update.expected_event_ids.contains(&row.event_id),
            "unexpected event `{}` in fusion window",
            row.event_id
        );
        ensure!(
            row.sample_time_ms >= update.window_start_ms
                && row.sample_time_ms < update.window_end_ms,
            "fusion observation is outside the declared window"
        );
        by_event
            .entry(row.event_id.clone())
            .or_default()
            .insert(row.phase);
    }
    for event_id in &update.expected_event_ids {
        ensure!(
            by_event.get(event_id) == Some(&expected_phases),
            "event `{event_id}` has incomplete phases; expected M0/M3/M5/M8"
        );
    }
    Ok(())
}

fn evaluate_stage(
    state: &mut CrossMarketFusionState,
    config: &CrossMarketFusionGovernanceConfig,
    dataset: FusionDataset,
) {
    if state
        .latest_evidence
        .as_ref()
        .is_some_and(|evidence| evidence.drift_detected)
    {
        state.stage = FusionGovernanceStage::DriftBlocked;
        state.blockers = vec!["feature_or_probability_drift_detected".to_string()];
        return;
    }
    let calibration_blockers = calibration_blockers(state, config);
    if !calibration_blockers.is_empty() {
        state.stage = FusionGovernanceStage::CollectingCalibration;
        state.blockers = calibration_blockers;
        return;
    }
    if dataset == FusionDataset::Calibration {
        state.stage = FusionGovernanceStage::MarkovFrozen;
        state.blockers.clear();
        return;
    }

    let mut blockers = Vec::new();
    let evidence = state.latest_evidence.as_ref();
    if evidence.map_or(0, |item| item.eligible_fused_events) < config.min_future_events {
        blockers.push(format!(
            "eligible_fused_events<{}",
            config.min_future_events
        ));
    }
    if evidence.map_or(0, |item| item.eligible_action_events) < config.min_future_events {
        blockers.push(format!(
            "eligible_action_events<{}",
            config.min_future_events
        ));
    }
    if evidence.map_or(0, |item| item.eligible_complete_windows) < config.min_future_windows {
        blockers.push(format!(
            "eligible_future_windows<{}",
            config.min_future_windows
        ));
    }
    if !blockers.is_empty() {
        state.stage = FusionGovernanceStage::FutureValidating;
        state.blockers = blockers;
        return;
    }
    blockers.extend(evidence_blockers(state.latest_evidence.as_ref(), config));
    if blockers.is_empty() {
        state.stage = FusionGovernanceStage::QualifiedForReview;
    } else {
        state.stage = FusionGovernanceStage::RejectedByEvidence;
    }
    state.blockers = blockers;
}

fn calibration_blockers(
    state: &CrossMarketFusionState,
    config: &CrossMarketFusionGovernanceConfig,
) -> Vec<String> {
    let mut blockers = Vec::new();
    if state.calibration_events.len() < config.min_calibration_events {
        blockers.push(format!(
            "calibration_events<{}",
            config.min_calibration_events
        ));
    }
    let coverage_hours = match (
        state.calibration_events.values().min(),
        state.calibration_events.values().max(),
    ) {
        (Some(first), Some(last)) => last.saturating_sub(*first) as f64 / 3_600_000.0,
        _ => 0.0,
    };
    if coverage_hours < config.min_calibration_hours as f64 {
        blockers.push(format!(
            "calibration_hours<{}",
            config.min_calibration_hours
        ));
    }
    for session in ["utc_00_06", "utc_06_12", "utc_12_18", "utc_18_24"] {
        let count = state
            .calibration_utc_sessions
            .get(session)
            .map_or(0, BTreeSet::len);
        if count < config.min_events_per_utc_session {
            blockers.push(format!(
                "{session}_events<{}",
                config.min_events_per_utc_session
            ));
        }
    }
    blockers
}

fn evidence_blockers(
    evidence: Option<&FusionValidationEvidence>,
    config: &CrossMarketFusionGovernanceConfig,
) -> Vec<String> {
    let Some(evidence) = evidence else {
        return vec!["future_validation_evidence_missing".to_string()];
    };
    let mut blockers = Vec::new();
    match evidence.fused_ece {
        Some(value) if value <= config.max_ece => {}
        Some(_) => blockers.push(format!("ece>{:.4}", config.max_ece)),
        None => blockers.push("ece_missing".to_string()),
    }
    if let Some(fused_brier) = evidence.fused_brier {
        for benchmark in ["base_rate", "poly_only", "binance_only", "logistic"] {
            match evidence.benchmark_brier.get(benchmark) {
                Some(value) if fused_brier < *value => {}
                Some(_) => blockers.push(format!(
                    "fused_brier_not_better_than_{}",
                    benchmark.replace("_only", "")
                )),
                None => blockers.push(format!("{benchmark}_brier_missing")),
            }
        }
    } else {
        blockers.push("fused_brier_missing".to_string());
    }
    if config.require_positive_ev_ci_lower
        && evidence
            .event_payoff_ev_ci_lower_r
            .is_none_or(|value| value <= 0.0)
    {
        blockers.push("event_payoff_ev_ci_not_positive".to_string());
    }
    if config.require_positive_edge_ci_lower
        && evidence
            .edge_vs_baseline_ci_lower_r
            .is_none_or(|value| value <= 0.0)
    {
        blockers.push("edge_vs_baseline_ci_not_positive".to_string());
    }
    match evidence.positive_edge_window_ratio {
        Some(value) if value >= config.min_positive_edge_window_ratio => {}
        Some(_) => blockers.push(format!(
            "positive_edge_window_ratio<{:.4}",
            config.min_positive_edge_window_ratio
        )),
        None => blockers.push("positive_edge_window_ratio_missing".to_string()),
    }
    blockers.sort();
    blockers.dedup();
    blockers
}

fn utc_session(timestamp_ms: i64) -> String {
    let hour = Utc
        .timestamp_millis_opt(timestamp_ms)
        .single()
        .map_or(0, |time| time.hour());
    match hour {
        0..=5 => "utc_00_06",
        6..=11 => "utc_06_12",
        12..=17 => "utc_12_18",
        _ => "utc_18_24",
    }
    .to_string()
}

fn update_hash(update: &FusionWindowUpdate) -> String {
    let observations = update
        .observations
        .iter()
        .map(|row| format!("{}:{}:{:?}", row.event_id, row.sample_time_ms, row.phase))
        .collect::<Vec<_>>()
        .join("|");
    let expected_event_ids = update
        .expected_event_ids
        .iter()
        .cloned()
        .collect::<Vec<_>>()
        .join("|");
    let evidence = serde_json::to_string(&update.evidence).unwrap_or_else(|_| "invalid".into());
    stable_hash(&format!(
        "{}|{}|{}|{}|{:?}|{}|{}|{}|{}",
        update.window_id,
        update.window_start_ms,
        update.window_end_ms,
        update.finalized_at_ms,
        update.dataset,
        fusion_state_hash(&update.versions),
        expected_event_ids,
        observations,
        evidence
    ))
}

fn report(state: &CrossMarketFusionState) -> FusionGovernanceReport {
    FusionGovernanceReport {
        stage: state.stage,
        calibration_events: state.calibration_events.len(),
        validation_events: state.validation_events.len(),
        complete_validation_windows: state.complete_validation_windows,
        state_hash: state.state_hash.clone(),
        blockers: state.blockers.clone(),
        paper_eligible: false,
        live_eligible: false,
    }
}

fn stable_hash(value: &str) -> String {
    let mut hash = 0xcbf29ce484222325_u64;
    for byte in value.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}
