use std::collections::{HashMap, HashSet};

use anyhow::ensure;
use serde::{Deserialize, Serialize};

use crate::crowd_entry::{
    joint_path::{
        JOINT_FRAME_SCHEMA_VERSION, JOINT_PATH_PROTOCOL_VERSION, JointPathBlockV1,
        JointPathFeatureSpecV1, JointPathStepV1,
    },
    joint_path_model::{
        CrowdEntryJointPathArtifactV1, JOINT_PATH_ARTIFACT_VERSION, JointPathCalibrationMethodV1,
        JointPathCalibrationStateV1, JointPathCalibrationV1, JointPathValidationMetricsV1,
    },
    joint_path_monte_carlo::{
        JointPathNeighborCacheV1, JointPathReadinessV1, JointPathSimulationConfig,
        joint_path_feature_values, simulate_joint_paths_with_cache,
    },
};
use crate::research::oos_kernel::sha256_prefixed_parts;

use super::{
    calibration::{
        FoldPredictionV1, apply_nested_calibration_selection, probability_metrics,
        select_nested_prior_calibration,
    },
    dataset::{JointFrameDatasetV1, JointFrameOutcomeV1},
    report::{
        ArtifactAcceptanceConfigV1, JointPathFoldReportV1, JointPathTrainingReportV1,
        ReplayObservationV1, build_replay_analysis, evaluate_artifact_acceptance_for_selection,
    },
    walk_forward::{PurgedWalkForwardConfigV1, build_purged_walk_forward},
};

const CALIBRATION_SELECTION_PROTOCOL_VERSION: &str = "crowd_entry_nested_prior_calibration.v1";
const MIN_SELECTED_FEATURE_SCALE: f64 = 1e-9;

pub const JOINT_PATH_TRAINING_FEATURE_NAMES_V2: &[&str] = &[
    "log_return_5s",
    "return_10s",
    "return_30s",
    "return_60s",
    "cvd_60s",
    "flow_decay_score",
    "depth_pressure",
    "order_book_age_ms",
    "realized_volatility",
    "jump_score",
    "data_quality",
    "bid_pulling_share",
    "ask_pulling_share",
    "bid_refill_share",
    "ask_refill_share",
    "cancel_to_execute_log_ratio",
    "add_to_cancel_log_ratio",
    "execution_share",
    "bid_add_then_cancel_share",
    "ask_add_then_cancel_share",
    "bid_cancel_then_refill_share",
    "ask_cancel_then_refill_share",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct V5ComparisonSampleV1 {
    pub signal_ts_ms: i64,
    pub target_ts_ms: i64,
    pub p_up: f64,
    pub event_up: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JointPathTrainingConfigV1 {
    pub walk_forward: PurgedWalkForwardConfigV1,
    pub simulation: JointPathSimulationConfig,
    pub block_steps: usize,
    pub feature_names: Vec<String>,
    pub min_effective_neighbors: f64,
    pub min_valid_paths: usize,
    pub min_calibration_samples: usize,
    pub artifact_validity_ms: i64,
    pub acceptance: ArtifactAcceptanceConfigV1,
    pub seed: u64,
    pub built_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JointPathTrainingOutputV1 {
    pub artifact: CrowdEntryJointPathArtifactV1,
    pub report: JointPathTrainingReportV1,
}

pub fn compute_artifact_id(
    protocol_hash: &str,
    training_cutoff_ms: i64,
    feature_spec: &JointPathFeatureSpecV1,
) -> String {
    let cutoff = training_cutoff_ms.to_le_bytes();
    let encoded_spec = serde_json::to_vec(feature_spec).unwrap_or_default();
    sha256_prefixed_parts([
        protocol_hash.as_bytes(),
        cutoff.as_slice(),
        encoded_spec.as_slice(),
    ])
}

pub fn train_joint_path_candidate(
    dataset: &JointFrameDatasetV1,
    v5_samples: &[V5ComparisonSampleV1],
    config: JointPathTrainingConfigV1,
) -> anyhow::Result<JointPathTrainingOutputV1> {
    validate_training_config(&config)?;
    let folds = build_purged_walk_forward(&dataset.samples, config.walk_forward)?;
    let protocol_hash = compute_training_protocol_hash(&config);
    let mut oos_predictions = Vec::new();
    let mut replay_observations = Vec::new();
    let mut replay_event_clusters = HashSet::new();
    let mut fold_reports = Vec::new();
    for fold in &folds {
        let feature_spec = build_feature_spec(
            dataset,
            &fold.training_indices,
            config.feature_names.clone(),
        )?;
        let blocks = build_blocks(
            dataset,
            &fold.training_indices,
            &feature_spec,
            config.block_steps,
        )?;
        let training_cutoff_ms = blocks
            .iter()
            .flat_map(|block| block.steps.iter())
            .map(|step| step.source_end_ts_ms)
            .max()
            .expect("blocks contain steps");
        let fold_artifact = candidate_artifact(
            &protocol_hash,
            &feature_spec,
            blocks,
            config.min_effective_neighbors,
            config.min_valid_paths,
            fold.training_signal_start_ms,
            training_cutoff_ms,
            fold.validation_signal_start_ms,
            config.artifact_validity_ms,
        );
        let prior_calibration = select_nested_prior_calibration(
            &oos_predictions,
            fold.fold_index,
            config.min_calibration_samples,
            config.acceptance.material_improvement,
        )?;
        let calibration_ready = prior_calibration.inner_fold_count > 0;
        let mut neighbor_cache = JointPathNeighborCacheV1::default();
        let mut fold_predictions = Vec::new();
        for &sample_index in &fold.validation_indices {
            let sample = &dataset.samples[sample_index];
            if sample.target.outcome == JointFrameOutcomeV1::Tie {
                continue;
            }
            let seed = config.seed
                ^ (fold.fold_index as u64).rotate_left(17)
                ^ (sample.frame.end_ts_ms as u64).rotate_left(31);
            let estimate = simulate_joint_paths_with_cache(
                &fold_artifact,
                &sample.frame,
                config.simulation,
                seed,
                &mut neighbor_cache,
            )?;
            if estimate.readiness != JointPathReadinessV1::Ready {
                continue;
            }
            let raw_p_up = estimate
                .raw_p_up
                .expect("ready estimate contains raw probability");
            let calibrated_p_up = calibration_ready
                .then(|| apply_nested_calibration_selection(raw_p_up, &prior_calibration))
                .transpose()?;
            let replay_event_key = if sample.event_cluster_id.trim().is_empty() {
                format!(
                    "legacy:{}:{}",
                    sample.frame.end_ts_ms, sample.target.target_ts_ms
                )
            } else {
                sample.event_cluster_id.clone()
            };
            if let Some(calibrated_p_up) = calibrated_p_up
                && replay_event_clusters.insert(replay_event_key)
            {
                replay_observations.push(ReplayObservationV1 {
                    event_cluster_id: sample.event_cluster_id.clone(),
                    fold_index: fold.fold_index,
                    signal_ts_ms: sample.frame.end_ts_ms,
                    target_ts_ms: sample.target.target_ts_ms,
                    raw_p_up,
                    calibrated_p_up,
                    event_up: sample.target.outcome == JointFrameOutcomeV1::Up,
                    realized_volatility: sample.frame.realized_volatility,
                    session: utc_session(sample.frame.end_ts_ms).to_owned(),
                    data_quality: sample.frame.data_quality,
                    effective_neighbor_count: estimate.effective_neighbor_count,
                    valid_paths: estimate.valid_paths,
                    model_ready_delay_ms: estimate.elapsed_ms,
                });
            }
            fold_predictions.push(FoldPredictionV1 {
                fold_index: fold.fold_index,
                signal_ts_ms: sample.frame.end_ts_ms,
                target_ts_ms: sample.target.target_ts_ms,
                raw_p_up,
                event_up: sample.target.outcome == JointFrameOutcomeV1::Up,
                calibrated_p_up,
            });
        }
        fold_reports.push(JointPathFoldReportV1 {
            fold_index: fold.fold_index,
            training_samples: fold.training_indices.len(),
            validation_samples: fold.validation_indices.len(),
            raw_prediction_count: fold_predictions.len(),
            calibrated_prediction_count: fold_predictions
                .iter()
                .filter(|prediction| prediction.calibrated_p_up.is_some())
                .count(),
            calibration_trained_through_fold: calibration_ready
                .then_some(prior_calibration.trained_through_fold)
                .flatten(),
            calibration_method: calibration_ready.then_some(prior_calibration.method),
            calibration_inner_fold_count: prior_calibration.inner_fold_count,
            calibration_trained_through_target_ms: calibration_ready
                .then_some(prior_calibration.trained_through_target_ms)
                .flatten(),
            calibration_selection_blockers: prior_calibration.selection_blockers.clone(),
        });
        oos_predictions.extend(fold_predictions);
    }

    let raw_metrics = probability_metrics(
        replay_observations
            .iter()
            .map(|observation| (observation.raw_p_up, observation.event_up)),
    );
    let calibrated_metrics = probability_metrics(
        replay_observations
            .iter()
            .map(|observation| (observation.calibrated_p_up, observation.event_up)),
    );
    let v5_by_key = v5_samples
        .iter()
        .map(|sample| ((sample.signal_ts_ms, sample.target_ts_ms), sample))
        .collect::<HashMap<_, _>>();
    let aligned_v5 = replay_observations
        .iter()
        .filter_map(|observation| {
            v5_by_key
                .get(&(observation.signal_ts_ms, observation.target_ts_ms))
                .filter(|sample| sample.event_up == observation.event_up)
                .map(|sample| (sample.p_up, sample.event_up))
        })
        .collect::<Vec<_>>();
    let v5_metrics = (aligned_v5.len() == replay_observations.len())
        .then(|| probability_metrics(aligned_v5))
        .flatten();
    let effective_scored_fold_count = fold_reports
        .iter()
        .filter(|fold| fold.calibrated_prediction_count > 0)
        .count();
    let validation = JointPathValidationMetricsV1 {
        fold_count: effective_scored_fold_count,
        scored_sample_count: calibrated_metrics.map_or(0, |metrics| metrics.2),
        raw_brier: raw_metrics.map(|metrics| metrics.0),
        calibrated_brier: calibrated_metrics.map(|metrics| metrics.0),
        raw_log_loss: raw_metrics.map(|metrics| metrics.1),
        calibrated_log_loss: calibrated_metrics.map(|metrics| metrics.1),
        v5_brier: v5_metrics.map(|metrics| metrics.0),
        v5_log_loss: v5_metrics.map(|metrics| metrics.1),
        baseline_brier: 0.25,
    };
    let final_calibrator = select_nested_prior_calibration(
        &oos_predictions,
        usize::MAX,
        config.min_calibration_samples,
        config.acceptance.material_improvement,
    )?;
    let calibration = evaluate_artifact_acceptance_for_selection(
        &validation,
        Some(&final_calibrator),
        config.acceptance,
    );
    let all_indices = (0..dataset.samples.len()).collect::<Vec<_>>();
    let final_feature_spec =
        build_feature_spec(dataset, &all_indices, config.feature_names.clone())?;
    let final_blocks = build_blocks(
        dataset,
        &all_indices,
        &final_feature_spec,
        config.block_steps,
    )?;
    let training_start_ms = dataset
        .samples
        .iter()
        .map(|sample| sample.frame.end_ts_ms)
        .min()
        .expect("dataset is not empty");
    let training_cutoff_ms = final_blocks
        .iter()
        .flat_map(|block| block.steps.iter())
        .map(|step| step.source_end_ts_ms)
        .max()
        .expect("final blocks contain steps");
    ensure!(
        config.built_at_ms >= training_cutoff_ms,
        "artifact build time predates training cutoff"
    );
    let artifact = CrowdEntryJointPathArtifactV1 {
        artifact_version: JOINT_PATH_ARTIFACT_VERSION.to_owned(),
        artifact_id: compute_artifact_id(&protocol_hash, training_cutoff_ms, &final_feature_spec),
        protocol_version: JOINT_PATH_PROTOCOL_VERSION.to_owned(),
        protocol_hash: protocol_hash.clone(),
        frame_schema_version: JOINT_FRAME_SCHEMA_VERSION.to_owned(),
        built_at_ms: config.built_at_ms,
        training_start_ms,
        training_cutoff_ms,
        valid_until_ms: config.built_at_ms + config.artifact_validity_ms,
        feature_spec: final_feature_spec,
        blocks: final_blocks,
        min_effective_neighbors: config.min_effective_neighbors,
        min_valid_paths: config.min_valid_paths,
        calibration: calibration.clone(),
        validation: validation.clone(),
    };
    artifact.validate_structure()?;
    let replay = build_replay_analysis(&replay_observations, v5_samples);
    let report = JointPathTrainingReportV1 {
        protocol_hash,
        configured_fold_count: folds.len(),
        fold_reports,
        oos_predictions,
        validation,
        calibration,
        calibration_selection: final_calibrator,
        final_block_count: artifact.blocks.len(),
        replay,
        provenance: None,
    };
    Ok(JointPathTrainingOutputV1 { artifact, report })
}

fn utc_session(timestamp_ms: i64) -> &'static str {
    let hour = timestamp_ms.rem_euclid(86_400_000) / 3_600_000;
    match hour {
        0..=7 => "asia",
        8..=15 => "europe",
        _ => "us",
    }
}

fn validate_training_config(config: &JointPathTrainingConfigV1) -> anyhow::Result<()> {
    ensure!(config.block_steps > 0, "block_steps must be positive");
    ensure!(!config.feature_names.is_empty(), "feature names are empty");
    ensure!(
        config.min_effective_neighbors.is_finite() && config.min_effective_neighbors > 0.0,
        "minimum effective neighbors must be positive"
    );
    ensure!(
        config.min_valid_paths > 0,
        "minimum valid paths must be positive"
    );
    ensure!(
        config.min_calibration_samples > 0,
        "minimum calibration samples must be positive"
    );
    ensure!(
        config.artifact_validity_ms > 0,
        "artifact validity must be positive"
    );
    Ok(())
}

pub fn compute_training_protocol_hash(config: &JointPathTrainingConfigV1) -> String {
    let mut protocol = config.clone();
    protocol.built_at_ms = 0;
    let encoded_protocol = serde_json::to_vec(&protocol).unwrap_or_default();
    sha256_prefixed_parts([
        JOINT_PATH_PROTOCOL_VERSION.as_bytes(),
        CALIBRATION_SELECTION_PROTOCOL_VERSION.as_bytes(),
        encoded_protocol.as_slice(),
    ])
}

fn build_feature_spec(
    dataset: &JointFrameDatasetV1,
    indices: &[usize],
    names: Vec<String>,
) -> anyhow::Result<JointPathFeatureSpecV1> {
    ensure!(!indices.is_empty(), "feature training indices are empty");
    let template = JointPathFeatureSpecV1 {
        centers: vec![0.0; names.len()],
        scales: vec![1.0; names.len()],
        weights: vec![1.0; names.len()],
        names,
    };
    let values = indices
        .iter()
        .map(|&index| joint_path_feature_values(&dataset.samples[index].frame, &template))
        .collect::<anyhow::Result<Vec<_>>>()?;
    let mut centers = vec![0.0; template.names.len()];
    for row in &values {
        for (index, value) in row.iter().enumerate() {
            centers[index] += value;
        }
    }
    for center in &mut centers {
        *center /= values.len() as f64;
    }
    let mut scales = vec![0.0; template.names.len()];
    for row in &values {
        for (index, value) in row.iter().enumerate() {
            scales[index] += (value - centers[index]).powi(2);
        }
    }
    for (index, scale) in scales.iter_mut().enumerate() {
        *scale = (*scale / values.len() as f64).sqrt();
        ensure!(
            scale.is_finite() && *scale > MIN_SELECTED_FEATURE_SCALE,
            "selected feature `{}` has zero variance (scale={scale})",
            template.names[index]
        );
    }
    let spec = JointPathFeatureSpecV1 {
        names: template.names,
        centers,
        scales,
        weights: template.weights,
    };
    spec.validate()?;
    Ok(spec)
}

fn build_blocks(
    dataset: &JointFrameDatasetV1,
    indices: &[usize],
    feature_spec: &JointPathFeatureSpecV1,
    block_steps: usize,
) -> anyhow::Result<Vec<JointPathBlockV1>> {
    let allowed = indices.iter().copied().collect::<HashSet<_>>();
    let mut by_sequence = HashMap::<String, Vec<usize>>::new();
    for &index in indices {
        by_sequence
            .entry(dataset.samples[index].frame.sequence_id.clone())
            .or_default()
            .push(index);
    }
    let mut blocks = Vec::new();
    for (sequence_id, mut sequence_indices) in by_sequence {
        sequence_indices.sort_by_key(|&index| dataset.samples[index].frame.frame_index);
        for window in sequence_indices.windows(block_steps + 1) {
            if !window.iter().all(|index| allowed.contains(index))
                || !window.windows(2).all(|pair| {
                    let left = &dataset.samples[pair[0]].frame;
                    let right = &dataset.samples[pair[1]].frame;
                    right.frame_index == left.frame_index + 1
                        && (4_000..=7_500).contains(&(right.end_ts_ms - left.end_ts_ms))
                })
            {
                continue;
            }
            let anchor = &dataset.samples[window[0]].frame;
            let anchor_features = joint_path_feature_values(anchor, feature_spec)?;
            let steps = window[1..]
                .iter()
                .map(|&index| {
                    let frame = &dataset.samples[index].frame;
                    Ok(JointPathStepV1 {
                        source_frame_index: frame.frame_index,
                        source_end_ts_ms: frame.end_ts_ms,
                        log_return_5s: frame.log_return_5s,
                        next_state_features: joint_path_feature_values(frame, feature_spec)?,
                    })
                })
                .collect::<anyhow::Result<Vec<_>>>()?;
            blocks.push(JointPathBlockV1 {
                block_id: format!("{sequence_id}:{}:{block_steps}", anchor.frame_index),
                sequence_id: sequence_id.clone(),
                anchor_features,
                steps,
            });
        }
    }
    blocks.sort_by(|left, right| left.block_id.cmp(&right.block_id));
    ensure!(
        !blocks.is_empty(),
        "no contiguous joint-path blocks were built"
    );
    Ok(blocks)
}

#[allow(clippy::too_many_arguments)]
fn candidate_artifact(
    protocol_hash: &str,
    feature_spec: &JointPathFeatureSpecV1,
    blocks: Vec<JointPathBlockV1>,
    min_effective_neighbors: f64,
    min_valid_paths: usize,
    training_start_ms: i64,
    training_cutoff_ms: i64,
    built_at_ms: i64,
    artifact_validity_ms: i64,
) -> CrowdEntryJointPathArtifactV1 {
    CrowdEntryJointPathArtifactV1 {
        artifact_version: JOINT_PATH_ARTIFACT_VERSION.to_owned(),
        artifact_id: compute_artifact_id(protocol_hash, training_cutoff_ms, feature_spec),
        protocol_version: JOINT_PATH_PROTOCOL_VERSION.to_owned(),
        protocol_hash: protocol_hash.to_owned(),
        frame_schema_version: JOINT_FRAME_SCHEMA_VERSION.to_owned(),
        built_at_ms,
        training_start_ms,
        training_cutoff_ms,
        valid_until_ms: built_at_ms + artifact_validity_ms,
        feature_spec: feature_spec.clone(),
        blocks,
        min_effective_neighbors,
        min_valid_paths,
        calibration: JointPathCalibrationV1 {
            state: JointPathCalibrationStateV1::InsufficientData,
            method: JointPathCalibrationMethodV1::Identity,
            intercept: 0.0,
            slope: 1.0,
            beta_log_one_minus_slope: 0.0,
            fitted_sample_count: 0,
            accepted_reason: None,
            blockers: vec!["fold artifact is training-only".to_owned()],
        },
        validation: JointPathValidationMetricsV1 {
            fold_count: 0,
            scored_sample_count: 0,
            raw_brier: None,
            calibrated_brier: None,
            raw_log_loss: None,
            calibrated_log_loss: None,
            v5_brier: None,
            v5_log_loss: None,
            baseline_brier: 0.25,
        },
    }
}
