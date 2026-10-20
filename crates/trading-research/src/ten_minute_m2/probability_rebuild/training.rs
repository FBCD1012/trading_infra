use anyhow::{ensure, Context};
use serde::{Deserialize, Serialize};

use crate::oos_kernel::sha256_hex;

use super::{
    predict_rebuilt_probability, validate_rebuilt_probability_artifact,
    RebuiltProbabilityArtifactV1, PROBABILITY_REBUILD_SCHEMA_VERSION,
};
use crate::ten_minute_m2::training::fit_logistic;
use crate::ten_minute_m2::{m2_probability_metrics, M2DatasetRow, M2Phase, M2ProbabilityMetrics};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProbabilityRebuildTrainingConfig {
    pub sigma_reference_bps: f64,
    pub l2_grid: Vec<f64>,
    pub max_iterations: usize,
    pub convergence_tolerance: f64,
    pub high_confidence_threshold: f64,
}

impl Default for ProbabilityRebuildTrainingConfig {
    fn default() -> Self {
        Self {
            sigma_reference_bps: 15.0,
            l2_grid: vec![0.001, 0.003, 0.01, 0.03, 0.1, 0.3],
            max_iterations: 100,
            convergence_tolerance: 1e-8,
            high_confidence_threshold: 0.70,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProbabilityRebuildPhaseFit {
    pub artifact: RebuiltProbabilityArtifactV1,
    pub selected_l2: f64,
    pub selection_metrics: M2ProbabilityMetrics,
}

pub fn fit_rebuilt_phase_probability(
    training_rows: &[M2DatasetRow],
    selection_rows: &[M2DatasetRow],
    phase: M2Phase,
    protocol_hash: &str,
    config: &ProbabilityRebuildTrainingConfig,
) -> anyhow::Result<ProbabilityRebuildPhaseFit> {
    validate_training_input(training_rows, selection_rows, phase, protocol_hash, config)?;
    let mut best = None::<ProbabilityRebuildPhaseFit>;
    let mut rejected_non_monotone = 0usize;
    for l2 in &config.l2_grid {
        let artifact = match fit_artifact(training_rows, phase, protocol_hash, *l2, config) {
            Ok(artifact) => artifact,
            Err(error) if error.to_string().contains("monotone") => {
                rejected_non_monotone += 1;
                continue;
            }
            Err(error) => return Err(error),
        };
        let predictions = selection_rows
            .iter()
            .map(|row| {
                let prediction = predict_rebuilt_probability(&artifact, row)?;
                Ok((
                    row.observation_time_ms,
                    prediction.up_probability,
                    row.actual_up,
                ))
            })
            .collect::<anyhow::Result<Vec<_>>>()?;
        let metrics = m2_probability_metrics(&predictions, config.high_confidence_threshold)?;
        let candidate = ProbabilityRebuildPhaseFit {
            artifact,
            selected_l2: *l2,
            selection_metrics: metrics,
        };
        let replace = best.as_ref().is_none_or(|current| {
            (
                candidate.selection_metrics.brier,
                candidate.selection_metrics.log_loss,
                candidate.selected_l2,
            ) < (
                current.selection_metrics.brier,
                current.selection_metrics.log_loss,
                current.selected_l2,
            )
        });
        if replace {
            best = Some(candidate);
        }
    }
    best.with_context(|| {
        format!(
            "probability rebuild has no monotone candidate; rejected {rejected_non_monotone} L2 fits"
        )
    })
}

pub(super) fn fit_artifact(
    rows: &[M2DatasetRow],
    phase: M2Phase,
    protocol_hash: &str,
    l2_penalty: f64,
    config: &ProbabilityRebuildTrainingConfig,
) -> anyhow::Result<RebuiltProbabilityArtifactV1> {
    let feature_rows = rows
        .iter()
        .map(|row| rebuilt_features(row, config.sigma_reference_bps))
        .collect::<anyhow::Result<Vec<_>>>()?;
    let feature_means = [mean_column(&feature_rows, 0), mean_column(&feature_rows, 1)];
    let feature_scales = [
        scale_column(&feature_rows, 0, feature_means[0]),
        scale_column(&feature_rows, 1, feature_means[1]),
    ];
    let design = feature_rows
        .iter()
        .map(|features| {
            vec![
                1.0,
                (features[0] - feature_means[0]) / feature_scales[0],
                (features[1] - feature_means[1]) / feature_scales[1],
            ]
        })
        .collect::<Vec<_>>();
    let outcomes = rows
        .iter()
        .map(|row| f64::from(row.actual_up))
        .collect::<Vec<_>>();
    let fit_config = crate::ten_minute_m2::M2TrainingConfig {
        max_iterations: config.max_iterations,
        convergence_tolerance: config.convergence_tolerance,
        ..crate::ten_minute_m2::M2TrainingConfig::default()
    };
    let coefficients = fit_logistic(&design, &outcomes, l2_penalty, &fit_config)?;
    let coefficients: [f64; 3] = coefficients
        .try_into()
        .map_err(|_| anyhow::anyhow!("probability rebuild coefficient width is invalid"))?;
    let mut volatilities = rows
        .iter()
        .map(|row| row.m0_remaining_volatility_bps)
        .collect::<Vec<_>>();
    volatilities.sort_by(f64::total_cmp);
    let volatility_support_bps = [
        percentile_nearest(&volatilities, 0.05),
        percentile_nearest(&volatilities, 0.95),
    ];
    let trained_through_ms = rows
        .iter()
        .map(|row| row.target_settlement_ms)
        .max()
        .context("probability rebuild training rows are empty")?;
    let identity = serde_json::json!({
        "protocol_hash": protocol_hash,
        "phase": phase,
        "trained_through_ms": trained_through_ms,
        "sigma_reference_bps": config.sigma_reference_bps,
        "volatility_support_bps": volatility_support_bps,
        "feature_means": feature_means,
        "feature_scales": feature_scales,
        "coefficients": coefficients,
        "l2_penalty": l2_penalty,
    });
    let short_hash = sha256_hex(&serde_json::to_vec(&identity)?)
        .chars()
        .take(24)
        .collect::<String>();
    let artifact = RebuiltProbabilityArtifactV1 {
        schema_version: PROBABILITY_REBUILD_SCHEMA_VERSION.to_string(),
        model_version: format!("m2-m3-rebuild-{phase:?}-{short_hash}").to_lowercase(),
        protocol_hash: protocol_hash.to_string(),
        phase,
        trained_through_ms,
        sigma_reference_bps: config.sigma_reference_bps,
        volatility_support_bps,
        feature_means,
        feature_scales,
        coefficients,
        temperature_intercept: 0.0,
        temperature_slope: 1.0,
        blockers: vec!["future_oos_required".to_string()],
        actionable: false,
    };
    validate_rebuilt_probability_artifact(&artifact)?;
    Ok(artifact)
}

fn validate_training_input(
    training_rows: &[M2DatasetRow],
    selection_rows: &[M2DatasetRow],
    phase: M2Phase,
    protocol_hash: &str,
    config: &ProbabilityRebuildTrainingConfig,
) -> anyhow::Result<()> {
    ensure!(
        training_rows.len() >= 20 && !selection_rows.is_empty(),
        "probability rebuild training or selection cohort is too small"
    );
    ensure!(
        !protocol_hash.is_empty(),
        "probability rebuild protocol is empty"
    );
    ensure!(
        config.sigma_reference_bps.is_finite()
            && config.sigma_reference_bps > 0.0
            && !config.l2_grid.is_empty()
            && config
                .l2_grid
                .iter()
                .all(|value| value.is_finite() && *value >= 0.0)
            && config.max_iterations > 0
            && config.convergence_tolerance > 0.0
            && (0.5..1.0).contains(&config.high_confidence_threshold),
        "probability rebuild training config is invalid"
    );
    ensure!(
        training_rows
            .iter()
            .chain(selection_rows)
            .all(|row| row.phase == phase
                && row.m0_remaining_volatility_bps.is_finite()
                && row.m0_remaining_volatility_bps > 0.0
                && row.distance_to_strike_bps.is_finite()),
        "probability rebuild rows do not match phase or feature contract"
    );
    let training_through_ms = training_rows
        .iter()
        .map(|row| row.target_settlement_ms)
        .max()
        .context("probability rebuild training rows are empty")?;
    let selection_from_ms = selection_rows
        .iter()
        .map(|row| row.observation_time_ms)
        .min()
        .context("probability rebuild selection rows are empty")?;
    ensure!(
        training_through_ms < selection_from_ms,
        "probability rebuild selection leaks training labels"
    );
    Ok(())
}

fn rebuilt_features(row: &M2DatasetRow, sigma_reference_bps: f64) -> anyhow::Result<[f64; 2]> {
    let remaining_fraction = row.remaining_secs as f64 / 600.0;
    let z_remaining =
        row.distance_to_strike_bps / (row.m0_remaining_volatility_bps * remaining_fraction.sqrt());
    let interaction = z_remaining * (row.m0_remaining_volatility_bps / sigma_reference_bps).ln();
    ensure!(
        z_remaining.is_finite() && interaction.is_finite(),
        "probability rebuild derived training feature is invalid"
    );
    Ok([z_remaining, interaction])
}

fn mean_column(rows: &[[f64; 2]], column: usize) -> f64 {
    rows.iter().map(|row| row[column]).sum::<f64>() / rows.len() as f64
}

fn scale_column(rows: &[[f64; 2]], column: usize, mean: f64) -> f64 {
    (rows
        .iter()
        .map(|row| (row[column] - mean).powi(2))
        .sum::<f64>()
        / rows.len() as f64)
        .sqrt()
        .max(1e-9)
}

fn percentile_nearest(sorted: &[f64], quantile: f64) -> f64 {
    let index = ((sorted.len() - 1) as f64 * quantile).round() as usize;
    sorted[index]
}
