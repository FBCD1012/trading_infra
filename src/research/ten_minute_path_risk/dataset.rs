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

pub const PATH_RISK_DATASET_SCHEMA_VERSION: &str = "ten-minute-path-risk-dataset.v1";
pub(super) const EXPECTED_MARKOUT_SCHEMA: &str = "ten_minute_pricing_markout.v4";
pub(super) const EXPECTED_MICROSTRUCTURE_SCHEMA: &str = "microstructure.v3";

pub const PATH_RISK_FEATURE_NAMES: [&str; 12] = [
    "price_change_10s_bps",
    "price_change_30s_bps",
    "price_change_60s_bps",
    "price_change_180s_bps",
    "cvd_delta_10s",
    "cvd_delta_60s",
    "flow_decay_score",
    "max_latency_ms",
    "orderbook_age_ms",
    "max_churn_score",
    "max_vacuum_score",
    "vp_10m_delta",
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathRiskDatasetConfig {
    pub max_markout_lag_ms: i64,
    pub max_snapshot_age_ms: i64,
    pub max_anchor_delay_ms: i64,
    pub max_path_gap_ms: i64,
}

impl Default for PathRiskDatasetConfig {
    fn default() -> Self {
        Self {
            max_markout_lag_ms: 5_000,
            max_snapshot_age_ms: 2_000,
            max_anchor_delay_ms: 10_000,
            max_path_gap_ms: 15_000,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PathRiskPhase {
    Seconds120,
    Seconds180,
}

impl PathRiskPhase {
    pub fn elapsed_ms(self) -> i64 {
        match self {
            Self::Seconds120 => 120_000,
            Self::Seconds180 => 180_000,
        }
    }

    pub const ALL: [Self; 2] = [Self::Seconds120, Self::Seconds180];
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathRiskSourceProvenance {
    pub path: PathBuf,
    pub sha256: String,
    pub rows: usize,
    pub first_time_ms: Option<i64>,
    pub last_time_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathRiskDatasetManifest {
    pub schema_version: String,
    pub feature_names: Vec<String>,
    pub max_markout_lag_ms: i64,
    pub max_snapshot_age_ms: i64,
    pub max_anchor_delay_ms: i64,
    pub max_path_gap_ms: i64,
    pub input_markout_rows: usize,
    pub input_microstructure_rows: usize,
    pub independent_windows: usize,
    pub eligible_windows: usize,
    pub dataset_cutoff_ms: Option<i64>,
    pub rejection_counts: BTreeMap<String, usize>,
    pub markout_source: PathRiskSourceProvenance,
    pub microstructure_source: PathRiskSourceProvenance,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathRiskPathPoint {
    pub offset_ms: i64,
    pub return_bps: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathRiskDatasetRow {
    pub window_id: String,
    pub phase: PathRiskPhase,
    pub window_start_ms: i64,
    pub observation_time_ms: i64,
    pub observation_id: String,
    pub target_settlement_ms: i64,
    pub observation_price: f64,
    pub feature_names: Vec<String>,
    pub feature_values: Vec<Option<f64>>,
    pub max_up_bps: f64,
    pub max_down_bps: f64,
    pub max_up_offset_ms: i64,
    pub max_down_offset_ms: i64,
    pub path_points: Vec<PathRiskPathPoint>,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathRiskDataset {
    pub manifest: PathRiskDatasetManifest,
    pub rows: Vec<PathRiskDatasetRow>,
}

#[derive(Debug, Clone)]
struct WindowAnchor {
    window_id: String,
    sample_time_ms: i64,
    window_start_ms: i64,
    target_settlement_ms: i64,
    settlement_price: f64,
}

#[derive(Debug, Clone)]
pub(super) struct Snapshot {
    pub(super) observation_id: String,
    pub(super) sample_time_ms: i64,
    pub(super) price: f64,
    pub(super) price_source: String,
    pub(super) high_confidence: bool,
    pub(super) execution_grade: bool,
    pub(super) feature_values: Vec<Option<f64>>,
}

struct LoadedAnchors {
    rows: usize,
    anchors: Vec<WindowAnchor>,
    rejection_counts: BTreeMap<String, usize>,
    first_time_ms: Option<i64>,
    last_time_ms: Option<i64>,
}

pub(super) struct LoadedSnapshots {
    pub(super) rows: usize,
    pub(super) snapshots: Vec<Snapshot>,
    pub(super) first_time_ms: Option<i64>,
    pub(super) last_time_ms: Option<i64>,
}

pub fn build_path_risk_dataset(
    markout_path: &Path,
    microstructure_path: &Path,
    config: &PathRiskDatasetConfig,
) -> anyhow::Result<PathRiskDataset> {
    ensure!(
        config.max_markout_lag_ms >= 0
            && config.max_snapshot_age_ms >= 0
            && config.max_anchor_delay_ms >= 0
            && config.max_path_gap_ms > 0,
        "PathRisk dataset tolerances are invalid"
    );
    let mut anchors = load_anchors(markout_path, config)?;
    let microstructure = load_snapshots(microstructure_path)?;
    let mut rows = Vec::new();

    for anchor in &anchors.anchors {
        for phase in PathRiskPhase::ALL {
            let scheduled_ms = anchor.window_start_ms + phase.elapsed_ms();
            let insertion = microstructure
                .snapshots
                .partition_point(|snapshot| snapshot.sample_time_ms <= scheduled_ms);
            let Some(snapshot) = insertion
                .checked_sub(1)
                .and_then(|index| microstructure.snapshots.get(index))
            else {
                increment(&mut anchors.rejection_counts, "missing_causal_snapshot");
                continue;
            };
            if scheduled_ms - snapshot.sample_time_ms > config.max_snapshot_age_ms {
                increment(&mut anchors.rejection_counts, "stale_snapshot");
                continue;
            }
            if !snapshot.high_confidence || !snapshot.execution_grade {
                increment(&mut anchors.rejection_counts, "snapshot_not_high_quality");
                continue;
            }
            if snapshot.price_source != "AggTradeLast" {
                increment(&mut anchors.rejection_counts, "unsupported_price_source");
                continue;
            }

            let future_start = microstructure
                .snapshots
                .partition_point(|candidate| candidate.sample_time_ms <= snapshot.sample_time_ms);
            let future_end = microstructure.snapshots.partition_point(|candidate| {
                candidate.sample_time_ms <= anchor.target_settlement_ms
            });
            let mut path = vec![(snapshot.sample_time_ms, snapshot.price)];
            path.extend(
                microstructure.snapshots[future_start..future_end]
                    .iter()
                    .filter(|candidate| candidate.price_source == "AggTradeLast")
                    .map(|candidate| (candidate.sample_time_ms, candidate.price)),
            );
            if path
                .last()
                .is_none_or(|(time_ms, _)| *time_ms < anchor.target_settlement_ms)
            {
                path.push((anchor.target_settlement_ms, anchor.settlement_price));
            } else if let Some(last) = path.last_mut() {
                *last = (anchor.target_settlement_ms, anchor.settlement_price);
            }
            path.dedup_by_key(|point| point.0);
            if path
                .windows(2)
                .any(|pair| pair[1].0 - pair[0].0 > config.max_path_gap_ms)
            {
                increment(&mut anchors.rejection_counts, "path_gap_exceeds_limit");
                continue;
            }

            let mut path_points = Vec::with_capacity(path.len());
            let mut max_up_bps = 0.0_f64;
            let mut max_down_bps = 0.0_f64;
            let mut max_up_offset_ms = 0;
            let mut max_down_offset_ms = 0;
            for (time_ms, price) in path {
                let return_bps = (price / snapshot.price - 1.0) * 10_000.0;
                ensure!(return_bps.is_finite(), "PathRisk path return is not finite");
                let offset_ms = time_ms - snapshot.sample_time_ms;
                if return_bps > max_up_bps {
                    max_up_bps = return_bps;
                    max_up_offset_ms = offset_ms;
                }
                if -return_bps > max_down_bps {
                    max_down_bps = -return_bps;
                    max_down_offset_ms = offset_ms;
                }
                path_points.push(PathRiskPathPoint {
                    offset_ms,
                    return_bps,
                });
            }
            rows.push(PathRiskDatasetRow {
                window_id: anchor.window_id.clone(),
                phase,
                window_start_ms: anchor.window_start_ms,
                observation_time_ms: snapshot.sample_time_ms,
                observation_id: snapshot.observation_id.clone(),
                target_settlement_ms: anchor.target_settlement_ms,
                observation_price: snapshot.price,
                feature_names: feature_names(),
                feature_values: snapshot.feature_values.clone(),
                max_up_bps,
                max_down_bps,
                max_up_offset_ms,
                max_down_offset_ms,
                path_points,
                actionable: false,
            });
        }
    }
    rows.sort_by(|left, right| {
        left.target_settlement_ms
            .cmp(&right.target_settlement_ms)
            .then_with(|| left.window_id.cmp(&right.window_id))
            .then_with(|| left.phase.cmp(&right.phase))
    });
    let eligible_windows = rows
        .iter()
        .map(|row| row.window_id.as_str())
        .collect::<std::collections::BTreeSet<_>>()
        .len();
    let dataset_cutoff_ms = rows.iter().map(|row| row.target_settlement_ms).max();

    Ok(PathRiskDataset {
        manifest: PathRiskDatasetManifest {
            schema_version: PATH_RISK_DATASET_SCHEMA_VERSION.to_string(),
            feature_names: feature_names(),
            max_markout_lag_ms: config.max_markout_lag_ms,
            max_snapshot_age_ms: config.max_snapshot_age_ms,
            max_anchor_delay_ms: config.max_anchor_delay_ms,
            max_path_gap_ms: config.max_path_gap_ms,
            input_markout_rows: anchors.rows,
            input_microstructure_rows: microstructure.rows,
            independent_windows: anchors.anchors.len(),
            eligible_windows,
            dataset_cutoff_ms,
            rejection_counts: anchors.rejection_counts,
            markout_source: PathRiskSourceProvenance {
                path: markout_path.to_path_buf(),
                sha256: hash_file(markout_path)?,
                rows: anchors.rows,
                first_time_ms: anchors.first_time_ms,
                last_time_ms: anchors.last_time_ms,
            },
            microstructure_source: PathRiskSourceProvenance {
                path: microstructure_path.to_path_buf(),
                sha256: hash_file(microstructure_path)?,
                rows: microstructure.rows,
                first_time_ms: microstructure.first_time_ms,
                last_time_ms: microstructure.last_time_ms,
            },
            actionable: false,
        },
        rows,
    })
}

fn load_anchors(path: &Path, config: &PathRiskDatasetConfig) -> anyhow::Result<LoadedAnchors> {
    let file = fs::File::open(path)
        .with_context(|| format!("failed to open PathRisk markouts {}", path.display()))?;
    let mut lines = BufReader::new(file).lines();
    let header = lines
        .next()
        .transpose()?
        .context("PathRisk markout CSV is empty")?;
    let indexes = csv_indexes(&header);
    for required in [
        "schema_version",
        "event_cluster_id",
        "sample_time",
        "target_markout_time",
        "settlement_price_source",
        "lag_ms",
        "timely",
        "settlement_price",
        "context_json",
    ] {
        ensure!(
            indexes.contains_key(required),
            "PathRisk markout CSV missing `{required}`"
        );
    }
    let mut rows = 0;
    let mut rejection_counts = BTreeMap::new();
    let mut by_window = HashMap::<String, WindowAnchor>::new();
    let mut first_time_ms = None;
    let mut last_time_ms = None;
    for line in lines {
        let fields = split_csv_line(&line?);
        if fields.iter().all(|field| field.trim().is_empty()) {
            continue;
        }
        rows += 1;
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
            increment(&mut rejection_counts, "unsupported_price_source");
            continue;
        }
        let Some(window_id) = field("event_cluster_id").filter(|value| !value.is_empty()) else {
            increment(&mut rejection_counts, "incomplete_anchor");
            continue;
        };
        let Some(sample_time_ms) = field("sample_time").and_then(parse_timestamp_ms) else {
            increment(&mut rejection_counts, "incomplete_anchor");
            continue;
        };
        let Some(target_settlement_ms) = field("target_markout_time").and_then(parse_timestamp_ms)
        else {
            increment(&mut rejection_counts, "incomplete_anchor");
            continue;
        };
        let Some(settlement_price) = field("settlement_price")
            .and_then(|value| value.parse::<f64>().ok())
            .filter(|value| value.is_finite() && *value > 0.0)
        else {
            increment(&mut rejection_counts, "incomplete_anchor");
            continue;
        };
        let Some(context) = field("context_json")
            .and_then(|value| serde_json::from_str::<serde_json::Value>(value).ok())
        else {
            increment(&mut rejection_counts, "incomplete_anchor");
            continue;
        };
        let Some(window_start_ms) = context
            .pointer("/base/window_start_ms")
            .and_then(|value| value.as_i64())
        else {
            increment(&mut rejection_counts, "incomplete_anchor");
            continue;
        };
        if sample_time_ms < window_start_ms
            || sample_time_ms - window_start_ms > config.max_anchor_delay_ms
            || target_settlement_ms != window_start_ms + 600_000
        {
            increment(&mut rejection_counts, "invalid_fixed_boundary_anchor");
            continue;
        }
        first_time_ms = Some(first_time_ms.map_or(sample_time_ms, |v: i64| v.min(sample_time_ms)));
        last_time_ms = Some(last_time_ms.map_or(sample_time_ms, |v: i64| v.max(sample_time_ms)));
        let anchor = WindowAnchor {
            window_id: window_id.to_string(),
            sample_time_ms,
            window_start_ms,
            target_settlement_ms,
            settlement_price,
        };
        match by_window.entry(window_id.to_string()) {
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(anchor);
            }
            std::collections::hash_map::Entry::Occupied(mut entry) => {
                if anchor.sample_time_ms < entry.get().sample_time_ms {
                    entry.insert(anchor);
                }
            }
        }
    }
    let mut anchors = by_window.into_values().collect::<Vec<_>>();
    anchors.sort_by_key(|anchor| anchor.target_settlement_ms);
    Ok(LoadedAnchors {
        rows,
        anchors,
        rejection_counts,
        first_time_ms,
        last_time_ms,
    })
}

pub(super) fn load_snapshots(path: &Path) -> anyhow::Result<LoadedSnapshots> {
    let file = fs::File::open(path)
        .with_context(|| format!("failed to open PathRisk microstructure {}", path.display()))?;
    let mut lines = BufReader::new(file).lines();
    let header = lines
        .next()
        .transpose()?
        .context("PathRisk microstructure CSV is empty")?;
    let indexes = csv_indexes(&header);
    for required in [
        "schema_version",
        "observation_id",
        "sample_time",
        "price",
        "price_source",
        "data_confidence",
        "execution_grade",
    ] {
        ensure!(
            indexes.contains_key(required),
            "PathRisk microstructure CSV missing `{required}`"
        );
    }
    let mut rows = 0;
    let mut snapshots = Vec::new();
    for line in lines {
        let fields = split_csv_line(&line?);
        if fields.iter().all(|field| field.trim().is_empty()) {
            continue;
        }
        rows += 1;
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
        let price_source = field("price_source").unwrap_or_default().to_string();
        let feature_values = PATH_RISK_FEATURE_NAMES
            .iter()
            .map(|name| parse_optional_f64(field(name)))
            .collect();
        snapshots.push(Snapshot {
            observation_id: observation_id.to_string(),
            sample_time_ms,
            price,
            price_source,
            high_confidence: field("data_confidence") == Some("High"),
            execution_grade: field("execution_grade").and_then(parse_bool) == Some(true),
            feature_values,
        });
    }
    snapshots.sort_by(|left, right| {
        left.sample_time_ms
            .cmp(&right.sample_time_ms)
            .then_with(|| left.observation_id.cmp(&right.observation_id))
    });
    Ok(LoadedSnapshots {
        rows,
        first_time_ms: snapshots.first().map(|snapshot| snapshot.sample_time_ms),
        last_time_ms: snapshots.last().map(|snapshot| snapshot.sample_time_ms),
        snapshots,
    })
}

fn feature_names() -> Vec<String> {
    PATH_RISK_FEATURE_NAMES
        .iter()
        .map(|name| (*name).to_string())
        .collect()
}

fn parse_optional_f64(value: Option<&str>) -> Option<f64> {
    value
        .filter(|value| !value.trim().is_empty())
        .and_then(|value| value.parse::<f64>().ok())
        .filter(|value| value.is_finite())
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

fn parse_bool(value: &str) -> Option<bool> {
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
    let bytes = fs::read(path)
        .with_context(|| format!("failed to hash PathRisk input {}", path.display()))?;
    let digest = Sha256::digest(bytes);
    Ok(digest.iter().map(|byte| format!("{byte:02x}")).collect())
}
