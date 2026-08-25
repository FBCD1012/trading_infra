use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::ten_minute_m2::M2ProbabilityMetrics;

pub const PROBABILITY_REBUILD_REPORT_SCHEMA_VERSION: &str =
    "ten-minute-m2-m3-probability-rebuild-report.v1";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProbabilityRebuildGateThresholds {
    pub min_relative_improvement: f64,
    pub max_overall_ece: f64,
    pub max_slice_ece: f64,
    pub min_slice_events: usize,
    pub max_auc_drop: f64,
}

impl Default for ProbabilityRebuildGateThresholds {
    fn default() -> Self {
        Self {
            min_relative_improvement: 0.01,
            max_overall_ece: 0.05,
            max_slice_ece: 0.08,
            min_slice_events: 100,
            max_auc_drop: 0.01,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProbabilityRebuildGateEvidence {
    pub current: M2ProbabilityMetrics,
    pub challenger: M2ProbabilityMetrics,
    pub challenger_volatility_slices: BTreeMap<String, M2ProbabilityMetrics>,
    pub monotone: bool,
    pub transfer_current: Option<M2ProbabilityMetrics>,
    pub transfer_challenger: Option<M2ProbabilityMetrics>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProbabilityRebuildGateDecision {
    pub accepted: bool,
    pub blockers: Vec<String>,
    pub evidence: ProbabilityRebuildGateEvidence,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProbabilityRebuildRunReportV1 {
    pub schema_version: String,
    pub identity_sha256: String,
    pub source_sha256: String,
    pub generated_at_ms: i64,
    pub phases: BTreeMap<String, ProbabilityRebuildGateDecision>,
    pub actionable: bool,
}

pub fn evaluate_probability_rebuild_gates(
    evidence: &ProbabilityRebuildGateEvidence,
    thresholds: &ProbabilityRebuildGateThresholds,
) -> ProbabilityRebuildGateDecision {
    let mut blockers = Vec::new();
    if evidence.challenger.brier > evidence.current.brier {
        blockers.push("holdout_brier_worse".to_string());
    }
    if evidence.challenger.log_loss > evidence.current.log_loss {
        blockers.push("holdout_log_loss_worse".to_string());
    }
    let brier_improvement = relative_improvement(evidence.current.brier, evidence.challenger.brier);
    let log_loss_improvement =
        relative_improvement(evidence.current.log_loss, evidence.challenger.log_loss);
    if brier_improvement < thresholds.min_relative_improvement
        && log_loss_improvement < thresholds.min_relative_improvement
    {
        blockers.push("holdout_improvement_below_materiality".to_string());
    }
    if evidence.challenger.ece > thresholds.max_overall_ece {
        blockers.push("holdout_ece_above_limit".to_string());
    }
    for (name, metrics) in &evidence.challenger_volatility_slices {
        if metrics.events >= thresholds.min_slice_events && metrics.ece > thresholds.max_slice_ece {
            blockers.push(format!("volatility_slice_ece_above_limit:{name}"));
        }
    }
    if evidence.challenger.auc + thresholds.max_auc_drop < evidence.current.auc {
        blockers.push("holdout_auc_drop_above_limit".to_string());
    }
    if evidence
        .current
        .high_confidence_error_rate
        .zip(evidence.challenger.high_confidence_error_rate)
        .is_some_and(|(current, challenger)| challenger > current)
    {
        blockers.push("high_confidence_error_rate_worse".to_string());
    }
    if !evidence.monotone {
        blockers.push("distance_response_not_monotone".to_string());
    }
    if evidence
        .transfer_current
        .as_ref()
        .zip(evidence.transfer_challenger.as_ref())
        .is_some_and(|(current, challenger)| {
            challenger.brier > current.brier && challenger.log_loss > current.log_loss
        })
    {
        blockers.push("transfer_brier_and_log_loss_worse".to_string());
    }
    ProbabilityRebuildGateDecision {
        accepted: blockers.is_empty(),
        blockers,
        evidence: evidence.clone(),
    }
}

fn relative_improvement(current: f64, challenger: f64) -> f64 {
    if current > 0.0 {
        (current - challenger) / current
    } else {
        0.0
    }
}
