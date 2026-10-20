//! Canonical trade context and typed optional local depth. No bookDepth features.
use crate::{
    dynamic_joint_live::features::path120,
    historical_walkforward::RawWindow,
    joint_microstructure_rebuild::candidate_v3::{base_features, JointInput},
    observable_depth_dataset::MatchingBase,
    observable_depth_training::{context_names, DatasetRow},
    raw_joint_model::{fusion_predict, Window},
    raw_path_model::PhaseRow,
};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceTier {
    PublicEventTime,
    LocalReceiptReplay,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AvailableRow {
    pub source: EvidenceTier,
    pub row: DatasetRow,
}

pub fn context_from_parts(input: &JointInput, t120: &[f64], t180: &[f64]) -> Result<Vec<f64>> {
    ensure!(
        t120.len() == 27 && t180.len() == 27 && t120.iter().chain(t180).all(|v| v.is_finite()),
        "AVAILABLE_TRADE_SHAPE"
    );
    let mut context = base_features(input)?.values;
    context.extend(t180);
    context.extend(t120);
    context.extend(t180.iter().zip(t120).map(|(a, b)| a - b));
    ensure!(
        context.len() == context_names().len(),
        "AVAILABLE_CONTEXT_SHAPE"
    );
    Ok(context)
}

/// Shared live protocol: only frozen prefix observations, never outcome fields.
pub fn context_from_prediction(
    base: &crate::fixed_joint_oos::FrozenJoint,
    p: &crate::fixed_joint_oos::Prediction,
) -> Result<Vec<f64>> {
    ensure!(p.phases.len() == 2, "TRADE_PHASE_COUNT");
    for (s, phase) in p.phases.iter().zip([120, 180]) {
        ensure!(
            s.phase == phase
                && s.feature_as_of_ms == p.window_start_ms + phase * 1000
                && (s.feature_as_of_ms + 1000..=s.feature_as_of_ms + 2000)
                    .contains(&s.available_at_ms)
                && s.available_at_ms <= p.prediction_time_ms
                && s.maximum_received_at_ms <= s.input_received_at_ms
                && s.source_generated_at_ms <= s.input_received_at_ms
                && s.input_received_at_ms <= s.available_at_ms,
            "TRADE_PHASE_CLOCK"
        );
    }
    let flow = |i: usize| -> Result<&[f64]> {
        let s = &p.phases[i];
        ensure!(s.dynamic_trade_rejection.is_none(), "TRADE_PHASE_REJECTED");
        s.dynamic_trade_features
            .as_deref()
            .context("TRADE_PHASE_MISSING")
    };
    let input = JointInput {
        window_start_ms: p.window_start_ms,
        target_ms: p.target_settlement_ms,
        original_probability: p.interactive_probability,
        p2: p.p2,
        p3: p.p3,
        path: p
            .path_features
            .clone()
            .try_into()
            .map_err(|_| anyhow::anyhow!("TRADE_PATH_WIDTH"))?,
        path_phase120: path120(&base.path, &p.phases[0].features)?
            .try_into()
            .map_err(|_| anyhow::anyhow!("TRADE_PATH120_WIDTH"))?,
    };
    context_from_parts(&input, flow(0)?, flow(1)?)
}

pub fn reconstruct_public(
    raw: &RawWindow,
    t120: &[f64],
    t180: &[f64],
    base: &MatchingBase,
) -> Result<AvailableRow> {
    let inference = base.inference();
    ensure!(
        raw.window_start_ms > inference.cutoff_ms,
        "AVAILABLE_FUTURE_BASE"
    );
    let phase = |elapsed, features: Vec<f64>| PhaseRow {
        event_id: raw.event_id.clone(),
        window_start_ms: raw.window_start_ms,
        target_settlement_ms: raw.target_settlement_ms,
        elapsed_seconds: elapsed,
        features,
        collector_protocol: "public_archive_event_time_reconstruction".into(),
        collector_build_sha: String::new(),
        up_bps: 0.,
        down_bps: 0.,
        actionable: false,
    };
    // Future excursion labels are deliberately not copied into inference input.
    let w = Window {
        event_id: raw.event_id.clone(),
        m2: phase(120, raw.m2_features.clone()),
        m3: phase(180, raw.m3_features.clone()),
        actual_up: raw.actual_up,
    };
    let evidence =
        inference
            .path
            .evidence(inference.m2, inference.m3, &w, raw.m0_volatility_bps)?;
    let probability = fusion_predict(inference.joint, std::slice::from_ref(&evidence), true)?[0];
    let input = JointInput {
        window_start_ms: raw.window_start_ms,
        target_ms: raw.target_settlement_ms,
        original_probability: probability,
        p2: evidence.p2,
        p3: evidence.p3,
        path: evidence
            .path
            .try_into()
            .map_err(|_| anyhow::anyhow!("AVAILABLE_PATH_WIDTH"))?,
        path_phase120: path120(inference.path, &raw.m2_features)?
            .try_into()
            .map_err(|_| anyhow::anyhow!("AVAILABLE_PATH120_WIDTH"))?,
    };
    Ok(AvailableRow {
        source: EvidenceTier::PublicEventTime,
        row: DatasetRow {
            window_start_ms: input.window_start_ms,
            target_ms: input.target_ms,
            outcome: usize::from(!raw.actual_up),
            base: probability,
            context: context_from_parts(&input, t120, t180)?,
            depth: None,
            depth_rejection: Some("PUBLIC_ARCHIVE_HAS_NO_EXACT_LOCAL_DEPTH".into()),
        },
    })
}

pub fn merge_sources(
    public: Vec<AvailableRow>,
    local: Vec<AvailableRow>,
) -> Result<(Vec<AvailableRow>, Vec<Value>)> {
    let mut rows = BTreeMap::new();
    let mut overlap = vec![];
    for (group, tier) in [
        (public, EvidenceTier::PublicEventTime),
        (local, EvidenceTier::LocalReceiptReplay),
    ] {
        let mut seen = std::collections::BTreeSet::new();
        for item in group {
            ensure!(
                item.source == tier && seen.insert(item.row.window_start_ms),
                "AVAILABLE_DUPLICATE_OR_SOURCE_TIER"
            );
            ensure!(
                tier != EvidenceTier::PublicEventTime || item.row.depth.is_none(),
                "PUBLIC_EXACT_DEPTH_FORBIDDEN"
            );
            if let Some(old) = rows.insert(item.row.window_start_ms, item.clone()) {
                let old: AvailableRow = old;
                ensure!(
                    old.source == EvidenceTier::PublicEventTime
                        && item.source == EvidenceTier::LocalReceiptReplay,
                    "AVAILABLE_DUPLICATE_TIER"
                );
                // Source precedence is declared before labels; disagreement is audited, not a label-based selection rule.
                overlap.push(json!({"window_start_ms":item.row.window_start_ms,"selected":"local_receipt_replay",
                    "public_base":old.row.base,"local_base":item.row.base,"labels_agree":old.row.outcome==item.row.outcome,
                    "context_max_absolute_delta":old.row.context.iter().zip(&item.row.context).map(|(a,b)|(a-b).abs()).fold(0.,f64::max)}));
            }
        }
    }
    Ok((rows.into_values().collect(), overlap))
}
