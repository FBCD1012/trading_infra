use std::collections::BTreeSet;

use anyhow::{ensure, Context};
use serde::{Deserialize, Serialize};

use trading_core::{
    poly_two_leg_time::SamplePhase, probability_math::sigmoid_clamped_35 as sigmoid,
};

#[derive(Debug, Clone, PartialEq)]
pub struct FusionBenchmarkFeaturesV1 {
    pub sample_phase: SamplePhase,
    pub poly_up_probability: f64,
    pub binance_up_probability: f64,
    pub logit_probability_gap: f64,
    pub gap_change_10s: f64,
    pub gap_change_30s: f64,
    pub quote_age_ms: i64,
    pub spread: f64,
    pub volatility_bucket: u8,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FusionBenchmarkExample {
    pub event_id: String,
    pub observation_id: String,
    pub sample_time_ms: i64,
    pub target_markout_ms: i64,
    pub actual_up: bool,
    pub features: FusionBenchmarkFeaturesV1,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FusionBenchmarkPrediction {
    pub observation_id: String,
    pub up_probability: f64,
}

pub fn fit_logistic_benchmark(
    training: &[FusionBenchmarkExample],
    validation: &[FusionBenchmarkExample],
) -> anyhow::Result<Vec<FusionBenchmarkPrediction>> {
    ensure!(!training.is_empty(), "benchmark training rows are empty");
    ensure!(
        !validation.is_empty(),
        "benchmark validation rows are empty"
    );
    let training_events = training
        .iter()
        .map(|row| row.event_id.as_str())
        .collect::<BTreeSet<_>>();
    let validation_events = validation
        .iter()
        .map(|row| row.event_id.as_str())
        .collect::<BTreeSet<_>>();
    ensure!(
        training_events.is_disjoint(&validation_events),
        "benchmark event groups overlap"
    );
    let trained_through_ms = training
        .iter()
        .map(|row| row.target_markout_ms)
        .max()
        .context("benchmark training rows are empty")?;
    let validation_from_ms = validation
        .iter()
        .map(|row| row.sample_time_ms)
        .min()
        .context("benchmark validation rows are empty")?;
    ensure!(
        trained_through_ms < validation_from_ms,
        "benchmark training is not strictly prior to validation"
    );
    let raw_training = training
        .iter()
        .map(|row| benchmark_vector(&row.features))
        .collect::<anyhow::Result<Vec<_>>>()?;
    let raw_validation = validation
        .iter()
        .map(|row| benchmark_vector(&row.features))
        .collect::<anyhow::Result<Vec<_>>>()?;
    let (centers, scales) = feature_scaling(&raw_training);
    let training_vectors = raw_training
        .iter()
        .map(|values| standardized_vector(values, &centers, &scales))
        .collect::<Vec<_>>();
    let validation_vectors = raw_validation
        .iter()
        .map(|values| standardized_vector(values, &centers, &scales))
        .collect::<Vec<_>>();
    let row_weights = grouped_weights(training.iter().map(|row| row.event_id.as_str()));
    let coefficients = fit_logistic_coefficients(training, &training_vectors, &row_weights);
    Ok(validation
        .iter()
        .zip(validation_vectors)
        .map(|(row, vector)| FusionBenchmarkPrediction {
            observation_id: row.observation_id.clone(),
            up_probability: sigmoid(dot(&coefficients, &vector)),
        })
        .collect())
}

fn benchmark_vector(features: &FusionBenchmarkFeaturesV1) -> anyhow::Result<Vec<f64>> {
    let values = vec![
        phase_rank(features.sample_phase) as f64 / 3.0,
        features.poly_up_probability,
        features.binance_up_probability,
        features.logit_probability_gap,
        features.gap_change_10s,
        features.gap_change_30s,
        features.quote_age_ms as f64 / 2_000.0,
        features.spread,
        f64::from(features.volatility_bucket) / 4.0,
    ];
    ensure!(
        values.iter().all(|value| value.is_finite()),
        "non-finite logistic benchmark feature"
    );
    ensure!(
        [
            features.poly_up_probability,
            features.binance_up_probability
        ]
        .iter()
        .all(|value| (0.0..=1.0).contains(value)),
        "invalid logistic benchmark probability"
    );
    Ok(values)
}

fn feature_scaling(rows: &[Vec<f64>]) -> (Vec<f64>, Vec<f64>) {
    let width = rows.first().map_or(0, Vec::len);
    let mut centers = vec![0.0; width];
    for row in rows {
        for (center, value) in centers.iter_mut().zip(row) {
            *center += value;
        }
    }
    for center in &mut centers {
        *center /= rows.len() as f64;
    }
    let mut scales = vec![0.0; width];
    for row in rows {
        for index in 0..width {
            scales[index] += (row[index] - centers[index]).powi(2);
        }
    }
    for scale in &mut scales {
        *scale = (*scale / rows.len() as f64).sqrt().max(1e-6);
    }
    (centers, scales)
}

fn standardized_vector(values: &[f64], centers: &[f64], scales: &[f64]) -> Vec<f64> {
    std::iter::once(1.0)
        .chain(
            values
                .iter()
                .enumerate()
                .map(|(index, value)| (value - centers[index]) / scales[index]),
        )
        .collect()
}

fn fit_logistic_coefficients(
    rows: &[FusionBenchmarkExample],
    vectors: &[Vec<f64>],
    row_weights: &[f64],
) -> Vec<f64> {
    let mut coefficients = vec![0.0; vectors.first().map_or(0, Vec::len)];
    let total_weight = row_weights.iter().sum::<f64>().max(1.0);
    for _ in 0..600 {
        let mut gradient = vec![0.0; coefficients.len()];
        for ((row, vector), weight) in rows.iter().zip(vectors).zip(row_weights) {
            let error = sigmoid(dot(&coefficients, vector)) - f64::from(row.actual_up);
            for index in 0..gradient.len() {
                gradient[index] += weight * error * vector[index];
            }
        }
        for index in 0..coefficients.len() {
            let regularization = if index == 0 {
                0.0
            } else {
                0.01 * coefficients[index]
            };
            coefficients[index] -= 0.20 * (gradient[index] / total_weight + regularization);
        }
    }
    coefficients
}

fn grouped_weights<'a>(event_ids: impl Iterator<Item = &'a str>) -> Vec<f64> {
    let event_ids = event_ids.collect::<Vec<_>>();
    let mut counts = std::collections::BTreeMap::<&str, usize>::new();
    for event_id in &event_ids {
        *counts.entry(*event_id).or_default() += 1;
    }
    event_ids
        .iter()
        .map(|event_id| 1.0 / counts[event_id] as f64)
        .collect()
}

fn phase_rank(phase: SamplePhase) -> u8 {
    match phase {
        SamplePhase::M0 => 0,
        SamplePhase::M3 => 1,
        SamplePhase::M5 => 2,
        SamplePhase::M8 => 3,
    }
}

fn dot(coefficients: &[f64], values: &[f64]) -> f64 {
    coefficients
        .iter()
        .zip(values)
        .map(|(left, right)| left * right)
        .sum()
}
