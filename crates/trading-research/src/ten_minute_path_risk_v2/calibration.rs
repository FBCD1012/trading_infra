use std::collections::BTreeMap;

use anyhow::{ensure, Context};
use serde::{Deserialize, Serialize};

use super::{
    project_non_crossing_quantiles, PathRiskV2Phase, PhaseVolatilityRegimeBoundariesV1,
    VolatilityRegimeV1,
};

const QUANTILES: [f64; 3] = [0.5, 0.8, 0.95];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PathSideV1 {
    Upper,
    Lower,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathCalibrationObservationV1 {
    pub phase: PathRiskV2Phase,
    pub side: PathSideV1,
    pub regime: VolatilityRegimeV1,
    pub actual_bps: f64,
    pub raw_quantiles_bps: [f64; 3],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RegimeQuantileCorrectionV1 {
    pub regime: VolatilityRegimeV1,
    pub sample_count: usize,
    pub raw_correction_bps: f64,
    pub shrink_weight: f64,
    pub correction_bps: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuantileCorrectionV1 {
    pub quantile: f64,
    pub global_sample_count: usize,
    pub global_correction_bps: f64,
    pub regime_corrections: Vec<RegimeQuantileCorrectionV1>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PhaseSideCalibrationV1 {
    pub phase: PathRiskV2Phase,
    pub side: PathSideV1,
    pub quantile_corrections: Vec<QuantileCorrectionV1>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathRiskV2CoverageCalibrationV1 {
    pub schema_version: String,
    pub regime_boundaries: Vec<PhaseVolatilityRegimeBoundariesV1>,
    pub phase_side_calibrations: Vec<PhaseSideCalibrationV1>,
    pub shrinkage_prior_rows: usize,
    pub actionable: bool,
}

pub fn fit_path_risk_v2_coverage_calibration(
    selection: &[PathCalibrationObservationV1],
    regime_boundaries: Vec<PhaseVolatilityRegimeBoundariesV1>,
    shrinkage_prior_rows: usize,
) -> anyhow::Result<PathRiskV2CoverageCalibrationV1> {
    ensure!(
        !selection.is_empty(),
        "calibration selection rows are empty"
    );
    ensure!(
        shrinkage_prior_rows > 0,
        "calibration shrinkage prior must be positive"
    );
    ensure!(
        selection.iter().all(|observation| {
            observation.actual_bps.is_finite()
                && observation.actual_bps >= 0.0
                && observation
                    .raw_quantiles_bps
                    .iter()
                    .all(|value| value.is_finite() && *value >= 0.0)
        }),
        "calibration selection rows contain invalid values"
    );
    ensure!(
        regime_boundaries
            .iter()
            .all(|boundaries| !boundaries.actionable),
        "calibration regime boundaries must be non-actionable"
    );
    for observation in selection {
        ensure!(
            regime_boundaries
                .iter()
                .any(|boundaries| boundaries.phase == observation.phase),
            "calibration phase regime boundaries are missing"
        );
    }

    let mut grouped = BTreeMap::<(PathRiskV2Phase, PathSideV1), Vec<_>>::new();
    for observation in selection {
        grouped
            .entry((observation.phase, observation.side))
            .or_default()
            .push(observation);
    }
    let mut phase_side_calibrations = Vec::new();
    for ((phase, side), observations) in grouped {
        let mut quantile_corrections = Vec::new();
        for (index, quantile) in QUANTILES.into_iter().enumerate() {
            let global_residuals = observations
                .iter()
                .map(|observation| observation.actual_bps - observation.raw_quantiles_bps[index])
                .collect::<Vec<_>>();
            let global_correction_bps = conformal_quantile(&global_residuals, quantile);
            let mut regime_corrections = Vec::new();
            for regime in [
                VolatilityRegimeV1::Low,
                VolatilityRegimeV1::Medium,
                VolatilityRegimeV1::High,
            ] {
                let residuals = observations
                    .iter()
                    .filter(|observation| observation.regime == regime)
                    .map(|observation| {
                        observation.actual_bps - observation.raw_quantiles_bps[index]
                    })
                    .collect::<Vec<_>>();
                let raw_correction_bps = if residuals.is_empty() {
                    global_correction_bps
                } else {
                    conformal_quantile(&residuals, quantile)
                };
                let shrink_weight =
                    residuals.len() as f64 / (residuals.len() + shrinkage_prior_rows) as f64;
                let blended_correction = shrink_weight * raw_correction_bps
                    + (1.0 - shrink_weight) * global_correction_bps;
                let correction_bps = if regime == VolatilityRegimeV1::High && quantile == 0.95 {
                    blended_correction.max(0.0)
                } else {
                    blended_correction
                };
                regime_corrections.push(RegimeQuantileCorrectionV1 {
                    regime,
                    sample_count: residuals.len(),
                    raw_correction_bps,
                    shrink_weight,
                    correction_bps,
                });
            }
            quantile_corrections.push(QuantileCorrectionV1 {
                quantile,
                global_sample_count: observations.len(),
                global_correction_bps,
                regime_corrections,
            });
        }
        phase_side_calibrations.push(PhaseSideCalibrationV1 {
            phase,
            side,
            quantile_corrections,
        });
    }

    Ok(PathRiskV2CoverageCalibrationV1 {
        schema_version: "ten_minute_path_risk_v2_coverage_calibration.v1".to_string(),
        regime_boundaries,
        phase_side_calibrations,
        shrinkage_prior_rows,
        actionable: false,
    })
}

pub fn calibrate_path_quantiles(
    artifact: &PathRiskV2CoverageCalibrationV1,
    phase: PathRiskV2Phase,
    side: PathSideV1,
    regime: VolatilityRegimeV1,
    raw_quantiles_bps: [f64; 3],
) -> anyhow::Result<[f64; 3]> {
    ensure!(
        !artifact.actionable,
        "coverage calibration must be non-actionable"
    );
    ensure!(
        raw_quantiles_bps
            .iter()
            .all(|value| value.is_finite() && *value >= 0.0),
        "raw path quantiles are invalid"
    );
    let calibration = artifact
        .phase_side_calibrations
        .iter()
        .find(|calibration| calibration.phase == phase && calibration.side == side)
        .context("phase-side coverage calibration is missing")?;
    ensure!(
        calibration.quantile_corrections.len() == 3,
        "coverage calibration quantile count is invalid"
    );
    let mut calibrated = [0.0; 3];
    for (index, correction) in calibration.quantile_corrections.iter().enumerate() {
        let regime_correction = correction
            .regime_corrections
            .iter()
            .find(|correction| correction.regime == regime)
            .context("coverage regime correction is missing")?;
        calibrated[index] = (raw_quantiles_bps[index] + regime_correction.correction_bps).max(0.0);
    }
    Ok(project_non_crossing_quantiles(calibrated))
}

fn conformal_quantile(values: &[f64], quantile: f64) -> f64 {
    let mut ordered = values.to_vec();
    ordered.sort_by(f64::total_cmp);
    let rank = (((ordered.len() + 1) as f64 * quantile).ceil() as usize).clamp(1, ordered.len());
    ordered[rank - 1]
}
