use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, ensure};
use chrono::{Timelike, Utc};
use serde::{Deserialize, Serialize};

use crate::oos_kernel::sha256_hex;

use super::{
    FrozenM2ProbabilityModel, M2Candidate, M2CandidateTrainingReport, M2DatasetRow, M2Phase,
    M2ProbabilityMetrics, M2TrainingConfig, m2_probability_metrics, train_m2_candidate,
};

pub const RECONSTRUCTED_PRETRAIN_PROTOCOL_VERSION: &str = "ten_minute_binance_vision_replay.v1";

#[derive(Debug, Clone, PartialEq)]
pub struct ReconstructedPretrainingInput {
    pub source_path: PathBuf,
    pub source_sha256: String,
    pub protocol_version: String,
    pub source_quality: String,
    pub independent_events: usize,
    pub rows: Vec<M2DatasetRow>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReconstructedPretrainingPolicy {
    pub min_events: usize,
    pub initial_walk_forward_events: usize,
    pub walk_forward_fold_events: usize,
    pub embargo_events: usize,
    pub bootstrap_samples: usize,
    pub bootstrap_block_events: usize,
    pub seed: u64,
}

impl Default for ReconstructedPretrainingPolicy {
    fn default() -> Self {
        Self {
            min_events: 2_000,
            initial_walk_forward_events: 2_000,
            walk_forward_fold_events: 500,
            embargo_events: 6,
            bootstrap_samples: 2_000,
            bootstrap_block_events: 20,
            seed: 7_341_991,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReconstructedCandidatePretraining {
    pub model: FrozenM2ProbabilityModel,
    pub report: M2CandidateTrainingReport,
    pub walk_forward_slices: ReconstructedMetricSlices,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReconstructedMetricSlices {
    pub sessions: BTreeMap<String, M2ProbabilityMetrics>,
    pub volatility_regimes: BTreeMap<String, M2ProbabilityMetrics>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReconstructedPretrainingOutput {
    pub schema_version: String,
    pub source_path: PathBuf,
    pub source_sha256: String,
    pub source_quality: String,
    pub independent_events: usize,
    pub rows: usize,
    pub policy: ReconstructedPretrainingPolicy,
    pub candidates: Vec<ReconstructedCandidatePretraining>,
}

#[derive(Debug, Deserialize)]
struct ReplayDataset {
    schema_version: String,
    source_quality: String,
    events: Vec<ReplayEvent>,
}

#[derive(Debug, Deserialize)]
struct ReplayEvent {
    event_cluster_id: String,
    window_start_ms: i64,
    target_settlement_ms: i64,
    strike_price: f64,
    actual_up: bool,
    m0_remaining_volatility_bps: f64,
    source_quality: String,
    phases: ReplayPhases,
}

#[derive(Debug, Deserialize)]
struct ReplayPhases {
    m2: ReplayPhase,
    m3: ReplayPhase,
}

#[derive(Debug, Deserialize)]
struct ReplayPhase {
    phase: String,
    scheduled_observation_ms: i64,
    observation_time_ms: i64,
    snapshot_age_ms: i64,
    current_price: f64,
    distance_to_strike_bps: f64,
    remaining_secs: u32,
    z_remaining: f64,
    price_change_60s_bps: f64,
}

pub fn load_reconstructed_pretraining_rows(
    path: &Path,
) -> anyhow::Result<ReconstructedPretrainingInput> {
    let bytes = fs::read(path)
        .with_context(|| format!("failed to read reconstructed dataset {}", path.display()))?;
    let dataset: ReplayDataset = serde_json::from_slice(&bytes)
        .with_context(|| format!("invalid reconstructed dataset {}", path.display()))?;
    ensure!(
        dataset.schema_version == RECONSTRUCTED_PRETRAIN_PROTOCOL_VERSION,
        "unsupported reconstructed dataset schema `{}`",
        dataset.schema_version
    );
    ensure!(
        dataset.source_quality == "reconstructed",
        "reconstructed pretraining requires source_quality=reconstructed"
    );
    ensure!(!dataset.events.is_empty(), "reconstructed dataset is empty");
    let mut windows = BTreeSet::new();
    let mut previous_window = None;
    let mut rows = Vec::with_capacity(dataset.events.len() * 2);
    for event in &dataset.events {
        ensure!(
            windows.insert(event.window_start_ms),
            "duplicate reconstructed window {}",
            event.window_start_ms
        );
        ensure!(
            previous_window.is_none_or(|previous| previous < event.window_start_ms),
            "reconstructed windows are not strictly increasing"
        );
        previous_window = Some(event.window_start_ms);
        validate_event(event)?;
        rows.push(convert_phase(event, M2Phase::M2, &event.phases.m2)?);
        rows.push(convert_phase(event, M2Phase::M3, &event.phases.m3)?);
    }
    Ok(ReconstructedPretrainingInput {
        source_path: path.to_path_buf(),
        source_sha256: sha256_hex(&bytes),
        protocol_version: dataset.schema_version,
        source_quality: dataset.source_quality,
        independent_events: dataset.events.len(),
        rows,
    })
}

pub fn pretrain_reconstructed_candidates(
    input: &ReconstructedPretrainingInput,
    policy: &ReconstructedPretrainingPolicy,
) -> anyhow::Result<ReconstructedPretrainingOutput> {
    ensure!(
        input.protocol_version == RECONSTRUCTED_PRETRAIN_PROTOCOL_VERSION
            && input.source_quality == "reconstructed",
        "invalid reconstructed pretraining input identity"
    );
    ensure!(
        input.independent_events * 2 == input.rows.len(),
        "reconstructed pretraining input is not fully paired"
    );
    let config = M2TrainingConfig {
        min_events: policy.min_events,
        initial_walk_forward_events: policy.initial_walk_forward_events,
        walk_forward_fold_events: policy.walk_forward_fold_events,
        embargo_events: policy.embargo_events,
        bootstrap_samples: policy.bootstrap_samples,
        bootstrap_block_events: policy.bootstrap_block_events,
        seed: policy.seed,
        ..M2TrainingConfig::default()
    };
    let protocol_hash = format!(
        "reconstructed:{}:{}",
        input.protocol_version, input.source_sha256
    );
    let candidates = M2Candidate::ALL
        .into_iter()
        .map(|candidate| {
            let output = train_m2_candidate(&input.rows, candidate, &protocol_hash, &config)?;
            let walk_forward_slices = build_metric_slices(
                &input.rows,
                candidate,
                &output.walk_forward_predictions,
                config.high_confidence_threshold,
            )?;
            Ok(ReconstructedCandidatePretraining {
                model: output.model,
                report: output.report,
                walk_forward_slices,
            })
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    Ok(ReconstructedPretrainingOutput {
        schema_version: "ten-minute-reconstructed-pretraining.v1".to_string(),
        source_path: input.source_path.clone(),
        source_sha256: input.source_sha256.clone(),
        source_quality: input.source_quality.clone(),
        independent_events: input.independent_events,
        rows: input.rows.len(),
        policy: policy.clone(),
        candidates,
    })
}

fn build_metric_slices(
    rows: &[M2DatasetRow],
    candidate: M2Candidate,
    predictions: &[(i64, f64, bool)],
    high_confidence_threshold: f64,
) -> anyhow::Result<ReconstructedMetricSlices> {
    let by_time = rows
        .iter()
        .filter(|row| row.phase == candidate.phase())
        .map(|row| (row.observation_time_ms, row))
        .collect::<BTreeMap<_, _>>();
    let mut sessions = BTreeMap::<String, Vec<(i64, f64, bool)>>::new();
    let mut volatility = BTreeMap::<String, Vec<(i64, f64, bool)>>::new();
    for prediction in predictions {
        let row = by_time.get(&prediction.0).with_context(|| {
            format!("missing reconstructed row for prediction {}", prediction.0)
        })?;
        let hour = chrono::DateTime::<Utc>::from_timestamp_millis(row.observation_time_ms)
            .context("reconstructed prediction timestamp is invalid")?
            .hour();
        let session = match hour {
            0..=7 => "asia",
            8..=15 => "eu",
            _ => "us",
        };
        let regime = if row.m0_remaining_volatility_bps < 15.0 {
            "low"
        } else if row.m0_remaining_volatility_bps < 30.0 {
            "medium"
        } else {
            "high"
        };
        sessions
            .entry(session.to_string())
            .or_default()
            .push(*prediction);
        volatility
            .entry(regime.to_string())
            .or_default()
            .push(*prediction);
    }
    Ok(ReconstructedMetricSlices {
        sessions: score_groups(sessions, high_confidence_threshold)?,
        volatility_regimes: score_groups(volatility, high_confidence_threshold)?,
    })
}

fn score_groups(
    groups: BTreeMap<String, Vec<(i64, f64, bool)>>,
    high_confidence_threshold: f64,
) -> anyhow::Result<BTreeMap<String, M2ProbabilityMetrics>> {
    groups
        .into_iter()
        .map(|(name, predictions)| {
            Ok((
                name,
                m2_probability_metrics(&predictions, high_confidence_threshold)?,
            ))
        })
        .collect()
}

fn validate_event(event: &ReplayEvent) -> anyhow::Result<()> {
    ensure!(
        !event.event_cluster_id.is_empty(),
        "reconstructed event id is empty"
    );
    ensure!(
        event.target_settlement_ms == event.window_start_ms + 600_000,
        "reconstructed settlement boundary is invalid"
    );
    ensure!(
        event.source_quality == "reconstructed",
        "reconstructed event quality is invalid"
    );
    ensure!(
        event.strike_price.is_finite() && event.strike_price > 0.0,
        "reconstructed strike price is invalid"
    );
    ensure!(
        event.m0_remaining_volatility_bps.is_finite() && event.m0_remaining_volatility_bps > 0.0,
        "reconstructed remaining volatility is invalid"
    );
    Ok(())
}

fn convert_phase(
    event: &ReplayEvent,
    phase: M2Phase,
    replay: &ReplayPhase,
) -> anyhow::Result<M2DatasetRow> {
    let phase_name = match phase {
        M2Phase::M2 => "m2",
        M2Phase::M3 => "m3",
    };
    let scheduled_ms = event.window_start_ms + phase.elapsed_ms();
    ensure!(
        replay.phase == phase_name,
        "reconstructed phase name mismatch"
    );
    ensure!(
        replay.scheduled_observation_ms == scheduled_ms
            && replay.observation_time_ms <= scheduled_ms
            && replay.snapshot_age_ms == scheduled_ms - replay.observation_time_ms
            && (0..=2_000).contains(&replay.snapshot_age_ms),
        "reconstructed phase clock is invalid"
    );
    ensure!(
        replay.remaining_secs == phase.remaining_secs(),
        "reconstructed remaining horizon is invalid"
    );
    ensure!(
        replay.current_price.is_finite()
            && replay.current_price > 0.0
            && replay.distance_to_strike_bps.is_finite()
            && replay.z_remaining.is_finite()
            && replay.price_change_60s_bps.is_finite(),
        "reconstructed phase contains invalid numeric data"
    );
    Ok(M2DatasetRow {
        event_cluster_id: event.event_cluster_id.clone(),
        phase,
        window_start_ms: event.window_start_ms,
        observation_time_ms: replay.observation_time_ms,
        observation_id: format!("reconstructed:{}:{phase_name}", event.window_start_ms),
        target_settlement_ms: event.target_settlement_ms,
        strike_price: event.strike_price,
        current_price: replay.current_price,
        distance_to_strike_bps: replay.distance_to_strike_bps,
        m0_remaining_volatility_bps: event.m0_remaining_volatility_bps,
        remaining_secs: replay.remaining_secs,
        z_remaining: replay.z_remaining,
        price_change_60s_bps: Some(replay.price_change_60s_bps),
        actual_up: event.actual_up,
    })
}
