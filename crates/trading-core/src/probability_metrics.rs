use std::collections::{BTreeMap, BTreeSet};

use anyhow::ensure;
use serde::{Deserialize, Serialize};

use crate::probability_math::stable_sigmoid;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BinaryForecastObservation {
    pub event_id: String,
    pub observation_time_ms: i64,
    pub target_time_ms: i64,
    pub up_probability: f64,
    pub actual_up: bool,
    pub weight: f64,
    pub strata: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProbabilityMetricPolicy {
    pub reliability_bin_count: usize,
    pub log_loss_probability_clip: f64,
    pub calibration_probability_clip: f64,
    pub calibration_iterations: usize,
    pub calibration_hessian_regularization: f64,
    pub calibration_sigmoid_input_clip: Option<f64>,
    pub high_confidence_threshold: f64,
}

impl ProbabilityMetricPolicy {
    pub fn m2_compatible(high_confidence_threshold: f64) -> Self {
        Self {
            reliability_bin_count: 10,
            log_loss_probability_clip: 1e-9,
            calibration_probability_clip: 1e-6,
            calibration_iterations: 60,
            calibration_hessian_regularization: 1e-6,
            calibration_sigmoid_input_clip: Some(35.0),
            high_confidence_threshold,
        }
    }

    pub fn m4_compatible() -> Self {
        Self::m4_compatible_with_threshold(0.70)
    }

    pub fn m4_compatible_with_threshold(high_confidence_threshold: f64) -> Self {
        Self {
            reliability_bin_count: 10,
            log_loss_probability_clip: 1e-12,
            calibration_probability_clip: 1e-6,
            calibration_iterations: 100,
            calibration_hessian_regularization: 1e-6,
            calibration_sigmoid_input_clip: None,
            high_confidence_threshold,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProbabilityReliabilityBin {
    pub lower_bound: f64,
    pub upper_bound: f64,
    pub row_count: usize,
    pub event_weight: f64,
    pub mean_probability: Option<f64>,
    pub actual_up_rate: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProbabilityDiagnostics {
    pub row_count: usize,
    pub independent_events: usize,
    pub effective_event_weight: f64,
    pub brier: f64,
    pub log_loss: f64,
    pub auc: f64,
    pub ece: f64,
    pub calibration_intercept: f64,
    pub calibration_slope: f64,
    pub high_confidence_event_weight: f64,
    pub high_confidence_error_rate: Option<f64>,
    pub reliability_bins: Vec<ProbabilityReliabilityBin>,
}

pub fn binary_log_loss(probability: f64, actual: f64, probability_clip: f64) -> f64 {
    let probability = probability.clamp(probability_clip, 1.0 - probability_clip);
    -(actual * probability.ln() + (1.0 - actual) * (1.0 - probability).ln())
}

const COMPATIBLE_PLATT_EPSILON: f64 = 1e-6;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CompatiblePlattParameters {
    pub intercept: f64,
    pub slope: f64,
}

/// Fits the historical Crowd Entry ridge-Platt curve without changing its
/// iteration count, clipping, initialization, or floating-point operation order.
pub fn fit_compatible_platt(samples: &[(f64, bool)]) -> anyhow::Result<CompatiblePlattParameters> {
    let mut intercept = 0.0;
    let mut slope = 1.0;
    for _ in 0..50 {
        let mut gradient_intercept = 0.0;
        let mut gradient_slope = slope;
        let mut hessian_intercept = 1e-9;
        let mut hessian_cross = 0.0;
        let mut hessian_slope = 1.0;
        for (raw_probability, event_up) in samples {
            let x = compatible_logit(*raw_probability);
            let y = f64::from(*event_up);
            let probability = stable_sigmoid(intercept + slope * x);
            let error = probability - y;
            let weight = (probability * (1.0 - probability)).max(1e-9);
            gradient_intercept += error;
            gradient_slope += error * x;
            hessian_intercept += weight;
            hessian_cross += weight * x;
            hessian_slope += weight * x * x;
        }
        let determinant = hessian_intercept * hessian_slope - hessian_cross * hessian_cross;
        ensure!(
            determinant.is_finite() && determinant > 1e-12,
            "singular Platt fit"
        );
        let delta_intercept =
            (hessian_slope * gradient_intercept - hessian_cross * gradient_slope) / determinant;
        let delta_slope = (-hessian_cross * gradient_intercept
            + hessian_intercept * gradient_slope)
            / determinant;
        intercept = (intercept - delta_intercept).clamp(-10.0, 10.0);
        slope = (slope - delta_slope).clamp(0.0, 5.0);
        if delta_intercept.abs() + delta_slope.abs() < 1e-8 {
            break;
        }
    }
    ensure!(
        intercept.is_finite() && slope.is_finite(),
        "invalid Platt fit"
    );
    Ok(CompatiblePlattParameters { intercept, slope })
}

pub fn apply_compatible_platt(raw_probability: f64, parameters: CompatiblePlattParameters) -> f64 {
    stable_sigmoid(parameters.intercept + parameters.slope * compatible_logit(raw_probability))
        .clamp(COMPATIBLE_PLATT_EPSILON, 1.0 - COMPATIBLE_PLATT_EPSILON)
}

fn compatible_logit(probability: f64) -> f64 {
    let probability = probability.clamp(COMPATIBLE_PLATT_EPSILON, 1.0 - COMPATIBLE_PLATT_EPSILON);
    (probability / (1.0 - probability)).ln()
}

pub fn optional_binary_auc(values: &[(f64, f64)]) -> Option<f64> {
    let positives = values
        .iter()
        .filter(|(_, actual)| *actual >= 0.5)
        .collect::<Vec<_>>();
    let negatives = values
        .iter()
        .filter(|(_, actual)| *actual < 0.5)
        .collect::<Vec<_>>();
    if positives.is_empty() || negatives.is_empty() {
        return None;
    }
    let favorable = positives
        .iter()
        .flat_map(|positive| negatives.iter().map(move |negative| (*positive, *negative)))
        .map(
            |(positive, negative)| match positive.0.total_cmp(&negative.0) {
                std::cmp::Ordering::Greater => 1.0,
                std::cmp::Ordering::Equal => 0.5,
                std::cmp::Ordering::Less => 0.0,
            },
        )
        .sum::<f64>();
    Some(favorable / (positives.len() * negatives.len()) as f64)
}

pub fn probability_diagnostics(
    rows: &[BinaryForecastObservation],
    policy: &ProbabilityMetricPolicy,
) -> anyhow::Result<ProbabilityDiagnostics> {
    validate(rows, policy)?;
    let total_weight = rows.iter().map(|row| row.weight).sum::<f64>();
    let reliability_bins = reliability_bins(rows, policy.reliability_bin_count);
    let brier = rows
        .iter()
        .map(|row| row.weight * (row.up_probability - f64::from(row.actual_up)).powi(2))
        .sum::<f64>()
        / total_weight;
    let log_loss = rows
        .iter()
        .map(|row| {
            row.weight
                * binary_log_loss(
                    row.up_probability,
                    f64::from(row.actual_up),
                    policy.log_loss_probability_clip,
                )
        })
        .sum::<f64>()
        / total_weight;
    let ece = reliability_bins
        .iter()
        .filter(|bin| bin.event_weight > 0.0)
        .map(|bin| {
            bin.event_weight / total_weight
                * (bin.mean_probability.unwrap() - bin.actual_up_rate.unwrap()).abs()
        })
        .sum::<f64>();
    let high_confidence = rows
        .iter()
        .filter(|row| {
            row.up_probability >= policy.high_confidence_threshold
                || row.up_probability <= 1.0 - policy.high_confidence_threshold
        })
        .collect::<Vec<_>>();
    let high_confidence_event_weight = high_confidence.iter().map(|row| row.weight).sum::<f64>();
    let high_confidence_error_rate = (high_confidence_event_weight > 0.0).then(|| {
        high_confidence
            .iter()
            .filter(|row| (row.up_probability >= 0.5) != row.actual_up)
            .map(|row| row.weight)
            .sum::<f64>()
            / high_confidence_event_weight
    });
    let (calibration_intercept, calibration_slope) = calibration_line(rows, policy)?;

    Ok(ProbabilityDiagnostics {
        row_count: rows.len(),
        independent_events: rows
            .iter()
            .map(|row| row.event_id.as_str())
            .collect::<BTreeSet<_>>()
            .len(),
        effective_event_weight: total_weight,
        brier,
        log_loss,
        auc: weighted_auc(rows),
        ece,
        calibration_intercept,
        calibration_slope,
        high_confidence_event_weight,
        high_confidence_error_rate,
        reliability_bins,
    })
}

fn validate(
    rows: &[BinaryForecastObservation],
    policy: &ProbabilityMetricPolicy,
) -> anyhow::Result<()> {
    ensure!(!rows.is_empty(), "probability metrics require observations");
    ensure!(
        policy.reliability_bin_count > 0
            && policy.log_loss_probability_clip.is_finite()
            && (0.0..0.5).contains(&policy.log_loss_probability_clip)
            && policy.calibration_probability_clip.is_finite()
            && (0.0..0.5).contains(&policy.calibration_probability_clip)
            && policy.calibration_iterations > 0
            && policy.calibration_hessian_regularization.is_finite()
            && policy.calibration_hessian_regularization >= 0.0
            && policy
                .calibration_sigmoid_input_clip
                .is_none_or(|clip| clip.is_finite() && clip > 0.0)
            && (0.5..1.0).contains(&policy.high_confidence_threshold),
        "probability metric policy is invalid"
    );
    ensure!(
        rows.iter().all(|row| {
            !row.event_id.is_empty()
                && row.observation_time_ms < row.target_time_ms
                && row.up_probability.is_finite()
                && (0.0..=1.0).contains(&row.up_probability)
                && row.weight.is_finite()
                && row.weight > 0.0
        }),
        "binary forecast observation is invalid"
    );
    Ok(())
}

fn reliability_bins(
    rows: &[BinaryForecastObservation],
    bin_count: usize,
) -> Vec<ProbabilityReliabilityBin> {
    let mut values = vec![(0_usize, 0.0_f64, 0.0_f64, 0.0_f64); bin_count];
    for row in rows {
        let index = ((row.up_probability * bin_count as f64).floor() as usize).min(bin_count - 1);
        values[index].0 += 1;
        values[index].1 += row.weight;
        values[index].2 += row.weight * row.up_probability;
        values[index].3 += row.weight * f64::from(row.actual_up);
    }
    values
        .iter()
        .enumerate()
        .map(
            |(index, (count, weight, probability, actual))| ProbabilityReliabilityBin {
                lower_bound: index as f64 / bin_count as f64,
                upper_bound: (index + 1) as f64 / bin_count as f64,
                row_count: *count,
                event_weight: *weight,
                mean_probability: (*weight > 0.0).then_some(*probability / *weight),
                actual_up_rate: (*weight > 0.0).then_some(*actual / *weight),
            },
        )
        .collect()
}

fn weighted_auc(rows: &[BinaryForecastObservation]) -> f64 {
    let positives = rows.iter().filter(|row| row.actual_up).collect::<Vec<_>>();
    let negatives = rows.iter().filter(|row| !row.actual_up).collect::<Vec<_>>();
    let positive_weight = positives.iter().map(|row| row.weight).sum::<f64>();
    let negative_weight = negatives.iter().map(|row| row.weight).sum::<f64>();
    if positive_weight == 0.0 || negative_weight == 0.0 {
        return 0.5;
    }
    let concordance = positives
        .iter()
        .flat_map(|positive| {
            negatives.iter().map(move |negative| {
                let score = if positive.up_probability > negative.up_probability {
                    1.0
                } else if positive.up_probability == negative.up_probability {
                    0.5
                } else {
                    0.0
                };
                positive.weight * negative.weight * score
            })
        })
        .sum::<f64>();
    concordance / (positive_weight * negative_weight)
}

fn calibration_line(
    rows: &[BinaryForecastObservation],
    policy: &ProbabilityMetricPolicy,
) -> anyhow::Result<(f64, f64)> {
    let total_weight = rows.iter().map(|row| row.weight).sum::<f64>();
    let logits = rows
        .iter()
        .map(|row| {
            let probability = row.up_probability.clamp(
                policy.calibration_probability_clip,
                1.0 - policy.calibration_probability_clip,
            );
            (probability / (1.0 - probability)).ln()
        })
        .collect::<Vec<_>>();
    let mean = rows
        .iter()
        .zip(&logits)
        .map(|(row, logit)| row.weight * logit)
        .sum::<f64>()
        / total_weight;
    let variance = rows
        .iter()
        .zip(&logits)
        .map(|(row, logit)| row.weight * (logit - mean).powi(2))
        .sum::<f64>()
        / total_weight;
    let base_rate = rows
        .iter()
        .map(|row| row.weight * f64::from(row.actual_up))
        .sum::<f64>()
        / total_weight;
    let rate = base_rate.clamp(1e-6, 1.0 - 1e-6);
    if variance < 1e-12 {
        return Ok(((rate / (1.0 - rate)).ln(), 0.0));
    }
    let mut intercept = (rate / (1.0 - rate)).ln();
    let mut slope = 1.0;
    for _ in 0..policy.calibration_iterations {
        let mut gradient = [0.0_f64; 2];
        let mut hessian = [[0.0_f64; 2]; 2];
        for (row, logit) in rows.iter().zip(&logits) {
            let linear = intercept + slope * logit;
            let linear = policy
                .calibration_sigmoid_input_clip
                .map_or(linear, |clip| linear.clamp(-clip, clip));
            let probability = stable_sigmoid(linear);
            let residual = probability - f64::from(row.actual_up);
            let curvature = (probability * (1.0 - probability)).max(1e-9);
            gradient[0] += row.weight * residual;
            gradient[1] += row.weight * residual * logit;
            hessian[0][0] += row.weight * curvature;
            hessian[0][1] += row.weight * curvature * logit;
            hessian[1][0] += row.weight * curvature * logit;
            hessian[1][1] += row.weight * curvature * logit * logit;
        }
        hessian[1][1] += policy.calibration_hessian_regularization;
        let determinant = hessian[0][0] * hessian[1][1] - hessian[0][1] * hessian[1][0];
        if determinant.abs() < 1e-12 {
            break;
        }
        let delta_intercept =
            (gradient[0] * hessian[1][1] - gradient[1] * hessian[0][1]) / determinant;
        let delta_slope = (hessian[0][0] * gradient[1] - hessian[1][0] * gradient[0]) / determinant;
        intercept -= delta_intercept.clamp(-5.0, 5.0);
        slope -= delta_slope.clamp(-5.0, 5.0);
        if delta_intercept.abs().max(delta_slope.abs()) < 1e-8 {
            break;
        }
    }
    ensure!(
        intercept.is_finite() && slope.is_finite(),
        "probability calibration fit is non-finite"
    );
    Ok((intercept, slope))
}

#[cfg(test)]
mod tests {
    use super::{apply_compatible_platt, fit_compatible_platt};

    #[test]
    fn compatible_platt_fit_preserves_the_crowd_entry_reference_curve() {
        let samples = [
            (0.12, false),
            (0.24, false),
            (0.38, false),
            (0.47, true),
            (0.58, false),
            (0.66, true),
            (0.79, true),
            (0.91, true),
        ];
        let fitted = fit_compatible_platt(&samples).expect("fit compatible Platt model");
        assert!(
            (fitted.intercept - (-0.106_965_238_086_805_18)).abs() < 1e-12,
            "{fitted:?}"
        );
        assert!(
            (fitted.slope - 1.068_962_575_589_861_3).abs() < 1e-12,
            "{fitted:?}"
        );
        let probability = apply_compatible_platt(0.73, fitted);
        assert!(
            (probability - 0.722_370_178_598_293_7).abs() < 1e-12,
            "{probability}"
        );
    }

    #[test]
    fn compatible_platt_preserves_the_empty_fit_fallback() {
        let fitted = fit_compatible_platt(&[]).expect("empty legacy fit remains defined");
        assert_eq!(fitted.intercept, 0.0);
        assert_eq!(fitted.slope, 0.0);
    }
}
