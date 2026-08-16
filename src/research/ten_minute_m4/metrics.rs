use std::collections::BTreeSet;

use anyhow::ensure;
use serde::{Deserialize, Serialize};

use crate::research::ten_minute_m2::M2Phase;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4ScoredRow {
    pub event_cluster_id: String,
    pub phase: M2Phase,
    pub observation_time_ms: i64,
    pub target_settlement_ms: i64,
    pub up_probability: f64,
    pub actual_up: bool,
    pub event_weight: f64,
    pub session: String,
    pub volatility_regime: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4ProbabilityMetrics {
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
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4ReliabilityBin {
    pub lower_bound: f64,
    pub upper_bound: f64,
    pub row_count: usize,
    pub event_weight: f64,
    pub mean_probability: Option<f64>,
    pub actual_up_rate: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4ProbabilityDiagnostics {
    pub overall: M4ProbabilityMetrics,
    pub m2: Option<M4ProbabilityMetrics>,
    pub m3: Option<M4ProbabilityMetrics>,
    pub reliability_bins: Vec<M4ReliabilityBin>,
}

pub fn m4_probability_diagnostics(
    rows: &[M4ScoredRow],
    high_confidence_threshold: f64,
) -> anyhow::Result<M4ProbabilityDiagnostics> {
    validate_scored_rows(rows, high_confidence_threshold)?;
    let overall_bins = reliability_bins(rows);
    let overall = metrics(rows, high_confidence_threshold, &overall_bins)?;
    let m2_rows = rows
        .iter()
        .filter(|row| row.phase == M2Phase::M2)
        .cloned()
        .collect::<Vec<_>>();
    let m3_rows = rows
        .iter()
        .filter(|row| row.phase == M2Phase::M3)
        .cloned()
        .collect::<Vec<_>>();
    Ok(M4ProbabilityDiagnostics {
        overall,
        m2: (!m2_rows.is_empty())
            .then(|| {
                let bins = reliability_bins(&m2_rows);
                metrics(&m2_rows, high_confidence_threshold, &bins)
            })
            .transpose()?,
        m3: (!m3_rows.is_empty())
            .then(|| {
                let bins = reliability_bins(&m3_rows);
                metrics(&m3_rows, high_confidence_threshold, &bins)
            })
            .transpose()?,
        reliability_bins: overall_bins,
    })
}

fn validate_scored_rows(rows: &[M4ScoredRow], threshold: f64) -> anyhow::Result<()> {
    ensure!(!rows.is_empty(), "M4 metrics require scored rows");
    ensure!(
        (0.5..1.0).contains(&threshold),
        "M4 high-confidence threshold must be in [0.5, 1.0)"
    );
    ensure!(
        rows.iter().all(|row| {
            !row.event_cluster_id.is_empty()
                && row.observation_time_ms < row.target_settlement_ms
                && row.up_probability.is_finite()
                && (0.0..=1.0).contains(&row.up_probability)
                && row.event_weight.is_finite()
                && row.event_weight > 0.0
        }),
        "M4 scored row is invalid"
    );
    Ok(())
}

fn metrics(
    rows: &[M4ScoredRow],
    threshold: f64,
    bins: &[M4ReliabilityBin],
) -> anyhow::Result<M4ProbabilityMetrics> {
    let total_weight = rows.iter().map(|row| row.event_weight).sum::<f64>();
    let brier = rows
        .iter()
        .map(|row| row.event_weight * (row.up_probability - f64::from(row.actual_up)).powi(2))
        .sum::<f64>()
        / total_weight;
    let log_loss = rows
        .iter()
        .map(|row| {
            let probability = row.up_probability.clamp(1e-12, 1.0 - 1e-12);
            let loss = if row.actual_up {
                -probability.ln()
            } else {
                -(1.0 - probability).ln()
            };
            row.event_weight * loss
        })
        .sum::<f64>()
        / total_weight;
    let ece = bins
        .iter()
        .filter(|bin| bin.event_weight > 0.0)
        .map(|bin| {
            bin.event_weight / total_weight
                * (bin.mean_probability.unwrap() - bin.actual_up_rate.unwrap()).abs()
        })
        .sum::<f64>();
    let (calibration_intercept, calibration_slope) = calibration_line(rows)?;
    let high_confidence = rows
        .iter()
        .filter(|row| row.up_probability >= threshold || row.up_probability <= 1.0 - threshold)
        .collect::<Vec<_>>();
    let high_confidence_event_weight = high_confidence
        .iter()
        .map(|row| row.event_weight)
        .sum::<f64>();
    let high_confidence_error_rate = (high_confidence_event_weight > 0.0).then(|| {
        high_confidence
            .iter()
            .filter(|row| (row.up_probability >= 0.5) != row.actual_up)
            .map(|row| row.event_weight)
            .sum::<f64>()
            / high_confidence_event_weight
    });
    Ok(M4ProbabilityMetrics {
        row_count: rows.len(),
        independent_events: rows
            .iter()
            .map(|row| row.event_cluster_id.as_str())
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
    })
}

fn reliability_bins(rows: &[M4ScoredRow]) -> Vec<M4ReliabilityBin> {
    let mut values = [(0_usize, 0.0_f64, 0.0_f64, 0.0_f64); 10];
    for row in rows {
        let index = ((row.up_probability * 10.0).floor() as usize).min(9);
        values[index].0 += 1;
        values[index].1 += row.event_weight;
        values[index].2 += row.event_weight * row.up_probability;
        values[index].3 += row.event_weight * f64::from(row.actual_up);
    }
    values
        .iter()
        .enumerate()
        .map(
            |(index, (count, weight, probability, actual))| M4ReliabilityBin {
                lower_bound: index as f64 / 10.0,
                upper_bound: (index + 1) as f64 / 10.0,
                row_count: *count,
                event_weight: *weight,
                mean_probability: (*weight > 0.0).then_some(*probability / *weight),
                actual_up_rate: (*weight > 0.0).then_some(*actual / *weight),
            },
        )
        .collect()
}

fn weighted_auc(rows: &[M4ScoredRow]) -> f64 {
    let positives = rows.iter().filter(|row| row.actual_up).collect::<Vec<_>>();
    let negatives = rows.iter().filter(|row| !row.actual_up).collect::<Vec<_>>();
    let positive_weight = positives.iter().map(|row| row.event_weight).sum::<f64>();
    let negative_weight = negatives.iter().map(|row| row.event_weight).sum::<f64>();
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
                positive.event_weight * negative.event_weight * score
            })
        })
        .sum::<f64>();
    concordance / (positive_weight * negative_weight)
}

fn calibration_line(rows: &[M4ScoredRow]) -> anyhow::Result<(f64, f64)> {
    let total_weight = rows.iter().map(|row| row.event_weight).sum::<f64>();
    let logits = rows
        .iter()
        .map(|row| {
            let p = row.up_probability.clamp(1e-6, 1.0 - 1e-6);
            (p / (1.0 - p)).ln()
        })
        .collect::<Vec<_>>();
    let mean = rows
        .iter()
        .zip(&logits)
        .map(|(row, logit)| row.event_weight * logit)
        .sum::<f64>()
        / total_weight;
    let variance = rows
        .iter()
        .zip(&logits)
        .map(|(row, logit)| row.event_weight * (logit - mean).powi(2))
        .sum::<f64>()
        / total_weight;
    let base_rate = rows
        .iter()
        .map(|row| row.event_weight * f64::from(row.actual_up))
        .sum::<f64>()
        / total_weight;
    if variance < 1e-12 {
        let rate = base_rate.clamp(1e-6, 1.0 - 1e-6);
        return Ok(((rate / (1.0 - rate)).ln(), 0.0));
    }
    let rate = base_rate.clamp(1e-6, 1.0 - 1e-6);
    let mut intercept = (rate / (1.0 - rate)).ln();
    let mut slope = 1.0;
    for _ in 0..100 {
        let mut gradient = [0.0; 2];
        let mut hessian = [[0.0; 2]; 2];
        for (row, logit) in rows.iter().zip(&logits) {
            let probability = sigmoid(intercept + slope * logit);
            let residual = probability - f64::from(row.actual_up);
            let curvature = (probability * (1.0 - probability)).max(1e-9);
            let weight = row.event_weight;
            gradient[0] += weight * residual;
            gradient[1] += weight * residual * logit;
            hessian[0][0] += weight * curvature;
            hessian[0][1] += weight * curvature * logit;
            hessian[1][0] += weight * curvature * logit;
            hessian[1][1] += weight * curvature * logit * logit;
        }
        hessian[1][1] += 1e-6;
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
        "M4 calibration line is not finite"
    );
    Ok((intercept, slope))
}

fn sigmoid(value: f64) -> f64 {
    if value >= 0.0 {
        1.0 / (1.0 + (-value).exp())
    } else {
        let exponential = value.exp();
        exponential / (1.0 + exponential)
    }
}
