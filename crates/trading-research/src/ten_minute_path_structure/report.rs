use std::collections::BTreeMap;

use anyhow::ensure;
use serde::{Deserialize, Serialize};
use trading_core::path_structure::{PathStructureClassV1, PathStructurePhaseV1};

use super::PathStructureRecorderStateV1;

const TEN_MINUTES_MS: i64 = 600_000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathStructureTrainingGateV1 {
    pub minimum_total: usize,
    pub minimum_per_regime: usize,
    pub trainable_total: usize,
    pub passed: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathStructureCoverageReportV1 {
    pub schema_version: String,
    pub as_of_ms: i64,
    pub theoretical_windows: usize,
    pub theoretical_phase_observations: usize,
    pub recorded_observations: usize,
    pub settled_observations: usize,
    pub trainable_settlements: usize,
    pub observation_coverage_ratio: f64,
    pub phase_observations: BTreeMap<String, usize>,
    pub regime_observations: BTreeMap<String, usize>,
    pub path_classes: BTreeMap<String, usize>,
    pub rejection_reasons: BTreeMap<String, usize>,
    pub training_gate: PathStructureTrainingGateV1,
    pub actionable: bool,
}

pub fn build_path_structure_coverage_report(
    state: &PathStructureRecorderStateV1,
    as_of_ms: i64,
) -> anyhow::Result<PathStructureCoverageReportV1> {
    ensure!(
        as_of_ms >= state.created_at_ms && !state.actionable,
        "invalid path structure report timing or state"
    );
    let theoretical_windows = ((as_of_ms - state.created_at_ms) / TEN_MINUTES_MS) as usize;
    let theoretical_phase_observations = theoretical_windows.saturating_mul(2);
    let mut phase_observations = BTreeMap::from([("m2".into(), 0), ("m3".into(), 0)]);
    let mut regime_observations =
        BTreeMap::from([("low".into(), 0), ("medium".into(), 0), ("high".into(), 0)]);
    for observation in &state.observations {
        *phase_observations
            .entry(phase_name(observation.phase).into())
            .or_default() += 1;
        *regime_observations
            .entry(observation.volatility_regime.clone())
            .or_default() += 1;
    }
    let mut path_classes = BTreeMap::new();
    let mut rejection_reasons = BTreeMap::new();
    let mut trainable_settlements = 0;
    for settlement in &state.settlements {
        settlement.validate()?;
        if settlement.trainable {
            trainable_settlements += 1;
            *path_classes
                .entry(class_name(settlement.path_class).into())
                .or_default() += 1;
        } else if let Some(reason) = &settlement.unavailable_reason {
            *rejection_reasons.entry(reason.clone()).or_default() += 1;
        }
    }
    let minimum_total = 1_000;
    let minimum_per_regime = 100;
    let regimes_pass = regime_observations
        .values()
        .all(|count| *count >= minimum_per_regime);
    Ok(PathStructureCoverageReportV1 {
        schema_version: "ten_minute_path_structure_coverage_report.v1".into(),
        as_of_ms,
        theoretical_windows,
        theoretical_phase_observations,
        recorded_observations: state.observations.len(),
        settled_observations: state.settlements.len(),
        trainable_settlements,
        observation_coverage_ratio: if theoretical_phase_observations == 0 {
            0.0
        } else {
            state.observations.len() as f64 / theoretical_phase_observations as f64
        },
        phase_observations,
        regime_observations,
        path_classes,
        rejection_reasons,
        training_gate: PathStructureTrainingGateV1 {
            minimum_total,
            minimum_per_regime,
            trainable_total: trainable_settlements,
            passed: trainable_settlements >= minimum_total && regimes_pass,
        },
        actionable: false,
    })
}

const fn phase_name(phase: PathStructurePhaseV1) -> &'static str {
    match phase {
        PathStructurePhaseV1::M2 => "m2",
        PathStructurePhaseV1::M3 => "m3",
    }
}

const fn class_name(class: PathStructureClassV1) -> &'static str {
    match class {
        PathStructureClassV1::OneSidedUp => "one_sided_up",
        PathStructureClassV1::OneSidedDown => "one_sided_down",
        PathStructureClassV1::TwoSided => "two_sided",
        PathStructureClassV1::SpikeReclaim => "spike_reclaim",
        PathStructureClassV1::NoCross => "no_cross",
        PathStructureClassV1::RepeatedCross => "repeated_cross",
        PathStructureClassV1::Unavailable => "unavailable",
    }
}
