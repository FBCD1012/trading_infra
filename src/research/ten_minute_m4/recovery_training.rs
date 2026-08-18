use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};

use super::{
    M4Dataset, M4DatasetRow, M4DevelopmentTraining, M4ProbabilityDiagnostics, M4ProbabilityMetrics,
    M4RecoveryDataset, M4RecoveryDatasetPair, M4RecoveryLedger, M4RecoveryQuality, M4ScoredRow,
    M4SourceFile, M4SourceProvenance, M4TrainingConfig, dataset::dataset_hash,
    m4_probability_diagnostics, materialize_m4_recovery_datasets, predict_m4_probability,
    train_m4_development, validate_m4_recovery_dataset,
};

pub const M4_RECOVERY_TRAINING_COMPARISON_FILE: &str = "m4_recovery_training_comparison_v2.json";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4RecoveryTrainingConfig {
    pub training: M4TrainingConfig,
    pub reconstruction_weight_grid: Vec<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4RecoveryTrainingComparison {
    pub selected_reconstruction_weight: f64,
    pub holdout_event_ids: Vec<String>,
    pub excluded_post_boundary_reconstructed_events: Vec<String>,
    pub exact_training: M4DevelopmentTraining,
    pub blended_training: M4DevelopmentTraining,
    pub exact_holdout: M4ProbabilityDiagnostics,
    pub blended_holdout: M4ProbabilityDiagnostics,
    pub blended_oof_by_quality: BTreeMap<String, M4ProbabilityDiagnostics>,
    pub blockers: Vec<String>,
    pub candidate_created: bool,
    pub actionable: bool,
}

pub fn train_m4_recovery_comparison(
    ledger: &M4RecoveryLedger,
    config: &M4RecoveryTrainingConfig,
) -> anyhow::Result<M4RecoveryTrainingComparison> {
    validate_config(config)?;
    let first_pair = materialize_m4_recovery_datasets(
        ledger,
        *config
            .reconstruction_weight_grid
            .first()
            .context("M4 reconstruction weight grid is empty")?,
    )?;
    let exact_events = sorted_events(&first_pair.exact_only);
    ensure!(
        exact_events.len() > config.training.holdout_events,
        "M4 exact recovery dataset is too small for a sealed holdout"
    );
    let holdout_event_ids = exact_events[exact_events.len() - config.training.holdout_events..]
        .iter()
        .map(|(_, id, _)| id.clone())
        .collect::<Vec<_>>();
    let holdout_set = holdout_event_ids
        .iter()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    let holdout_first_observation = first_pair
        .exact_only
        .rows
        .iter()
        .filter(|row| holdout_set.contains(row.event_cluster_id.as_str()))
        .map(|row| row.observation_time_ms)
        .min()
        .context("M4 exact holdout has no observations")?;

    let exact_aligned = align_dataset(
        &first_pair.exact_only,
        &holdout_set,
        holdout_first_observation,
    )?;
    let exact_training = train_m4_development(&exact_aligned, &config.training)?;
    ensure!(
        exact_training.holdout_event_ids == holdout_event_ids,
        "M4 exact training did not preserve the declared holdout"
    );

    let mut best = None::<(
        usize,
        f64,
        f64,
        M4RecoveryDatasetPair,
        M4Dataset,
        M4DevelopmentTraining,
        Vec<String>,
    )>;
    for (index, weight) in config
        .reconstruction_weight_grid
        .iter()
        .copied()
        .enumerate()
    {
        let pair = materialize_m4_recovery_datasets(ledger, weight)?;
        let (aligned, excluded) =
            align_blended_dataset(&pair.blended, &holdout_set, holdout_first_observation)?;
        let training = train_m4_development(&aligned, &config.training)?;
        ensure!(
            training.holdout_event_ids == holdout_event_ids,
            "M4 blended training did not preserve the exact holdout"
        );
        let candidate = (
            index,
            training.oof_diagnostics.overall.log_loss,
            training.oof_diagnostics.overall.brier,
            pair,
            aligned,
            training,
            excluded,
        );
        if best.as_ref().is_none_or(|current| {
            (candidate.1, candidate.2, candidate.0) < (current.1, current.2, current.0)
        }) {
            best = Some(candidate);
        }
    }
    let (_, _, _, selected_pair, _blended_aligned, blended_training, excluded) =
        best.context("M4 reconstruction weight selection produced no result")?;

    let exact_holdout_rows = holdout_rows(&exact_aligned, &holdout_set);
    let exact_scores = score_rows(&exact_training, &exact_holdout_rows)?;
    let blended_scores = score_rows(&blended_training, &exact_holdout_rows)?;
    let exact_holdout = m4_probability_diagnostics(&exact_scores, 0.70)?;
    let blended_holdout = m4_probability_diagnostics(&blended_scores, 0.70)?;
    let blended_oof_by_quality = diagnostics_by_quality(
        &blended_training.oof_predictions,
        &selected_pair.blended,
        0.70,
    )?;
    let blockers =
        m4_recovery_comparison_blockers(&exact_holdout.overall, &blended_holdout.overall);

    Ok(M4RecoveryTrainingComparison {
        selected_reconstruction_weight: selected_pair.blended.reconstruction_weight,
        holdout_event_ids,
        excluded_post_boundary_reconstructed_events: excluded,
        exact_training,
        blended_training,
        exact_holdout,
        blended_holdout,
        blended_oof_by_quality,
        blockers,
        candidate_created: false,
        actionable: false,
    })
}

pub fn persist_m4_recovery_training_comparison(
    output_dir: &Path,
    comparison: &M4RecoveryTrainingComparison,
) -> anyhow::Result<()> {
    validate_training_comparison(comparison)?;
    let path = output_dir.join(M4_RECOVERY_TRAINING_COMPARISON_FILE);
    ensure!(
        !path.exists(),
        "refusing to overwrite M4 recovery training comparison"
    );
    trading_infra::storage::atomic_json::write_pretty_durable(&path, comparison)
}

pub fn load_m4_recovery_training_comparison(
    output_dir: &Path,
) -> anyhow::Result<M4RecoveryTrainingComparison> {
    let path = output_dir.join(M4_RECOVERY_TRAINING_COMPARISON_FILE);
    let comparison: M4RecoveryTrainingComparison = serde_json::from_slice(
        &fs::read(&path).with_context(|| format!("failed to read {}", path.display()))?,
    )
    .with_context(|| format!("invalid M4 recovery training comparison {}", path.display()))?;
    validate_training_comparison(&comparison)?;
    Ok(comparison)
}

fn validate_training_comparison(comparison: &M4RecoveryTrainingComparison) -> anyhow::Result<()> {
    ensure!(
        !comparison.actionable && !comparison.candidate_created,
        "M4 recovery comparison must remain research-only"
    );
    ensure!(
        comparison.selected_reconstruction_weight.is_finite()
            && (0.0..1.0).contains(&comparison.selected_reconstruction_weight),
        "invalid selected M4 reconstruction weight"
    );
    ensure!(
        !comparison.holdout_event_ids.is_empty(),
        "M4 recovery holdout is empty"
    );
    Ok(())
}

pub fn m4_recovery_comparison_blockers(
    exact: &M4ProbabilityMetrics,
    blended: &M4ProbabilityMetrics,
) -> Vec<String> {
    let mut blockers = Vec::new();
    if blended.brier >= exact.brier {
        blockers.push("blended_exact_holdout_brier_not_better".to_string());
    }
    if blended.log_loss >= exact.log_loss {
        blockers.push("blended_exact_holdout_log_loss_not_better".to_string());
    }
    if blended.ece > exact.ece {
        blockers.push("blended_exact_holdout_ece_worse".to_string());
    }
    blockers
}

fn validate_config(config: &M4RecoveryTrainingConfig) -> anyhow::Result<()> {
    ensure!(
        !config.reconstruction_weight_grid.is_empty()
            && config
                .reconstruction_weight_grid
                .iter()
                .all(|weight| weight.is_finite() && (0.0..1.0).contains(weight))
            && config
                .reconstruction_weight_grid
                .windows(2)
                .all(|pair| pair[0] < pair[1]),
        "invalid M4 reconstruction weight grid"
    );
    Ok(())
}

fn sorted_events(dataset: &M4RecoveryDataset) -> Vec<(i64, String, i64)> {
    let mut events = BTreeMap::<&str, (i64, i64)>::new();
    for row in &dataset.rows {
        events
            .entry(&row.event_cluster_id)
            .and_modify(|event| {
                event.0 = event.0.max(row.target_settlement_ms);
                event.1 = event.1.min(row.observation_time_ms);
            })
            .or_insert((row.target_settlement_ms, row.observation_time_ms));
    }
    let mut events = events
        .into_iter()
        .map(|(id, (target, observation))| (target, id.to_string(), observation))
        .collect::<Vec<_>>();
    events.sort();
    events
}

fn align_dataset(
    dataset: &M4RecoveryDataset,
    holdout: &BTreeSet<&str>,
    holdout_first_observation: i64,
) -> anyhow::Result<M4Dataset> {
    validate_m4_recovery_dataset(dataset)?;
    let rows = dataset
        .rows
        .iter()
        .filter(|row| {
            holdout.contains(row.event_cluster_id.as_str())
                || row.target_settlement_ms < holdout_first_observation
        })
        .map(to_v1_row)
        .collect();
    recovery_training_dataset(dataset, rows)
}

fn align_blended_dataset(
    dataset: &M4RecoveryDataset,
    holdout: &BTreeSet<&str>,
    holdout_first_observation: i64,
) -> anyhow::Result<(M4Dataset, Vec<String>)> {
    validate_m4_recovery_dataset(dataset)?;
    let excluded = dataset
        .rows
        .iter()
        .filter(|row| {
            row.source_quality == M4RecoveryQuality::Reconstructed
                && !holdout.contains(row.event_cluster_id.as_str())
                && row.target_settlement_ms >= holdout_first_observation
        })
        .map(|row| row.event_cluster_id.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    Ok((
        align_dataset(dataset, holdout, holdout_first_observation)?,
        excluded,
    ))
}

fn recovery_training_dataset(
    source: &M4RecoveryDataset,
    rows: Vec<M4DatasetRow>,
) -> anyhow::Result<M4Dataset> {
    let source_file = |name: &str| M4SourceFile {
        original_path: format!("recovery://{name}").into(),
        snapshot_path: format!("recovery/{name}").into(),
        sha256: source.dataset_sha256.clone(),
        bytes: 1,
    };
    let mut dataset = M4Dataset {
        schema_version: super::M4_DATASET_SCHEMA_VERSION.to_string(),
        dataset_sha256: String::new(),
        feature_names: super::M4_FEATURE_NAMES
            .iter()
            .map(ToString::to_string)
            .collect(),
        source: M4SourceProvenance {
            source_m2_schema_version: "ten-minute-m2-dataset.v2".to_string(),
            max_markout_lag_ms: 5_000,
            max_snapshot_age_ms: 2_000,
            max_m0_anchor_delay_ms: 10_000,
            markouts: source_file("ledger"),
            microstructure: source_file("features"),
        },
        independent_events: rows
            .iter()
            .map(|row| row.event_cluster_id.as_str())
            .collect::<BTreeSet<_>>()
            .len(),
        rows,
        actionable: false,
    };
    dataset.dataset_sha256 = dataset_hash(&dataset)?;
    super::validate_m4_dataset(&dataset)?;
    Ok(dataset)
}

fn to_v1_row(row: &super::M4RecoveryDatasetRow) -> M4DatasetRow {
    M4DatasetRow {
        event_cluster_id: row.event_cluster_id.clone(),
        phase: row.phase,
        observation_time_ms: row.observation_time_ms,
        target_settlement_ms: row.target_settlement_ms,
        features: row.features,
        baseline_distance_to_strike_bps: row.baseline_distance_to_strike_bps,
        actual_up: row.actual_up,
        event_weight: row.event_weight,
        session: row.session.clone(),
        volatility_regime: row.volatility_regime.clone(),
        actionable: false,
    }
}

fn holdout_rows(dataset: &M4Dataset, ids: &BTreeSet<&str>) -> Vec<M4DatasetRow> {
    dataset
        .rows
        .iter()
        .filter(|row| ids.contains(row.event_cluster_id.as_str()))
        .cloned()
        .collect()
}

fn score_rows(
    training: &M4DevelopmentTraining,
    rows: &[M4DatasetRow],
) -> anyhow::Result<Vec<M4ScoredRow>> {
    rows.iter()
        .map(|row| {
            let prediction = predict_m4_probability(&training.development_model, row)?;
            Ok(M4ScoredRow {
                event_cluster_id: row.event_cluster_id.clone(),
                phase: row.phase,
                observation_time_ms: row.observation_time_ms,
                target_settlement_ms: row.target_settlement_ms,
                up_probability: prediction.up_probability,
                actual_up: row.actual_up,
                event_weight: row.event_weight,
                session: row.session.clone(),
                volatility_regime: row.volatility_regime.clone(),
            })
        })
        .collect()
}

fn diagnostics_by_quality(
    scores: &[M4ScoredRow],
    source: &M4RecoveryDataset,
    threshold: f64,
) -> anyhow::Result<BTreeMap<String, M4ProbabilityDiagnostics>> {
    let quality = source
        .rows
        .iter()
        .map(|row| {
            (
                (row.event_cluster_id.as_str(), row.phase),
                row.source_quality,
            )
        })
        .collect::<BTreeMap<_, _>>();
    let mut grouped = BTreeMap::<String, Vec<M4ScoredRow>>::new();
    for score in scores {
        let row_quality = quality
            .get(&(score.event_cluster_id.as_str(), score.phase))
            .context("M4 OOF score lacks source quality")?;
        let name = match row_quality {
            M4RecoveryQuality::Exact => "exact",
            M4RecoveryQuality::Reconstructed => "reconstructed",
            M4RecoveryQuality::Partial | M4RecoveryQuality::Rejected => {
                anyhow::bail!("M4 OOF contains a non-training source quality")
            }
        };
        grouped
            .entry(name.to_string())
            .or_default()
            .push(score.clone());
    }
    grouped
        .into_iter()
        .map(|(name, rows)| Ok((name, m4_probability_diagnostics(&rows, threshold)?)))
        .collect()
}
