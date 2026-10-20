use std::collections::BTreeSet;

use anyhow::ensure;
use serde::{Deserialize, Serialize};

use super::{
    predict_remaining_volatility_bps, PathRiskV2Phase, PathRiskV2Row, RemainingVolatilityScaleModel,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VolatilityRegimeV1 {
    Low,
    Medium,
    High,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PhaseVolatilityRegimeBoundariesV1 {
    pub phase: PathRiskV2Phase,
    pub low_medium_bps: f64,
    pub medium_high_bps: f64,
    pub training_windows: usize,
    pub actionable: bool,
}

pub fn fit_phase_regime_boundaries(
    rows: &[PathRiskV2Row],
    phase: PathRiskV2Phase,
    scale_model: &RemainingVolatilityScaleModel,
    training_windows: &BTreeSet<i64>,
) -> anyhow::Result<PhaseVolatilityRegimeBoundariesV1> {
    ensure!(
        scale_model.phase == phase,
        "volatility regime scale phase mismatch"
    );
    ensure!(
        !training_windows.is_empty(),
        "volatility regime training windows are empty"
    );
    let training_rows = rows
        .iter()
        .filter(|row| row.phase == phase && training_windows.contains(&row.window_start_ms))
        .collect::<Vec<_>>();
    ensure!(
        training_rows.len() == training_windows.len(),
        "volatility regime requires one phase row per training window"
    );
    let scales = training_rows
        .iter()
        .map(|row| predict_remaining_volatility_bps(scale_model, row))
        .collect::<anyhow::Result<Vec<_>>>()?;
    let low_medium_bps = interpolated_quantile(&scales, 0.33);
    let medium_high_bps = interpolated_quantile(&scales, 0.67);
    ensure!(
        low_medium_bps.is_finite()
            && medium_high_bps.is_finite()
            && low_medium_bps > 0.0
            && medium_high_bps >= low_medium_bps,
        "volatility regime boundaries are invalid"
    );
    Ok(PhaseVolatilityRegimeBoundariesV1 {
        phase,
        low_medium_bps,
        medium_high_bps,
        training_windows: training_windows.len(),
        actionable: false,
    })
}

pub fn classify_phase_regime(
    boundaries: &PhaseVolatilityRegimeBoundariesV1,
    phase: PathRiskV2Phase,
    predicted_scale_bps: f64,
) -> anyhow::Result<VolatilityRegimeV1> {
    ensure!(
        boundaries.phase == phase,
        "volatility regime phase mismatch"
    );
    ensure!(
        predicted_scale_bps.is_finite() && predicted_scale_bps > 0.0,
        "predicted volatility scale is invalid"
    );
    Ok(if predicted_scale_bps <= boundaries.low_medium_bps {
        VolatilityRegimeV1::Low
    } else if predicted_scale_bps <= boundaries.medium_high_bps {
        VolatilityRegimeV1::Medium
    } else {
        VolatilityRegimeV1::High
    })
}

fn interpolated_quantile(values: &[f64], quantile: f64) -> f64 {
    let mut ordered = values.to_vec();
    ordered.sort_by(f64::total_cmp);
    let position = quantile * (ordered.len() - 1) as f64;
    let lower = position.floor() as usize;
    let upper = position.ceil() as usize;
    let fraction = position - lower as f64;
    ordered[lower] * (1.0 - fraction) + ordered[upper] * fraction
}
