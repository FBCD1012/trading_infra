use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
};

use anyhow::{Context, ensure};
use chrono::DateTime;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const M4_POST_PAIR_DATASET_SCHEMA_VERSION: &str = "ten-minute-m4-post-pair-dataset.v1";
const PRICING_SAMPLE_SCHEMA: &str = "ten_minute_pricing_sample.v4";
const M2_Z_CANDIDATE: &str = "m2_z_only.v2";
const M2_MOMENTUM_CANDIDATE: &str = "m2_z_momentum.v2";
const M3_CANDIDATE: &str = "m3_distance_shadow.v2";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4PostPairDatasetConfig {
    pub max_price_lag_ms: i64,
}

impl Default for M4PostPairDatasetConfig {
    fn default() -> Self {
        Self {
            max_price_lag_ms: 5_000,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4PostPairSource {
    pub path: PathBuf,
    pub sha256: String,
    pub rows: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4PostPairDatasetManifest {
    pub schema_version: String,
    pub dataset_sha256: String,
    pub max_price_lag_ms: i64,
    pub input_oos_rows: usize,
    pub grouped_events: usize,
    pub independent_events: usize,
    pub first_activation_ms: Option<i64>,
    pub last_activation_ms: Option<i64>,
    pub rejection_counts: BTreeMap<String, usize>,
    pub future_oos_source: M4PostPairSource,
    pub pricing_source: M4PostPairSource,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4PostPairDatasetRow {
    pub event_cluster_id: String,
    pub activated_at_ms: i64,
    pub target_settlement_ms: i64,
    pub strike_price: f64,
    pub settlement_price: f64,
    pub activation_price_source_id: String,
    pub settlement_price_source_id: String,
    pub m2_observation_time_ms: i64,
    pub m3_observation_time_ms: i64,
    pub m2_z_model_version: String,
    pub m2_momentum_model_version: String,
    pub m3_model_version: String,
    pub m2_z_up_probability: f64,
    pub m2_momentum_up_probability: f64,
    pub m3_up_probability: f64,
    pub actual_up: bool,
    pub session: String,
    pub volatility_regime: String,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4PostPairDataset {
    pub manifest: M4PostPairDatasetManifest,
    pub rows: Vec<M4PostPairDatasetRow>,
}

#[derive(Debug, Clone)]
struct FrozenOosPrediction {
    model_version: String,
    observation_time_ms: i64,
    up_probability: f64,
    session: String,
    volatility_regime: String,
}

#[derive(Debug, Default)]
struct EventPredictions {
    m2_z: Option<FrozenOosPrediction>,
    m2_momentum: Option<FrozenOosPrediction>,
    m3: Option<FrozenOosPrediction>,
}

#[derive(Debug, Clone)]
struct PricePoint {
    source_id: String,
    sample_time_ms: i64,
    price: f64,
}

pub fn build_m4_post_pair_dataset(
    future_oos_events: &Path,
    pricing_samples: &Path,
    config: &M4PostPairDatasetConfig,
) -> anyhow::Result<M4PostPairDataset> {
    ensure!(
        config.max_price_lag_ms >= 0,
        "M4 post-pair price lag must be non-negative"
    );
    let (input_oos_rows, by_event) = load_oos_predictions(future_oos_events)?;
    let (input_pricing_rows, prices) = load_pricing_points(pricing_samples)?;
    let mut rejection_counts = BTreeMap::new();
    let mut rows = Vec::new();
    for (event_cluster_id, predictions) in &by_event {
        let (Some(m2_z), Some(m2_momentum), Some(m3)) = (
            predictions.m2_z.as_ref(),
            predictions.m2_momentum.as_ref(),
            predictions.m3.as_ref(),
        ) else {
            increment(&mut rejection_counts, "missing_phase_probability");
            continue;
        };
        let Some(activation) =
            first_price_at_or_after(&prices, m3.observation_time_ms, config.max_price_lag_ms)
        else {
            increment(&mut rejection_counts, "missing_activation_price");
            continue;
        };
        let target_settlement_ms = activation.sample_time_ms + 600_000;
        let Some(settlement) =
            first_price_at_or_after(&prices, target_settlement_ms, config.max_price_lag_ms)
        else {
            increment(&mut rejection_counts, "late_settlement_price");
            continue;
        };
        if settlement.price == activation.price {
            increment(&mut rejection_counts, "flat_settlement");
            continue;
        }
        rows.push(M4PostPairDatasetRow {
            event_cluster_id: event_cluster_id.clone(),
            activated_at_ms: activation.sample_time_ms,
            target_settlement_ms,
            strike_price: activation.price,
            settlement_price: settlement.price,
            activation_price_source_id: activation.source_id.clone(),
            settlement_price_source_id: settlement.source_id.clone(),
            m2_observation_time_ms: m2_z
                .observation_time_ms
                .max(m2_momentum.observation_time_ms),
            m3_observation_time_ms: m3.observation_time_ms,
            m2_z_model_version: m2_z.model_version.clone(),
            m2_momentum_model_version: m2_momentum.model_version.clone(),
            m3_model_version: m3.model_version.clone(),
            m2_z_up_probability: m2_z.up_probability,
            m2_momentum_up_probability: m2_momentum.up_probability,
            m3_up_probability: m3.up_probability,
            actual_up: settlement.price > activation.price,
            session: m3.session.clone(),
            volatility_regime: m3.volatility_regime.clone(),
            actionable: false,
        });
    }
    rows.sort_by(|left, right| {
        left.activated_at_ms
            .cmp(&right.activated_at_ms)
            .then_with(|| left.event_cluster_id.cmp(&right.event_cluster_id))
    });
    let mut dataset = M4PostPairDataset {
        manifest: M4PostPairDatasetManifest {
            schema_version: M4_POST_PAIR_DATASET_SCHEMA_VERSION.to_string(),
            dataset_sha256: String::new(),
            max_price_lag_ms: config.max_price_lag_ms,
            input_oos_rows,
            grouped_events: by_event.len(),
            independent_events: rows.len(),
            first_activation_ms: rows.first().map(|row| row.activated_at_ms),
            last_activation_ms: rows.last().map(|row| row.activated_at_ms),
            rejection_counts,
            future_oos_source: source_identity(future_oos_events, input_oos_rows)?,
            pricing_source: source_identity(pricing_samples, input_pricing_rows)?,
            actionable: false,
        },
        rows,
    };
    dataset.manifest.dataset_sha256 = dataset_hash(&dataset)?;
    validate_m4_post_pair_dataset(&dataset)?;
    Ok(dataset)
}

pub fn validate_m4_post_pair_dataset(dataset: &M4PostPairDataset) -> anyhow::Result<()> {
    ensure!(
        dataset.manifest.schema_version == M4_POST_PAIR_DATASET_SCHEMA_VERSION
            && !dataset.manifest.actionable
            && dataset.manifest.max_price_lag_ms >= 0,
        "unsupported or actionable M4 post-pair dataset"
    );
    ensure!(
        dataset.manifest.independent_events == dataset.rows.len(),
        "M4 post-pair event count mismatch"
    );
    let mut ids = BTreeSet::new();
    let mut previous = None;
    for row in &dataset.rows {
        ensure!(
            !row.event_cluster_id.is_empty()
                && ids.insert(row.event_cluster_id.as_str())
                && !row.actionable
                && row.m2_observation_time_ms <= row.m3_observation_time_ms
                && row.m3_observation_time_ms <= row.activated_at_ms
                && row.target_settlement_ms == row.activated_at_ms + 600_000
                && row.strike_price.is_finite()
                && row.strike_price > 0.0
                && row.settlement_price.is_finite()
                && row.settlement_price > 0.0
                && row.strike_price != row.settlement_price
                && row.actual_up == (row.settlement_price > row.strike_price)
                && valid_probability(row.m2_z_up_probability)
                && valid_probability(row.m2_momentum_up_probability)
                && valid_probability(row.m3_up_probability),
            "invalid M4 post-pair dataset row"
        );
        if let Some(previous) = previous {
            ensure!(
                previous <= row.activated_at_ms,
                "M4 post-pair rows are not chronological"
            );
        }
        previous = Some(row.activated_at_ms);
    }
    ensure!(
        dataset.manifest.dataset_sha256 == dataset_hash(dataset)?,
        "M4 post-pair dataset hash mismatch"
    );
    Ok(())
}

fn load_oos_predictions(
    path: &Path,
) -> anyhow::Result<(usize, BTreeMap<String, EventPredictions>)> {
    let file = fs::File::open(path)
        .with_context(|| format!("failed to open M4 post-pair OOS source {}", path.display()))?;
    let mut lines = BufReader::new(file).lines();
    let header = lines
        .next()
        .transpose()?
        .context("OOS event CSV is empty")?;
    let indexes = csv_indexes(&header);
    for required in [
        "candidate",
        "model_version",
        "event_cluster_id",
        "observation_time_ms",
        "up_probability",
        "session",
        "volatility_regime",
        "actionable",
    ] {
        ensure!(
            indexes.contains_key(required),
            "OOS CSV missing `{required}`"
        );
    }
    let mut input_rows = 0;
    let mut by_event = BTreeMap::<String, EventPredictions>::new();
    for line in lines {
        let fields = split_csv_line(&line?);
        if fields.iter().all(|field| field.trim().is_empty()) {
            continue;
        }
        input_rows += 1;
        let field = |name: &str| csv_field(&fields, &indexes, name);
        if field("actionable") != Some("false") {
            continue;
        }
        let (Some(candidate), Some(model_version), Some(event_cluster_id)) = (
            field("candidate"),
            field("model_version"),
            field("event_cluster_id"),
        ) else {
            continue;
        };
        let Some(observation_time_ms) = field("observation_time_ms")
            .and_then(|value| value.parse::<i64>().ok())
            .filter(|value| *value > 0)
        else {
            continue;
        };
        let Some(up_probability) = field("up_probability")
            .and_then(|value| value.parse::<f64>().ok())
            .filter(|value| valid_probability(*value))
        else {
            continue;
        };
        let prediction = FrozenOosPrediction {
            model_version: model_version.to_string(),
            observation_time_ms,
            up_probability,
            session: field("session").unwrap_or_default().to_string(),
            volatility_regime: field("volatility_regime").unwrap_or_default().to_string(),
        };
        let event = by_event.entry(event_cluster_id.to_string()).or_default();
        match candidate {
            M2_Z_CANDIDATE => event.m2_z.get_or_insert(prediction),
            M2_MOMENTUM_CANDIDATE => event.m2_momentum.get_or_insert(prediction),
            M3_CANDIDATE => event.m3.get_or_insert(prediction),
            _ => continue,
        };
    }
    Ok((input_rows, by_event))
}

fn load_pricing_points(path: &Path) -> anyhow::Result<(usize, Vec<PricePoint>)> {
    let file = fs::File::open(path).with_context(|| {
        format!(
            "failed to open M4 post-pair pricing source {}",
            path.display()
        )
    })?;
    let mut lines = BufReader::new(file).lines();
    let header = lines
        .next()
        .transpose()?
        .context("pricing sample CSV is empty")?;
    let indexes = csv_indexes(&header);
    for required in [
        "schema_version",
        "event_cluster_id",
        "sample_time",
        "current_price",
        "pricing_ready",
    ] {
        ensure!(
            indexes.contains_key(required),
            "pricing CSV missing `{required}`"
        );
    }
    let mut input_rows = 0;
    let mut points = Vec::new();
    for line in lines {
        let fields = split_csv_line(&line?);
        if fields.iter().all(|field| field.trim().is_empty()) {
            continue;
        }
        input_rows += 1;
        let field = |name: &str| csv_field(&fields, &indexes, name);
        if field("schema_version") != Some(PRICING_SAMPLE_SCHEMA)
            || field("pricing_ready") != Some("true")
        {
            continue;
        }
        let Some(sample_time_ms) = field("sample_time").and_then(parse_timestamp_ms) else {
            continue;
        };
        let Some(price) = field("current_price")
            .and_then(|value| value.parse::<f64>().ok())
            .filter(|value| value.is_finite() && *value > 0.0)
        else {
            continue;
        };
        points.push(PricePoint {
            source_id: field("event_cluster_id").unwrap_or_default().to_string(),
            sample_time_ms,
            price,
        });
    }
    points.sort_by_key(|point| point.sample_time_ms);
    Ok((input_rows, points))
}

fn first_price_at_or_after(
    points: &[PricePoint],
    target_ms: i64,
    max_lag_ms: i64,
) -> Option<&PricePoint> {
    let index = points.partition_point(|point| point.sample_time_ms < target_ms);
    points.get(index).filter(|point| {
        point.sample_time_ms >= target_ms && point.sample_time_ms - target_ms <= max_lag_ms
    })
}

fn source_identity(path: &Path, rows: usize) -> anyhow::Result<M4PostPairSource> {
    let bytes = fs::read(path)
        .with_context(|| format!("failed to hash M4 post-pair source {}", path.display()))?;
    Ok(M4PostPairSource {
        path: path.to_path_buf(),
        sha256: format!("sha256:{:x}", Sha256::digest(bytes)),
        rows,
    })
}

fn dataset_hash(dataset: &M4PostPairDataset) -> anyhow::Result<String> {
    let mut canonical = dataset.clone();
    canonical.manifest.dataset_sha256.clear();
    let bytes = serde_json::to_vec(&canonical)?;
    Ok(format!("sha256:{:x}", Sha256::digest(bytes)))
}

fn valid_probability(value: f64) -> bool {
    value.is_finite() && (0.0..=1.0).contains(&value)
}

fn increment(counts: &mut BTreeMap<String, usize>, reason: &str) {
    *counts.entry(reason.to_string()).or_default() += 1;
}

fn csv_indexes(header: &str) -> BTreeMap<String, usize> {
    split_csv_line(header)
        .into_iter()
        .enumerate()
        .map(|(index, name)| (name, index))
        .collect()
}

fn csv_field<'a>(
    fields: &'a [String],
    indexes: &BTreeMap<String, usize>,
    name: &str,
) -> Option<&'a str> {
    indexes
        .get(name)
        .and_then(|index| fields.get(*index))
        .map(String::as_str)
}

fn split_csv_line(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut field = String::new();
    let mut chars = line.chars().peekable();
    let mut quoted = false;
    while let Some(character) = chars.next() {
        match character {
            '"' if quoted && chars.peek() == Some(&'"') => {
                field.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            ',' if !quoted => fields.push(std::mem::take(&mut field)),
            _ => field.push(character),
        }
    }
    fields.push(field);
    fields
}

fn parse_timestamp_ms(value: &str) -> Option<i64> {
    if let Ok(value) = value.parse::<i64>() {
        return Some(value);
    }
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|value| value.timestamp_millis())
}
