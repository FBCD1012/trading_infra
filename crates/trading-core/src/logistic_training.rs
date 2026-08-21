use anyhow::{Context, ensure};

use crate::probability_math::sigmoid_clamped_35 as sigmoid;

#[derive(Debug, Clone, PartialEq)]
pub struct LogisticTrainingConfig {
    pub min_training_events: usize,
    pub oof_folds: usize,
    pub min_fold_training_events: usize,
    pub max_iterations: usize,
    pub learning_rate: f64,
    pub l2_penalty: f64,
    pub convergence_tolerance: f64,
}

impl Default for LogisticTrainingConfig {
    fn default() -> Self {
        Self {
            min_training_events: 300,
            oof_folds: 5,
            min_fold_training_events: 100,
            max_iterations: 200,
            learning_rate: 1.0,
            l2_penalty: 0.05,
            convergence_tolerance: 1e-7,
        }
    }
}

pub fn fit_weighted_logistic(
    design: &[Vec<f64>],
    outcomes: &[f64],
    weights: &[f64],
    l2_penalty: f64,
    config: &LogisticTrainingConfig,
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
    for _ in 0..config.max_iterations {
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
            gradient[column] += l2_penalty * coefficients[column];
            hessian[column][column] += l2_penalty;
        }
        for (column, row) in hessian.iter_mut().enumerate() {
            row[column] += 1e-8;
        }
        let delta = solve_linear_system(hessian, gradient)?;
        let max_delta = delta.iter().map(|value| value.abs()).fold(0.0, f64::max);
        for (coefficient, delta) in coefficients.iter_mut().zip(delta) {
            *coefficient -= config.learning_rate * delta.clamp(-5.0, 5.0);
        }
        ensure!(
            coefficients.iter().all(|value| value.is_finite()),
            "logistic coefficients became non-finite"
        );
        if max_delta * config.learning_rate <= config.convergence_tolerance.sqrt() {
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
