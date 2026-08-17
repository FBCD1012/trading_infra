use std::collections::BTreeMap;

use anyhow::ensure;
use serde::{Deserialize, Serialize};

use crate::research::{
    probability_metrics::{
        BinaryForecastObservation, ProbabilityDiagnostics, ProbabilityMetricPolicy,
        probability_diagnostics,
    },
    ten_minute_m2::M2Phase,
};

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
    let overall = shared_diagnostics(rows, high_confidence_threshold)?;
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
        m2: (!m2_rows.is_empty())
            .then(|| shared_diagnostics(&m2_rows, high_confidence_threshold).map(to_metrics))
            .transpose()?,
        m3: (!m3_rows.is_empty())
            .then(|| shared_diagnostics(&m3_rows, high_confidence_threshold).map(to_metrics))
            .transpose()?,
        reliability_bins: overall
            .reliability_bins
            .iter()
            .map(|bin| M4ReliabilityBin {
                lower_bound: bin.lower_bound,
                upper_bound: bin.upper_bound,
                row_count: bin.row_count,
                event_weight: bin.event_weight,
                mean_probability: bin.mean_probability,
                actual_up_rate: bin.actual_up_rate,
            })
            .collect(),
        overall: to_metrics(overall),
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

fn shared_diagnostics(
    rows: &[M4ScoredRow],
    high_confidence_threshold: f64,
) -> anyhow::Result<ProbabilityDiagnostics> {
    let observations = rows
        .iter()
        .map(|row| BinaryForecastObservation {
            event_id: row.event_cluster_id.clone(),
            observation_time_ms: row.observation_time_ms,
            target_time_ms: row.target_settlement_ms,
            up_probability: row.up_probability,
            actual_up: row.actual_up,
            weight: row.event_weight,
            strata: BTreeMap::from([
                ("phase".to_owned(), format!("{:?}", row.phase)),
                ("session".to_owned(), row.session.clone()),
                (
                    "volatility_regime".to_owned(),
                    row.volatility_regime.clone(),
                ),
            ]),
        })
        .collect::<Vec<_>>();
    probability_diagnostics(
        &observations,
        &ProbabilityMetricPolicy::m4_compatible_with_threshold(high_confidence_threshold),
    )
}

fn to_metrics(metrics: ProbabilityDiagnostics) -> M4ProbabilityMetrics {
    M4ProbabilityMetrics {
        row_count: metrics.row_count,
        independent_events: metrics.independent_events,
        effective_event_weight: metrics.effective_event_weight,
        brier: metrics.brier,
        log_loss: metrics.log_loss,
        auc: metrics.auc,
        ece: metrics.ece,
        calibration_intercept: metrics.calibration_intercept,
        calibration_slope: metrics.calibration_slope,
        high_confidence_event_weight: metrics.high_confidence_event_weight,
        high_confidence_error_rate: metrics.high_confidence_error_rate,
    }
}
