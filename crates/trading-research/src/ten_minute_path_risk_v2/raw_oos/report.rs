use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, ensure};

use super::{
    PATH_RISK_V2_RAW_REPORT_SCHEMA, PATH_RISK_V2_RAW_STATE_SCHEMA, PathRiskV2FutureMetricV2,
    PathRiskV2FutureOosEventV2, PathRiskV2FutureOosReportV2, PathRiskV2FutureOosStateV2,
};
use crate::ten_minute_path_risk_v2::{
    PATH_RISK_V2_RAW_PREDICTION_SCHEMA, PathRiskV2Phase, PathSideV1, V2CoverageTrainingReportV1,
    VolatilityRegimeV1, pinball_loss_v2,
};

const QUANTILES: [f64; 3] = [0.5, 0.8, 0.95];
const REGIMES: [VolatilityRegimeV1; 3] = [
    VolatilityRegimeV1::Low,
    VolatilityRegimeV1::Medium,
    VolatilityRegimeV1::High,
];

/// Evaluate only frozen raw predictions. This function does not infer, fit or calibrate.
pub fn build_path_risk_v2_raw_oos_report(
    state: &PathRiskV2FutureOosStateV2,
    historical: &V2CoverageTrainingReportV1,
) -> anyhow::Result<PathRiskV2FutureOosReportV2> {
    validate_state(state)?;
    ensure!(
        historical.schema_version == "ten_minute_path_risk_v2_coverage_training_report.v1"
            && !historical.actionable,
        "unsupported or actionable Path Risk historical report"
    );
    let settled: Vec<_> = state
        .events
        .iter()
        .filter(|event| event.settlement.is_some())
        .collect();
    let mut phases_by_window = BTreeMap::<i64, BTreeSet<PathRiskV2Phase>>::new();
    let mut regime_windows = BTreeMap::<VolatilityRegimeV1, BTreeSet<i64>>::new();
    for event in &settled {
        let prediction = &event.prediction;
        phases_by_window
            .entry(prediction.window_start_ms)
            .or_default()
            .insert(prediction.phase);
        regime_windows
            .entry(prediction.regime)
            .or_default()
            .insert(prediction.window_start_ms);
    }
    let complete_windows = phases_by_window
        .values()
        .filter(|phases| phases.len() == 2)
        .count();
    let mut metrics = Vec::new();
    for phase in [PathRiskV2Phase::M2, PathRiskV2Phase::M3] {
        for side in [PathSideV1::Upper, PathSideV1::Lower] {
            for (index, quantile) in QUANTILES.into_iter().enumerate() {
                for regime in std::iter::once(None).chain(REGIMES.into_iter().map(Some)) {
                    let selected: Vec<_> = settled
                        .iter()
                        .copied()
                        .filter(|event| {
                            event.prediction.phase == phase
                                && regime.is_none_or(|value| value == event.prediction.regime)
                        })
                        .collect();
                    if selected.is_empty() {
                        continue;
                    }
                    let actual: Vec<_> = selected.iter().map(|event| actual(event, side)).collect();
                    let predicted: Vec<_> = selected
                        .iter()
                        .map(|event| match side {
                            PathSideV1::Upper => event.prediction.upper_bps[index],
                            PathSideV1::Lower => event.prediction.lower_bps[index],
                        })
                        .collect();
                    let empirical_coverage = actual
                        .iter()
                        .zip(&predicted)
                        .filter(|(a, p)| a <= p)
                        .count() as f64
                        / actual.len() as f64;
                    metrics.push(PathRiskV2FutureMetricV2 {
                        phase,
                        side,
                        quantile,
                        regime,
                        sample_count: actual.len(),
                        empirical_coverage,
                        coverage_error: empirical_coverage - quantile,
                        pinball_loss: pinball_loss_v2(&actual, &predicted, quantile)?,
                        mean_prediction: predicted.iter().sum::<f64>() / predicted.len() as f64,
                    });
                }
            }
        }
    }
    let improvement = pinball_improvement(&metrics, &settled, historical);
    let mut blockers = Vec::new();
    if complete_windows < 1000 {
        blockers.push("complete_windows_below_1000".into());
    }
    for regime in REGIMES {
        if regime_windows.get(&regime).map_or(0, BTreeSet::len) < 100 {
            blockers.push(format!("{regime:?}_regime_windows_below_100").to_lowercase());
        }
    }
    for metric in metrics.iter().filter(|metric| {
        metric.regime.is_none()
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
        blockers.push("pinball_improvement_below_10pct".into());
    }
    blockers.sort();
    blockers.dedup();
    Ok(PathRiskV2FutureOosReportV2 {
        schema_version: PATH_RISK_V2_RAW_REPORT_SCHEMA.into(),
        identity_sha256: state.identity_sha256.clone(),
        prediction_rows: state.events.len(),
        complete_rows: settled.len(),
        complete_windows,
        metrics,
        pinball_improvement_vs_frozen_baseline: improvement,
        release_ready: blockers.is_empty(),
        blockers,
        actionable: false,
    })
}

fn actual(event: &PathRiskV2FutureOosEventV2, side: PathSideV1) -> f64 {
    let settlement = event.settlement.as_ref().expect("settled event");
    match side {
        PathSideV1::Upper => settlement.max_up_bps,
        PathSideV1::Lower => settlement.max_down_bps,
    }
}

fn pinball_improvement(
    metrics: &[PathRiskV2FutureMetricV2],
    settled: &[&PathRiskV2FutureOosEventV2],
    historical: &V2CoverageTrainingReportV1,
) -> Option<f64> {
    let overall: Vec<_> = metrics
        .iter()
        .filter(|metric| metric.regime.is_none())
        .collect();
    if overall.is_empty() {
        return None;
    }
    let mut baseline_losses = Vec::new();
    // Pair every model metric with exactly one frozen constant and identical actuals.
    // Missing/duplicate baselines must not silently change the comparison denominator.
    for metric in &overall {
        let mut matches = historical.comparisons.iter().filter(|comparison| {
            comparison.phase == metric.phase
                && comparison.side == metric.side
                && comparison.quantile == metric.quantile
                && comparison.regime.is_none()
        });
        let baseline = matches.next()?.phase_baseline.as_ref()?.mean_prediction;
        if matches.next().is_some() || !baseline.is_finite() || baseline < 0.0 {
            return None;
        }
        let actuals: Vec<_> = settled
            .iter()
            .filter(|event| event.prediction.phase == metric.phase)
            .map(|event| actual(event, metric.side))
            .collect();
        baseline_losses
            .push(pinball_loss_v2(&actuals, &vec![baseline; actuals.len()], metric.quantile).ok()?);
    }
    let model_loss = overall
        .iter()
        .map(|metric| metric.pinball_loss)
        .sum::<f64>()
        / overall.len() as f64;
    let baseline_loss = baseline_losses.iter().sum::<f64>() / baseline_losses.len() as f64;
    if !baseline_loss.is_finite() || baseline_loss <= 0.0 || !model_loss.is_finite() {
        return None;
    }
    Some((baseline_loss - model_loss) / baseline_loss)
}

fn validate_state(state: &PathRiskV2FutureOosStateV2) -> anyhow::Result<()> {
    ensure!(
        state.schema_version == PATH_RISK_V2_RAW_STATE_SCHEMA
            && !state.actionable
            && !state.identity_sha256.is_empty()
            && state.updated_at_ms >= 0,
        "invalid raw-only Path Risk OOS state protocol or authority"
    );
    let mut ids = BTreeSet::new();
    let mut phases = BTreeSet::new();
    for event in &state.events {
        let p = &event.prediction;
        let elapsed = if p.phase == PathRiskV2Phase::M2 {
            120_000
        } else {
            180_000
        };
        let scheduled = p
            .window_start_ms
            .checked_add(elapsed)
            .context("Path Risk phase time overflow")?;
        let target = p
            .window_start_ms
            .checked_add(600_000)
            .context("Path Risk target time overflow")?;
        ensure!(
            p.window_start_ms >= 0
                && p.target_settlement_ms == target
                && p.observation_time_ms >= p.window_start_ms
                && p.observation_time_ms <= scheduled
                && event.predicted_at_ms >= scheduled
                && event.predicted_at_ms - scheduled <= 30_000
                && event.predicted_at_ms <= state.updated_at_ms,
            "invalid Path Risk event timeline"
        );
        ensure!(
            !event.actionable
                && !p.actionable
                && p.schema_version == PATH_RISK_V2_RAW_PREDICTION_SCHEMA,
            "invalid raw-only Path Risk prediction protocol or authority"
        );
        ensure!(
            event.record_id == p.event_cluster_id
                && ids.insert(&event.record_id)
                && phases.insert((p.window_start_ms, p.phase)),
            "duplicate or mismatched Path Risk event identity"
        );
        ensure!(
            p.predicted_scale_bps.is_finite() && p.predicted_scale_bps > 0.0,
            "invalid raw-only Path Risk scale"
        );
        for values in [p.upper_bps, p.lower_bps] {
            ensure!(
                values
                    .iter()
                    .all(|value| value.is_finite() && *value >= 0.0)
                    && values.windows(2).all(|pair| pair[0] <= pair[1]),
                "invalid raw-only Path Risk quantiles"
            );
        }
        if let Some(settlement) = &event.settlement {
            ensure!(
                settlement.settlement_time_ms >= target
                    && settlement.settlement_time_ms <= state.updated_at_ms
                    && settlement.settlement_lag_ms == settlement.settlement_time_ms - target,
                "invalid Path Risk settlement timeline"
            );
            ensure!(
                [settlement.max_up_bps, settlement.max_down_bps]
                    .iter()
                    .all(|value| value.is_finite() && *value >= 0.0),
                "invalid Path Risk settlement excursion"
            );
        }
    }
    Ok(())
}
