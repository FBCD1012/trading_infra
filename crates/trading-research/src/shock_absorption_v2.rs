use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct AbsorptionInput {
    pub time_ms: i64,
    pub pressure_5s: f64,
    pub pressure_15s: f64,
    pub displacement_5s_bps: f64,
    pub quote_5s: f64,
    pub path_length_5s_bps: f64,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct MedianCell {
    pub pressure_bin: usize,
    pub quote_bin: Option<usize>,
    pub path_bin: Option<usize>,
    pub count: usize,
    pub median_aligned_move_bps: f64,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct ConditionalMedianModel {
    pub pressure_boundaries: [f64; 3],
    pub log_quote_boundaries: [f64; 3],
    pub path_boundaries: [f64; 3],
    pub minimum_cell_support: usize,
    pub global_count: usize,
    pub global_median_aligned_move_bps: f64,
    pub cells: Vec<MedianCell>,
    pub pressure_fallbacks: Vec<MedianCell>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct AbsorptionThresholdsV2 {
    pub pressure_abs: f64,
    pub residual_bps: f64,
    pub trained_through_ms: i64,
    pub training_rows: usize,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct FrozenAbsorptionCandidateV2 {
    pub schema_version: String,
    pub candidate_id: String,
    pub symbol: String,
    pub feature_protocol: String,
    pub state_protocol: String,
    pub training_start_ms: i64,
    pub training_end_ms: i64,
    pub inspected_through_ms: i64,
    pub response_model: ConditionalMedianModel,
    pub thresholds: AbsorptionThresholdsV2,
    pub selected_horizon_ms: i64,
    pub dataset_sha256: String,
    pub model_code_sha256: String,
    pub calibrated: bool,
    pub actionable: bool,
    pub release_ready: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct AbsorptionDecisionV2 {
    pub expected_aligned_move_bps: f64,
    pub actual_aligned_move_bps: f64,
    pub absorption_residual_bps: f64,
    pub pressure_acceleration: f64,
    pub triggered: bool,
    pub predicted_direction: Option<f64>,
}

pub fn aligned_move_bps(pressure: f64, displacement_bps: f64) -> Result<f64> {
    ensure!(
        pressure.is_finite() && displacement_bps.is_finite(),
        "non-finite aligned move input"
    );
    Ok(if pressure == 0.0 {
        0.0
    } else {
        pressure.signum() * displacement_bps
    })
}

pub fn absorbed_direction(pressure: f64) -> Result<f64> {
    ensure!(
        pressure.is_finite() && pressure != 0.0,
        "absorbed direction requires non-zero pressure"
    );
    Ok(-pressure.signum())
}

fn quantile(mut values: Vec<f64>, numerator: usize, denominator: usize) -> Result<f64> {
    ensure!(
        !values.is_empty() && denominator > 0 && numerator <= denominator,
        "invalid quantile input"
    );
    ensure!(
        values.iter().all(|value| value.is_finite()),
        "non-finite quantile input"
    );
    values.sort_by(f64::total_cmp);
    let index = ((values.len() - 1) * numerator) / denominator;
    Ok(values[index])
}

fn boundaries(values: Vec<f64>) -> Result<[f64; 3]> {
    Ok([
        quantile(values.clone(), 1, 4)?,
        quantile(values.clone(), 2, 4)?,
        quantile(values, 3, 4)?,
    ])
}

fn bin(value: f64, boundaries: &[f64; 3]) -> usize {
    boundaries.partition_point(|boundary| value > *boundary)
}

impl ConditionalMedianModel {
    pub fn fit(rows: &[AbsorptionInput], minimum_cell_support: usize) -> Result<Self> {
        ensure!(
            rows.len() >= minimum_cell_support.max(4) && minimum_cell_support > 0,
            "insufficient conditional-median rows"
        );
        ensure!(
            rows.iter().all(valid_input),
            "invalid conditional-median input"
        );
        let pressure_boundaries =
            boundaries(rows.iter().map(|row| row.pressure_5s.abs()).collect())?;
        let log_quote_boundaries =
            boundaries(rows.iter().map(|row| row.quote_5s.ln_1p()).collect())?;
        let path_boundaries = boundaries(rows.iter().map(|row| row.path_length_5s_bps).collect())?;
        let aligned = rows
            .iter()
            .map(|row| aligned_move_bps(row.pressure_5s, row.displacement_5s_bps))
            .collect::<Result<Vec<_>>>()?;
        let global_median_aligned_move_bps = quantile(aligned.clone(), 1, 2)?;
        let mut cells = Vec::new();
        for pressure_bin in 0..4 {
            for quote_bin in 0..4 {
                for path_bin in 0..4 {
                    let values = rows
                        .iter()
                        .zip(&aligned)
                        .filter_map(|(row, value)| {
                            (bin(row.pressure_5s.abs(), &pressure_boundaries) == pressure_bin
                                && bin(row.quote_5s.ln_1p(), &log_quote_boundaries) == quote_bin
                                && bin(row.path_length_5s_bps, &path_boundaries) == path_bin)
                                .then_some(*value)
                        })
                        .collect::<Vec<_>>();
                    if !values.is_empty() {
                        cells.push(MedianCell {
                            pressure_bin,
                            quote_bin: Some(quote_bin),
                            path_bin: Some(path_bin),
                            count: values.len(),
                            median_aligned_move_bps: quantile(values, 1, 2)?,
                        });
                    }
                }
            }
        }
        let mut pressure_fallbacks = Vec::new();
        for pressure_bin in 0..4 {
            let values = rows
                .iter()
                .zip(&aligned)
                .filter_map(|(row, value)| {
                    (bin(row.pressure_5s.abs(), &pressure_boundaries) == pressure_bin)
                        .then_some(*value)
                })
                .collect::<Vec<_>>();
            if !values.is_empty() {
                pressure_fallbacks.push(MedianCell {
                    pressure_bin,
                    quote_bin: None,
                    path_bin: None,
                    count: values.len(),
                    median_aligned_move_bps: quantile(values, 1, 2)?,
                });
            }
        }
        Ok(Self {
            pressure_boundaries,
            log_quote_boundaries,
            path_boundaries,
            minimum_cell_support,
            global_count: rows.len(),
            global_median_aligned_move_bps,
            cells,
            pressure_fallbacks,
        })
    }

    pub fn expected_move(&self, row: &AbsorptionInput) -> Result<f64> {
        ensure!(
            valid_input(row),
            "invalid conditional-median inference input"
        );
        let pressure_bin = bin(row.pressure_5s.abs(), &self.pressure_boundaries);
        let quote_bin = bin(row.quote_5s.ln_1p(), &self.log_quote_boundaries);
        let path_bin = bin(row.path_length_5s_bps, &self.path_boundaries);
        if let Some(cell) = self.cells.iter().find(|cell| {
            cell.pressure_bin == pressure_bin
                && cell.quote_bin == Some(quote_bin)
                && cell.path_bin == Some(path_bin)
                && cell.count >= self.minimum_cell_support
        }) {
            return Ok(cell.median_aligned_move_bps);
        }
        if let Some(cell) = self.pressure_fallbacks.iter().find(|cell| {
            cell.pressure_bin == pressure_bin && cell.count >= self.minimum_cell_support
        }) {
            return Ok(cell.median_aligned_move_bps);
        }
        Ok(self.global_median_aligned_move_bps)
    }
}

impl FrozenAbsorptionCandidateV2 {
    pub fn fit(
        rows: &[AbsorptionInput],
        inspected_through_ms: i64,
        minimum_cell_support: usize,
        dataset_sha256: String,
        model_code_sha256: String,
    ) -> Result<Self> {
        ensure!(rows.len() >= 128, "insufficient V2 training rows");
        ensure!(rows.iter().all(valid_input), "invalid V2 training input");
        let training_start_ms = rows.iter().map(|row| row.time_ms).min().unwrap();
        let training_end_ms = rows.iter().map(|row| row.time_ms).max().unwrap();
        ensure!(
            inspected_through_ms >= training_end_ms,
            "invalid V2 inspected cutoff"
        );
        let pressure_abs = quantile(rows.iter().map(|row| row.pressure_5s.abs()).collect(), 3, 4)?;
        let response_model = ConditionalMedianModel::fit(rows, minimum_cell_support)?;
        let residuals = rows
            .iter()
            .filter(|row| {
                row.pressure_5s.abs() >= pressure_abs
                    && (row.pressure_5s - row.pressure_15s) * row.pressure_5s > 0.0
            })
            .map(|row| {
                Ok(response_model.expected_move(row)?
                    - aligned_move_bps(row.pressure_5s, row.displacement_5s_bps)?)
            })
            .collect::<Result<Vec<_>>>()?;
        ensure!(
            residuals.len() >= 32,
            "insufficient accelerating strong-flow rows"
        );
        let residual_bps = quantile(residuals, 3, 4)?.max(0.0);
        let candidate = Self {
            schema_version: "shock_absorption_candidate.v2".into(),
            candidate_id: "btcusdt-conditional-median-absorption-5m-v2".into(),
            symbol: "BTCUSDT".into(),
            feature_protocol: "shock_absorption_features.v2".into(),
            state_protocol: "shock_absorption_classifier.v2".into(),
            training_start_ms,
            training_end_ms,
            inspected_through_ms,
            response_model,
            thresholds: AbsorptionThresholdsV2 {
                pressure_abs,
                residual_bps,
                trained_through_ms: training_end_ms,
                training_rows: rows.len(),
            },
            selected_horizon_ms: 300_000,
            dataset_sha256,
            model_code_sha256,
            calibrated: false,
            actionable: false,
            release_ready: false,
        };
        candidate.validate()?;
        Ok(candidate)
    }

    #[cfg(test)]
    fn fit_for_test(rows: &[AbsorptionInput], inspected_through_ms: i64) -> Result<Self> {
        Self::fit(
            rows,
            inspected_through_ms,
            16,
            "a".repeat(64),
            "b".repeat(64),
        )
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.schema_version == "shock_absorption_candidate.v2"
                && self.symbol == "BTCUSDT"
                && self.feature_protocol == "shock_absorption_features.v2"
                && self.state_protocol == "shock_absorption_classifier.v2"
                && self.selected_horizon_ms == 300_000
                && self.training_start_ms <= self.training_end_ms
                && self.inspected_through_ms >= self.training_end_ms
                && self.thresholds.trained_through_ms == self.training_end_ms
                && self.thresholds.training_rows >= 128
                && self.thresholds.pressure_abs.is_finite()
                && self.thresholds.pressure_abs > 0.0
                && self.thresholds.residual_bps.is_finite()
                && self.thresholds.residual_bps >= 0.0
                && !self.calibrated
                && !self.actionable
                && !self.release_ready,
            "invalid frozen V2 candidate"
        );
        ensure!(
            [&self.dataset_sha256, &self.model_code_sha256]
                .iter()
                .all(|hash| hash.len() == 64
                    && hash
                        .bytes()
                        .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())),
            "invalid V2 provenance hash"
        );
        Ok(())
    }

    pub fn infer(&self, row: &AbsorptionInput) -> Result<AbsorptionDecisionV2> {
        self.validate()?;
        ensure!(
            row.time_ms > self.inspected_through_ms,
            "V2 inference must be after inspected labels"
        );
        self.decide(row)
    }

    pub fn audit_historical(&self, row: &AbsorptionInput) -> Result<AbsorptionDecisionV2> {
        self.validate()?;
        ensure!(
            row.time_ms <= self.inspected_through_ms,
            "V2 historical audit exceeds inspected labels"
        );
        self.decide(row)
    }

    fn decide(&self, row: &AbsorptionInput) -> Result<AbsorptionDecisionV2> {
        let expected = self.response_model.expected_move(row)?;
        let actual = aligned_move_bps(row.pressure_5s, row.displacement_5s_bps)?;
        let residual = expected - actual;
        let acceleration = row.pressure_5s - row.pressure_15s;
        let triggered = row.pressure_5s.abs() >= self.thresholds.pressure_abs
            && acceleration * row.pressure_5s > 0.0
            && residual >= self.thresholds.residual_bps;
        Ok(AbsorptionDecisionV2 {
            expected_aligned_move_bps: expected,
            actual_aligned_move_bps: actual,
            absorption_residual_bps: residual,
            pressure_acceleration: acceleration,
            triggered,
            predicted_direction: triggered
                .then(|| absorbed_direction(row.pressure_5s))
                .transpose()?,
        })
    }
}

fn valid_input(row: &AbsorptionInput) -> bool {
    row.time_ms >= 0
        && [
            row.pressure_5s,
            row.pressure_15s,
            row.displacement_5s_bps,
            row.quote_5s,
            row.path_length_5s_bps,
        ]
        .iter()
        .all(|value| value.is_finite())
        && (-1.0..=1.0).contains(&row.pressure_5s)
        && (-1.0..=1.0).contains(&row.pressure_15s)
        && row.quote_5s >= 0.0
        && row.path_length_5s_bps >= 0.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(
        time_ms: i64,
        pressure: f64,
        displacement: f64,
        quote: f64,
        path: f64,
    ) -> AbsorptionInput {
        AbsorptionInput {
            time_ms,
            pressure_5s: pressure,
            pressure_15s: pressure * 0.5,
            displacement_5s_bps: displacement,
            quote_5s: quote,
            path_length_5s_bps: path,
        }
    }

    #[test]
    fn aligned_move_is_finite_at_zero_and_near_zero_pressure() {
        assert_eq!(aligned_move_bps(0.0, 12.0).unwrap(), 0.0);
        assert_eq!(aligned_move_bps(1e-15, 12.0).unwrap(), 12.0);
        assert!(aligned_move_bps(1e-15, 12.0).unwrap().is_finite());
    }

    #[test]
    fn absorbed_flow_predicts_opposite_the_aggressive_side() {
        assert_eq!(absorbed_direction(0.9).unwrap(), -1.0);
        assert_eq!(absorbed_direction(-0.9).unwrap(), 1.0);
        assert!(absorbed_direction(0.0).is_err());
    }

    #[test]
    fn conditional_median_model_uses_finite_fallback_for_sparse_cells() {
        let rows = (0..128)
            .map(|i| {
                row(
                    i,
                    0.5 + i as f64 / 1000.0,
                    i as f64 / 100.0,
                    1_000.0 + i as f64,
                    2.0,
                )
            })
            .collect::<Vec<_>>();
        let model = ConditionalMedianModel::fit(&rows, 16).unwrap();
        let expected = model
            .expected_move(&row(999, 0.99, 0.0, 1_000_000.0, 100.0))
            .unwrap();
        assert!(expected.is_finite());
    }

    #[test]
    fn frozen_candidate_triggers_on_large_residual_and_returns_pressure_opposite_direction() {
        let rows = (0..256)
            .map(|i| row(i, 0.8, 2.0 + (i % 5) as f64 * 0.1, 10_000.0, 3.0))
            .collect::<Vec<_>>();
        let candidate = FrozenAbsorptionCandidateV2::fit_for_test(&rows, 300).unwrap();
        let input = row(301, 0.95, -2.0, 10_000.0, 3.0);
        let decision = candidate.infer(&input).unwrap();
        assert!(decision.triggered);
        assert_eq!(decision.predicted_direction, Some(-1.0));
        assert!(decision.absorption_residual_bps.is_finite());
    }
}
