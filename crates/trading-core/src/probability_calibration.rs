use anyhow::{Context, ensure};

use crate::probability_math::sigmoid_clamped_35 as sigmoid;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SoftCalibrationObservation {
    pub probability: f64,
    pub actual: f64,
    pub correct: bool,
}

impl SoftCalibrationObservation {
    pub const fn new(probability: f64, actual: f64, correct: bool) -> Self {
        Self {
            probability,
            actual,
            correct,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SoftCalibrationSummary {
    pub ece: f64,
    pub intercept: Option<f64>,
    pub slope: Option<f64>,
    pub high_confidence_events: usize,
    pub high_confidence_accuracy: Option<f64>,
    pub high_confidence_mean_confidence: Option<f64>,
    pub high_confidence_calibration_gap: Option<f64>,
    pub high_confidence_wrong_rate: Option<f64>,
}

pub fn soft_calibration_summary(
    rows: &[SoftCalibrationObservation],
    bin_count: usize,
    high_confidence_threshold: f64,
) -> SoftCalibrationSummary {
    if rows.is_empty() {
        return SoftCalibrationSummary::default();
    }
    let mut bins = vec![(0_usize, 0.0_f64, 0.0_f64); bin_count];
    for row in rows {
        let index = ((row.probability * bin_count as f64).floor() as usize).min(bin_count - 1);
        bins[index].0 += 1;
        bins[index].1 += row.probability;
        bins[index].2 += row.actual;
    }
    let ece = bins
        .into_iter()
        .filter(|(count, _, _)| *count > 0)
        .map(|(count, probability, actual)| {
            count as f64 / rows.len() as f64
                * (probability / count as f64 - actual / count as f64).abs()
        })
        .sum();
    let design = rows
        .iter()
        .map(|row| {
            let probability = row.probability.clamp(1e-6, 1.0 - 1e-6);
            vec![1.0, (probability / (1.0 - probability)).ln()]
        })
        .collect::<Vec<_>>();
    let outcomes = rows.iter().map(|row| row.actual).collect::<Vec<_>>();
    let weights = vec![1.0; rows.len()];
    let coefficients = fit_weighted_logistic(&design, &outcomes, &weights)
        .ok()
        .filter(|coefficients| coefficients.len() == 2);
    let high = rows
        .iter()
        .filter(|row| {
            row.probability >= high_confidence_threshold
                || row.probability <= 1.0 - high_confidence_threshold
        })
        .collect::<Vec<_>>();
    let high_confidence_accuracy = (!high.is_empty())
        .then(|| high.iter().filter(|row| row.correct).count() as f64 / high.len() as f64);
    let high_confidence_mean_confidence = (!high.is_empty()).then(|| {
        high.iter()
            .map(|row| row.probability.max(1.0 - row.probability))
            .sum::<f64>()
            / high.len() as f64
    });
    SoftCalibrationSummary {
        ece,
        intercept: coefficients.as_ref().map(|values| values[0]),
        slope: coefficients.as_ref().map(|values| values[1]),
        high_confidence_events: high.len(),
        high_confidence_accuracy,
        high_confidence_mean_confidence,
        high_confidence_calibration_gap: high_confidence_accuracy
            .zip(high_confidence_mean_confidence)
            .map(|(accuracy, confidence)| (accuracy - confidence).abs()),
        high_confidence_wrong_rate: high_confidence_accuracy.map(|accuracy| 1.0 - accuracy),
    }
}

fn fit_weighted_logistic(
    design: &[Vec<f64>],
    outcomes: &[f64],
    weights: &[f64],
) -> anyhow::Result<Vec<f64>> {
    ensure!(
        !design.is_empty() && design.len() == outcomes.len() && design.len() == weights.len(),
        "invalid logistic training matrix"
    );
    let width = design[0].len();
    ensure!(width > 0, "logistic training matrix has no columns");
    ensure!(
        design.iter().all(|row| row.len() == width),
        "ragged design matrix"
    );
    let mut coefficients = vec![0.0; width];
    let total_weight = weights.iter().sum::<f64>().max(f64::EPSILON);
    let positive = outcomes
        .iter()
        .zip(weights)
        .map(|(outcome, weight)| outcome * weight)
        .sum::<f64>();
    let initial_probability = ((positive + 0.5) / (total_weight + 1.0)).clamp(1e-6, 1.0 - 1e-6);
    coefficients[0] = (initial_probability / (1.0 - initial_probability)).ln();

    let mut converged = false;
    for _ in 0..200 {
        let mut gradient = vec![0.0; width];
        let mut hessian = vec![vec![0.0; width]; width];
        for ((row, outcome), weight) in design.iter().zip(outcomes).zip(weights) {
            let probability = sigmoid(dot(row, &coefficients));
            let residual = (probability - outcome) * weight / total_weight;
            let curvature = probability * (1.0 - probability) * weight / total_weight;
            for column in 0..width {
                gradient[column] += residual * row[column];
                for other in 0..width {
                    hessian[column][other] += curvature * row[column] * row[other];
                }
            }
        }
        for column in 1..width {
            gradient[column] += 1e-4 * coefficients[column];
            hessian[column][column] += 1e-4;
        }
        for (column, row) in hessian.iter_mut().enumerate() {
            row[column] += 1e-8;
        }
        let delta = solve_linear_system(hessian, gradient)?;
        let max_delta = delta.iter().map(|value| value.abs()).fold(0.0, f64::max);
        for (coefficient, delta) in coefficients.iter_mut().zip(delta) {
            *coefficient -= delta.clamp(-5.0, 5.0);
        }
        ensure!(
            coefficients.iter().all(|value| value.is_finite()),
            "logistic coefficients became non-finite"
        );
        if max_delta <= 1e-7_f64.sqrt() {
            converged = true;
            break;
        }
    }
    ensure!(converged, "logistic optimizer did not converge");
    Ok(coefficients)
}

fn solve_linear_system(mut matrix: Vec<Vec<f64>>, mut rhs: Vec<f64>) -> anyhow::Result<Vec<f64>> {
    let size = rhs.len();
    for pivot in 0..size {
        let best = (pivot..size)
            .max_by(|left, right| {
                matrix[*left][pivot]
                    .abs()
                    .total_cmp(&matrix[*right][pivot].abs())
            })
            .context("empty linear system")?;
        ensure!(
            matrix[best][pivot].abs() > 1e-12,
            "singular logistic Hessian"
        );
        matrix.swap(pivot, best);
        rhs.swap(pivot, best);
        let divisor = matrix[pivot][pivot];
        for column in pivot..size {
            matrix[pivot][column] /= divisor;
        }
        rhs[pivot] /= divisor;
        for row in 0..size {
            if row == pivot {
                continue;
            }
            let factor = matrix[row][pivot];
            if factor == 0.0 {
                continue;
            }
            for column in pivot..size {
                matrix[row][column] -= factor * matrix[pivot][column];
            }
            rhs[row] -= factor * rhs[pivot];
        }
    }
    ensure!(
        rhs.iter().all(|value| value.is_finite()),
        "linear solve is non-finite"
    );
    Ok(rhs)
}

fn dot(left: &[f64], right: &[f64]) -> f64 {
    left.iter()
        .zip(right)
        .map(|(left, right)| left * right)
        .sum()
}
