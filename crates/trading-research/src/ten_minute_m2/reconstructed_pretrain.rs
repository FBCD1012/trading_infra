use std::{collections::BTreeSet, fs, path::{Path, PathBuf}};

use anyhow::{Context, ensure};
use serde::Deserialize;

use crate::oos_kernel::sha256_hex;

use super::{M2DatasetRow, M2Phase};

pub const RECONSTRUCTED_PRETRAIN_PROTOCOL_VERSION: &str =
    "ten_minute_binance_vision_replay.v1";

#[derive(Debug, Clone, PartialEq)]
pub struct ReconstructedPretrainingInput {
    pub source_path: PathBuf,
    pub source_sha256: String,
    pub protocol_version: String,
    pub source_quality: String,
    pub independent_events: usize,
    pub rows: Vec<M2DatasetRow>,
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
        event.m0_remaining_volatility_bps.is_finite()
            && event.m0_remaining_volatility_bps > 0.0,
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
    ensure!(replay.phase == phase_name, "reconstructed phase name mismatch");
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
