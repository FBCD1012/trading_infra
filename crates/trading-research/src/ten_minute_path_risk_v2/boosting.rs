use anyhow::ensure;
use serde::{Deserialize, Serialize};

use super::quantile::{empirical_quantile, pinball_loss_v2, validate_training_matrix};

const MAXIMUM_SPLIT_CANDIDATES: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct QuantileBoostConfig {
    pub quantile: f64,
    pub iterations: usize,
    pub learning_rate: f64,
    pub minimum_leaf_rows: usize,
    pub l2_leaf_penalty: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuantileStump {
    pub feature_index: usize,
    pub threshold: f64,
    pub left_value: f64,
    pub right_value: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuantileBoostModel {
    pub quantile: f64,
    pub feature_width: usize,
    pub base_value: f64,
    pub learning_rate: f64,
    pub stumps: Vec<QuantileStump>,
    pub actionable: bool,
}

impl QuantileBoostModel {
    pub fn predict(&self, features: &[f64]) -> anyhow::Result<f64> {
        ensure!(
            features.len() == self.feature_width,
            "quantile boost feature width mismatch"
        );
        ensure!(
            features.iter().all(|value| value.is_finite()),
            "quantile boost features must be finite"
        );
        Ok(self.base_value
            + self
                .stumps
                .iter()
                .map(|stump| {
                    self.learning_rate
                        * if features[stump.feature_index] <= stump.threshold {
                            stump.left_value
                        } else {
                            stump.right_value
                        }
                })
                .sum::<f64>())
    }
}

pub fn fit_quantile_boosted_stumps(
    features: &[Vec<f64>],
    targets: &[f64],
    config: &QuantileBoostConfig,
) -> anyhow::Result<QuantileBoostModel> {
    let width = validate_training_matrix(features, targets, config.quantile)?;
    ensure!(
        config.iterations > 0,
        "quantile boost iterations must be positive"
    );
    ensure!(
        config.learning_rate.is_finite()
            && config.learning_rate > 0.0
            && config.learning_rate <= 1.0,
        "quantile boost learning rate is invalid"
    );
    ensure!(
        config.minimum_leaf_rows > 0,
        "quantile boost minimum leaf rows must be positive"
    );
    ensure!(
        features.len() >= config.minimum_leaf_rows * 2,
        "quantile boost has too few rows"
    );
    ensure!(
        config.l2_leaf_penalty.is_finite() && config.l2_leaf_penalty >= 0.0,
        "quantile boost leaf L2 is invalid"
    );

    let base_value = empirical_quantile(targets, config.quantile);
    let mut predictions = vec![base_value; targets.len()];
    let mut stumps = Vec::with_capacity(config.iterations);
    let split_candidates = candidate_splits(features, config.minimum_leaf_rows);
    ensure!(
        !split_candidates.is_empty(),
        "quantile boost found no valid split candidates"
    );
    for _ in 0..config.iterations {
        let residuals = targets
            .iter()
            .zip(&predictions)
            .map(|(target, prediction)| target - prediction)
            .collect::<Vec<_>>();
        let mut best: Option<(f64, QuantileStump)> = None;
        for &(feature_index, threshold) in &split_candidates {
            let mut left = Vec::new();
            let mut right = Vec::new();
            for (row, residual) in features.iter().zip(&residuals) {
                if row[feature_index] <= threshold {
                    left.push(*residual);
                } else {
                    right.push(*residual);
                }
            }
            if left.len() < config.minimum_leaf_rows || right.len() < config.minimum_leaf_rows {
                continue;
            }
            let shrink = 1.0 + config.l2_leaf_penalty;
            let stump = QuantileStump {
                feature_index,
                threshold,
                left_value: empirical_quantile(&left, config.quantile) / shrink,
                right_value: empirical_quantile(&right, config.quantile) / shrink,
            };
            let candidate_predictions = features
                .iter()
                .zip(&predictions)
                .map(|(row, prediction)| {
                    prediction
                        + config.learning_rate
                            * if row[feature_index] <= threshold {
                                stump.left_value
                            } else {
                                stump.right_value
                            }
                })
                .collect::<Vec<_>>();
            let loss = pinball_loss_v2(targets, &candidate_predictions, config.quantile)?;
            if best.as_ref().is_none_or(|(best_loss, best_stump)| {
                loss < *best_loss - 1e-15
                    || ((loss - *best_loss).abs() <= 1e-15
                        && (feature_index, threshold)
                            < (best_stump.feature_index, best_stump.threshold))
            }) {
                best = Some((loss, stump));
            }
        }
        let (_, stump) = best.expect("validated split candidates must remain valid");
        for (row, prediction) in features.iter().zip(&mut predictions) {
            *prediction += config.learning_rate
                * if row[stump.feature_index] <= stump.threshold {
                    stump.left_value
                } else {
                    stump.right_value
                };
        }
        stumps.push(stump);
    }
    Ok(QuantileBoostModel {
        quantile: config.quantile,
        feature_width: width,
        base_value,
        learning_rate: config.learning_rate,
        stumps,
        actionable: false,
    })
}

fn candidate_splits(features: &[Vec<f64>], minimum_leaf_rows: usize) -> Vec<(usize, f64)> {
    let mut output = Vec::new();
    for feature_index in 0..features[0].len() {
        let mut values = features
            .iter()
            .map(|row| row[feature_index])
            .collect::<Vec<_>>();
        values.sort_by(f64::total_cmp);
        values.dedup_by(|left, right| left.total_cmp(right).is_eq());
        if values.len() < 2 {
            continue;
        }
        let step = ((values.len() - 1) / MAXIMUM_SPLIT_CANDIDATES).max(1);
        for index in (minimum_leaf_rows..values.len()).step_by(step) {
            let threshold = (values[index - 1] + values[index]) / 2.0;
            let left_rows = features
                .iter()
                .filter(|row| row[feature_index] <= threshold)
                .count();
            if left_rows >= minimum_leaf_rows && features.len() - left_rows >= minimum_leaf_rows {
                output.push((feature_index, threshold));
            }
        }
    }
    output
}
