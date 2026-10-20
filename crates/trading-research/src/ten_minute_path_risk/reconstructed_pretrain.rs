use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{BufReader, Read},
    path::{Path, PathBuf},
};

use anyhow::{ensure, Context};
use flate2::read::GzDecoder;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::{
    PathRiskDataset, PathRiskDatasetManifest, PathRiskDatasetRow, PathRiskPathPoint, PathRiskPhase,
    PathRiskSourceProvenance, PATH_RISK_FEATURE_NAMES,
};

pub const RECONSTRUCTED_PATH_PROTOCOL_VERSION: &str = "ten_minute_binance_vision_path_replay.v1";

#[derive(Debug, Deserialize)]
struct ReplayDataset {
    schema_version: String,
    source_quality: String,
    actionable: bool,
    events: Vec<ReplayEvent>,
}

#[derive(Debug, Deserialize)]
struct ReplayEvent {
    event_cluster_id: String,
    window_start_ms: i64,
    target_settlement_ms: i64,
    source_quality: String,
    actionable: bool,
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
    observation_time_ms: i64,
    current_price: f64,
    price_change_bps: BTreeMap<String, f64>,
    max_up_bps: f64,
    max_down_bps: f64,
    max_up_offset_ms: i64,
    max_down_offset_ms: i64,
    path_points: Vec<PathRiskPathPoint>,
}

pub fn load_reconstructed_path_risk_dataset(path: &Path) -> anyhow::Result<PathRiskDataset> {
    ensure!(path.is_file(), "reconstructed Path Risk dataset is missing");
    let source_sha = stream_sha256(path)?;
    let file = File::open(path)
        .with_context(|| format!("failed to open reconstructed dataset {}", path.display()))?;
    let reader: Box<dyn Read> = if path.extension().is_some_and(|value| value == "gz") {
        Box::new(GzDecoder::new(BufReader::new(file)))
    } else {
        Box::new(BufReader::new(file))
    };
    let replay: ReplayDataset = serde_json::from_reader(reader)
        .with_context(|| format!("invalid reconstructed dataset {}", path.display()))?;
    ensure!(
        replay.schema_version == RECONSTRUCTED_PATH_PROTOCOL_VERSION,
        "unsupported reconstructed Path Risk schema `{}`",
        replay.schema_version
    );
    ensure!(
        replay.source_quality == "reconstructed",
        "Path Risk pretraining requires source_quality=reconstructed"
    );
    ensure!(
        !replay.actionable,
        "reconstructed Path Risk dataset must be non-actionable"
    );
    ensure!(
        !replay.events.is_empty(),
        "reconstructed Path Risk dataset is empty"
    );

    let mut windows = BTreeSet::new();
    let mut rows = Vec::with_capacity(replay.events.len() * 2);
    let mut previous_target = None;
    for event in replay.events {
        ensure!(
            event.source_quality == "reconstructed" && !event.actionable,
            "reconstructed Path Risk event must be non-actionable"
        );
        ensure!(
            windows.insert(event.window_start_ms),
            "duplicate reconstructed Path Risk window {}",
            event.window_start_ms
        );
        ensure!(
            event.target_settlement_ms == event.window_start_ms + 600_000,
            "reconstructed Path Risk window boundary mismatch"
        );
        if let Some(previous) = previous_target {
            ensure!(
                event.target_settlement_ms > previous,
                "reconstructed Path Risk events are not strictly ordered"
            );
        }
        previous_target = Some(event.target_settlement_ms);
        let ReplayEvent {
            event_cluster_id,
            window_start_ms,
            target_settlement_ms,
            phases,
            ..
        } = event;
        rows.push(convert_phase(
            &event_cluster_id,
            window_start_ms,
            target_settlement_ms,
            phases.m2,
            PathRiskPhase::Seconds120,
        )?);
        rows.push(convert_phase(
            &event_cluster_id,
            window_start_ms,
            target_settlement_ms,
            phases.m3,
            PathRiskPhase::Seconds180,
        )?);
    }
    let first_time_ms = rows.iter().map(|row| row.observation_time_ms).min();
    let last_time_ms = rows.iter().map(|row| row.target_settlement_ms).max();
    let independent_windows = windows.len();
    let source = PathRiskSourceProvenance {
        path: path.to_path_buf(),
        sha256: source_sha,
        rows: independent_windows,
        first_time_ms,
        last_time_ms,
    };
    Ok(PathRiskDataset {
        manifest: PathRiskDatasetManifest {
            schema_version: super::PATH_RISK_DATASET_SCHEMA_VERSION.to_string(),
            feature_names: PATH_RISK_FEATURE_NAMES
                .iter()
                .map(ToString::to_string)
                .collect(),
            max_markout_lag_ms: 0,
            max_snapshot_age_ms: 2_000,
            max_anchor_delay_ms: 10_000,
            max_path_gap_ms: 0,
            input_markout_rows: rows.len(),
            input_microstructure_rows: 0,
            independent_windows,
            eligible_windows: independent_windows,
            dataset_cutoff_ms: last_time_ms,
            rejection_counts: BTreeMap::from([(
                "historical_reconstructed_not_future_oos".to_string(),
                independent_windows,
            )]),
            markout_source: source,
            microstructure_source: PathRiskSourceProvenance {
                path: PathBuf::from("unavailable-by-reconstructed-protocol"),
                sha256: "unavailable-by-reconstructed-protocol".to_string(),
                rows: 0,
                first_time_ms: None,
                last_time_ms: None,
            },
            actionable: false,
        },
        rows,
    })
}

fn convert_phase(
    event_cluster_id: &str,
    window_start_ms: i64,
    target_settlement_ms: i64,
    phase: ReplayPhase,
    expected: PathRiskPhase,
) -> anyhow::Result<PathRiskDatasetRow> {
    let expected_name = match expected {
        PathRiskPhase::Seconds120 => "m2",
        PathRiskPhase::Seconds180 => "m3",
    };
    ensure!(
        phase.phase == expected_name,
        "reconstructed Path Risk phase mismatch"
    );
    ensure!(
        phase.observation_time_ms >= window_start_ms
            && phase.observation_time_ms < target_settlement_ms,
        "reconstructed Path Risk observation is outside its window"
    );
    ensure!(
        phase.current_price.is_finite() && phase.current_price > 0.0,
        "reconstructed Path Risk observation price is invalid"
    );
    ensure!(
        !phase.path_points.is_empty(),
        "reconstructed Path Risk path is empty"
    );
    ensure!(
        phase
            .path_points
            .first()
            .is_some_and(|point| point.offset_ms == 0),
        "reconstructed Path Risk path must start at observation"
    );
    let horizon_ms = target_settlement_ms - phase.observation_time_ms;
    ensure!(
        phase
            .path_points
            .last()
            .is_some_and(|point| point.offset_ms == horizon_ms),
        "reconstructed Path Risk path must end at settlement boundary"
    );
    ensure!(
        phase
            .path_points
            .windows(2)
            .all(|pair| pair[0].offset_ms <= pair[1].offset_ms),
        "reconstructed Path Risk path is not ordered"
    );
    ensure!(
        phase.max_up_bps.is_finite()
            && phase.max_down_bps.is_finite()
            && phase.max_up_bps >= 0.0
            && phase.max_down_bps >= 0.0
            && phase.max_up_offset_ms >= 0
            && phase.max_down_offset_ms >= 0,
        "reconstructed Path Risk extrema are invalid"
    );
    let mut price_features = Vec::with_capacity(4);
    for seconds in ["10", "30", "60", "180"] {
        let value = *phase
            .price_change_bps
            .get(seconds)
            .with_context(|| format!("reconstructed Path Risk is missing {seconds}s feature"))?;
        ensure!(
            value.is_finite(),
            "reconstructed Path Risk feature is non-finite"
        );
        price_features.push(Some(value));
    }
    let mut feature_values = price_features;
    feature_values.resize(PATH_RISK_FEATURE_NAMES.len(), None);
    Ok(PathRiskDatasetRow {
        window_id: event_cluster_id.to_string(),
        phase: expected,
        window_start_ms,
        observation_time_ms: phase.observation_time_ms,
        observation_id: format!("{event_cluster_id}:{expected_name}"),
        target_settlement_ms,
        observation_price: phase.current_price,
        feature_names: PATH_RISK_FEATURE_NAMES
            .iter()
            .map(ToString::to_string)
            .collect(),
        feature_values,
        max_up_bps: phase.max_up_bps,
        max_down_bps: phase.max_down_bps,
        max_up_offset_ms: phase.max_up_offset_ms,
        max_down_offset_ms: phase.max_down_offset_ms,
        path_points: phase.path_points,
        actionable: false,
    })
}

fn stream_sha256(path: &Path) -> anyhow::Result<String> {
    let mut reader = BufReader::new(
        File::open(path).with_context(|| format!("failed to hash {}", path.display()))?,
    );
    let mut digest = Sha256::new();
    let mut buffer = [0_u8; 1024 * 1024];
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        digest.update(&buffer[..read]);
    }
    Ok(format!("sha256:{:x}", digest.finalize()))
}
