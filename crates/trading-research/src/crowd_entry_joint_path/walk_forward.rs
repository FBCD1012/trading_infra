use std::collections::HashMap;

use anyhow::ensure;
use serde::{Deserialize, Serialize};

use super::dataset::JointFrameSampleV1;

const TARGET_HORIZON_MS: i64 = 600_000;
const TARGET_TIME_TOLERANCE_MS: i64 = 1_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PurgedWalkForwardConfigV1 {
    pub fold_count: usize,
    pub purge_ms: i64,
    pub max_block_ms: i64,
    pub min_training_samples: usize,
    pub min_validation_samples: usize,
}

impl PurgedWalkForwardConfigV1 {
    fn validate(self) -> anyhow::Result<()> {
        ensure!(self.fold_count > 0, "fold_count must be positive");
        ensure!(self.purge_ms >= 0, "purge_ms must be non-negative");
        ensure!(self.max_block_ms >= 0, "max_block_ms must be non-negative");
        ensure!(
            self.min_training_samples > 0,
            "min_training_samples must be positive"
        );
        ensure!(
            self.min_validation_samples > 0,
            "min_validation_samples must be positive"
        );
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PurgedWalkForwardFoldV1 {
    pub fold_index: usize,
    pub training_indices: Vec<usize>,
    pub validation_indices: Vec<usize>,
    pub training_signal_start_ms: i64,
    pub training_target_cutoff_ms: i64,
    pub validation_signal_start_ms: i64,
    pub validation_signal_end_ms: i64,
    pub validation_target_end_ms: i64,
    pub purge_ms: i64,
    pub max_block_ms: i64,
}

#[derive(Debug)]
struct EventCluster {
    key: String,
    sample_indices: Vec<usize>,
    signal_start_ms: i64,
    signal_end_ms: i64,
    target_end_ms: i64,
}

pub fn build_purged_walk_forward(
    samples: &[JointFrameSampleV1],
    config: PurgedWalkForwardConfigV1,
) -> anyhow::Result<Vec<PurgedWalkForwardFoldV1>> {
    config.validate()?;
    ensure!(!samples.is_empty(), "walk-forward samples are empty");
    let clusters = event_clusters(samples)?;
    let bucket_count = config.fold_count + 1;
    ensure!(
        clusters.len() >= bucket_count,
        "insufficient event clusters: need at least {bucket_count}, got {}",
        clusters.len()
    );
    let separation_ms = config
        .purge_ms
        .checked_add(config.max_block_ms)
        .ok_or_else(|| anyhow::anyhow!("purge and block separation overflow"))?;
    let mut folds = Vec::with_capacity(config.fold_count);
    for fold_index in 0..config.fold_count {
        let validation_bucket = fold_index + 1;
        let validation_start = validation_bucket * clusters.len() / bucket_count;
        let validation_end = (validation_bucket + 1) * clusters.len() / bucket_count;
        ensure!(
            validation_start < validation_end,
            "validation bucket {fold_index} is empty"
        );
        let validation_clusters = &clusters[validation_start..validation_end];
        let validation_signal_start_ms = validation_clusters
            .iter()
            .map(|cluster| cluster.signal_start_ms)
            .min()
            .expect("validation cluster slice is not empty");
        let training_clusters = clusters[..validation_start]
            .iter()
            .filter(|cluster| {
                cluster
                    .target_end_ms
                    .checked_add(separation_ms)
                    .is_some_and(|cutoff| cutoff <= validation_signal_start_ms)
            })
            .collect::<Vec<_>>();
        let mut training_indices = training_clusters
            .iter()
            .flat_map(|cluster| cluster.sample_indices.iter().copied())
            .collect::<Vec<_>>();
        let mut validation_indices = validation_clusters
            .iter()
            .flat_map(|cluster| cluster.sample_indices.iter().copied())
            .collect::<Vec<_>>();
        sort_sample_indices(samples, &mut training_indices);
        sort_sample_indices(samples, &mut validation_indices);
        ensure!(
            training_indices.len() >= config.min_training_samples,
            "fold {fold_index} has insufficient training samples: need {}, got {}",
            config.min_training_samples,
            training_indices.len()
        );
        ensure!(
            validation_indices.len() >= config.min_validation_samples,
            "fold {fold_index} has insufficient validation samples: need {}, got {}",
            config.min_validation_samples,
            validation_indices.len()
        );
        let training_signal_start_ms = training_indices
            .iter()
            .map(|&index| samples[index].frame.end_ts_ms)
            .min()
            .expect("training indices are not empty");
        let training_target_cutoff_ms = training_indices
            .iter()
            .map(|&index| samples[index].target.target_ts_ms)
            .max()
            .expect("training indices are not empty");
        let validation_signal_end_ms = validation_indices
            .iter()
            .map(|&index| samples[index].frame.end_ts_ms)
            .max()
            .expect("validation indices are not empty");
        let validation_target_end_ms = validation_indices
            .iter()
            .map(|&index| samples[index].target.target_ts_ms)
            .max()
            .expect("validation indices are not empty");
        folds.push(PurgedWalkForwardFoldV1 {
            fold_index,
            training_indices,
            validation_indices,
            training_signal_start_ms,
            training_target_cutoff_ms,
            validation_signal_start_ms,
            validation_signal_end_ms,
            validation_target_end_ms,
            purge_ms: config.purge_ms,
            max_block_ms: config.max_block_ms,
        });
    }
    Ok(folds)
}

fn event_clusters(samples: &[JointFrameSampleV1]) -> anyhow::Result<Vec<EventCluster>> {
    let mut cluster_by_key = HashMap::<String, EventCluster>::new();
    for (sample_index, sample) in samples.iter().enumerate() {
        sample.frame.validate()?;
        ensure!(!sample.run_id.trim().is_empty(), "sample run_id is empty");
        ensure!(
            !sample.event_cluster_id.trim().is_empty(),
            "sample event_cluster_id is empty"
        );
        let horizon_ms = sample.target.target_ts_ms - sample.frame.end_ts_ms;
        ensure!(
            (horizon_ms - TARGET_HORIZON_MS).abs() <= TARGET_TIME_TOLERANCE_MS,
            "sample target is not a ten-minute horizon"
        );
        let key = format!("{}\0{}", sample.run_id, sample.event_cluster_id);
        let cluster = cluster_by_key
            .entry(key.clone())
            .or_insert_with(|| EventCluster {
                key,
                sample_indices: Vec::new(),
                signal_start_ms: sample.frame.end_ts_ms,
                signal_end_ms: sample.frame.end_ts_ms,
                target_end_ms: sample.target.target_ts_ms,
            });
        cluster.sample_indices.push(sample_index);
        cluster.signal_start_ms = cluster.signal_start_ms.min(sample.frame.end_ts_ms);
        cluster.signal_end_ms = cluster.signal_end_ms.max(sample.frame.end_ts_ms);
        cluster.target_end_ms = cluster.target_end_ms.max(sample.target.target_ts_ms);
    }
    let mut clusters = cluster_by_key.into_values().collect::<Vec<_>>();
    clusters.sort_by(|left, right| {
        left.signal_start_ms
            .cmp(&right.signal_start_ms)
            .then(left.signal_end_ms.cmp(&right.signal_end_ms))
            .then(left.key.cmp(&right.key))
    });
    Ok(clusters)
}

fn sort_sample_indices(samples: &[JointFrameSampleV1], indices: &mut [usize]) {
    indices.sort_by(|left, right| {
        samples[*left]
            .frame
            .end_ts_ms
            .cmp(&samples[*right].frame.end_ts_ms)
            .then(
                samples[*left]
                    .observation_id
                    .cmp(&samples[*right].observation_id),
            )
            .then(left.cmp(right))
    });
}
