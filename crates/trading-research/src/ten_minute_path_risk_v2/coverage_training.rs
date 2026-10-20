use anyhow::{ensure, Context};
use serde::{Deserialize, Serialize};

use super::{
    audit_path_quantile_coverage, calibrate_path_quantiles, classify_phase_regime,
    fit_path_risk_v2_coverage_calibration, fit_phase_regime_boundaries,
    predict_remaining_volatility_bps, PathCalibrationObservationV1, PathQuantileCoverageMetricsV1,
    PathQuantileObservationV1, PathRiskV2CoverageCalibrationV1, PathRiskV2Dataset, PathRiskV2Phase,
    PathRiskV2Row, PathRiskV2WindowSplit, PathSideV1, PhaseVolatilityRegimeBoundariesV1,
    V2PhaseVolatilityModel, V2VolatilityTrainingConfig, VolatilityRegimeV1,
};

const QUANTILES: [f64; 3] = [0.5, 0.8, 0.95];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct V2CoverageComparisonV1 {
    pub phase: PathRiskV2Phase,
    pub side: PathSideV1,
    pub quantile: f64,
    pub regime: Option<VolatilityRegimeV1>,
    pub raw: Option<PathQuantileCoverageMetricsV1>,
    pub calibrated: Option<PathQuantileCoverageMetricsV1>,
    pub phase_baseline: Option<PathQuantileCoverageMetricsV1>,
    pub v1: Option<PathQuantileCoverageMetricsV1>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct V2CoverageTrainingReportV1 {
    pub schema_version: String,
    pub comparisons: Vec<V2CoverageComparisonV1>,
    pub blockers: Vec<String>,
    pub historically_eligible_for_future_oos: bool,
    pub actionable: bool,
}

#[derive(Debug)]
struct HoldoutPrediction {
    window_start_ms: i64,
    phase: PathRiskV2Phase,
    side: PathSideV1,
    regime: VolatilityRegimeV1,
    actual: f64,
    raw: [f64; 3],
    calibrated: [f64; 3],
    baseline: [f64; 3],
    v1: Option<[f64; 3]>,
}

pub(super) fn train_coverage_calibration_and_report(
    dataset: &PathRiskV2Dataset,
    phase_models: &[V2PhaseVolatilityModel],
    split: &PathRiskV2WindowSplit,
    v1: Option<&crate::ten_minute_path_risk::PathRiskTrainingOutput>,
    config: &V2VolatilityTrainingConfig,
) -> anyhow::Result<(PathRiskV2CoverageCalibrationV1, V2CoverageTrainingReportV1)> {
    ensure!(
        config.coverage_bootstrap_iterations > 0,
        "coverage bootstrap iterations must be positive"
    );
    ensure!(
        config.calibration_shrinkage_prior_rows > 0,
        "calibration shrinkage prior must be positive"
    );
    let mut boundaries = Vec::new();
    for model in phase_models {
        boundaries.push(fit_phase_regime_boundaries(
            &dataset.rows,
            model.phase,
            &model.scale_model,
            &split.training_windows,
        )?);
    }

    let mut selection_observations = Vec::new();
    for model in phase_models {
        let phase_boundaries = phase_boundaries(&boundaries, model.phase)?;
        for row in rows_for(dataset, model.phase, &split.selection_windows) {
            let (upper, lower) = super::volatility_head::predict_phase_quantiles(model, row)?;
            let scale = predict_remaining_volatility_bps(&model.scale_model, row)?;
            let regime = classify_phase_regime(phase_boundaries, model.phase, scale)?;
            selection_observations.extend([
                PathCalibrationObservationV1 {
                    phase: model.phase,
                    side: PathSideV1::Upper,
                    regime,
                    actual_bps: row.max_up_bps,
                    raw_quantiles_bps: upper,
                },
                PathCalibrationObservationV1 {
                    phase: model.phase,
                    side: PathSideV1::Lower,
                    regime,
                    actual_bps: row.max_down_bps,
                    raw_quantiles_bps: lower,
                },
            ]);
        }
    }
    let calibration = fit_path_risk_v2_coverage_calibration(
        &selection_observations,
        boundaries,
        config.calibration_shrinkage_prior_rows,
    )?;

    let holdout = build_holdout_predictions(dataset, phase_models, split, &calibration, v1)?;
    let comparisons = build_comparisons(&holdout, config)?;
    let blockers = coverage_gate_blockers(&comparisons);
    let report = V2CoverageTrainingReportV1 {
        schema_version: "ten_minute_path_risk_v2_coverage_training_report.v1".to_string(),
        historically_eligible_for_future_oos: blockers.is_empty(),
        blockers,
        comparisons,
        actionable: false,
    };
    Ok((calibration, report))
}

fn build_holdout_predictions(
    dataset: &PathRiskV2Dataset,
    phase_models: &[V2PhaseVolatilityModel],
    split: &PathRiskV2WindowSplit,
    calibration: &PathRiskV2CoverageCalibrationV1,
    v1: Option<&crate::ten_minute_path_risk::PathRiskTrainingOutput>,
) -> anyhow::Result<Vec<HoldoutPrediction>> {
    let mut predictions = Vec::new();
    for model in phase_models {
        let training = rows_for(dataset, model.phase, &split.training_windows);
        let baselines =
            [PathSideV1::Upper, PathSideV1::Lower].map(|side| phase_baseline(&training, side));
        let boundaries = phase_boundaries(&calibration.regime_boundaries, model.phase)?;
        for row in rows_for(dataset, model.phase, &split.holdout_windows) {
            let (upper, lower) = super::volatility_head::predict_phase_quantiles(model, row)?;
            let scale = predict_remaining_volatility_bps(&model.scale_model, row)?;
            let regime = classify_phase_regime(boundaries, model.phase, scale)?;
            let v1_prediction = v1
                .map(|artifact| predict_v1_row(artifact, model.phase, row))
                .transpose()?;
            for (index, (side, actual, raw)) in [
                (PathSideV1::Upper, row.max_up_bps, upper),
                (PathSideV1::Lower, row.max_down_bps, lower),
            ]
            .into_iter()
            .enumerate()
            {
                predictions.push(HoldoutPrediction {
                    window_start_ms: row.window_start_ms,
                    phase: model.phase,
                    side,
                    regime,
                    actual,
                    raw,
                    calibrated: calibrate_path_quantiles(
                        calibration,
                        model.phase,
                        side,
                        regime,
                        raw,
                    )?,
                    baseline: baselines[index],
                    v1: v1_prediction.map(|prediction| {
                        if side == PathSideV1::Upper {
                            prediction.0
                        } else {
                            prediction.1
                        }
                    }),
                });
            }
        }
    }
    Ok(predictions)
}

fn build_comparisons(
    predictions: &[HoldoutPrediction],
    config: &V2VolatilityTrainingConfig,
) -> anyhow::Result<Vec<V2CoverageComparisonV1>> {
    let mut comparisons = Vec::new();
    let mut seed_offset = 0u64;
    for phase in [PathRiskV2Phase::M2, PathRiskV2Phase::M3] {
        for side in [PathSideV1::Upper, PathSideV1::Lower] {
            for (quantile_index, quantile) in QUANTILES.into_iter().enumerate() {
                for regime in [
                    None,
                    Some(VolatilityRegimeV1::Low),
                    Some(VolatilityRegimeV1::Medium),
                    Some(VolatilityRegimeV1::High),
                ] {
                    let selected = predictions
                        .iter()
                        .filter(|prediction| {
                            prediction.phase == phase
                                && prediction.side == side
                                && regime.is_none_or(|value| prediction.regime == value)
                        })
                        .collect::<Vec<_>>();
                    let seed = config.coverage_bootstrap_seed ^ seed_offset;
                    seed_offset = seed_offset.wrapping_add(0x9e37_79b9);
                    comparisons.push(V2CoverageComparisonV1 {
                        phase,
                        side,
                        quantile,
                        regime,
                        raw: audit_predictions(
                            &selected,
                            quantile,
                            config.coverage_bootstrap_iterations,
                            seed,
                            |prediction| Some(prediction.raw[quantile_index]),
                        )?,
                        calibrated: audit_predictions(
                            &selected,
                            quantile,
                            config.coverage_bootstrap_iterations,
                            seed ^ 0x11,
                            |prediction| Some(prediction.calibrated[quantile_index]),
                        )?,
                        phase_baseline: audit_predictions(
                            &selected,
                            quantile,
                            config.coverage_bootstrap_iterations,
                            seed ^ 0x22,
                            |prediction| Some(prediction.baseline[quantile_index]),
                        )?,
                        v1: audit_predictions(
                            &selected,
                            quantile,
                            config.coverage_bootstrap_iterations,
                            seed ^ 0x33,
                            |prediction| prediction.v1.map(|values| values[quantile_index]),
                        )?,
                    });
                }
            }
        }
    }
    Ok(comparisons)
}

fn audit_predictions(
    predictions: &[&HoldoutPrediction],
    quantile: f64,
    iterations: usize,
    seed: u64,
    predicted: impl Fn(&HoldoutPrediction) -> Option<f64>,
) -> anyhow::Result<Option<PathQuantileCoverageMetricsV1>> {
    let observations = predictions
        .iter()
        .filter_map(|prediction| {
            predicted(prediction).map(|value| PathQuantileObservationV1 {
                window_start_ms: prediction.window_start_ms,
                actual: prediction.actual,
                prediction: value,
            })
        })
        .collect::<Vec<_>>();
    if observations.is_empty() {
        return Ok(None);
    }
    Ok(Some(audit_path_quantile_coverage(
        &observations,
        quantile,
        iterations,
        seed,
    )?))
}

fn coverage_gate_blockers(comparisons: &[V2CoverageComparisonV1]) -> Vec<String> {
    let mut blockers = Vec::new();
    let aggregates = comparisons
        .iter()
        .filter(|comparison| comparison.regime.is_none())
        .collect::<Vec<_>>();
    for comparison in aggregates
        .iter()
        .filter(|comparison| comparison.quantile == 0.8 || comparison.quantile == 0.95)
    {
        let calibrated = comparison
            .calibrated
            .as_ref()
            .expect("aggregate calibrated metrics");
        let label = format!(
            "{:?}_{:?}_p{}",
            comparison.phase,
            comparison.side,
            (comparison.quantile * 100.0) as usize
        );
        if calibrated.coverage_error.abs() > 0.05 {
            blockers.push(format!("{label}_coverage_error_above_5pct"));
        }
        if calibrated.coverage_interval.lower > comparison.quantile
            || calibrated.coverage_interval.upper < comparison.quantile
        {
            blockers.push(format!("{label}_nominal_outside_bootstrap_interval"));
        }
    }
    let mean = |selector: fn(&V2CoverageComparisonV1) -> Option<&PathQuantileCoverageMetricsV1>| {
        aggregates
            .iter()
            .filter_map(|comparison| selector(comparison))
            .map(|metrics| metrics.pinball_loss)
            .sum::<f64>()
            / aggregates.len() as f64
    };
    let raw_pinball = mean(|comparison| comparison.raw.as_ref());
    let calibrated_pinball = mean(|comparison| comparison.calibrated.as_ref());
    let baseline_pinball = mean(|comparison| comparison.phase_baseline.as_ref());
    if calibrated_pinball > raw_pinball * 1.01 {
        blockers.push("calibrated_pinball_worse_than_raw_by_more_than_1pct".to_string());
    }
    if calibrated_pinball >= baseline_pinball {
        blockers.push("calibrated_pinball_not_better_than_phase_baseline".to_string());
    }
    for comparison in comparisons.iter().filter(|comparison| {
        comparison.regime == Some(VolatilityRegimeV1::High) && comparison.quantile == 0.95
    }) {
        if let (Some(raw), Some(calibrated)) = (&comparison.raw, &comparison.calibrated)
            && calibrated.mean_exceedance_shortfall > raw.mean_exceedance_shortfall
        {
            blockers.push(format!(
                "{:?}_{:?}_high_vol_p95_tail_shortfall_worse",
                comparison.phase, comparison.side
            ));
        }
    }
    blockers
}

fn phase_baseline(training: &[&PathRiskV2Row], side: PathSideV1) -> [f64; 3] {
    let actual = training
        .iter()
        .map(|row| {
            if side == PathSideV1::Upper {
                row.max_up_bps
            } else {
                row.max_down_bps
            }
        })
        .collect::<Vec<_>>();
    QUANTILES.map(|quantile| super::quantile::empirical_quantile(&actual, quantile))
}

fn predict_v1_row(
    artifact: &crate::ten_minute_path_risk::PathRiskTrainingOutput,
    phase: PathRiskV2Phase,
    row: &PathRiskV2Row,
) -> anyhow::Result<([f64; 3], [f64; 3])> {
    use crate::ten_minute_path_risk::{predict_path_distribution, PathRiskPhase};
    let old_phase = if phase == PathRiskV2Phase::M2 {
        PathRiskPhase::Seconds120
    } else {
        PathRiskPhase::Seconds180
    };
    let values = vec![
        Some(row.price_change_bps[&10]),
        Some(row.price_change_bps[&30]),
        Some(row.price_change_bps[&60]),
        Some(row.price_change_bps[&180]),
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
    ];
    let prediction = predict_path_distribution(&artifact.model, old_phase, &values)?;
    Ok((
        [
            prediction.upper_excursion.p50,
            prediction.upper_excursion.p80,
            prediction.upper_excursion.p95,
        ],
        [
            prediction.lower_excursion.p50,
            prediction.lower_excursion.p80,
            prediction.lower_excursion.p95,
        ],
    ))
}

fn phase_boundaries(
    boundaries: &[PhaseVolatilityRegimeBoundariesV1],
    phase: PathRiskV2Phase,
) -> anyhow::Result<&PhaseVolatilityRegimeBoundariesV1> {
    boundaries
        .iter()
        .find(|boundaries| boundaries.phase == phase)
        .context("phase volatility regime boundaries are missing")
}

fn rows_for<'a>(
    dataset: &'a PathRiskV2Dataset,
    phase: PathRiskV2Phase,
    windows: &std::collections::BTreeSet<i64>,
) -> Vec<&'a PathRiskV2Row> {
    dataset
        .rows
        .iter()
        .filter(|row| row.phase == phase && windows.contains(&row.window_start_ms))
        .collect()
}
