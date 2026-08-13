use anyhow::ensure;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M2ProbabilityMetrics {
    pub events: usize,
    pub brier: f64,
    pub log_loss: f64,
    pub auc: f64,
    pub ece: f64,
    pub calibration_intercept: f64,
    pub calibration_slope: f64,
    pub high_confidence_events: usize,
    pub high_confidence_error_rate: Option<f64>,
}

pub fn m2_probability_metrics(
    predictions: &[(i64, f64, bool)],
    high_confidence_threshold: f64,
) -> anyhow::Result<M2ProbabilityMetrics> {
    ensure!(
        !predictions.is_empty(),
        "M2 probability metrics require predictions"
    );
    ensure!(
        (0.5..1.0).contains(&high_confidence_threshold),
        "M2 high-confidence threshold must be in [0.5, 1.0)"
    );
    ensure!(
        predictions
            .iter()
            .all(|(_, probability, _)| probability.is_finite() && (0.0..=1.0).contains(probability)),
        "M2 prediction contains an invalid probability"
    );
    let count = predictions.len() as f64;
    let brier = predictions
        .iter()
        .map(|(_, probability, actual)| (probability - f64::from(*actual)).powi(2))
        .sum::<f64>()
        / count;
    let log_loss = predictions
        .iter()
        .map(|(_, probability, actual)| {
            let probability = probability.clamp(1e-9, 1.0 - 1e-9);
            if *actual {
                -probability.ln()
            } else {
                -(1.0 - probability).ln()
            }
        })
        .sum::<f64>()
        / count;
    let auc = auc(predictions);
    let mut bins = [(0_usize, 0.0_f64, 0.0_f64); 10];
    for (_, probability, actual) in predictions {
        let index = (probability * 10.0).floor().clamp(0.0, 9.0) as usize;
        bins[index].0 += 1;
        bins[index].1 += probability;
        bins[index].2 += f64::from(*actual);
    }
    let ece = bins
        .iter()
        .filter(|(events, _, _)| *events > 0)
        .map(|(events, predicted, actual)| {
            let events = *events as f64;
            events / count * (predicted / events - actual / events).abs()
        })
        .sum();
    let (calibration_intercept, calibration_slope) = calibration_line(predictions)?;
    let high_confidence = predictions
        .iter()
        .filter(|(_, probability, _)| {
            *probability >= high_confidence_threshold
                || *probability <= 1.0 - high_confidence_threshold
        })
        .collect::<Vec<_>>();
    let high_confidence_events = high_confidence.len();
    let high_confidence_error_rate = if high_confidence.is_empty() {
        None
    } else {
        Some(
            high_confidence
                .iter()
                .filter(|item| (item.1 >= 0.5) != item.2)
                .count() as f64
                / high_confidence.len() as f64,
        )
    };
    Ok(M2ProbabilityMetrics {
        events: predictions.len(),
        brier,
        log_loss,
        auc,
        ece,
        calibration_intercept,
        calibration_slope,
        high_confidence_events,
        high_confidence_error_rate,
    })
}

fn auc(predictions: &[(i64, f64, bool)]) -> f64 {
    let positive = predictions.iter().filter(|(_, _, actual)| *actual).count();
    let negative = predictions.len() - positive;
    if positive == 0 || negative == 0 {
        return 0.5;
    }
    let mut ordered = predictions
        .iter()
        .map(|(_, probability, actual)| (*probability, *actual))
        .collect::<Vec<_>>();
    ordered.sort_by(|left, right| left.0.total_cmp(&right.0));
    let mut rank_sum = 0.0;
    let mut start = 0;
    while start < ordered.len() {
        let mut end = start + 1;
        while end < ordered.len() && ordered[end].0 == ordered[start].0 {
            end += 1;
        }
        let average_rank = ((start + 1 + end) as f64) / 2.0;
        rank_sum += ordered[start..end]
            .iter()
            .filter(|(_, actual)| *actual)
            .count() as f64
            * average_rank;
        start = end;
    }
    (rank_sum - (positive * (positive + 1) / 2) as f64) / (positive * negative) as f64
}

fn calibration_line(predictions: &[(i64, f64, bool)]) -> anyhow::Result<(f64, f64)> {
    let logits = predictions
        .iter()
        .map(|(_, probability, _)| {
            let probability = probability.clamp(1e-6, 1.0 - 1e-6);
            (probability / (1.0 - probability)).ln()
        })
        .collect::<Vec<_>>();
    let mean = logits.iter().sum::<f64>() / logits.len() as f64;
    let variance = logits
        .iter()
        .map(|value| (value - mean).powi(2))
        .sum::<f64>()
        / logits.len() as f64;
    let base_rate = predictions.iter().filter(|(_, _, actual)| *actual).count() as f64
        / predictions.len() as f64;
    if variance < 1e-12 {
        let intercept = if (base_rate - 0.5).abs() < 1e-12 {
            0.0
        } else {
            let rate = base_rate.clamp(1e-6, 1.0 - 1e-6);
            (rate / (1.0 - rate)).ln()
        };
        return Ok((intercept, 0.0));
    }
    let mut intercept = {
        let rate = base_rate.clamp(1e-6, 1.0 - 1e-6);
        (rate / (1.0 - rate)).ln()
    };
    let mut slope = 1.0;
    for _ in 0..60 {
        let mut gradient = [0.0_f64; 2];
        let mut hessian = [[0.0_f64; 2]; 2];
        for ((_, _, actual), logit) in predictions.iter().zip(&logits) {
            let probability = sigmoid(intercept + slope * logit);
            let residual = probability - f64::from(*actual);
            let curvature = (probability * (1.0 - probability)).max(1e-9);
            gradient[0] += residual;
            gradient[1] += residual * logit;
            hessian[0][0] += curvature;
            hessian[0][1] += curvature * logit;
            hessian[1][0] += curvature * logit;
            hessian[1][1] += curvature * logit * logit;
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
        "M2 calibration fit is non-finite"
    );
    Ok((intercept, slope))
}

fn sigmoid(value: f64) -> f64 {
    let value = value.clamp(-35.0, 35.0);
    if value >= 0.0 {
        1.0 / (1.0 + (-value).exp())
    } else {
        let exp = value.exp();
        exp / (1.0 + exp)
    }
}
