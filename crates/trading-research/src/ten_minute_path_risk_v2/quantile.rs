use anyhow::ensure;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LinearQuantileModelV2 {
    pub quantile: f64,
    pub feature_means: Vec<f64>,
    pub feature_scales: Vec<f64>,
    pub intercept: f64,
    pub coefficients: Vec<f64>,
    pub actionable: bool,
}

impl LinearQuantileModelV2 {
    pub fn predict(&self, features: &[f64]) -> anyhow::Result<f64> {
        ensure!(
            features.len() == self.coefficients.len(),
            "linear quantile feature width mismatch"
        );
        ensure!(
            features.iter().all(|value| value.is_finite()),
            "linear quantile features must be finite"
        );
        Ok(self.intercept
            + features
                .iter()
                .zip(&self.feature_means)
                .zip(&self.feature_scales)
                .zip(&self.coefficients)
                .map(|(((value, mean), scale), coefficient)| (value - mean) / scale * coefficient)
                .sum::<f64>())
    }
}

pub fn fit_linear_quantile(
    features: &[Vec<f64>],
    targets: &[f64],
    quantile: f64,
    l2: f64,
    iterations: usize,
) -> anyhow::Result<LinearQuantileModelV2> {
    let width = validate_training_matrix(features, targets, quantile)?;
    ensure!(l2.is_finite() && l2 >= 0.0, "linear quantile L2 is invalid");
    ensure!(
        iterations > 0,
        "linear quantile iterations must be positive"
    );
    let mut means = vec![0.0; width];
    for row in features {
        for (index, value) in row.iter().enumerate() {
            means[index] += value / features.len() as f64;
        }
    }
    let mut scales = vec![0.0; width];
    for row in features {
        for (index, value) in row.iter().enumerate() {
            scales[index] += (value - means[index]).powi(2) / features.len() as f64;
        }
    }
    for scale in &mut scales {
        *scale = scale.sqrt().max(1e-9);
    }
    let normalized = features
        .iter()
        .map(|row| {
            row.iter()
                .zip(&means)
                .zip(&scales)
                .map(|((value, mean), scale)| (value - mean) / scale)
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    let mut intercept = empirical_quantile(targets, quantile);
    let mut coefficients = vec![0.0; width];
    let learning_rate = 0.02;
    for _ in 0..iterations {
        let mut intercept_gradient = 0.0;
        let mut gradients = vec![0.0; width];
        for ((row, target), _) in normalized.iter().zip(targets).zip(0..) {
            let prediction = intercept
                + coefficients
                    .iter()
                    .zip(row)
                    .map(|(coefficient, feature)| coefficient * feature)
                    .sum::<f64>();
            let gradient = if prediction >= *target {
                1.0 - quantile
            } else {
                -quantile
            };
            intercept_gradient += gradient;
            for (index, feature) in row.iter().enumerate() {
                gradients[index] += gradient * feature;
            }
        }
        intercept -= learning_rate * intercept_gradient / targets.len() as f64;
        for (coefficient, gradient) in coefficients.iter_mut().zip(gradients) {
            *coefficient -= learning_rate * (gradient / targets.len() as f64 + l2 * *coefficient);
        }
    }
    Ok(LinearQuantileModelV2 {
        quantile,
        feature_means: means,
        feature_scales: scales,
        intercept,
        coefficients,
        actionable: false,
    })
}

pub fn pinball_loss_v2(actual: &[f64], predicted: &[f64], quantile: f64) -> anyhow::Result<f64> {
    ensure!(!actual.is_empty(), "pinball inputs cannot be empty");
    ensure!(
        actual.len() == predicted.len(),
        "pinball input lengths differ"
    );
    ensure!(
        (0.0..1.0).contains(&quantile),
        "pinball quantile must be inside (0,1)"
    );
    ensure!(
        actual
            .iter()
            .chain(predicted)
            .all(|value| value.is_finite()),
        "pinball inputs must be finite"
    );
    Ok(actual
        .iter()
        .zip(predicted)
        .map(|(actual, predicted)| {
            let error = actual - predicted;
            if error >= 0.0 {
                quantile * error
            } else {
                (1.0 - quantile) * -error
            }
        })
        .sum::<f64>()
        / actual.len() as f64)
}

pub fn project_non_crossing_quantiles(mut values: [f64; 3]) -> [f64; 3] {
    values.sort_by(f64::total_cmp);
    values
}

pub(crate) fn validate_training_matrix(
    features: &[Vec<f64>],
    targets: &[f64],
    quantile: f64,
) -> anyhow::Result<usize> {
    ensure!(!features.is_empty(), "quantile training rows are empty");
    ensure!(
        features.len() == targets.len(),
        "quantile training lengths differ"
    );
    ensure!(
        (0.0..1.0).contains(&quantile),
        "quantile must be inside (0,1)"
    );
    let width = features[0].len();
    ensure!(width > 0, "quantile training features are empty");
    ensure!(
        features
            .iter()
            .all(|row| row.len() == width && row.iter().all(|value| value.is_finite())),
        "quantile training matrix is invalid"
    );
    ensure!(
        targets.iter().all(|value| value.is_finite()),
        "quantile targets must be finite"
    );
    Ok(width)
}

pub(crate) fn empirical_quantile(values: &[f64], quantile: f64) -> f64 {
    let mut ordered = values.to_vec();
    ordered.sort_by(f64::total_cmp);
    let index = ((ordered.len() - 1) as f64 * quantile).round() as usize;
    ordered[index]
}
