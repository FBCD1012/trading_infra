use std::collections::{BTreeMap, BTreeSet};

use super::{PathRiskV2FutureMetricV1, PathRiskV2FutureOosReportV1, PathRiskV2FutureOosStateV1};
use crate::ten_minute_path_risk_v2::{PathSideV1, V2CoverageTrainingReportV1, VolatilityRegimeV1};

const QUANTILES: [f64; 3] = [0.5, 0.8, 0.95];

pub(super) fn build_report(
    state: &PathRiskV2FutureOosStateV1,
    historical: &V2CoverageTrainingReportV1,
) -> anyhow::Result<PathRiskV2FutureOosReportV1> {
    let settled = state
        .events
        .iter()
        .filter(|event| event.settlement.is_some())
        .collect::<Vec<_>>();
    let complete_windows = settled
        .iter()
        .fold(
            BTreeMap::<i64, BTreeSet<super::super::PathRiskV2Phase>>::new(),
            |mut phases, event| {
                phases
                    .entry(event.prediction.window_start_ms)
                    .or_default()
                    .insert(event.prediction.phase);
                phases
            },
        )
        .values()
        .filter(|phases| phases.len() == 2)
        .count();
    let mut metrics = Vec::new();
    for phase in [
        super::super::PathRiskV2Phase::M2,
        super::super::PathRiskV2Phase::M3,
    ] {
        for side in [PathSideV1::Upper, PathSideV1::Lower] {
            for (index, quantile) in QUANTILES.into_iter().enumerate() {
                for calibrated in [false, true] {
                    for regime in [
                        None,
                        Some(VolatilityRegimeV1::Low),
                        Some(VolatilityRegimeV1::Medium),
                        Some(VolatilityRegimeV1::High),
                    ] {
                        let observations = settled
                            .iter()
                            .filter(|event| {
                                event.prediction.phase == phase
                                    && regime.is_none_or(|value| event.prediction.regime == value)
                            })
                            .map(|event| {
                                let settlement = event.settlement.as_ref().expect("settled event");
                                let actual = if side == PathSideV1::Upper {
                                    settlement.max_up_bps
                                } else {
                                    settlement.max_down_bps
                                };
                                let prediction = match (side, calibrated) {
                                    (PathSideV1::Upper, false) => {
                                        event.prediction.raw_upper_bps[index]
                                    }
                                    (PathSideV1::Lower, false) => {
                                        event.prediction.raw_lower_bps[index]
                                    }
                                    (PathSideV1::Upper, true) => {
                                        event.prediction.calibrated_upper_bps[index]
                                    }
                                    (PathSideV1::Lower, true) => {
                                        event.prediction.calibrated_lower_bps[index]
                                    }
                                };
                                (actual, prediction)
                            })
                            .collect::<Vec<_>>();
                        if let Some(metric) =
                            metric(phase, side, quantile, calibrated, regime, &observations)
                        {
                            metrics.push(metric);
                        }
                    }
                }
            }
        }
    }

    let improvement = pinball_improvement(&metrics, &settled, historical);
    let mut blockers = Vec::new();
    if complete_windows < 1_000 {
        blockers.push("complete_windows_below_1000".to_string());
    }
    let regime_windows = settled.iter().fold(
        BTreeMap::<VolatilityRegimeV1, BTreeSet<i64>>::new(),
        |mut windows, event| {
            windows
                .entry(event.prediction.regime)
                .or_default()
                .insert(event.prediction.window_start_ms);
            windows
        },
    );
    for regime in [
        VolatilityRegimeV1::Low,
        VolatilityRegimeV1::Medium,
        VolatilityRegimeV1::High,
    ] {
        if regime_windows.get(&regime).map_or(0, BTreeSet::len) < 100 {
            blockers.push(format!("{:?}_regime_windows_below_100", regime).to_lowercase());
        }
    }
    for metric in metrics.iter().filter(|metric| {
        metric.calibrated
            && metric.regime.is_none()
            && (metric.quantile == 0.8 || metric.quantile == 0.95)
            && metric.coverage_error.abs() > 0.05
    }) {
        blockers.push(
            format!(
                "{:?}_{:?}_p{}_coverage_error_above_5pct",
                metric.phase,
                metric.side,
                (metric.quantile * 100.0) as usize
            )
            .to_lowercase(),
        );
    }
    if improvement.is_none_or(|value| value < 0.10) {
        blockers.push("calibrated_pinball_improvement_below_10pct".to_string());
    }
    blockers.sort();
    blockers.dedup();
    Ok(PathRiskV2FutureOosReportV1 {
        schema_version: "ten_minute_path_risk_v2_future_oos_report.v1".to_string(),
        identity_sha256: state.identity_sha256.clone(),
        prediction_rows: state.events.len(),
        complete_rows: settled.len(),
        complete_windows,
        metrics,
        calibrated_pinball_improvement_vs_historical_baseline: improvement,
        release_ready: blockers.is_empty(),
        blockers,
        actionable: false,
    })
}

fn metric(
    phase: super::super::PathRiskV2Phase,
    side: PathSideV1,
    quantile: f64,
    calibrated: bool,
    regime: Option<VolatilityRegimeV1>,
    observations: &[(f64, f64)],
) -> Option<PathRiskV2FutureMetricV1> {
    if observations.is_empty() {
        return None;
    }
    let sample_count = observations.len();
    let empirical_coverage = observations
        .iter()
        .filter(|(actual, prediction)| actual <= prediction)
        .count() as f64
        / sample_count as f64;
    let pinball_loss = observations
        .iter()
        .map(|(actual, prediction)| {
            let residual = actual - prediction;
            if residual >= 0.0 {
                quantile * residual
            } else {
                (quantile - 1.0) * residual
            }
        })
        .sum::<f64>()
        / sample_count as f64;
    Some(PathRiskV2FutureMetricV1 {
        phase,
        side,
        quantile,
        calibrated,
        regime,
        sample_count,
        empirical_coverage,
        coverage_error: empirical_coverage - quantile,
        pinball_loss,
        mean_prediction: observations.iter().map(|(_, value)| value).sum::<f64>()
            / sample_count as f64,
    })
}

fn pinball_improvement(
    metrics: &[PathRiskV2FutureMetricV1],
    settled: &[&super::PathRiskV2FutureOosEventV1],
    historical: &V2CoverageTrainingReportV1,
) -> Option<f64> {
    let calibrated = metrics
        .iter()
        .filter(|metric| metric.calibrated && metric.regime.is_none())
        .collect::<Vec<_>>();
    if calibrated.is_empty() {
        return None;
    }
    let model_loss = calibrated
        .iter()
        .map(|metric| metric.pinball_loss)
        .sum::<f64>()
        / calibrated.len() as f64;
    let baseline_losses = historical
        .comparisons
        .iter()
        .filter(|comparison| comparison.regime.is_none())
        .filter_map(|comparison| {
            let prediction = comparison.phase_baseline.as_ref()?.mean_prediction;
            let observations = settled
                .iter()
                .filter(|event| event.prediction.phase == comparison.phase)
                .map(|event| {
                    let settlement = event.settlement.as_ref().expect("settled event");
                    let actual = if comparison.side == PathSideV1::Upper {
                        settlement.max_up_bps
                    } else {
                        settlement.max_down_bps
                    };
                    let residual = actual - prediction;
                    if residual >= 0.0 {
                        comparison.quantile * residual
                    } else {
                        (comparison.quantile - 1.0) * residual
                    }
                })
                .collect::<Vec<_>>();
            (!observations.is_empty())
                .then(|| observations.iter().sum::<f64>() / observations.len() as f64)
        })
        .collect::<Vec<_>>();
    if baseline_losses.is_empty() {
        return None;
    }
    let baseline_loss = baseline_losses.iter().sum::<f64>() / baseline_losses.len() as f64;
    if !baseline_loss.is_finite() || baseline_loss <= 0.0 {
        return None;
    }
    Some((baseline_loss - model_loss) / baseline_loss)
}
