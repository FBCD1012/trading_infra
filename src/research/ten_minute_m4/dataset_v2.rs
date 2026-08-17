use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use anyhow::{Context, ensure};
use chrono::{Timelike, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::research::ten_minute_m2::M2Phase;

use super::{M4_FEATURE_NAMES, M4RecoveryLedger, M4RecoveryQuality};

pub const M4_RECOVERY_DATASET_SCHEMA_VERSION: &str = "ten-minute-m4-recovery-dataset.v2";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum M4RecoveryDatasetKind {
    ExactOnly,
    ExactPlusReconstructed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4RecoveryDatasetRow {
    pub event_cluster_id: String,
    pub phase: M2Phase,
    pub observation_time_ms: i64,
    pub target_settlement_ms: i64,
    pub features: [f64; 6],
    pub baseline_distance_to_strike_bps: Option<f64>,
    pub actual_up: bool,
    pub event_weight: f64,
    pub source_quality: M4RecoveryQuality,
    pub session: String,
    pub volatility_regime: String,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4RecoveryDataset {
    pub schema_version: String,
    pub dataset_sha256: String,
    pub source_ledger_schema_version: String,
    pub kind: M4RecoveryDatasetKind,
    pub reconstruction_weight: f64,
    pub feature_names: Vec<String>,
    pub independent_events: usize,
    pub rows: Vec<M4RecoveryDatasetRow>,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4RecoveryDatasetPair {
    pub exact_only: M4RecoveryDataset,
    pub blended: M4RecoveryDataset,
}

pub fn materialize_m4_recovery_datasets(
    ledger: &M4RecoveryLedger,
    reconstruction_weight: f64,
) -> anyhow::Result<M4RecoveryDatasetPair> {
    ensure!(
        reconstruction_weight.is_finite() && (0.0..1.0).contains(&reconstruction_weight),
        "M4 reconstruction weight must be strictly between zero and one"
    );
    ensure!(
        !ledger.actionable,
        "M4 recovery ledger cannot be actionable"
    );
    let exact_only = materialize(
        ledger,
        M4RecoveryDatasetKind::ExactOnly,
        reconstruction_weight,
    )?;
    let blended = materialize(
        ledger,
        M4RecoveryDatasetKind::ExactPlusReconstructed,
        reconstruction_weight,
    )?;
    Ok(M4RecoveryDatasetPair {
        exact_only,
        blended,
    })
}

pub fn validate_m4_recovery_dataset(dataset: &M4RecoveryDataset) -> anyhow::Result<()> {
    ensure!(
        dataset.schema_version == M4_RECOVERY_DATASET_SCHEMA_VERSION,
        "unsupported M4 recovery dataset schema"
    );
    ensure!(
        !dataset.actionable,
        "M4 recovery dataset cannot be actionable"
    );
    ensure!(
        dataset.reconstruction_weight.is_finite()
            && (0.0..1.0).contains(&dataset.reconstruction_weight),
        "invalid M4 recovery dataset weight"
    );
    ensure!(
        dataset.feature_names
            == M4_FEATURE_NAMES
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>(),
        "M4 recovery feature contract mismatch"
    );
    let mut weights = BTreeMap::<&str, f64>::new();
    let mut truths = BTreeMap::<&str, (i64, bool)>::new();
    let mut keys = BTreeSet::new();
    for row in &dataset.rows {
        ensure!(!row.actionable, "M4 recovery row cannot be actionable");
        ensure!(
            row.observation_time_ms < row.target_settlement_ms,
            "M4 recovery dataset row is not causal"
        );
        ensure!(
            row.features.iter().all(|value| value.is_finite())
                && row
                    .baseline_distance_to_strike_bps
                    .is_none_or(f64::is_finite)
                && row.event_weight.is_finite()
                && row.event_weight > 0.0,
            "M4 recovery dataset row has invalid numeric values"
        );
        ensure!(
            matches!(
                row.source_quality,
                M4RecoveryQuality::Exact | M4RecoveryQuality::Reconstructed
            ),
            "M4 non-training quality entered a dataset"
        );
        if dataset.kind == M4RecoveryDatasetKind::ExactOnly {
            ensure!(
                row.source_quality == M4RecoveryQuality::Exact,
                "M4 exact-only dataset contains reconstructed rows"
            );
        }
        ensure!(
            keys.insert((&row.event_cluster_id, row.phase)),
            "duplicate M4 recovery event phase"
        );
        *weights.entry(&row.event_cluster_id).or_default() += row.event_weight;
        let truth = (row.target_settlement_ms, row.actual_up);
        if let Some(existing) = truths.insert(&row.event_cluster_id, truth) {
            ensure!(existing == truth, "M4 recovery event truth mismatch");
        }
    }
    ensure!(
        weights.values().all(|weight| (*weight - 1.0).abs() < 1e-12),
        "M4 recovery event weights must sum to one"
    );
    ensure!(
        dataset.independent_events == truths.len(),
        "M4 recovery independent event count mismatch"
    );
    ensure!(
        dataset.dataset_sha256 == dataset_hash(dataset)?,
        "M4 recovery dataset hash mismatch"
    );
    Ok(())
}

pub fn persist_m4_recovery_datasets(
    output_dir: &Path,
    datasets: &M4RecoveryDatasetPair,
) -> anyhow::Result<()> {
    validate_m4_recovery_dataset(&datasets.exact_only)?;
    validate_m4_recovery_dataset(&datasets.blended)?;
    for (name, dataset) in [
        ("m4_dataset_exact_v2.json", &datasets.exact_only),
        (
            "m4_dataset_exact_plus_reconstructed_v2.json",
            &datasets.blended,
        ),
    ] {
        let path = output_dir.join(name);
        ensure!(!path.exists(), "refusing to overwrite {}", path.display());
        crate::storage::atomic_json::write_pretty_durable(&path, dataset)?;
    }
    Ok(())
}

fn materialize(
    ledger: &M4RecoveryLedger,
    kind: M4RecoveryDatasetKind,
    reconstruction_weight: f64,
) -> anyhow::Result<M4RecoveryDataset> {
    let eligible = ledger
        .rows
        .iter()
        .filter(|row| {
            row.included_in_training
                && match kind {
                    M4RecoveryDatasetKind::ExactOnly => row.quality == M4RecoveryQuality::Exact,
                    M4RecoveryDatasetKind::ExactPlusReconstructed => matches!(
                        row.quality,
                        M4RecoveryQuality::Exact | M4RecoveryQuality::Reconstructed
                    ),
                }
        })
        .collect::<Vec<_>>();
    let mut event_raw_weight = BTreeMap::<&str, f64>::new();
    for row in &eligible {
        *event_raw_weight
            .entry(row.event_cluster_id.as_str())
            .or_default() += quality_weight(row.quality, reconstruction_weight);
    }
    let mut rows = eligible
        .into_iter()
        .map(|row| {
            let z = row
                .features
                .z_remaining
                .context("trainable M4 recovery row lacks z_remaining")?;
            let momentum_missing = f64::from(row.features.price_change_60s_bps.is_none());
            let momentum = row.features.price_change_60s_bps.unwrap_or(0.0);
            let phase_is_m3 = f64::from(row.phase == M2Phase::M3);
            let denominator = event_raw_weight[row.event_cluster_id.as_str()];
            Ok(M4RecoveryDatasetRow {
                event_cluster_id: row.event_cluster_id.clone(),
                phase: row.phase,
                observation_time_ms: row.observation_time_ms,
                target_settlement_ms: row.target_settlement_ms,
                features: [
                    z,
                    momentum,
                    phase_is_m3,
                    z * phase_is_m3,
                    momentum * phase_is_m3,
                    momentum_missing,
                ],
                baseline_distance_to_strike_bps: row.features.distance_to_strike_bps,
                actual_up: row.actual_up,
                event_weight: quality_weight(row.quality, reconstruction_weight) / denominator,
                source_quality: row.quality,
                session: session(row.observation_time_ms)?.to_string(),
                volatility_regime: row
                    .features
                    .remaining_volatility_bps
                    .map(volatility_regime)
                    .unwrap_or("unknown_reconstructed")
                    .to_string(),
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
    let mut dataset = M4RecoveryDataset {
        schema_version: M4_RECOVERY_DATASET_SCHEMA_VERSION.to_string(),
        dataset_sha256: String::new(),
        source_ledger_schema_version: ledger.schema_version.clone(),
        kind,
        reconstruction_weight,
        feature_names: M4_FEATURE_NAMES.iter().map(ToString::to_string).collect(),
        independent_events: rows
            .iter()
            .map(|row| row.event_cluster_id.as_str())
            .collect::<BTreeSet<_>>()
            .len(),
        rows,
        actionable: false,
    };
    dataset.dataset_sha256 = dataset_hash(&dataset)?;
    validate_m4_recovery_dataset(&dataset)?;
    Ok(dataset)
}

fn quality_weight(quality: M4RecoveryQuality, reconstruction_weight: f64) -> f64 {
    match quality {
        M4RecoveryQuality::Exact => 1.0,
        M4RecoveryQuality::Reconstructed => reconstruction_weight,
        M4RecoveryQuality::Partial | M4RecoveryQuality::Rejected => 0.0,
    }
}

fn session(timestamp_ms: i64) -> anyhow::Result<&'static str> {
    let time = chrono::DateTime::<Utc>::from_timestamp_millis(timestamp_ms)
        .context("M4 recovery observation timestamp is invalid")?;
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

fn dataset_hash(dataset: &M4RecoveryDataset) -> anyhow::Result<String> {
    let mut unsigned = dataset.clone();
    unsigned.dataset_sha256.clear();
    Ok(format!(
        "sha256:{:x}",
        Sha256::digest(serde_json::to_vec(&unsigned)?)
    ))
}
