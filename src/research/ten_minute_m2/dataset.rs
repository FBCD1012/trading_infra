use std::{
    collections::{BTreeMap, HashMap},
    fs,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
};

use anyhow::{Context, ensure};
use chrono::DateTime;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const M2_DATASET_SCHEMA_VERSION: &str = "ten-minute-m2-dataset.v2";
pub(super) const EXPECTED_MARKOUT_SCHEMA: &str = "ten_minute_pricing_markout.v4";
pub(super) const EXPECTED_MICROSTRUCTURE_SCHEMA: &str = "microstructure.v3";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M2DatasetConfig {
    pub max_markout_lag_ms: i64,
    pub max_snapshot_age_ms: i64,
    pub max_m0_anchor_delay_ms: i64,
}

impl Default for M2DatasetConfig {
    fn default() -> Self {
        Self {
            max_markout_lag_ms: 5_000,
            max_snapshot_age_ms: 2_000,
            max_m0_anchor_delay_ms: 10_000,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum M2Phase {
    M2,
    M3,
}

impl M2Phase {
    pub fn elapsed_ms(self) -> i64 {
        match self {
            Self::M2 => 120_000,
            Self::M3 => 180_000,
        }
    }

    pub fn remaining_secs(self) -> u32 {
        match self {
            Self::M2 => 480,
            Self::M3 => 420,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M2SourceProvenance {
    pub path: PathBuf,
    pub sha256: String,
    pub rows: usize,
    pub first_time_ms: Option<i64>,
    pub last_time_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M2DatasetManifest {
    pub schema_version: String,
    pub cohort: String,
    pub max_markout_lag_ms: i64,
    pub max_snapshot_age_ms: i64,
    pub max_m0_anchor_delay_ms: i64,
    pub input_markout_rows: usize,
    pub input_microstructure_rows: usize,
    pub independent_events: usize,
    pub scored_events: usize,
    pub duplicate_markout_rows: usize,
    pub dataset_cutoff_ms: Option<i64>,
    pub rejection_counts: BTreeMap<String, usize>,
    pub markout_source: M2SourceProvenance,
    pub microstructure_source: M2SourceProvenance,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M2DatasetRow {
    pub event_cluster_id: String,
    pub phase: M2Phase,
    pub window_start_ms: i64,
    pub observation_time_ms: i64,
    pub observation_id: String,
    pub target_settlement_ms: i64,
    pub strike_price: f64,
    pub current_price: f64,
    pub distance_to_strike_bps: f64,
    pub m0_remaining_volatility_bps: f64,
    pub remaining_secs: u32,
    pub z_remaining: f64,
    pub price_change_60s_bps: Option<f64>,
    pub actual_up: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M2Dataset {
    pub manifest: M2DatasetManifest,
    pub rows: Vec<M2DatasetRow>,
}

#[derive(Debug, Clone)]
struct EventAnchor {
    event_cluster_id: String,
    sample_time_ms: i64,
    window_start_ms: i64,
    target_settlement_ms: i64,
    strike_price: f64,
    remaining_volatility_bps: f64,
    actual_up: bool,
}

#[derive(Debug, Clone)]
struct MicrostructureSnapshot {
    observation_id: String,
    sample_time_ms: i64,
    price: f64,
    price_change_60s_bps: Option<f64>,
    high_confidence: bool,
    execution_grade: bool,
}

#[derive(Debug)]
struct LoadedAnchors {
    input_rows: usize,
    duplicates: usize,
    rejection_counts: BTreeMap<String, usize>,
    anchors: Vec<EventAnchor>,
    first_time_ms: Option<i64>,
    last_time_ms: Option<i64>,
}

#[derive(Debug)]
struct LoadedMicrostructure {
    input_rows: usize,
    snapshots: Vec<MicrostructureSnapshot>,
    first_time_ms: Option<i64>,
    last_time_ms: Option<i64>,
}

pub fn build_m2_dataset(
    markout_path: &Path,
    microstructure_path: &Path,
    config: &M2DatasetConfig,
) -> anyhow::Result<M2Dataset> {
    ensure!(
        config.max_markout_lag_ms >= 0
            && config.max_snapshot_age_ms >= 0
            && config.max_m0_anchor_delay_ms >= 0,
        "M2 dataset tolerances must be non-negative"
    );
    let mut anchors = load_anchors(markout_path, config)?;
    let microstructure = load_microstructure(microstructure_path)?;
    let mut rows = Vec::new();
    for anchor in &anchors.anchors {
        for phase in [M2Phase::M2, M2Phase::M3] {
            let desired_time_ms = anchor.window_start_ms + phase.elapsed_ms();
            let insertion = microstructure
                .snapshots
                .partition_point(|snapshot| snapshot.sample_time_ms <= desired_time_ms);
            let Some(snapshot) = insertion
                .checked_sub(1)
                .and_then(|index| microstructure.snapshots.get(index))
            else {
                increment(&mut anchors.rejection_counts, "missing_causal_snapshot");
                continue;
            };
            let age_ms = desired_time_ms - snapshot.sample_time_ms;
            if age_ms > config.max_snapshot_age_ms {
                increment(&mut anchors.rejection_counts, "stale_snapshot");
                continue;
            }
            if !snapshot.high_confidence || !snapshot.execution_grade {
                increment(&mut anchors.rejection_counts, "snapshot_not_high_quality");
                continue;
            }
            let distance_to_strike_bps = (snapshot.price / anchor.strike_price - 1.0) * 10_000.0;
            let remaining_fraction = phase.remaining_secs() as f64 / 600.0;
            let denominator = anchor.remaining_volatility_bps * remaining_fraction.sqrt();
            let z_remaining = distance_to_strike_bps / denominator;
            ensure!(
                distance_to_strike_bps.is_finite() && z_remaining.is_finite(),
                "M2 derived feature is not finite"
            );
            rows.push(M2DatasetRow {
                event_cluster_id: anchor.event_cluster_id.clone(),
                phase,
                window_start_ms: anchor.window_start_ms,
                observation_time_ms: snapshot.sample_time_ms,
                observation_id: snapshot.observation_id.clone(),
                target_settlement_ms: anchor.target_settlement_ms,
                strike_price: anchor.strike_price,
                current_price: snapshot.price,
                distance_to_strike_bps,
                m0_remaining_volatility_bps: anchor.remaining_volatility_bps,
                remaining_secs: phase.remaining_secs(),
                z_remaining,
                price_change_60s_bps: snapshot.price_change_60s_bps,
                actual_up: anchor.actual_up,
            });
        }
    }
    rows.sort_by(|left, right| {
        left.target_settlement_ms
            .cmp(&right.target_settlement_ms)
            .then_with(|| left.event_cluster_id.cmp(&right.event_cluster_id))
            .then_with(|| left.phase.cmp(&right.phase))
    });
    let scored_events = rows
        .iter()
        .map(|row| row.event_cluster_id.as_str())
        .collect::<std::collections::BTreeSet<_>>()
        .len();
    let dataset_cutoff_ms = rows.iter().map(|row| row.target_settlement_ms).max();
    let markout_hash = hash_file(markout_path)?;
    let microstructure_hash = hash_file(microstructure_path)?;
    Ok(M2Dataset {
        manifest: M2DatasetManifest {
            schema_version: M2_DATASET_SCHEMA_VERSION.to_string(),
            cohort: "discovery_replay_v2".to_string(),
            max_markout_lag_ms: config.max_markout_lag_ms,
            max_snapshot_age_ms: config.max_snapshot_age_ms,
            max_m0_anchor_delay_ms: config.max_m0_anchor_delay_ms,
            input_markout_rows: anchors.input_rows,
            input_microstructure_rows: microstructure.input_rows,
            independent_events: anchors.anchors.len(),
            scored_events,
            duplicate_markout_rows: anchors.duplicates,
            dataset_cutoff_ms,
            rejection_counts: anchors.rejection_counts,
            markout_source: M2SourceProvenance {
                path: markout_path.to_path_buf(),
                sha256: markout_hash,
                rows: anchors.input_rows,
                first_time_ms: anchors.first_time_ms,
                last_time_ms: anchors.last_time_ms,
            },
            microstructure_source: M2SourceProvenance {
                path: microstructure_path.to_path_buf(),
                sha256: microstructure_hash,
                rows: microstructure.input_rows,
                first_time_ms: microstructure.first_time_ms,
                last_time_ms: microstructure.last_time_ms,
            },
        },
        rows,
    })
}

fn load_anchors(path: &Path, config: &M2DatasetConfig) -> anyhow::Result<LoadedAnchors> {
    let file = fs::File::open(path)
        .with_context(|| format!("failed to open M2 markouts {}", path.display()))?;
    let mut lines = BufReader::new(file).lines();
    let header = lines
        .next()
        .transpose()?
        .context("M2 markout CSV is empty")?;
    let indexes = csv_indexes(&header);
    for required in [
        "schema_version",
        "event_cluster_id",
        "sample_time",
        "target_markout_time",
        "lag_ms",
        "timely",
        "outcome",
        "settlement_price_source",
        "context_json",
    ] {
        ensure!(
            indexes.contains_key(required),
            "M2 markout CSV missing `{required}`"
        );
    }
    let mut input_rows = 0;
    let mut duplicates = 0;
    let mut rejection_counts = BTreeMap::new();
    let mut by_event = HashMap::<String, EventAnchor>::new();
    let mut first_time_ms = None;
    let mut last_time_ms = None;
    for line in lines {
        let fields = split_csv_line(&line?);
        if fields.iter().all(|field| field.trim().is_empty()) {
            continue;
        }
        input_rows += 1;
        let field = |name: &str| csv_field(&fields, &indexes, name);
        if field("schema_version") != Some(EXPECTED_MARKOUT_SCHEMA) {
            increment(&mut rejection_counts, "unsupported_markout_schema");
            continue;
        }
        let timely = field("timely").and_then(parse_bool) == Some(true);
        let lag_ms = field("lag_ms").and_then(|value| value.parse::<i64>().ok());
        if !timely || !lag_ms.is_some_and(|lag| (0..=config.max_markout_lag_ms).contains(&lag)) {
            increment(&mut rejection_counts, "late_settlement");
            continue;
        }
        if field("settlement_price_source") != Some("AggTradeLast") {
            increment(&mut rejection_counts, "ambiguous_settlement");
            continue;
        }
        let actual_up = match field("outcome") {
            Some("WIN") => true,
            Some("LOSS") => false,
            Some("FLAT") => {
                increment(&mut rejection_counts, "flat_settlement");
                continue;
            }
            _ => {
                increment(&mut rejection_counts, "ambiguous_settlement");
                continue;
            }
        };
        let Some(event_cluster_id) = field("event_cluster_id").filter(|value| !value.is_empty())
        else {
            increment(&mut rejection_counts, "incomplete_markout");
            continue;
        };
        let Some(sample_time_ms) = field("sample_time").and_then(parse_timestamp_ms) else {
            increment(&mut rejection_counts, "incomplete_markout");
            continue;
        };
        let Some(target_settlement_ms) = field("target_markout_time").and_then(parse_timestamp_ms)
        else {
            increment(&mut rejection_counts, "incomplete_markout");
            continue;
        };
        let Some(context) = field("context_json")
            .filter(|value| !value.is_empty())
            .and_then(|value| serde_json::from_str::<serde_json::Value>(value).ok())
        else {
            increment(&mut rejection_counts, "incomplete_markout");
            continue;
        };
        let window_start_ms = context
            .pointer("/base/window_start_ms")
            .and_then(|v| v.as_i64());
        let strike_price = context
            .pointer("/base/strike_price")
            .and_then(|v| v.as_f64());
        let volatility = context
            .pointer("/base/remaining_volatility_bps")
            .and_then(|v| v.as_f64());
        let Some(window_start_ms) = window_start_ms else {
            increment(&mut rejection_counts, "missing_m0_anchor");
            continue;
        };
        if sample_time_ms < window_start_ms
            || sample_time_ms - window_start_ms > config.max_m0_anchor_delay_ms
            || target_settlement_ms != window_start_ms + 600_000
        {
            increment(&mut rejection_counts, "missing_m0_anchor");
            continue;
        }
        let Some(strike_price) = strike_price.filter(|value| value.is_finite() && *value > 0.0)
        else {
            increment(&mut rejection_counts, "invalid_strike_price");
            continue;
        };
        let Some(remaining_volatility_bps) =
            volatility.filter(|value| value.is_finite() && *value > 0.0)
        else {
            increment(&mut rejection_counts, "invalid_m0_remaining_volatility");
            continue;
        };
        first_time_ms = Some(first_time_ms.map_or(sample_time_ms, |v: i64| v.min(sample_time_ms)));
        last_time_ms = Some(last_time_ms.map_or(sample_time_ms, |v: i64| v.max(sample_time_ms)));
        let anchor = EventAnchor {
            event_cluster_id: event_cluster_id.to_string(),
            sample_time_ms,
            window_start_ms,
            target_settlement_ms,
            strike_price,
            remaining_volatility_bps,
            actual_up,
        };
        match by_event.entry(event_cluster_id.to_string()) {
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(anchor);
            }
            std::collections::hash_map::Entry::Occupied(mut entry) => {
                duplicates += 1;
                if anchor.sample_time_ms < entry.get().sample_time_ms {
                    entry.insert(anchor);
                }
            }
        }
    }
    let mut anchors = by_event.into_values().collect::<Vec<_>>();
    anchors.sort_by(|left, right| {
        left.target_settlement_ms
            .cmp(&right.target_settlement_ms)
            .then_with(|| left.event_cluster_id.cmp(&right.event_cluster_id))
    });
    Ok(LoadedAnchors {
        input_rows,
        duplicates,
        rejection_counts,
        anchors,
        first_time_ms,
        last_time_ms,
    })
}

fn load_microstructure(path: &Path) -> anyhow::Result<LoadedMicrostructure> {
    let file = fs::File::open(path)
        .with_context(|| format!("failed to open M2 microstructure {}", path.display()))?;
    let mut lines = BufReader::new(file).lines();
    let header = lines
        .next()
        .transpose()?
        .context("M2 microstructure CSV is empty")?;
    let indexes = csv_indexes(&header);
    for required in [
        "schema_version",
        "observation_id",
        "sample_time",
        "price",
        "data_confidence",
        "execution_grade",
        "price_change_60s_bps",
    ] {
        ensure!(
            indexes.contains_key(required),
            "M2 microstructure CSV missing `{required}`"
        );
    }
    let mut input_rows = 0;
    let mut snapshots = Vec::new();
    for line in lines {
        let fields = split_csv_line(&line?);
        if fields.iter().all(|field| field.trim().is_empty()) {
            continue;
        }
        input_rows += 1;
        let field = |name: &str| csv_field(&fields, &indexes, name);
        if field("schema_version") != Some(EXPECTED_MICROSTRUCTURE_SCHEMA) {
            continue;
        }
        let Some(observation_id) = field("observation_id").filter(|value| !value.is_empty()) else {
            continue;
        };
        let Some(sample_time_ms) = field("sample_time").and_then(parse_timestamp_ms) else {
            continue;
        };
        let Some(price) = field("price")
            .and_then(|value| value.parse::<f64>().ok())
            .filter(|value| value.is_finite() && *value > 0.0)
        else {
            continue;
        };
        let price_change_60s_bps = field("price_change_60s_bps")
            .filter(|value| !value.trim().is_empty())
            .and_then(|value| value.parse::<f64>().ok())
            .filter(|value| value.is_finite());
        snapshots.push(MicrostructureSnapshot {
            observation_id: observation_id.to_string(),
            sample_time_ms,
            price,
            price_change_60s_bps,
            high_confidence: field("data_confidence") == Some("High"),
            execution_grade: field("execution_grade").and_then(parse_bool) == Some(true),
        });
    }
    snapshots.sort_by(|left, right| {
        left.sample_time_ms
            .cmp(&right.sample_time_ms)
            .then_with(|| left.observation_id.cmp(&right.observation_id))
    });
    let first_time_ms = snapshots.first().map(|snapshot| snapshot.sample_time_ms);
    let last_time_ms = snapshots.last().map(|snapshot| snapshot.sample_time_ms);
    Ok(LoadedMicrostructure {
        input_rows,
        snapshots,
        first_time_ms,
        last_time_ms,
    })
}

pub(super) fn csv_indexes(header: &str) -> BTreeMap<String, usize> {
    split_csv_line(header)
        .into_iter()
        .enumerate()
        .map(|(index, name)| (name, index))
        .collect()
}

pub(super) fn csv_field<'a>(
    fields: &'a [String],
    indexes: &BTreeMap<String, usize>,
    name: &str,
) -> Option<&'a str> {
    indexes
        .get(name)
        .and_then(|index| fields.get(*index))
        .map(String::as_str)
}

pub(super) fn split_csv_line(line: &str) -> Vec<String> {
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

pub(super) fn parse_timestamp_ms(value: &str) -> Option<i64> {
    if let Ok(value) = value.parse::<i64>() {
        return Some(value);
    }
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|value| value.timestamp_millis())
}

pub(super) fn parse_bool(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "true" | "1" => Some(true),
        "false" | "0" => Some(false),
        _ => None,
    }
}

fn increment(counts: &mut BTreeMap<String, usize>, reason: &str) {
    *counts.entry(reason.to_string()).or_default() += 1;
}

fn hash_file(path: &Path) -> anyhow::Result<String> {
    let bytes =
        fs::read(path).with_context(|| format!("failed to hash M2 input {}", path.display()))?;
    let digest = Sha256::digest(bytes);
    Ok(digest.iter().map(|byte| format!("{byte:02x}")).collect())
}
