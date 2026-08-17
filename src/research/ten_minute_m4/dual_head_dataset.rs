use std::collections::{BTreeMap, BTreeSet};

use anyhow::ensure;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::research::ten_minute_m2::M2Phase;

use super::{
    M4RecoveryHead, M4RecoveryLedger, M4RecoveryQuality, recovery_row_is_trainable_for_head,
    validate_recovery_ledger,
};

pub const M4_DUAL_HEAD_DATASET_SCHEMA_VERSION: &str = "ten-minute-m4-dual-head-dataset.v3";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum M4DualHeadDatasetKind {
    ExactOnly,
    ExactPlusRecovered,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4DualHeadDatasetRow {
    pub event_cluster_id: String,
    pub phase: M2Phase,
    pub observation_time_ms: i64,
    pub target_settlement_ms: i64,
    pub z_remaining: Option<f64>,
    pub price_change_60s_bps: Option<f64>,
    pub distance_to_strike_bps: Option<f64>,
    pub actual_up: bool,
    pub event_weight: f64,
    pub source_quality: M4RecoveryQuality,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4DualHeadDataset {
    pub schema_version: String,
    pub dataset_sha256: String,
    pub source_ledger_schema_version: String,
    pub kind: M4DualHeadDatasetKind,
    pub m2_recovery_weight: f64,
    pub m3_recovery_weight: f64,
    pub independent_events: usize,
    pub rows: Vec<M4DualHeadDatasetRow>,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4DualHeadDatasetPair {
    pub exact_only: M4DualHeadDataset,
    pub blended: M4DualHeadDataset,
}

pub fn build_m4_dual_head_datasets(
    ledger: &M4RecoveryLedger,
    recovery_weight: f64,
) -> anyhow::Result<M4DualHeadDatasetPair> {
    build_m4_dual_head_datasets_with_weights(ledger, recovery_weight, recovery_weight)
}

pub fn build_m4_dual_head_datasets_with_weights(
    ledger: &M4RecoveryLedger,
    m2_recovery_weight: f64,
    m3_recovery_weight: f64,
) -> anyhow::Result<M4DualHeadDatasetPair> {
    validate_recovery_ledger(ledger)?;
    ensure!(
        valid_recovery_weight(m2_recovery_weight) && valid_recovery_weight(m3_recovery_weight),
        "invalid M4 dual-head phase recovery weight"
    );
    Ok(M4DualHeadDatasetPair {
        exact_only: materialize(
            ledger,
            M4DualHeadDatasetKind::ExactOnly,
            m2_recovery_weight,
            m3_recovery_weight,
        )?,
        blended: materialize(
            ledger,
            M4DualHeadDatasetKind::ExactPlusRecovered,
            m2_recovery_weight,
            m3_recovery_weight,
        )?,
    })
}

pub fn validate_m4_dual_head_dataset(dataset: &M4DualHeadDataset) -> anyhow::Result<()> {
    ensure!(
        dataset.schema_version == M4_DUAL_HEAD_DATASET_SCHEMA_VERSION && !dataset.actionable,
        "unsupported or actionable M4 dual-head dataset"
    );
    ensure!(
        valid_recovery_weight(dataset.m2_recovery_weight)
            && valid_recovery_weight(dataset.m3_recovery_weight),
        "invalid M4 dual-head phase recovery weight"
    );
    let mut event_weights = BTreeMap::<&str, f64>::new();
    for row in &dataset.rows {
        ensure!(
            !row.actionable
                && row.observation_time_ms < row.target_settlement_ms
                && row.event_weight.is_finite()
                && row.event_weight > 0.0,
            "invalid M4 dual-head row"
        );
        for value in [
            row.z_remaining,
            row.price_change_60s_bps,
            row.distance_to_strike_bps,
        ]
        .into_iter()
        .flatten()
        {
            ensure!(value.is_finite(), "non-finite M4 dual-head feature");
        }
        match row.phase {
            M2Phase::M2 => ensure!(row.z_remaining.is_some(), "M2 dual-head row lacks Z"),
            M2Phase::M3 => ensure!(
                row.distance_to_strike_bps.is_some(),
                "M3 dual-head row lacks distance"
            ),
        }
        if dataset.kind == M4DualHeadDatasetKind::ExactOnly {
            ensure!(
                row.source_quality == M4RecoveryQuality::Exact,
                "exact M4 dual-head dataset contains recovered rows"
            );
        }
        *event_weights.entry(&row.event_cluster_id).or_default() += row.event_weight;
    }
    ensure!(
        event_weights
            .values()
            .all(|weight| (*weight - 1.0).abs() < 1e-12),
        "M4 dual-head event weights must sum to one"
    );
    ensure!(
        dataset.independent_events == event_weights.len(),
        "M4 dual-head independent event count mismatch"
    );
    ensure!(
        dataset.dataset_sha256 == dataset_hash(dataset)?,
        "M4 dual-head dataset hash mismatch"
    );
    Ok(())
}

fn materialize(
    ledger: &M4RecoveryLedger,
    kind: M4DualHeadDatasetKind,
    m2_recovery_weight: f64,
    m3_recovery_weight: f64,
) -> anyhow::Result<M4DualHeadDataset> {
    let eligible = ledger
        .rows
        .iter()
        .filter(|row| {
            let head = match row.phase {
                M2Phase::M2 => M4RecoveryHead::M2ZMomentum,
                M2Phase::M3 => M4RecoveryHead::M3Distance,
            };
            recovery_row_is_trainable_for_head(row, head)
                && (kind == M4DualHeadDatasetKind::ExactPlusRecovered
                    || row.quality == M4RecoveryQuality::Exact)
                && (row.quality == M4RecoveryQuality::Exact
                    || phase_recovery_weight(row.phase, m2_recovery_weight, m3_recovery_weight)
                        > 0.0)
        })
        .collect::<Vec<_>>();
    let mut raw_event_weights = BTreeMap::<&str, f64>::new();
    for row in &eligible {
        *raw_event_weights
            .entry(row.event_cluster_id.as_str())
            .or_default() += raw_weight(
            row.quality,
            phase_recovery_weight(row.phase, m2_recovery_weight, m3_recovery_weight),
        );
    }
    let mut rows = eligible
        .into_iter()
        .map(|row| M4DualHeadDatasetRow {
            event_cluster_id: row.event_cluster_id.clone(),
            phase: row.phase,
            observation_time_ms: row.observation_time_ms,
            target_settlement_ms: row.target_settlement_ms,
            z_remaining: row.features.z_remaining,
            price_change_60s_bps: row.features.price_change_60s_bps,
            distance_to_strike_bps: row.features.distance_to_strike_bps,
            actual_up: row.actual_up,
            event_weight: raw_weight(
                row.quality,
                phase_recovery_weight(row.phase, m2_recovery_weight, m3_recovery_weight),
            ) / raw_event_weights[row.event_cluster_id.as_str()],
            source_quality: row.quality,
            actionable: false,
        })
        .collect::<Vec<_>>();
    rows.sort_by(|left, right| {
        left.target_settlement_ms
            .cmp(&right.target_settlement_ms)
            .then_with(|| left.event_cluster_id.cmp(&right.event_cluster_id))
            .then_with(|| left.phase.cmp(&right.phase))
    });
    let mut dataset = M4DualHeadDataset {
        schema_version: M4_DUAL_HEAD_DATASET_SCHEMA_VERSION.to_string(),
        dataset_sha256: String::new(),
        source_ledger_schema_version: ledger.schema_version.clone(),
        kind,
        m2_recovery_weight,
        m3_recovery_weight,
        independent_events: rows
            .iter()
            .map(|row| row.event_cluster_id.as_str())
            .collect::<BTreeSet<_>>()
            .len(),
        rows,
        actionable: false,
    };
    dataset.dataset_sha256 = dataset_hash(&dataset)?;
    validate_m4_dual_head_dataset(&dataset)?;
    Ok(dataset)
}

fn raw_weight(quality: M4RecoveryQuality, recovery_weight: f64) -> f64 {
    if quality == M4RecoveryQuality::Exact {
        1.0
    } else {
        recovery_weight
    }
}

fn phase_recovery_weight(phase: M2Phase, m2_weight: f64, m3_weight: f64) -> f64 {
    match phase {
        M2Phase::M2 => m2_weight,
        M2Phase::M3 => m3_weight,
    }
}

fn valid_recovery_weight(weight: f64) -> bool {
    weight.is_finite() && ((0.0..1.0).contains(&weight) || weight == 0.0)
}

fn dataset_hash(dataset: &M4DualHeadDataset) -> anyhow::Result<String> {
    let mut unsigned = dataset.clone();
    unsigned.dataset_sha256.clear();
    Ok(format!(
        "sha256:{:x}",
        Sha256::digest(serde_json::to_vec(&unsigned)?)
    ))
}
