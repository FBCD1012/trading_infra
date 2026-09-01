use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{
    ten_minute_m2::{M2LiveOutcome, M2ProbabilityMetrics, m2_probability_metrics},
    ten_minute_path_risk_v2::{PathRiskV2Phase, PathSideV1},
};

use super::{
    InputReasonV1, InputStatusV1, JOINT_SHADOW_SCHEMA, JointShadowStateV1,
    validate_joint_shadow_state,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JointShadowAuditSummaryV1 {
    pub audit_windows: usize,
    pub stale_invalid_windows: usize,
    pub admitted_windows: usize,
    pub complete_windows: usize,
}

pub fn build_joint_shadow_audit_summary(
    state: &JointShadowStateV1,
) -> anyhow::Result<JointShadowAuditSummaryV1> {
    validate_joint_shadow_state(state)?;
    let stale_invalid_windows = state
        .events
        .iter()
        .filter(|event| {
            event
                .evaluation
                .reasons
                .contains(&InputReasonV1::StaleInput)
        })
        .count();
    Ok(JointShadowAuditSummaryV1 {
        audit_windows: state.events.len(),
        stale_invalid_windows,
        admitted_windows: state.events.len().saturating_sub(stale_invalid_windows),
        complete_windows: state
            .events
            .iter()
            .filter(|event| event.evaluation.status == InputStatusV1::Complete)
            .count(),
    })
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JointPathCoverageMetricV1 {
    pub phase: PathRiskV2Phase,
    pub side: PathSideV1,
    pub quantile: f64,
    pub sample_count: usize,
    pub empirical_coverage: f64,
    pub pinball_loss: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JointShadowReportV1 {
    pub schema_version: String,
    pub identity_sha256: String,
    pub total_windows: usize,
    pub complete_windows: usize,
    pub settled_windows: usize,
    pub input_status_counts: BTreeMap<String, usize>,
    pub joint_interpretation_counts: BTreeMap<String, usize>,
    pub m2_metrics: Option<M2ProbabilityMetrics>,
    pub m3_metrics: Option<M2ProbabilityMetrics>,
    pub path_metrics: Vec<JointPathCoverageMetricV1>,
    pub blockers: Vec<String>,
    pub release_ready: bool,
    pub actionable: bool,
}

pub fn build_joint_shadow_report(
    state: &JointShadowStateV1,
) -> anyhow::Result<JointShadowReportV1> {
    validate_joint_shadow_state(state)?;
    let mut status_counts = BTreeMap::new();
    let mut interpretation_counts = BTreeMap::new();
    let mut m2 = Vec::new();
    let mut m3 = Vec::new();
    for event in &state.events {
        *status_counts
            .entry(format!("{:?}", event.evaluation.status).to_lowercase())
            .or_default() += 1;
        *interpretation_counts
            .entry(format!("{:?}", event.evaluation.interpretation).to_lowercase())
            .or_default() += 1;
        if let Some(settlement) = &event.settlement {
            let actual_up = match settlement.outcome {
                M2LiveOutcome::Up => Some(true),
                M2LiveOutcome::Down => Some(false),
                M2LiveOutcome::Flat => None,
            };
            if let Some(value) = &event.evaluation.input.m2 {
                if let Some(actual_up) = actual_up {
                    m2.push((value.observation_time_ms, value.up_probability, actual_up));
                }
            }
            if let Some(value) = &event.evaluation.input.m3 {
                if let Some(actual_up) = actual_up {
                    m3.push((value.observation_time_ms, value.up_probability, actual_up));
                }
            }
        }
    }
    let complete_windows = state
        .events
        .iter()
        .filter(|event| event.evaluation.status == InputStatusV1::Complete)
        .count();
    let settled_windows = state
        .events
        .iter()
        .filter(|event| event.settlement.is_some())
        .count();
    let mut blockers = Vec::new();
    if complete_windows < 1_000 {
        blockers.push("complete_windows_below_1000".into());
    }
    blockers.push("v1_joint_shadow_has_no_probability".into());
    Ok(JointShadowReportV1 {
        schema_version: JOINT_SHADOW_SCHEMA.into(),
        identity_sha256: state.identity_sha256.clone(),
        total_windows: state.events.len(),
        complete_windows,
        settled_windows,
        input_status_counts: status_counts,
        joint_interpretation_counts: interpretation_counts,
        m2_metrics: probability_metrics(&m2)?,
        m3_metrics: probability_metrics(&m3)?,
        path_metrics: path_metrics(state),
        blockers,
        release_ready: false,
        actionable: false,
    })
}

fn probability_metrics(rows: &[(i64, f64, bool)]) -> anyhow::Result<Option<M2ProbabilityMetrics>> {
    if rows.is_empty() {
        Ok(None)
    } else {
        m2_probability_metrics(rows, 0.65).map(Some)
    }
}

fn path_metrics(state: &JointShadowStateV1) -> Vec<JointPathCoverageMetricV1> {
    let mut output = Vec::new();
    for phase in [PathRiskV2Phase::M2, PathRiskV2Phase::M3] {
        for side in [PathSideV1::Upper, PathSideV1::Lower] {
            for (index, quantile) in [0.5, 0.8, 0.95].into_iter().enumerate() {
                let mut values = Vec::new();
                for event in &state.events {
                    let Some(settlement) = &event.settlement else {
                        continue;
                    };
                    let path = match phase {
                        PathRiskV2Phase::M2 => event.evaluation.input.path_m2.as_ref(),
                        PathRiskV2Phase::M3 => event.evaluation.input.path_m3.as_ref(),
                    };
                    let Some(path) = path else { continue };
                    let predicted = match side {
                        PathSideV1::Upper => path.upper_bps[index],
                        PathSideV1::Lower => path.lower_bps[index],
                    };
                    let actual = match (phase, side) {
                        (PathRiskV2Phase::M2, PathSideV1::Upper) => settlement.m2_max_up_bps,
                        (PathRiskV2Phase::M2, PathSideV1::Lower) => settlement.m2_max_down_bps,
                        (PathRiskV2Phase::M3, PathSideV1::Upper) => settlement.m3_max_up_bps,
                        (PathRiskV2Phase::M3, PathSideV1::Lower) => settlement.m3_max_down_bps,
                    };
                    values.push((predicted, actual));
                }
                if values.is_empty() {
                    continue;
                }
                let count = values.len();
                let covered = values
                    .iter()
                    .filter(|(prediction, actual)| actual <= prediction)
                    .count();
                let pinball = values
                    .iter()
                    .map(|(prediction, actual)| {
                        if actual >= prediction {
                            quantile * (actual - prediction)
                        } else {
                            (1.0 - quantile) * (prediction - actual)
                        }
                    })
                    .sum::<f64>()
                    / count as f64;
                output.push(JointPathCoverageMetricV1 {
                    phase,
                    side,
                    quantile,
                    sample_count: count,
                    empirical_coverage: covered as f64 / count as f64,
                    pinball_loss: pinball,
                });
            }
        }
    }
    output
}
