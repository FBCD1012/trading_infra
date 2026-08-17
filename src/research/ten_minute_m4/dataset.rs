use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

use anyhow::{Context, ensure};
use chrono::{Timelike, Utc};
use serde::{Deserialize, Serialize};

use crate::research::oos_kernel::sha256_prefixed;
use crate::research::ten_minute_m2::{M2_DATASET_SCHEMA_VERSION, M2DatasetRow, M2Phase};

pub const M4_DATASET_SCHEMA_VERSION: &str = "ten-minute-m4-dataset.v1";
pub const M4_FEATURE_NAMES: [&str; 6] = [
    "z_remaining",
    "price_change_60s_bps",
    "phase_is_m3",
    "z_x_phase_is_m3",
    "momentum_x_phase_is_m3",
    "momentum_missing",
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4DatasetConfig {
    pub max_markout_lag_ms: i64,
    pub max_snapshot_age_ms: i64,
    pub max_m0_anchor_delay_ms: i64,
}

impl Default for M4DatasetConfig {
    fn default() -> Self {
        Self {
            max_markout_lag_ms: 5_000,
            max_snapshot_age_ms: 2_000,
            max_m0_anchor_delay_ms: 10_000,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4SourceFile {
    pub original_path: PathBuf,
    pub snapshot_path: PathBuf,
    pub sha256: String,
    pub bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4SourceProvenance {
    pub source_m2_schema_version: String,
    pub max_markout_lag_ms: i64,
    pub max_snapshot_age_ms: i64,
    pub max_m0_anchor_delay_ms: i64,
    pub markouts: M4SourceFile,
    pub microstructure: M4SourceFile,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4DatasetRow {
    pub event_cluster_id: String,
    pub phase: M2Phase,
    pub observation_time_ms: i64,
    pub target_settlement_ms: i64,
    pub features: [f64; 6],
    pub baseline_distance_to_strike_bps: Option<f64>,
    pub actual_up: bool,
    pub event_weight: f64,
    pub session: String,
    pub volatility_regime: String,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4Dataset {
    pub schema_version: String,
    pub dataset_sha256: String,
    pub feature_names: Vec<String>,
    pub source: M4SourceProvenance,
    pub independent_events: usize,
    pub rows: Vec<M4DatasetRow>,
    pub actionable: bool,
}

pub fn build_m4_dataset_from_m2_rows(
    source_rows: &[M2DatasetRow],
    source: M4SourceProvenance,
) -> anyhow::Result<M4Dataset> {
    validate_source(&source)?;

    let mut unique = BTreeMap::<(String, M2Phase), M2DatasetRow>::new();
    for row in source_rows {
        validate_source_row(row)?;
        let key = (row.event_cluster_id.clone(), row.phase);
        if let Some(existing) = unique.get(&key) {
            ensure!(existing == row, "conflicting duplicate M4 source row");
        } else {
            unique.insert(key, row.clone());
        }
    }

    let mut event_truth = BTreeMap::<String, (i64, bool)>::new();
    for row in unique.values() {
        let truth = (row.target_settlement_ms, row.actual_up);
        if let Some(existing) = event_truth.get(&row.event_cluster_id) {
            ensure!(
                *existing == truth,
                "M4 event has conflicting target or settlement label"
            );
        } else {
            event_truth.insert(row.event_cluster_id.clone(), truth);
        }
    }

    let mut phase_count = BTreeMap::<String, usize>::new();
    for row in unique.values() {
        *phase_count.entry(row.event_cluster_id.clone()).or_default() += 1;
    }

    let mut rows = unique
        .into_values()
        .map(|row| {
            let momentum_missing = f64::from(row.price_change_60s_bps.is_none());
            let momentum = row.price_change_60s_bps.unwrap_or(0.0);
            let phase_is_m3 = f64::from(row.phase == M2Phase::M3);
            let count = phase_count[&row.event_cluster_id];
            ensure!((1..=2).contains(&count), "invalid M4 event phase count");
            Ok(M4DatasetRow {
                event_cluster_id: row.event_cluster_id,
                phase: row.phase,
                observation_time_ms: row.observation_time_ms,
                target_settlement_ms: row.target_settlement_ms,
                features: [
                    row.z_remaining,
                    momentum,
                    phase_is_m3,
                    row.z_remaining * phase_is_m3,
                    momentum * phase_is_m3,
                    momentum_missing,
                ],
                baseline_distance_to_strike_bps: Some(row.distance_to_strike_bps),
                actual_up: row.actual_up,
                event_weight: 1.0 / count as f64,
                session: session(row.observation_time_ms)?.to_string(),
                volatility_regime: volatility_regime(row.m0_remaining_volatility_bps).to_string(),
                actionable: false,
            })
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    rows.sort_by(|left, right| {
        left.target_settlement_ms
            .cmp(&right.target_settlement_ms)
            .then_with(|| left.event_cluster_id.cmp(&right.event_cluster_id))
            .then_with(|| left.phase.cmp(&right.phase))
    });

    let mut dataset = M4Dataset {
        schema_version: M4_DATASET_SCHEMA_VERSION.to_string(),
        dataset_sha256: String::new(),
        feature_names: M4_FEATURE_NAMES.iter().map(ToString::to_string).collect(),
        source,
        independent_events: event_truth.len(),
        rows,
        actionable: false,
    };
    dataset.dataset_sha256 = dataset_hash(&dataset)?;
    validate_m4_dataset(&dataset)?;
    Ok(dataset)
}

pub fn validate_m4_dataset(dataset: &M4Dataset) -> anyhow::Result<()> {
    ensure!(
        dataset.schema_version == M4_DATASET_SCHEMA_VERSION,
        "unsupported M4 dataset schema"
    );
    ensure!(
        dataset.feature_names
            == M4_FEATURE_NAMES
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>(),
        "M4 feature contract mismatch"
    );
    ensure!(
        !dataset.actionable,
        "M4 research dataset cannot be actionable"
    );
    validate_source(&dataset.source)?;
    ensure!(
        dataset.independent_events
            == dataset
                .rows
                .iter()
                .map(|row| row.event_cluster_id.as_str())
                .collect::<BTreeSet<_>>()
                .len(),
        "M4 independent event count mismatch"
    );
    let mut weights = BTreeMap::<&str, f64>::new();
    let mut truth = BTreeMap::<&str, (i64, bool)>::new();
    let mut keys = BTreeSet::new();
    for row in &dataset.rows {
        ensure!(!row.actionable, "M4 row cannot be actionable");
        ensure!(
            row.observation_time_ms < row.target_settlement_ms,
            "M4 row is not causal"
        );
        ensure!(
            row.features.iter().all(|value| value.is_finite())
                && row
                    .baseline_distance_to_strike_bps
                    .is_none_or(f64::is_finite),
            "M4 row contains a non-finite feature"
        );
        ensure!(
            row.event_weight.is_finite() && row.event_weight > 0.0,
            "invalid M4 event weight"
        );
        ensure!(
            keys.insert((&row.event_cluster_id, row.phase)),
            "duplicate M4 event phase"
        );
        *weights.entry(&row.event_cluster_id).or_default() += row.event_weight;
        let value = (row.target_settlement_ms, row.actual_up);
        if let Some(existing) = truth.insert(&row.event_cluster_id, value) {
            ensure!(existing == value, "M4 event truth mismatch");
        }
    }
    ensure!(
        weights.values().all(|weight| (*weight - 1.0).abs() < 1e-12),
        "M4 event weights must sum to one"
    );
    ensure!(
        dataset.dataset_sha256 == dataset_hash(dataset)?,
        "M4 dataset hash mismatch"
    );
    Ok(())
}

fn validate_source(source: &M4SourceProvenance) -> anyhow::Result<()> {
    ensure!(
        source.source_m2_schema_version == M2_DATASET_SCHEMA_VERSION,
        "unsupported M4 source dataset schema"
    );
    ensure!(
        source.max_markout_lag_ms >= 0
            && source.max_snapshot_age_ms >= 0
            && source.max_m0_anchor_delay_ms >= 0,
        "M4 source tolerances must be non-negative"
    );
    for file in [&source.markouts, &source.microstructure] {
        ensure!(file.bytes > 0, "M4 source file is empty");
        ensure!(
            file.sha256.starts_with("sha256:") && file.sha256.len() > "sha256:".len(),
            "M4 source hash is missing"
        );
    }
    Ok(())
}

fn validate_source_row(row: &M2DatasetRow) -> anyhow::Result<()> {
    ensure!(!row.event_cluster_id.is_empty(), "M4 event id is empty");
    ensure!(
        row.observation_time_ms < row.target_settlement_ms,
        "M4 source row is not causal"
    );
    ensure!(
        row.z_remaining.is_finite()
            && row.m0_remaining_volatility_bps.is_finite()
            && row.m0_remaining_volatility_bps > 0.0
            && row.price_change_60s_bps.is_none_or(f64::is_finite),
        "M4 source row contains invalid features"
    );
    Ok(())
}

fn session(timestamp_ms: i64) -> anyhow::Result<&'static str> {
    let time = chrono::DateTime::<Utc>::from_timestamp_millis(timestamp_ms)
        .context("M4 observation timestamp is invalid")?;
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

pub(super) fn dataset_hash(dataset: &M4Dataset) -> anyhow::Result<String> {
    let mut unsigned = dataset.clone();
    unsigned.dataset_sha256.clear();
    let bytes = serde_json::to_vec(&unsigned)?;
    Ok(sha256_prefixed(&bytes))
}
