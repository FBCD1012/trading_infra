use std::collections::BTreeSet;

use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};

use super::{
    LinearQuantileModelV2, PathRiskV2Dataset, PathRiskV2Phase, PathRiskV2Row, QuantileBoostConfig,
    QuantileBoostModel, RemainingVolatilityScaleModel, VolatilityScaleKind,
    chronological_v2_window_split, fit_linear_quantile, fit_quantile_boosted_stumps,
    fit_remaining_volatility_scale, pinball_loss_v2, predict_remaining_volatility_bps,
    project_non_crossing_quantiles,
};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct V2VolatilityTrainingConfig {
    pub training_fraction: f64,
    pub selection_fraction: f64,
    pub embargo_windows: usize,
    pub scale_iterations: usize,
    pub quantile_iterations: usize,
    pub minimum_leaf_rows: usize,
    pub coverage_bootstrap_iterations: usize,
    pub coverage_bootstrap_seed: u64,
    pub calibration_shrinkage_prior_rows: usize,
}

impl Default for V2VolatilityTrainingConfig {
    fn default() -> Self {
        Self {
            training_fraction: 0.60,
            selection_fraction: 0.20,
            embargo_windows: 6,
            scale_iterations: 1_200,
            quantile_iterations: 60,
            minimum_leaf_rows: 32,
            coverage_bootstrap_iterations: 2_000,
            coverage_bootstrap_seed: 0x7061_7468_7632,
            calibration_shrinkage_prior_rows: 200,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "algorithm", rename_all = "snake_case")]
pub enum FittedQuantileModelV2 {
    Linear(LinearQuantileModelV2),
    Boosted(QuantileBoostModel),
}

impl FittedQuantileModelV2 {
    fn predict(&self, features: &[f64]) -> anyhow::Result<f64> {
        match self {
            Self::Linear(model) => model.predict(features),
            Self::Boosted(model) => model.predict(features),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct V2PathQuantileModels {
    pub p50: FittedQuantileModelV2,
    pub p80: FittedQuantileModelV2,
    pub p95: FittedQuantileModelV2,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct V2PhaseVolatilityModel {
    pub phase: PathRiskV2Phase,
    pub selected_algorithm: String,
    pub scale_model: RemainingVolatilityScaleModel,
    pub upper: V2PathQuantileModels,
    pub lower: V2PathQuantileModels,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct V2VolatilityPhaseReport {
    pub phase: PathRiskV2Phase,
    pub training_windows: usize,
    pub selection_windows: usize,
    pub holdout_windows: usize,
    pub selected_scale: VolatilityScaleKind,
    pub linear_selection_pinball: f64,
    pub boosted_selection_pinball: f64,
    pub selected_holdout_pinball: f64,
    pub phase_baseline_holdout_pinball: f64,
    pub v1_holdout_pinball: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct V2VolatilityTrainingReport {
    pub schema_version: String,
    pub source_sha256: String,
    pub phase_reports: Vec<V2VolatilityPhaseReport>,
    pub blockers: Vec<String>,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct V2VolatilityHeadOutput {
    pub schema_version: String,
    pub phase_models: Vec<V2PhaseVolatilityModel>,
    pub report: V2VolatilityTrainingReport,
    pub coverage_calibration: super::PathRiskV2CoverageCalibrationV1,
    pub coverage_report: super::V2CoverageTrainingReportV1,
    pub actionable: bool,
}

pub fn train_v2_volatility_head(
    dataset: &PathRiskV2Dataset,
    v1: Option<&crate::ten_minute_path_risk::PathRiskTrainingOutput>,
    config: &V2VolatilityTrainingConfig,
) -> anyhow::Result<V2VolatilityHeadOutput> {
    ensure!(
        !dataset.actionable,
        "V2 historical dataset must be non-actionable"
    );
    ensure!(
        (0.0..1.0).contains(&config.training_fraction),
        "invalid training fraction"
    );
    ensure!(
        (0.0..1.0).contains(&config.selection_fraction),
        "invalid selection fraction"
    );
    ensure!(
        config.training_fraction + config.selection_fraction < 1.0,
        "training and selection consume the holdout"
    );
    let training_count =
        (dataset.independent_windows as f64 * config.training_fraction).floor() as usize;
    let selection_count =
        (dataset.independent_windows as f64 * config.selection_fraction).floor() as usize;
    let split = chronological_v2_window_split(
        &dataset.rows,
        training_count,
        selection_count,
        config.embargo_windows,
    )?;
    let mut phase_models = Vec::new();
    let mut phase_reports = Vec::new();
    let mut blockers = vec!["historical_reconstructed_not_future_oos".to_string()];
    for phase in [PathRiskV2Phase::M2, PathRiskV2Phase::M3] {
        let scale_candidates = [VolatilityScaleKind::Har, VolatilityScaleKind::Shar]
            .into_iter()
            .map(|kind| {
                let model = fit_remaining_volatility_scale(
                    &dataset.rows,
                    phase,
                    kind,
                    &split.training_windows,
                    0.1,
                    config.scale_iterations,
                )?;
                let loss = scale_log_mse(&model, &dataset.rows, phase, &split.selection_windows)?;
                Ok::<_, anyhow::Error>((loss, model))
            })
            .collect::<anyhow::Result<Vec<_>>>()?;
        let (_, scale_model) = scale_candidates
            .into_iter()
            .min_by(|left, right| left.0.total_cmp(&right.0))
            .expect("two scale candidates");
        let training_rows = rows_for(&dataset.rows, phase, &split.training_windows);
        let selection_rows = rows_for(&dataset.rows, phase, &split.selection_windows);
        let holdout_rows = rows_for(&dataset.rows, phase, &split.holdout_windows);
        let linear = fit_phase_models(&training_rows, &scale_model, "linear", config)?;
        let boosted = fit_phase_models(&training_rows, &scale_model, "boosted", config)?;
        let linear_selection = evaluate_models(&linear, &scale_model, &selection_rows)?;
        let boosted_selection = evaluate_models(&boosted, &scale_model, &selection_rows)?;
        let (selected_algorithm, selected) = if boosted_selection < linear_selection {
            ("boosted", boosted)
        } else {
            ("linear", linear)
        };
        let selected_holdout = evaluate_models(&selected, &scale_model, &holdout_rows)?;
        let baseline_holdout = phase_baseline_loss(&training_rows, &holdout_rows)?;
        let v1_holdout = v1
            .map(|artifact| evaluate_v1(artifact, phase, &holdout_rows))
            .transpose()?;
        if selected_holdout >= baseline_holdout {
            blockers.push(format!(
                "{phase:?}_volatility_head_not_better_than_phase_baseline"
            ));
        }
        if v1_holdout.is_some_and(|loss| selected_holdout >= loss) {
            blockers.push(format!("{phase:?}_volatility_head_not_better_than_v1"));
        }
        phase_reports.push(V2VolatilityPhaseReport {
            phase,
            training_windows: training_rows.len(),
            selection_windows: selection_rows.len(),
            holdout_windows: holdout_rows.len(),
            selected_scale: scale_model.kind,
            linear_selection_pinball: linear_selection,
            boosted_selection_pinball: boosted_selection,
            selected_holdout_pinball: selected_holdout,
            phase_baseline_holdout_pinball: baseline_holdout,
            v1_holdout_pinball: v1_holdout,
        });
        phase_models.push(V2PhaseVolatilityModel {
            phase,
            selected_algorithm: selected_algorithm.to_string(),
            scale_model,
            upper: selected.0,
            lower: selected.1,
            actionable: false,
        });
    }
    let (coverage_calibration, coverage_report) =
        super::coverage_training::train_coverage_calibration_and_report(
            dataset,
            &phase_models,
            &split,
            v1,
            config,
        )?;
    Ok(V2VolatilityHeadOutput {
        schema_version: "ten_minute_path_risk_v2_volatility_head.v1".to_string(),
        phase_models,
        report: V2VolatilityTrainingReport {
            schema_version: "ten_minute_path_risk_v2_volatility_training_report.v1".to_string(),
            source_sha256: dataset.source_sha256.clone(),
            phase_reports,
            blockers,
            actionable: false,
        },
        coverage_calibration,
        coverage_report,
        actionable: false,
    })
}

pub(super) fn predict_phase_quantiles(
    model: &V2PhaseVolatilityModel,
    row: &PathRiskV2Row,
) -> anyhow::Result<([f64; 3], [f64; 3])> {
    ensure!(model.phase == row.phase, "V2 phase prediction mismatch");
    let features = feature_vector(row)?;
    let scale = predict_remaining_volatility_bps(&model.scale_model, row)?;
    let predict_side = |models: &V2PathQuantileModels| -> anyhow::Result<[f64; 3]> {
        Ok(project_non_crossing_quantiles([
            models.p50.predict(&features)?.max(0.0) * scale,
            models.p80.predict(&features)?.max(0.0) * scale,
            models.p95.predict(&features)?.max(0.0) * scale,
        ]))
    };
    Ok((predict_side(&model.upper)?, predict_side(&model.lower)?))
}

fn fit_phase_models(
    rows: &[&PathRiskV2Row],
    scale: &RemainingVolatilityScaleModel,
    algorithm: &str,
    config: &V2VolatilityTrainingConfig,
) -> anyhow::Result<(V2PathQuantileModels, V2PathQuantileModels)> {
    let features = rows
        .iter()
        .map(|row| feature_vector(row))
        .collect::<anyhow::Result<Vec<_>>>()?;
    let scales = rows
        .iter()
        .map(|row| predict_remaining_volatility_bps(scale, row))
        .collect::<anyhow::Result<Vec<_>>>()?;
    let upper = rows
        .iter()
        .zip(&scales)
        .map(|(row, scale)| row.max_up_bps / scale)
        .collect::<Vec<_>>();
    let lower = rows
        .iter()
        .zip(&scales)
        .map(|(row, scale)| row.max_down_bps / scale)
        .collect::<Vec<_>>();
    let fit_side = |targets: &[f64]| -> anyhow::Result<V2PathQuantileModels> {
        let mut models = Vec::new();
        for quantile in [0.5, 0.8, 0.95] {
            let model = if algorithm == "linear" {
                FittedQuantileModelV2::Linear(fit_linear_quantile(
                    &features, targets, quantile, 0.1, 2_000,
                )?)
            } else {
                FittedQuantileModelV2::Boosted(fit_quantile_boosted_stumps(
                    &features,
                    targets,
                    &QuantileBoostConfig {
                        quantile,
                        iterations: config.quantile_iterations,
                        learning_rate: 0.1,
                        minimum_leaf_rows: config.minimum_leaf_rows,
                        l2_leaf_penalty: 0.1,
                    },
                )?)
            };
            models.push(model);
        }
        Ok(V2PathQuantileModels {
            p50: models.remove(0),
            p80: models.remove(0),
            p95: models.remove(0),
        })
    };
    Ok((fit_side(&upper)?, fit_side(&lower)?))
}

fn evaluate_models(
    models: &(V2PathQuantileModels, V2PathQuantileModels),
    scale: &RemainingVolatilityScaleModel,
    rows: &[&PathRiskV2Row],
) -> anyhow::Result<f64> {
    let mut total = 0.0;
    for (side, targets) in [
        (
            &models.0,
            rows.iter().map(|row| row.max_up_bps).collect::<Vec<_>>(),
        ),
        (
            &models.1,
            rows.iter().map(|row| row.max_down_bps).collect::<Vec<_>>(),
        ),
    ] {
        for (quantile, model) in [(0.5, &side.p50), (0.8, &side.p80), (0.95, &side.p95)] {
            let predictions = rows
                .iter()
                .map(|row| {
                    let features = feature_vector(row)?;
                    Ok(model.predict(&features)?.max(0.0)
                        * predict_remaining_volatility_bps(scale, row)?)
                })
                .collect::<anyhow::Result<Vec<_>>>()?;
            total += pinball_loss_v2(&targets, &predictions, quantile)?;
        }
    }
    Ok(total / 6.0)
}

fn phase_baseline_loss(
    training: &[&PathRiskV2Row],
    holdout: &[&PathRiskV2Row],
) -> anyhow::Result<f64> {
    let mut total = 0.0;
    let sides = [
        (
            training
                .iter()
                .map(|row| row.max_up_bps)
                .collect::<Vec<_>>(),
            holdout.iter().map(|row| row.max_up_bps).collect::<Vec<_>>(),
        ),
        (
            training
                .iter()
                .map(|row| row.max_down_bps)
                .collect::<Vec<_>>(),
            holdout
                .iter()
                .map(|row| row.max_down_bps)
                .collect::<Vec<_>>(),
        ),
    ];
    for (train, actual) in sides {
        for quantile in [0.5, 0.8, 0.95] {
            let constant = super::quantile::empirical_quantile(&train, quantile);
            total += pinball_loss_v2(&actual, &vec![constant; actual.len()], quantile)?;
        }
    }
    Ok(total / 6.0)
}

fn evaluate_v1(
    artifact: &crate::ten_minute_path_risk::PathRiskTrainingOutput,
    phase: PathRiskV2Phase,
    rows: &[&PathRiskV2Row],
) -> anyhow::Result<f64> {
    use crate::ten_minute_path_risk::{PathRiskPhase, predict_path_distribution};
    let old_phase = if phase == PathRiskV2Phase::M2 {
        PathRiskPhase::Seconds120
    } else {
        PathRiskPhase::Seconds180
    };
    let mut upper = [Vec::new(), Vec::new(), Vec::new()];
    let mut lower = [Vec::new(), Vec::new(), Vec::new()];
    for row in rows {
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
        for (index, value) in [
            prediction.upper_excursion.p50,
            prediction.upper_excursion.p80,
            prediction.upper_excursion.p95,
        ]
        .into_iter()
        .enumerate()
        {
            upper[index].push(value);
        }
        for (index, value) in [
            prediction.lower_excursion.p50,
            prediction.lower_excursion.p80,
            prediction.lower_excursion.p95,
        ]
        .into_iter()
        .enumerate()
        {
            lower[index].push(value);
        }
    }
    let actual_upper = rows.iter().map(|row| row.max_up_bps).collect::<Vec<_>>();
    let actual_lower = rows.iter().map(|row| row.max_down_bps).collect::<Vec<_>>();
    let mut total = 0.0;
    for (index, quantile) in [0.5, 0.8, 0.95].into_iter().enumerate() {
        total += pinball_loss_v2(&actual_upper, &upper[index], quantile)?;
        total += pinball_loss_v2(&actual_lower, &lower[index], quantile)?;
    }
    Ok(total / 6.0)
}

fn scale_log_mse(
    model: &RemainingVolatilityScaleModel,
    rows: &[PathRiskV2Row],
    phase: PathRiskV2Phase,
    windows: &BTreeSet<i64>,
) -> anyhow::Result<f64> {
    let selected = rows_for(rows, phase, windows);
    ensure!(!selected.is_empty(), "scale selection rows are empty");
    Ok(selected
        .iter()
        .map(|row| {
            let predicted = predict_remaining_volatility_bps(model, row)?;
            let actual = row
                .future_path_variation
                .realized_variance
                .max(1e-16)
                .sqrt()
                * 10_000.0;
            Ok((predicted.ln() - actual.ln()).powi(2))
        })
        .collect::<anyhow::Result<Vec<_>>>()?
        .into_iter()
        .sum::<f64>()
        / selected.len() as f64)
}

fn rows_for<'a>(
    rows: &'a [PathRiskV2Row],
    phase: PathRiskV2Phase,
    windows: &BTreeSet<i64>,
) -> Vec<&'a PathRiskV2Row> {
    rows.iter()
        .filter(|row| row.phase == phase && windows.contains(&row.window_start_ms))
        .collect()
}

fn feature_vector(row: &PathRiskV2Row) -> anyhow::Result<Vec<f64>> {
    let mut values = [10, 30, 60, 180]
        .into_iter()
        .map(|horizon| {
            row.price_change_bps
                .get(&horizon)
                .copied()
                .context("missing price horizon")
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    for horizon in [10, 30, 60, 180] {
        let variation = row
            .variation_by_horizon_secs
            .get(&horizon)
            .context("missing variation horizon")?;
        values.push(
            variation
                .as_ref()
                .map_or(0.0, |value| value.realized_variance.sqrt() * 10_000.0),
        );
        values.push(if variation.is_none() { 1.0 } else { 0.0 });
    }
    let long = row.variation_by_horizon_secs[&180]
        .as_ref()
        .context("missing 180s variation")?;
    values.extend([
        long.positive_semivariance.sqrt() * 10_000.0,
        long.negative_semivariance.sqrt() * 10_000.0,
        long.jump_ratio,
        long.realized_quarticity.sqrt().sqrt() * 10_000.0,
        row.volatility_of_volatility * 10_000.0,
        row.trade_arrival_intensity_180s,
        row.aggressive_trade_imbalance_180s,
        row.high_low_range_180s_bps,
        row.remaining_volatility_bps,
    ]);
    ensure!(
        values.iter().all(|value| value.is_finite()),
        "V2 volatility features are invalid"
    );
    Ok(values)
}
