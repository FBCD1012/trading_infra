use std::collections::BTreeSet;

use anyhow::ensure;
use serde::{Deserialize, Serialize};

use super::{PathRiskPhase, PathRiskStructuralFold};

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
