use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{BufReader, Read},
    path::Path,
};

use anyhow::{ensure, Context};
use flate2::read::GzDecoder;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

pub const PATH_RISK_V2_DATASET_SCHEMA_VERSION: &str = "ten_minute_path_risk_v2_dataset.v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PathRiskV2Phase {
    M2,
    M3,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathRiskV2HistoricalVariation {
    pub realized_variance: f64,
    pub positive_semivariance: f64,
    pub negative_semivariance: f64,
    pub bipower_variation: f64,
    pub jump_variation: f64,
    pub jump_ratio: f64,
    pub realized_quarticity: f64,
    pub trade_count: usize,
    pub aggressive_trade_imbalance: f64,
    pub high_low_range_bps: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathRiskV2Row {
    pub event_cluster_id: String,
    pub phase: PathRiskV2Phase,
    pub window_start_ms: i64,
    pub observation_time_ms: i64,
    pub target_settlement_ms: i64,
    pub actual_up: bool,
    pub strike_price: f64,
    pub current_price: f64,
    pub remaining_volatility_bps: f64,
    pub price_change_bps: BTreeMap<u32, f64>,
    pub variation_by_horizon_secs: BTreeMap<u32, Option<PathRiskV2HistoricalVariation>>,
    pub volatility_of_volatility: f64,
    pub trade_arrival_intensity_180s: f64,
    pub aggressive_trade_imbalance_180s: f64,
    pub high_low_range_180s_bps: f64,
    pub microstructure_features: Option<Value>,
    pub future_path_variation: PathRiskV2HistoricalVariation,
    pub max_up_bps: f64,
    pub max_down_bps: f64,
    pub max_up_offset_ms: i64,
    pub max_down_offset_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathRiskV2Dataset {
    pub schema_version: String,
    pub source_sha256: String,
    pub independent_windows: usize,
    pub rows: Vec<PathRiskV2Row>,
    pub actionable: bool,
}

#[derive(Debug, Deserialize)]
struct SourceManifest {
    protocol_version: String,
    source_quality: String,
    actionable: bool,
    accepted_events: usize,
    accepted_phase_rows: usize,
    artifact_sha256: BTreeMap<String, String>,
}

#[derive(Debug, Deserialize)]
struct SourceDataset {
    schema_version: String,
    source_quality: String,
    actionable: bool,
    events: Vec<SourceEvent>,
}

#[derive(Debug, Deserialize)]
struct SourceEvent {
    event_cluster_id: String,
    window_start_ms: i64,
    target_settlement_ms: i64,
    source_quality: String,
    actionable: bool,
    m0_remaining_volatility_bps: f64,
    actual_up: bool,
    strike_price: f64,
    phases: SourcePhases,
}

#[derive(Debug, Deserialize)]
struct SourcePhases {
    m2: SourcePhase,
    m3: SourcePhase,
}

#[derive(Debug, Deserialize)]
struct SourcePhase {
    phase: PathRiskV2Phase,
    observation_time_ms: i64,
    current_price: f64,
    price_change_bps: BTreeMap<u32, f64>,
    max_up_bps: f64,
    max_down_bps: f64,
    max_up_offset_ms: i64,
    max_down_offset_ms: i64,
    future_path_variation_v2: PathRiskV2HistoricalVariation,
    historical_features_v2: SourceHistoricalFeatures,
}

#[derive(Debug, Deserialize)]
struct SourceHistoricalFeatures {
    variation_by_horizon_secs: BTreeMap<u32, Option<PathRiskV2HistoricalVariation>>,
    volatility_of_volatility: f64,
    trade_arrival_intensity_180s: f64,
    aggressive_trade_imbalance_180s: f64,
    high_low_range_180s_bps: f64,
    microstructure_features: Option<Value>,
}

pub fn load_path_risk_v2_historical_dataset(
    dataset_path: &Path,
    manifest_path: &Path,
) -> anyhow::Result<PathRiskV2Dataset> {
    ensure!(dataset_path.is_file(), "Path Risk V2 dataset is missing");
    ensure!(
        manifest_path.is_file(),
        "Path Risk V2 source manifest is missing"
    );
    let manifest: SourceManifest = serde_json::from_reader(BufReader::new(
        File::open(manifest_path).with_context(|| {
            format!(
                "failed to open Path Risk V2 manifest {}",
                manifest_path.display()
            )
        })?,
    ))
    .with_context(|| format!("invalid Path Risk V2 manifest {}", manifest_path.display()))?;
    ensure!(
        manifest.protocol_version == PATH_RISK_V2_DATASET_SCHEMA_VERSION,
        "unsupported Path Risk V2 manifest protocol `{}`",
        manifest.protocol_version
    );
    ensure!(
        manifest.source_quality == "reconstructed" && !manifest.actionable,
        "Path Risk V2 historical manifest must be reconstructed and non-actionable"
    );

    let dataset_bytes = read_dataset_bytes(dataset_path)?;
    let source_sha256 = format!("{:x}", Sha256::digest(&dataset_bytes));
    let expected_sha256 = manifest
        .artifact_sha256
        .get("path_v2_dataset_v1.json")
        .context("Path Risk V2 manifest is missing dataset SHA-256")?;
    ensure!(
        &source_sha256 == expected_sha256,
        "Path Risk V2 dataset SHA-256 mismatch"
    );
    let source: SourceDataset = serde_json::from_slice(&dataset_bytes)
        .with_context(|| format!("invalid Path Risk V2 dataset {}", dataset_path.display()))?;
    ensure!(
        source.schema_version == PATH_RISK_V2_DATASET_SCHEMA_VERSION,
        "unsupported Path Risk V2 dataset schema `{}`",
        source.schema_version
    );
    ensure!(
        source.source_quality == "reconstructed" && !source.actionable,
        "Path Risk V2 historical dataset must be reconstructed and non-actionable"
    );
    ensure!(!source.events.is_empty(), "Path Risk V2 dataset is empty");
    ensure!(
        source.events.len() == manifest.accepted_events
            && source.events.len() * 2 == manifest.accepted_phase_rows,
        "Path Risk V2 manifest row counts do not match the dataset"
    );

    let mut windows = BTreeSet::new();
    let mut previous_window = None;
    let mut rows = Vec::with_capacity(source.events.len() * 2);
    for event in source.events {
        ensure!(
            event.source_quality == "reconstructed" && !event.actionable,
            "Path Risk V2 historical event must be reconstructed and non-actionable"
        );
        ensure!(
            event.target_settlement_ms == event.window_start_ms + 600_000,
            "Path Risk V2 window boundary mismatch"
        );
        ensure!(
            windows.insert(event.window_start_ms),
            "duplicate Path Risk V2 window {}",
            event.window_start_ms
        );
        if let Some(previous) = previous_window {
            ensure!(
                event.window_start_ms > previous,
                "Path Risk V2 events are not strictly ordered"
            );
        }
        previous_window = Some(event.window_start_ms);
        let SourceEvent {
            event_cluster_id,
            window_start_ms,
            target_settlement_ms,
            m0_remaining_volatility_bps,
            actual_up,
            strike_price,
            phases,
            ..
        } = event;
        ensure!(
            m0_remaining_volatility_bps.is_finite() && m0_remaining_volatility_bps > 0.0,
            "Path Risk V2 remaining volatility must be finite and positive"
        );
        rows.push(convert_phase(
            &event_cluster_id,
            window_start_ms,
            target_settlement_ms,
            m0_remaining_volatility_bps,
            actual_up,
            strike_price,
            PathRiskV2Phase::M2,
            phases.m2,
        )?);
        rows.push(convert_phase(
            &event_cluster_id,
            window_start_ms,
            target_settlement_ms,
            m0_remaining_volatility_bps,
            actual_up,
            strike_price,
            PathRiskV2Phase::M3,
            phases.m3,
        )?);
    }

    Ok(PathRiskV2Dataset {
        schema_version: PATH_RISK_V2_DATASET_SCHEMA_VERSION.to_string(),
        source_sha256,
        independent_windows: windows.len(),
        rows,
        actionable: false,
    })
}

fn convert_phase(
    event_cluster_id: &str,
    window_start_ms: i64,
    target_settlement_ms: i64,
    remaining_volatility_bps: f64,
    actual_up: bool,
    strike_price: f64,
    expected_phase: PathRiskV2Phase,
    source: SourcePhase,
) -> anyhow::Result<PathRiskV2Row> {
    ensure!(
        source.phase == expected_phase,
        "Path Risk V2 phase contract mismatch"
    );
    ensure!(
        source.observation_time_ms > window_start_ms
            && source.observation_time_ms < target_settlement_ms,
        "Path Risk V2 observation is outside its window"
    );
    ensure!(
        source.current_price.is_finite() && source.current_price > 0.0,
        "Path Risk V2 observation price must be finite and positive"
    );
    ensure!(
        source.max_up_bps.is_finite()
            && source.max_up_bps >= 0.0
            && source.max_down_bps.is_finite()
            && source.max_down_bps >= 0.0,
        "Path Risk V2 path labels must be finite and non-negative"
    );
    let horizon_ms = target_settlement_ms - source.observation_time_ms;
    ensure!(
        (0..=horizon_ms).contains(&source.max_up_offset_ms)
            && (0..=horizon_ms).contains(&source.max_down_offset_ms),
        "Path Risk V2 path label offset is outside the remaining horizon"
    );
    ensure!(
        [10_u32, 30, 60, 180]
            .iter()
            .all(|horizon| source.price_change_bps.contains_key(horizon)
                && source
                    .historical_features_v2
                    .variation_by_horizon_secs
                    .contains_key(horizon)),
        "Path Risk V2 historical feature horizons are incomplete"
    );
    ensure!(
        source
            .price_change_bps
            .values()
            .all(|value| value.is_finite()),
        "Path Risk V2 price changes must be finite"
    );
    ensure!(
        source
            .historical_features_v2
            .microstructure_features
            .is_none(),
        "historical V2 rows cannot contain microstructure features"
    );
    validate_historical_features(&source.historical_features_v2)?;
    validate_variation(&source.future_path_variation_v2)?;
    ensure!(
        strike_price.is_finite() && strike_price > 0.0,
        "Path Risk V2 strike price must be finite and positive"
    );

    Ok(PathRiskV2Row {
        event_cluster_id: event_cluster_id.to_string(),
        phase: expected_phase,
        window_start_ms,
        observation_time_ms: source.observation_time_ms,
        target_settlement_ms,
        actual_up,
        strike_price,
        current_price: source.current_price,
        remaining_volatility_bps,
        price_change_bps: source.price_change_bps,
        variation_by_horizon_secs: source.historical_features_v2.variation_by_horizon_secs,
        volatility_of_volatility: source.historical_features_v2.volatility_of_volatility,
        trade_arrival_intensity_180s: source.historical_features_v2.trade_arrival_intensity_180s,
        aggressive_trade_imbalance_180s: source
            .historical_features_v2
            .aggressive_trade_imbalance_180s,
        high_low_range_180s_bps: source.historical_features_v2.high_low_range_180s_bps,
        microstructure_features: source.historical_features_v2.microstructure_features,
        future_path_variation: source.future_path_variation_v2,
        max_up_bps: source.max_up_bps,
        max_down_bps: source.max_down_bps,
        max_up_offset_ms: source.max_up_offset_ms,
        max_down_offset_ms: source.max_down_offset_ms,
    })
}

fn validate_historical_features(features: &SourceHistoricalFeatures) -> anyhow::Result<()> {
    ensure!(
        features.volatility_of_volatility.is_finite()
            && features.volatility_of_volatility >= 0.0
            && features.trade_arrival_intensity_180s.is_finite()
            && features.trade_arrival_intensity_180s >= 0.0
            && features.aggressive_trade_imbalance_180s.is_finite()
            && (-1.0..=1.0).contains(&features.aggressive_trade_imbalance_180s)
            && features.high_low_range_180s_bps.is_finite()
            && features.high_low_range_180s_bps >= 0.0,
        "Path Risk V2 aggregate historical features are invalid"
    );
    ensure!(
        features
            .variation_by_horizon_secs
            .get(&180)
            .is_some_and(Option::is_some),
        "Path Risk V2 requires a 180-second variation feature"
    );
    for variation in features.variation_by_horizon_secs.values().flatten() {
        validate_variation(variation)?;
    }
    Ok(())
}

fn validate_variation(variation: &PathRiskV2HistoricalVariation) -> anyhow::Result<()> {
    ensure!(
        variation.realized_variance.is_finite()
            && variation.realized_variance >= 0.0
            && variation.positive_semivariance.is_finite()
            && variation.positive_semivariance >= 0.0
            && variation.negative_semivariance.is_finite()
            && variation.negative_semivariance >= 0.0
            && variation.bipower_variation.is_finite()
            && variation.bipower_variation >= 0.0
            && variation.jump_variation.is_finite()
            && variation.jump_variation >= 0.0
            && variation.jump_ratio.is_finite()
            && (0.0..=1.0).contains(&variation.jump_ratio)
            && variation.realized_quarticity.is_finite()
            && variation.realized_quarticity >= 0.0
            && variation.trade_count > 0
            && variation.aggressive_trade_imbalance.is_finite()
            && (-1.0..=1.0).contains(&variation.aggressive_trade_imbalance)
            && variation.high_low_range_bps.is_finite()
            && variation.high_low_range_bps >= 0.0,
        "Path Risk V2 realized variation feature is invalid"
    );
    Ok(())
}

fn read_dataset_bytes(path: &Path) -> anyhow::Result<Vec<u8>> {
    let file = File::open(path)
        .with_context(|| format!("failed to open Path Risk V2 dataset {}", path.display()))?;
    let mut reader: Box<dyn Read> = if path.extension().is_some_and(|value| value == "gz") {
        Box::new(GzDecoder::new(BufReader::new(file)))
    } else {
        Box::new(BufReader::new(file))
    };
    let mut bytes = Vec::new();
    reader
        .read_to_end(&mut bytes)
        .with_context(|| format!("failed to read Path Risk V2 dataset {}", path.display()))?;
    Ok(bytes)
}
