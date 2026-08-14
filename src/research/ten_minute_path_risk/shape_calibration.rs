use std::collections::BTreeSet;

use anyhow::ensure;
use serde::{Deserialize, Serialize};

use super::{
    FrozenPathRiskModel, PATH_RISK_MODEL_SCHEMA_VERSION, PathDistributionPrediction,
    PathRiskDataset, PathRiskDatasetRow, PathRiskFeatureRecipe, PathRiskModelState, PathRiskPhase,
    PathRiskPhaseModel, PathRiskStructuralFold, PathRiskTrainingConfig, PathRiskVariantKind,
    PredictedPathQuantiles, pinball_loss, plan_path_risk_structural_folds,
    predict_path_distribution,
    structural_sweep::{rows_for_phase_and_windows, transform_dataset_rows},
    training::{evaluate_path_risk_phase_for_research, fit_path_risk_phase_for_research},
};

pub const PATH_SHAPE_CALIBRATION_SCHEMA_VERSION: &str = "ten-minute-path-shape-calibration.v1";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PathShapeCalibrationSlice {
    pub base_training_windows: BTreeSet<String>,
    pub calibration_embargo_windows: BTreeSet<String>,
    pub calibration_windows: BTreeSet<String>,
    pub outer_validation_windows: BTreeSet<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExcursionQuantileOffsets {
    pub upper: [f64; 3],
    pub lower: [f64; 3],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathShapePhaseCalibration {
    pub phase: PathRiskPhase,
    pub offsets: ExcursionQuantileOffsets,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathShapeCalibrationConfig {
    pub min_training_windows: usize,
    pub requested_folds: usize,
    pub outer_embargo_windows: usize,
    pub calibration_fraction: f64,
    pub min_calibration_windows: usize,
    pub calibration_embargo_windows: usize,
    pub l2: f64,
    pub optimization_iterations: usize,
    pub learning_rate: f64,
}

impl Default for PathShapeCalibrationConfig {
    fn default() -> Self {
        Self {
            min_training_windows: 220,
            requested_folds: 3,
            outer_embargo_windows: 1,
            calibration_fraction: 0.20,
            min_calibration_windows: 40,
            calibration_embargo_windows: 1,
            l2: 0.1,
            optimization_iterations: 1_200,
            learning_rate: 0.08,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathShapeCalibrationPhaseReport {
    pub phase: PathRiskPhase,
    pub base_training_rows: usize,
    pub calibration_rows: usize,
    pub holdout_rows: usize,
    pub evaluation_windows: BTreeSet<String>,
    pub calibration: PathShapePhaseCalibration,
    pub raw_pinball_loss: f64,
    pub calibrated_pinball_loss: f64,
    pub baseline_pinball_loss: f64,
    pub raw_p50_coverage: f64,
    pub raw_p80_coverage: f64,
    pub raw_p95_coverage: f64,
    pub raw_coverage_error: f64,
    pub calibrated_p50_coverage: f64,
    pub calibrated_p80_coverage: f64,
    pub calibrated_p95_coverage: f64,
    pub calibrated_coverage_error: f64,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathShapeCalibrationFoldReport {
    pub fold: PathRiskStructuralFold,
    pub slice: PathShapeCalibrationSlice,
    pub phase_reports: Vec<PathShapeCalibrationPhaseReport>,
    pub raw_aggregate_pinball_loss: f64,
    pub calibrated_aggregate_pinball_loss: f64,
    pub aggregate_baseline_pinball_loss: f64,
    pub calibrated_improvement_ratio: f64,
    pub improves_over_baseline: bool,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ExcursionCalibrationSample {
    pub actual_upper_bps: f64,
    pub actual_lower_bps: f64,
    pub predicted_upper_bps: [f64; 3],
    pub predicted_lower_bps: [f64; 3],
}

pub fn plan_path_shape_calibration_slice(
    outer: &PathRiskStructuralFold,
    calibration_fraction: f64,
    min_calibration_windows: usize,
    calibration_embargo_windows: usize,
) -> anyhow::Result<PathShapeCalibrationSlice> {
    ensure!(
        calibration_fraction.is_finite()
            && calibration_fraction > 0.0
            && calibration_fraction < 1.0,
        "Path-Shape calibration fraction must be inside (0, 1)"
    );
    ensure!(
        min_calibration_windows > 0,
        "Path-Shape minimum calibration windows must be positive"
    );
    let ordered = outer.training_windows.iter().cloned().collect::<Vec<_>>();
    let calibration_windows = ((ordered.len() as f64 * calibration_fraction).ceil() as usize)
        .max(min_calibration_windows);
    let reserved = calibration_windows
        .checked_add(calibration_embargo_windows)
        .ok_or_else(|| anyhow::anyhow!("Path-Shape calibration slice overflow"))?;
    ensure!(
        ordered.len() > reserved,
        "Path-Shape outer training fold is too small for calibration"
    );
    let base_end = ordered.len() - reserved;
    let embargo_end = base_end + calibration_embargo_windows;
    Ok(PathShapeCalibrationSlice {
        base_training_windows: ordered[..base_end].iter().cloned().collect(),
        calibration_embargo_windows: ordered[base_end..embargo_end].iter().cloned().collect(),
        calibration_windows: ordered[embargo_end..].iter().cloned().collect(),
        outer_validation_windows: outer.validation_windows.clone(),
    })
}

pub fn fit_excursion_calibration_offsets(
    samples: &[ExcursionCalibrationSample],
) -> anyhow::Result<ExcursionQuantileOffsets> {
    ensure!(
        !samples.is_empty(),
        "Path-Shape calibration samples are empty"
    );
    ensure!(
        samples.iter().all(|sample| {
            sample.actual_upper_bps.is_finite()
                && sample.actual_lower_bps.is_finite()
                && sample
                    .predicted_upper_bps
                    .iter()
                    .all(|value| value.is_finite())
                && sample
                    .predicted_lower_bps
                    .iter()
                    .all(|value| value.is_finite())
        }),
        "Path-Shape calibration samples contain non-finite values"
    );
    let quantiles = [0.50, 0.80, 0.95];
    let mut upper = [0.0; 3];
    let mut lower = [0.0; 3];
    for index in 0..3 {
        upper[index] = empirical_quantile(
            &samples
                .iter()
                .map(|sample| sample.actual_upper_bps - sample.predicted_upper_bps[index])
                .collect::<Vec<_>>(),
            quantiles[index],
        );
        lower[index] = empirical_quantile(
            &samples
                .iter()
                .map(|sample| sample.actual_lower_bps - sample.predicted_lower_bps[index])
                .collect::<Vec<_>>(),
            quantiles[index],
        );
    }
    Ok(ExcursionQuantileOffsets { upper, lower })
}

pub fn apply_excursion_calibration(
    prediction: &PathDistributionPrediction,
    offsets: &ExcursionQuantileOffsets,
) -> anyhow::Result<PathDistributionPrediction> {
    ensure!(
        offsets.upper.iter().all(|value| value.is_finite())
            && offsets.lower.iter().all(|value| value.is_finite()),
        "Path-Shape calibration offsets contain non-finite values"
    );
    let mut calibrated = prediction.clone();
    calibrated.upper_excursion = calibrated_quantiles(&prediction.upper_excursion, offsets.upper);
    calibrated.lower_excursion = calibrated_quantiles(&prediction.lower_excursion, offsets.lower);
    Ok(calibrated)
}

pub fn evaluate_path_shape_calibration_folds(
    dataset: &PathRiskDataset,
    config: &PathShapeCalibrationConfig,
) -> anyhow::Result<Vec<PathShapeCalibrationFoldReport>> {
    validate_calibration_config(config)?;
    ensure!(
        !dataset.manifest.actionable && dataset.rows.iter().all(|row| !row.actionable),
        "Path-Shape calibration data must be non-actionable"
    );
    let recipe = PathRiskFeatureRecipe::for_kind(PathRiskVariantKind::Shape);
    let transformed_rows = transform_dataset_rows(&dataset.rows, &recipe)?;
    let folds = plan_path_risk_structural_folds(
        &transformed_rows,
        config.min_training_windows,
        config.requested_folds,
        config.outer_embargo_windows,
    )?;
    let training_config = PathRiskTrainingConfig {
        min_windows_per_phase: config.min_training_windows,
        embargo_windows: config.outer_embargo_windows,
        l2_grid: vec![config.l2],
        optimization_iterations: config.optimization_iterations,
        learning_rate: config.learning_rate,
    };
    folds
        .into_iter()
        .map(|fold| {
            let slice = plan_path_shape_calibration_slice(
                &fold,
                config.calibration_fraction,
                config.min_calibration_windows,
                config.calibration_embargo_windows,
            )?;
            let phase_reports = PathRiskPhase::ALL
                .into_iter()
                .map(|phase| {
                    evaluate_calibrated_phase(
                        &transformed_rows,
                        phase,
                        &slice,
                        config,
                        &training_config,
                    )
                })
                .collect::<anyhow::Result<Vec<_>>>()?;
            Ok(calibration_fold_report(fold, slice, phase_reports))
        })
        .collect()
}

fn validate_calibration_config(config: &PathShapeCalibrationConfig) -> anyhow::Result<()> {
    ensure!(
        config.min_training_windows > 0
            && config.requested_folds >= 2
            && config.calibration_fraction.is_finite()
            && config.calibration_fraction > 0.0
            && config.calibration_fraction < 1.0
            && config.min_calibration_windows > 0
            && config.l2.is_finite()
            && config.l2 > 0.0
            && config.optimization_iterations > 0
            && config.learning_rate.is_finite()
            && config.learning_rate > 0.0,
        "Path-Shape calibration config is invalid"
    );
    Ok(())
}

fn evaluate_calibrated_phase(
    rows: &[PathRiskDatasetRow],
    phase: PathRiskPhase,
    slice: &PathShapeCalibrationSlice,
    config: &PathShapeCalibrationConfig,
    training_config: &PathRiskTrainingConfig,
) -> anyhow::Result<PathShapeCalibrationPhaseReport> {
    let base_training = rows_for_phase_and_windows(rows, phase, &slice.base_training_windows);
    let calibration_rows = rows_for_phase_and_windows(rows, phase, &slice.calibration_windows);
    let holdout = rows_for_phase_and_windows(rows, phase, &slice.outer_validation_windows);
    ensure!(
        !base_training.is_empty() && !calibration_rows.is_empty() && !holdout.is_empty(),
        "Path-Shape calibration phase contains an empty role"
    );
    let phase_model =
        fit_path_risk_phase_for_research(&base_training, phase, config.l2, training_config)?;
    let frozen = temporary_calibration_model(phase_model.clone());
    let calibration_predictions = predict_rows(&frozen, phase, &calibration_rows)?;
    let samples = calibration_rows
        .iter()
        .zip(&calibration_predictions)
        .map(|(row, prediction)| ExcursionCalibrationSample {
            actual_upper_bps: row.max_up_bps,
            actual_lower_bps: row.max_down_bps,
            predicted_upper_bps: quantile_array(&prediction.upper_excursion),
            predicted_lower_bps: quantile_array(&prediction.lower_excursion),
        })
        .collect::<Vec<_>>();
    let offsets = fit_excursion_calibration_offsets(&samples)?;
    let raw_predictions = predict_rows(&frozen, phase, &holdout)?;
    let calibrated_predictions = raw_predictions
        .iter()
        .map(|prediction| apply_excursion_calibration(prediction, &offsets))
        .collect::<anyhow::Result<Vec<_>>>()?;
    let raw_metrics =
        evaluate_path_risk_phase_for_research(&phase_model, &base_training, &holdout)?;
    let calibrated_pinball_loss = prediction_pinball_loss(&holdout, &calibrated_predictions)?;
    let calibrated_coverage = coverage_values(&holdout, &calibrated_predictions);
    let raw_coverage = [
        raw_metrics.p50_coverage,
        raw_metrics.p80_coverage,
        raw_metrics.p95_coverage,
    ];
    Ok(PathShapeCalibrationPhaseReport {
        phase,
        base_training_rows: base_training.len(),
        calibration_rows: calibration_rows.len(),
        holdout_rows: holdout.len(),
        evaluation_windows: slice.outer_validation_windows.clone(),
        calibration: PathShapePhaseCalibration { phase, offsets },
        raw_pinball_loss: raw_metrics.holdout_pinball_loss,
        calibrated_pinball_loss,
        baseline_pinball_loss: raw_metrics.baseline_pinball_loss,
        raw_p50_coverage: raw_coverage[0],
        raw_p80_coverage: raw_coverage[1],
        raw_p95_coverage: raw_coverage[2],
        raw_coverage_error: coverage_error(raw_coverage),
        calibrated_p50_coverage: calibrated_coverage[0],
        calibrated_p80_coverage: calibrated_coverage[1],
        calibrated_p95_coverage: calibrated_coverage[2],
        calibrated_coverage_error: coverage_error(calibrated_coverage),
        actionable: false,
    })
}

fn predict_rows(
    model: &FrozenPathRiskModel,
    phase: PathRiskPhase,
    rows: &[&PathRiskDatasetRow],
) -> anyhow::Result<Vec<PathDistributionPrediction>> {
    rows.iter()
        .map(|row| predict_path_distribution(model, phase, &row.feature_values))
        .collect()
}

fn prediction_pinball_loss(
    rows: &[&PathRiskDatasetRow],
    predictions: &[PathDistributionPrediction],
) -> anyhow::Result<f64> {
    ensure!(
        !rows.is_empty() && rows.len() == predictions.len(),
        "Path-Shape calibrated evaluation rows are malformed"
    );
    let actual_upper = rows.iter().map(|row| row.max_up_bps).collect::<Vec<_>>();
    let actual_lower = rows.iter().map(|row| row.max_down_bps).collect::<Vec<_>>();
    let mut losses = Vec::with_capacity(6);
    for (index, quantile) in [0.50, 0.80, 0.95].into_iter().enumerate() {
        let predicted_upper = predictions
            .iter()
            .map(|prediction| quantile_array(&prediction.upper_excursion)[index])
            .collect::<Vec<_>>();
        let predicted_lower = predictions
            .iter()
            .map(|prediction| quantile_array(&prediction.lower_excursion)[index])
            .collect::<Vec<_>>();
        losses.push(pinball_loss(&actual_upper, &predicted_upper, quantile)?);
        losses.push(pinball_loss(&actual_lower, &predicted_lower, quantile)?);
    }
    Ok(losses.iter().sum::<f64>() / losses.len() as f64)
}

fn coverage_values(
    rows: &[&PathRiskDatasetRow],
    predictions: &[PathDistributionPrediction],
) -> [f64; 3] {
    let mut coverages = [0.0; 3];
    for index in 0..3 {
        let hits = rows
            .iter()
            .zip(predictions)
            .map(|(row, prediction)| {
                usize::from(row.max_up_bps <= quantile_array(&prediction.upper_excursion)[index])
                    + usize::from(
                        row.max_down_bps <= quantile_array(&prediction.lower_excursion)[index],
                    )
            })
            .sum::<usize>();
        coverages[index] = hits as f64 / (rows.len() * 2) as f64;
    }
    coverages
}

fn coverage_error(coverages: [f64; 3]) -> f64 {
    coverages
        .into_iter()
        .zip([0.50, 0.80, 0.95])
        .map(|(coverage, nominal)| (coverage - nominal).abs())
        .sum::<f64>()
        / 3.0
}

fn calibration_fold_report(
    fold: PathRiskStructuralFold,
    slice: PathShapeCalibrationSlice,
    phase_reports: Vec<PathShapeCalibrationPhaseReport>,
) -> PathShapeCalibrationFoldReport {
    let count = phase_reports.len() as f64;
    let raw_aggregate_pinball_loss = phase_reports
        .iter()
        .map(|phase| phase.raw_pinball_loss)
        .sum::<f64>()
        / count;
    let calibrated_aggregate_pinball_loss = phase_reports
        .iter()
        .map(|phase| phase.calibrated_pinball_loss)
        .sum::<f64>()
        / count;
    let aggregate_baseline_pinball_loss = phase_reports
        .iter()
        .map(|phase| phase.baseline_pinball_loss)
        .sum::<f64>()
        / count;
    PathShapeCalibrationFoldReport {
        fold,
        slice,
        phase_reports,
        raw_aggregate_pinball_loss,
        calibrated_aggregate_pinball_loss,
        aggregate_baseline_pinball_loss,
        calibrated_improvement_ratio: relative_improvement(
            calibrated_aggregate_pinball_loss,
            aggregate_baseline_pinball_loss,
        ),
        improves_over_baseline: calibrated_aggregate_pinball_loss < aggregate_baseline_pinball_loss,
        actionable: false,
    }
}

fn quantile_array(quantiles: &PredictedPathQuantiles) -> [f64; 3] {
    [quantiles.p50, quantiles.p80, quantiles.p95]
}

fn relative_improvement(loss: f64, baseline: f64) -> f64 {
    if baseline > 0.0 {
        (baseline - loss) / baseline
    } else {
        0.0
    }
}

fn temporary_calibration_model(phase_model: PathRiskPhaseModel) -> FrozenPathRiskModel {
    FrozenPathRiskModel {
        schema_version: PATH_RISK_MODEL_SCHEMA_VERSION.to_string(),
        model_version: "path-shape-calibration-evaluation".to_string(),
        training_cutoff_ms: 1,
        source_identity_sha256: "sha256:path-shape-calibration-evaluation".to_string(),
        phase_models: vec![phase_model],
        state: PathRiskModelState::ResearchRejected,
        blockers: Vec::new(),
        actionable: false,
    }
}

fn calibrated_quantiles(
    prediction: &PredictedPathQuantiles,
    offsets: [f64; 3],
) -> PredictedPathQuantiles {
    let p50 = (prediction.p50 + offsets[0]).max(0.0);
    let p80 = (prediction.p80 + offsets[1]).max(p50);
    let p95 = (prediction.p95 + offsets[2]).max(p80);
    PredictedPathQuantiles { p50, p80, p95 }
}

fn empirical_quantile(values: &[f64], quantile: f64) -> f64 {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    if sorted.len() == 1 {
        return sorted[0];
    }
    let position = (sorted.len() - 1) as f64 * quantile;
    let lower = position.floor() as usize;
    let upper = position.ceil() as usize;
    if lower == upper {
        sorted[lower]
    } else {
        sorted[lower] * (upper as f64 - position) + sorted[upper] * (position - lower as f64)
    }
}
