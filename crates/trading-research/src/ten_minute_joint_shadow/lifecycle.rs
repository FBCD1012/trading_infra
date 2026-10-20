use anyhow::ensure;
use serde::{Deserialize, Serialize};

use crate::oos_kernel::serialized_sha256_prefixed;
use crate::ten_minute_m2::M2LiveOutcome;

use super::{
    InputReasonV1, InputStatusV1, JointEvaluationV1, JointShadowPolicyV1, JOINT_SHADOW_SCHEMA,
};

pub const JOINT_SHADOW_STATE_SCHEMA: &str = "ten_minute_pricing_path_joint_shadow_state.v1";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JointShadowIdentityV1 {
    pub schema_version: String,
    pub m2_identity_sha256: String,
    pub path_identity_sha256: String,
    pub policy: JointShadowPolicyV1,
    pub identity_sha256: String,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JointShadowEventV1 {
    pub record_id: String,
    pub first_observed_at_ms: i64,
    pub last_updated_at_ms: i64,
    pub evaluation: JointEvaluationV1,
    pub settlement: Option<JointSettlementV1>,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JointSettlementV1 {
    pub target_settlement_ms: i64,
    pub settlement_time_ms: i64,
    pub outcome: M2LiveOutcome,
    pub m2_max_up_bps: f64,
    pub m2_max_down_bps: f64,
    pub m3_max_up_bps: f64,
    pub m3_max_down_bps: f64,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JointShadowStateV1 {
    pub schema_version: String,
    pub identity_sha256: String,
    pub identity: JointShadowIdentityV1,
    pub updated_at_ms: i64,
    pub events: Vec<JointShadowEventV1>,
    pub actionable: bool,
}

pub fn initialize_joint_shadow_state(
    m2_identity_sha256: &str,
    path_identity_sha256: &str,
    policy: &JointShadowPolicyV1,
    now_ms: i64,
) -> anyhow::Result<JointShadowStateV1> {
    policy.validate()?;
    ensure!(
        !m2_identity_sha256.trim().is_empty()
            && !path_identity_sha256.trim().is_empty()
            && now_ms >= 0,
        "invalid joint shadow identity inputs"
    );
    let mut identity = JointShadowIdentityV1 {
        schema_version: JOINT_SHADOW_SCHEMA.into(),
        m2_identity_sha256: m2_identity_sha256.into(),
        path_identity_sha256: path_identity_sha256.into(),
        policy: policy.clone(),
        identity_sha256: String::new(),
        actionable: false,
    };
    identity.identity_sha256 = identity_hash(&identity)?;
    Ok(JointShadowStateV1 {
        schema_version: JOINT_SHADOW_STATE_SCHEMA.into(),
        identity_sha256: identity.identity_sha256.clone(),
        identity,
        updated_at_ms: now_ms,
        events: Vec::new(),
        actionable: false,
    })
}

pub fn validate_joint_shadow_state(state: &JointShadowStateV1) -> anyhow::Result<()> {
    ensure!(
        state.schema_version == JOINT_SHADOW_STATE_SCHEMA
            && state.identity.schema_version == JOINT_SHADOW_SCHEMA
            && state.identity.identity_sha256 == identity_hash(&state.identity)?
            && state.identity_sha256 == state.identity.identity_sha256
            && !state.identity.actionable
            && !state.actionable,
        "invalid joint shadow state identity"
    );
    let mut previous = None;
    for event in &state.events {
        ensure!(
            !event.actionable
                && !event.evaluation.actionable
                && event.evaluation.adjusted_up_probability.is_none()
                && event.record_id == record_id(&event.evaluation)
                && previous.is_none_or(|value| value < event.evaluation.input.window_start_ms),
            "invalid joint shadow event"
        );
        event.evaluation.input.validate(&state.identity.policy)?;
        if let Some(settlement) = &event.settlement {
            ensure!(
                !settlement.actionable
                    && settlement.target_settlement_ms
                        == event.evaluation.input.target_settlement_ms
                    && settlement.settlement_time_ms >= settlement.target_settlement_ms
                    && [
                        settlement.m2_max_up_bps,
                        settlement.m2_max_down_bps,
                        settlement.m3_max_up_bps,
                        settlement.m3_max_down_bps,
                    ]
                    .into_iter()
                    .all(|value| value.is_finite() && value >= 0.0),
                "invalid joint shadow settlement"
            );
        }
        previous = Some(event.evaluation.input.window_start_ms);
    }
    Ok(())
}

pub fn upsert_joint_evaluation(
    state: &mut JointShadowStateV1,
    evaluation: JointEvaluationV1,
    now_ms: i64,
) -> anyhow::Result<bool> {
    validate_joint_shadow_state(state)?;
    ensure!(
        now_ms >= state.updated_at_ms
            && !evaluation.actionable
            && evaluation.adjusted_up_probability.is_none(),
        "invalid joint shadow update"
    );
    evaluation.input.validate(&state.identity.policy)?;
    let id = record_id(&evaluation);
    if let Some(existing) = state.events.iter_mut().find(|event| event.record_id == id) {
        if existing.evaluation == evaluation {
            return Ok(false);
        }
        let replaces_historical_stale_invalid = existing.evaluation.status
            == InputStatusV1::Invalid
            && existing.settlement.is_none()
            && existing
                .evaluation
                .reasons
                .contains(&InputReasonV1::StaleInput)
            && !evaluation.reasons.contains(&InputReasonV1::StaleInput);
        let previous_rank = lifecycle_rank(existing.evaluation.status);
        let next_rank = lifecycle_rank(evaluation.status);
        if !replaces_historical_stale_invalid {
            ensure!(
                next_rank >= previous_rank,
                "joint shadow lifecycle regression"
            );
            ensure!(
                existing.evaluation.status != InputStatusV1::Complete,
                "completed joint shadow prediction changed"
            );
        }
        existing.evaluation = evaluation;
        existing.last_updated_at_ms = now_ms;
    } else {
        state.events.push(JointShadowEventV1 {
            record_id: id,
            first_observed_at_ms: now_ms,
            last_updated_at_ms: now_ms,
            evaluation,
            settlement: None,
            actionable: false,
        });
        state
            .events
            .sort_by_key(|event| event.evaluation.input.window_start_ms);
    }
    state.updated_at_ms = now_ms;
    validate_joint_shadow_state(state)?;
    Ok(true)
}

pub fn attach_joint_settlement(
    state: &mut JointShadowStateV1,
    window_start_ms: i64,
    settlement: JointSettlementV1,
    now_ms: i64,
) -> anyhow::Result<bool> {
    validate_joint_shadow_state(state)?;
    ensure!(
        now_ms >= state.updated_at_ms,
        "joint shadow clock moved backwards"
    );
    let event = state
        .events
        .iter_mut()
        .find(|event| event.evaluation.input.window_start_ms == window_start_ms)
        .ok_or_else(|| anyhow::anyhow!("joint shadow settlement has no prediction"))?;
    ensure!(
        event.evaluation.status == InputStatusV1::Complete
            && settlement.target_settlement_ms == event.evaluation.input.target_settlement_ms
            && !settlement.actionable,
        "joint shadow settlement mismatch"
    );
    if let Some(existing) = &event.settlement {
        ensure!(existing == &settlement, "joint shadow settlement changed");
        return Ok(false);
    }
    event.settlement = Some(settlement);
    event.last_updated_at_ms = now_ms;
    state.updated_at_ms = now_ms;
    validate_joint_shadow_state(state)?;
    Ok(true)
}

fn identity_hash(identity: &JointShadowIdentityV1) -> anyhow::Result<String> {
    let mut unsigned = identity.clone();
    unsigned.identity_sha256.clear();
    serialized_sha256_prefixed(&unsigned)
}

fn record_id(evaluation: &JointEvaluationV1) -> String {
    format!(
        "joint:{}:{}",
        evaluation.input.window_start_ms, evaluation.input.target_settlement_ms
    )
}

fn lifecycle_rank(status: InputStatusV1) -> u8 {
    match status {
        InputStatusV1::Awaiting | InputStatusV1::Unavailable => 0,
        InputStatusV1::Partial => 1,
        InputStatusV1::Complete => 2,
        InputStatusV1::Invalid => 3,
    }
}
