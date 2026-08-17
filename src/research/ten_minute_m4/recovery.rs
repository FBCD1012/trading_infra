use std::collections::{BTreeMap, BTreeSet};

use anyhow::ensure;
use serde::{Deserialize, Serialize};

use crate::research::ten_minute_m2::M2Phase;

pub const M4_RECOVERY_LEDGER_SCHEMA_VERSION: &str = "ten-minute-m4-recovery-ledger.v2";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum M4RecoveryQuality {
    Rejected,
    Partial,
    Reconstructed,
    Exact,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum M4RecoveryMethod {
    Unavailable,
    FrozenProbabilityInversion,
    RawCausalSnapshot,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct M4RecoveredFeatures {
    pub z_remaining: Option<f64>,
    pub price_change_60s_bps: Option<f64>,
    pub distance_to_strike_bps: Option<f64>,
    pub remaining_volatility_bps: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4RecoveryInputRow {
    pub event_cluster_id: String,
    pub phase: M2Phase,
    pub observation_time_ms: i64,
    pub target_settlement_ms: i64,
    pub actual_up: bool,
    pub quality: M4RecoveryQuality,
    pub method: M4RecoveryMethod,
    pub source_id: String,
    pub model_version: Option<String>,
    pub features: M4RecoveredFeatures,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4RecoveryLedgerRow {
    pub event_cluster_id: String,
    pub phase: M2Phase,
    pub observation_time_ms: i64,
    pub target_settlement_ms: i64,
    pub actual_up: bool,
    pub quality: M4RecoveryQuality,
    pub method: M4RecoveryMethod,
    pub source_ids: Vec<String>,
    pub model_version: Option<String>,
    pub features: M4RecoveredFeatures,
    pub included_in_training: bool,
    pub reason: Option<String>,
    pub actionable: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct M4RecoveryAudit {
    pub known_events: usize,
    pub known_event_phases: usize,
    pub exact_event_phases: usize,
    pub reconstructed_event_phases: usize,
    pub partial_event_phases: usize,
    pub rejected_event_phases: usize,
    pub rejected_events: usize,
    pub trainable_event_phases: usize,
    pub duplicate_input_rows: usize,
    pub reason_counts: BTreeMap<String, usize>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M4RecoveryLedger {
    pub schema_version: String,
    pub rows: Vec<M4RecoveryLedgerRow>,
    pub audit: M4RecoveryAudit,
    pub actionable: bool,
}

pub fn build_recovery_ledger(inputs: &[M4RecoveryInputRow]) -> anyhow::Result<M4RecoveryLedger> {
    for input in inputs {
        validate_input(input)?;
    }

    let mut events = BTreeMap::<String, Vec<&M4RecoveryInputRow>>::new();
    for input in inputs {
        events
            .entry(input.event_cluster_id.clone())
            .or_default()
            .push(input);
    }

    let mut rows = Vec::new();
    let mut rejected_events = 0;
    let mut duplicate_input_rows = 0;
    for (event_id, event_inputs) in &events {
        let rejection = event_rejection_reason(event_inputs);
        if let Some(reason) = rejection {
            rejected_events += 1;
            let phases = event_inputs
                .iter()
                .map(|input| input.phase)
                .collect::<BTreeSet<_>>();
            for phase in phases {
                let phase_rows = event_inputs
                    .iter()
                    .copied()
                    .filter(|input| input.phase == phase)
                    .collect::<Vec<_>>();
                rows.push(rejected_row(event_id, phase, &phase_rows, reason));
            }
            continue;
        }

        let mut phases = BTreeMap::<M2Phase, Vec<&M4RecoveryInputRow>>::new();
        for input in event_inputs {
            phases.entry(input.phase).or_default().push(input);
        }
        for phase_inputs in phases.into_values() {
            let selected = phase_inputs
                .iter()
                .max_by_key(|input| input.quality)
                .expect("phase input cannot be empty");
            if phase_inputs
                .iter()
                .filter(|input| input.quality == selected.quality && same_payload(input, selected))
                .count()
                > 1
            {
                duplicate_input_rows += phase_inputs
                    .iter()
                    .filter(|input| {
                        input.quality == selected.quality && same_payload(input, selected)
                    })
                    .count()
                    - 1;
            }
            let mut source_ids = phase_inputs
                .iter()
                .map(|input| input.source_id.clone())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect::<Vec<_>>();
            source_ids.sort();
            let included_in_training = matches!(
                selected.quality,
                M4RecoveryQuality::Exact | M4RecoveryQuality::Reconstructed
            );
            rows.push(M4RecoveryLedgerRow {
                event_cluster_id: selected.event_cluster_id.clone(),
                phase: selected.phase,
                observation_time_ms: selected.observation_time_ms,
                target_settlement_ms: selected.target_settlement_ms,
                actual_up: selected.actual_up,
                quality: selected.quality,
                method: selected.method,
                source_ids,
                model_version: selected.model_version.clone(),
                features: selected.features.clone(),
                included_in_training,
                reason: selected.reason.clone(),
                actionable: false,
            });
        }
    }
    rows.sort_by(|left, right| {
        left.target_settlement_ms
            .cmp(&right.target_settlement_ms)
            .then_with(|| left.event_cluster_id.cmp(&right.event_cluster_id))
            .then_with(|| left.phase.cmp(&right.phase))
    });

    let mut audit = M4RecoveryAudit {
        known_events: events.len(),
        known_event_phases: rows.len(),
        rejected_events,
        duplicate_input_rows,
        ..M4RecoveryAudit::default()
    };
    for row in &rows {
        match row.quality {
            M4RecoveryQuality::Exact => audit.exact_event_phases += 1,
            M4RecoveryQuality::Reconstructed => audit.reconstructed_event_phases += 1,
            M4RecoveryQuality::Partial => audit.partial_event_phases += 1,
            M4RecoveryQuality::Rejected => audit.rejected_event_phases += 1,
        }
        if row.included_in_training {
            audit.trainable_event_phases += 1;
        }
        if let Some(reason) = &row.reason {
            *audit.reason_counts.entry(reason.clone()).or_default() += 1;
        }
    }
    ensure!(
        audit.known_event_phases
            == audit.exact_event_phases
                + audit.reconstructed_event_phases
                + audit.partial_event_phases
                + audit.rejected_event_phases,
        "M4 recovery audit does not reconcile"
    );

    Ok(M4RecoveryLedger {
        schema_version: M4_RECOVERY_LEDGER_SCHEMA_VERSION.to_string(),
        rows,
        audit,
        actionable: false,
    })
}

fn validate_input(input: &M4RecoveryInputRow) -> anyhow::Result<()> {
    ensure!(
        !input.event_cluster_id.is_empty(),
        "M4 recovery event id is empty"
    );
    ensure!(
        !input.source_id.is_empty(),
        "M4 recovery source id is empty"
    );
    ensure!(
        input.observation_time_ms < input.target_settlement_ms,
        "M4 recovery row is not causal"
    );
    for value in [
        input.features.z_remaining,
        input.features.price_change_60s_bps,
        input.features.distance_to_strike_bps,
        input.features.remaining_volatility_bps,
    ]
    .into_iter()
    .flatten()
    {
        ensure!(value.is_finite(), "M4 recovery feature is not finite");
    }
    if matches!(
        input.quality,
        M4RecoveryQuality::Exact | M4RecoveryQuality::Reconstructed
    ) {
        ensure!(
            input.features.z_remaining.is_some()
                && input.features.distance_to_strike_bps.is_some()
                && input
                    .features
                    .remaining_volatility_bps
                    .is_some_and(|value| value > 0.0),
            "M4 trainable recovery row lacks required features"
        );
        ensure!(
            input.reason.is_none(),
            "M4 trainable recovery row has a rejection reason"
        );
    } else {
        ensure!(
            input.reason.is_some(),
            "M4 non-training recovery row lacks a reason"
        );
    }
    Ok(())
}

fn event_rejection_reason(inputs: &[&M4RecoveryInputRow]) -> Option<&'static str> {
    let truth = inputs
        .iter()
        .map(|input| (input.target_settlement_ms, input.actual_up))
        .collect::<BTreeSet<_>>();
    if truth.len() != 1 {
        return Some("conflicting_event_truth");
    }
    for phase in [M2Phase::M2, M2Phase::M3] {
        let exact = inputs
            .iter()
            .copied()
            .filter(|input| input.phase == phase && input.quality == M4RecoveryQuality::Exact)
            .collect::<Vec<_>>();
        if let Some(first) = exact.first()
            && exact
                .iter()
                .skip(1)
                .any(|other| !same_payload(first, other))
        {
            return Some("conflicting_exact_sources");
        }
    }
    None
}

fn same_payload(left: &M4RecoveryInputRow, right: &M4RecoveryInputRow) -> bool {
    left.event_cluster_id == right.event_cluster_id
        && left.phase == right.phase
        && left.observation_time_ms == right.observation_time_ms
        && left.target_settlement_ms == right.target_settlement_ms
        && left.actual_up == right.actual_up
        && left.quality == right.quality
        && left.method == right.method
        && left.model_version == right.model_version
        && left.features == right.features
        && left.reason == right.reason
}

fn rejected_row(
    event_id: &str,
    phase: M2Phase,
    inputs: &[&M4RecoveryInputRow],
    reason: &str,
) -> M4RecoveryLedgerRow {
    let first = inputs[0];
    M4RecoveryLedgerRow {
        event_cluster_id: event_id.to_string(),
        phase,
        observation_time_ms: first.observation_time_ms,
        target_settlement_ms: first.target_settlement_ms,
        actual_up: first.actual_up,
        quality: M4RecoveryQuality::Rejected,
        method: M4RecoveryMethod::Unavailable,
        source_ids: inputs
            .iter()
            .map(|input| input.source_id.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect(),
        model_version: None,
        features: M4RecoveredFeatures::default(),
        included_in_training: false,
        reason: Some(reason.to_string()),
        actionable: false,
    }
}
