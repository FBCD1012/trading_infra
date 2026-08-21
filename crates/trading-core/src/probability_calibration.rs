use crate::logistic_training::{LogisticTrainingConfig, fit_weighted_logistic};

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
    let config = LogisticTrainingConfig {
        max_iterations: 200,
        learning_rate: 1.0,
        l2_penalty: 1e-4,
        convergence_tolerance: 1e-7,
        ..Default::default()
    };
    let coefficients = fit_weighted_logistic(&design, &outcomes, &weights, 1e-4, &config)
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
