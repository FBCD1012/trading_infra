use std::collections::BTreeMap;

use anyhow::ensure;
use serde::{Deserialize, Serialize};

const DAY_MS: i64 = 86_400_000;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PathQuantileObservationV1 {
    pub window_start_ms: i64,
    pub actual: f64,
    pub prediction: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CoverageIntervalV1 {
    pub lower: f64,
    pub upper: f64,
    pub iterations: usize,
    pub block_count: usize,
    pub seed: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathQuantileCoverageMetricsV1 {
    pub sample_count: usize,
    pub nominal_coverage: f64,
    pub empirical_coverage: f64,
    pub coverage_error: f64,
    pub pinball_loss: f64,
    pub mean_prediction: f64,
    pub median_prediction: f64,
    pub exceedance_rate: f64,
    pub mean_exceedance_shortfall: f64,
    pub p90_exceedance_shortfall: f64,
    pub p95_exceedance_shortfall: f64,
    pub coverage_interval: CoverageIntervalV1,
}

pub fn audit_path_quantile_coverage(
    observations: &[PathQuantileObservationV1],
    nominal_coverage: f64,
    bootstrap_iterations: usize,
    bootstrap_seed: u64,
) -> anyhow::Result<PathQuantileCoverageMetricsV1> {
    ensure!(!observations.is_empty(), "coverage observations are empty");
    ensure!(
        nominal_coverage.is_finite() && (0.0..1.0).contains(&nominal_coverage),
        "nominal coverage must be between zero and one"
    );
    ensure!(
        bootstrap_iterations > 0,
        "coverage bootstrap iterations must be positive"
    );
    ensure!(
        observations.iter().all(|observation| {
            observation.window_start_ms >= 0
                && observation.actual.is_finite()
                && observation.actual >= 0.0
                && observation.prediction.is_finite()
                && observation.prediction >= 0.0
        }),
        "coverage observations contain invalid values"
    );

    let sample_count = observations.len();
    let covered = observations
        .iter()
        .filter(|observation| observation.actual <= observation.prediction)
        .count();
    let empirical_coverage = covered as f64 / sample_count as f64;
    let predictions = observations
        .iter()
        .map(|observation| observation.prediction)
        .collect::<Vec<_>>();
    let shortfalls = observations
        .iter()
        .filter_map(|observation| {
            let shortfall = observation.actual - observation.prediction;
            (shortfall > 0.0).then_some(shortfall)
        })
        .collect::<Vec<_>>();
    let pinball_loss = observations
        .iter()
        .map(|observation| {
            let residual = observation.actual - observation.prediction;
            if residual >= 0.0 {
                nominal_coverage * residual
            } else {
                (nominal_coverage - 1.0) * residual
            }
        })
        .sum::<f64>()
        / sample_count as f64;
    let (lower, upper, block_count) =
        day_block_coverage_interval(observations, bootstrap_iterations, bootstrap_seed);

    Ok(PathQuantileCoverageMetricsV1 {
        sample_count,
        nominal_coverage,
        empirical_coverage,
        coverage_error: empirical_coverage - nominal_coverage,
        pinball_loss,
        mean_prediction: predictions.iter().sum::<f64>() / sample_count as f64,
        median_prediction: interpolated_quantile(&predictions, 0.5),
        exceedance_rate: shortfalls.len() as f64 / sample_count as f64,
        mean_exceedance_shortfall: if shortfalls.is_empty() {
            0.0
        } else {
            shortfalls.iter().sum::<f64>() / shortfalls.len() as f64
        },
        p90_exceedance_shortfall: interpolated_quantile(&shortfalls, 0.9),
        p95_exceedance_shortfall: interpolated_quantile(&shortfalls, 0.95),
        coverage_interval: CoverageIntervalV1 {
            lower,
            upper,
            iterations: bootstrap_iterations,
            block_count,
            seed: bootstrap_seed,
        },
    })
}

fn day_block_coverage_interval(
    observations: &[PathQuantileObservationV1],
    iterations: usize,
    seed: u64,
) -> (f64, f64, usize) {
    let mut blocks = BTreeMap::<i64, Vec<bool>>::new();
    for observation in observations {
        blocks
            .entry(observation.window_start_ms.div_euclid(DAY_MS))
            .or_default()
            .push(observation.actual <= observation.prediction);
    }
    let blocks = blocks.into_values().collect::<Vec<_>>();
    let mut state = seed.max(1);
    let mut estimates = Vec::with_capacity(iterations);
    for _ in 0..iterations {
        let mut covered = 0usize;
        let mut samples = 0usize;
        for _ in 0..blocks.len() {
            let index = (xorshift64(&mut state) as usize) % blocks.len();
            covered += blocks[index].iter().filter(|value| **value).count();
            samples += blocks[index].len();
        }
        estimates.push(covered as f64 / samples as f64);
    }
    (
        interpolated_quantile(&estimates, 0.025),
        interpolated_quantile(&estimates, 0.975),
        blocks.len(),
    )
}

fn xorshift64(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}

fn interpolated_quantile(values: &[f64], quantile: f64) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    let mut ordered = values.to_vec();
    ordered.sort_by(f64::total_cmp);
    let position = quantile * (ordered.len() - 1) as f64;
    let lower = position.floor() as usize;
    let upper = position.ceil() as usize;
    let fraction = position - lower as f64;
    ordered[lower] * (1.0 - fraction) + ordered[upper] * fraction
}
