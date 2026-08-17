use std::collections::BTreeMap;

use anyhow::ensure;
use serde::{Deserialize, Serialize};

use crate::research::probability_metrics::{
    BinaryForecastObservation, ProbabilityMetricPolicy, probability_diagnostics,
};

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

    let observations = predictions
        .iter()
        .map(
            |(observation_time_ms, up_probability, actual_up)| BinaryForecastObservation {
                event_id: observation_time_ms.to_string(),
                observation_time_ms: 0,
                target_time_ms: 1,
                up_probability: *up_probability,
                actual_up: *actual_up,
                weight: 1.0,
                strata: BTreeMap::new(),
            },
        )
        .collect::<Vec<_>>();
    let metrics = probability_diagnostics(
        &observations,
        &ProbabilityMetricPolicy::m2_compatible(high_confidence_threshold),
    )?;

    Ok(M2ProbabilityMetrics {
        events: metrics.row_count,
        brier: metrics.brier,
        log_loss: metrics.log_loss,
        auc: metrics.auc,
        ece: metrics.ece,
        calibration_intercept: metrics.calibration_intercept,
        calibration_slope: metrics.calibration_slope,
        high_confidence_events: metrics.high_confidence_event_weight as usize,
        high_confidence_error_rate: metrics.high_confidence_error_rate,
    })
}
