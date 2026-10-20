use serde::{Deserialize, Serialize};

use crate::{
    ten_minute_m2::{M2Candidate, M2LiveEvent, M2LiveState, M2_LIVE_SCHEMA_VERSION},
    ten_minute_path_risk_v2::{
        PathRiskV2FutureOosEventV2, PathRiskV2FutureOosStateV2, PathRiskV2Phase,
        PATH_RISK_V2_RAW_PREDICTION_SCHEMA, PATH_RISK_V2_RAW_STATE_SCHEMA,
    },
};

use super::{
    classify_path_geometry, classify_pricing_relation, classify_strike_survival,
    m2_signed_distance_bps, m3_signed_distance_bps, pricing_direction, JointShadowPolicyV1,
    JointWindowInputV1, PathGeometryV1, PathPhaseInputV1, PricingDirectionV1, PricingPhaseInputV1,
    PricingRelationV1, StrikeSurvivalV1, JOINT_SHADOW_SCHEMA,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputStatusV1 {
    Complete,
    Partial,
    Awaiting,
    Unavailable,
    Invalid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputReasonV1 {
    AwaitingM2,
    AwaitingM3,
    AwaitingPathM2,
    AwaitingPathM3,
    MissingM2,
    MissingM3,
    MissingPathM2,
    MissingPathM3,
    StaleInput,
    DuplicateConflict,
    IdentityMismatch,
    PhaseMismatch,
    SettlementMismatch,
    InvalidProbability,
    InvalidPathQuantiles,
    ActionableUpstream,
    UnsupportedSchema,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JointInterpretationV1 {
    DirectionalAndProtected,
    DirectionalButFragile,
    DirectionalButExposed,
    PricingConflictPathSupportsM2,
    PricingConflictPathSupportsM3,
    PricingConflictPathNeutral,
    UncertainUpperAsymmetry,
    UncertainLowerAsymmetry,
    ExtremeTwoSidedRisk,
    InsufficientEvidence,
    InvalidJoin,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JointEvaluationV1 {
    pub input: JointWindowInputV1,
    pub status: InputStatusV1,
    pub reasons: Vec<InputReasonV1>,
    pub pricing_relation: PricingRelationV1,
    pub path_geometry: PathGeometryV1,
    pub m2_survival: StrikeSurvivalV1,
    pub m3_survival: StrikeSurvivalV1,
    pub interpretation: JointInterpretationV1,
    /// V1 deliberately has no fitted or adjusted probability.
    pub adjusted_up_probability: Option<f64>,
    pub actionable: bool,
}

pub fn join_upstream_states(
    m2_state: &M2LiveState,
    path_state: &PathRiskV2FutureOosStateV2,
    window_start_ms: i64,
    now_ms: i64,
    policy: &JointShadowPolicyV1,
) -> JointEvaluationV1 {
    let target_settlement_ms = window_start_ms + 600_000;
    let mut reasons = Vec::new();
    validate_state_headers(m2_state, path_state, now_ms, policy, &mut reasons);

    let m2_event = unique_m2_event(
        m2_state,
        window_start_ms,
        target_settlement_ms,
        &mut reasons,
    );
    let pricing_m2 =
        m2_event.and_then(|event| adapt_pricing(event, M2Candidate::M2ZOnly, &mut reasons));
    let pricing_m3 = m2_event
        .and_then(|event| adapt_pricing(event, M2Candidate::M3DistanceShadow, &mut reasons));
    let path_m2 = unique_path_event(
        path_state,
        window_start_ms,
        target_settlement_ms,
        PathRiskV2Phase::M2,
        &mut reasons,
    )
    .and_then(|event| adapt_path(event, &path_state.identity_sha256, &mut reasons));
    let path_m3 = unique_path_event(
        path_state,
        window_start_ms,
        target_settlement_ms,
        PathRiskV2Phase::M3,
        &mut reasons,
    )
    .and_then(|event| adapt_path(event, &path_state.identity_sha256, &mut reasons));

    add_absence_reason(
        &mut reasons,
        pricing_m2.is_some(),
        now_ms,
        window_start_ms + 120_000,
        policy.m2_max_observation_lag_ms,
        InputReasonV1::AwaitingM2,
        InputReasonV1::MissingM2,
    );
    add_absence_reason(
        &mut reasons,
        pricing_m3.is_some(),
        now_ms,
        window_start_ms + 180_000,
        policy.m3_max_observation_lag_ms,
        InputReasonV1::AwaitingM3,
        InputReasonV1::MissingM3,
    );
    add_absence_reason(
        &mut reasons,
        path_m2.is_some(),
        now_ms,
        window_start_ms + 120_000,
        policy.m2_max_observation_lag_ms,
        InputReasonV1::AwaitingPathM2,
        InputReasonV1::MissingPathM2,
    );
    add_absence_reason(
        &mut reasons,
        path_m3.is_some(),
        now_ms,
        window_start_ms + 180_000,
        policy.m3_max_observation_lag_ms,
        InputReasonV1::AwaitingPathM3,
        InputReasonV1::MissingPathM3,
    );
    reasons.sort_unstable();
    reasons.dedup();

    let input = JointWindowInputV1 {
        schema_version: JOINT_SHADOW_SCHEMA.into(),
        window_start_ms,
        target_settlement_ms,
        m2: pricing_m2,
        m3: pricing_m3,
        path_m2,
        path_m3,
        actionable: false,
    };
    if input.validate(policy).is_err() && !contains_invalid_reason(&reasons) {
        reasons.push(InputReasonV1::PhaseMismatch);
    }
    let status = input_status(&input, &reasons);
    evaluate(input, status, reasons, policy)
}

fn validate_state_headers(
    m2: &M2LiveState,
    path: &PathRiskV2FutureOosStateV2,
    now_ms: i64,
    policy: &JointShadowPolicyV1,
    reasons: &mut Vec<InputReasonV1>,
) {
    if m2.schema_version != M2_LIVE_SCHEMA_VERSION
        || path.schema_version != PATH_RISK_V2_RAW_STATE_SCHEMA
    {
        reasons.push(InputReasonV1::UnsupportedSchema);
    }
    if m2.identity_sha256.trim().is_empty() || path.identity_sha256.trim().is_empty() {
        reasons.push(InputReasonV1::IdentityMismatch);
    }
    if m2.actionable || path.actionable {
        reasons.push(InputReasonV1::ActionableUpstream);
    }
    if now_ms.saturating_sub(m2.updated_at_ms) > policy.source_state_stale_after_ms
        || now_ms.saturating_sub(path.updated_at_ms) > policy.source_state_stale_after_ms
    {
        reasons.push(InputReasonV1::StaleInput);
    }
}

fn unique_m2_event<'a>(
    state: &'a M2LiveState,
    window: i64,
    target: i64,
    reasons: &mut Vec<InputReasonV1>,
) -> Option<&'a M2LiveEvent> {
    let matches: Vec<_> = state
        .events
        .iter()
        .filter(|event| event.window_start_ms == window)
        .collect();
    if matches
        .iter()
        .any(|event| event.target_settlement_ms != target)
    {
        reasons.push(InputReasonV1::SettlementMismatch);
        return None;
    }
    let first = matches.first().copied()?;
    if matches.iter().skip(1).any(|event| *event != first) {
        reasons.push(InputReasonV1::DuplicateConflict);
        return None;
    }
    Some(first)
}

fn unique_path_event<'a>(
    state: &'a PathRiskV2FutureOosStateV2,
    window: i64,
    target: i64,
    phase: PathRiskV2Phase,
    reasons: &mut Vec<InputReasonV1>,
) -> Option<&'a PathRiskV2FutureOosEventV2> {
    let matches: Vec<_> = state
        .events
        .iter()
        .filter(|event| {
            event.prediction.window_start_ms == window && event.prediction.phase == phase
        })
        .collect();
    if matches
        .iter()
        .any(|event| event.prediction.target_settlement_ms != target)
    {
        reasons.push(InputReasonV1::SettlementMismatch);
        return None;
    }
    let first = matches.first().copied()?;
    if matches.iter().skip(1).any(|event| *event != first) {
        reasons.push(InputReasonV1::DuplicateConflict);
        return None;
    }
    Some(first)
}

fn adapt_pricing(
    event: &M2LiveEvent,
    wanted: M2Candidate,
    reasons: &mut Vec<InputReasonV1>,
) -> Option<PricingPhaseInputV1> {
    if event.actionable {
        reasons.push(InputReasonV1::ActionableUpstream);
        return None;
    }
    let candidate = event.candidates.get(wanted.name())?;
    if candidate.actionable || candidate.candidate != wanted {
        reasons.push(if candidate.actionable {
            InputReasonV1::ActionableUpstream
        } else {
            InputReasonV1::PhaseMismatch
        });
        return None;
    }
    let prediction = candidate.prediction.as_ref()?;
    if prediction.actionable {
        reasons.push(InputReasonV1::ActionableUpstream);
        return None;
    }
    if !prediction.up_probability.is_finite() || !(0.0..=1.0).contains(&prediction.up_probability) {
        reasons.push(InputReasonV1::InvalidProbability);
        return None;
    }
    let distance = match wanted {
        M2Candidate::M2ZOnly => prediction
            .feature_values
            .first()
            .copied()
            .ok_or(())
            .and_then(|z| {
                m2_signed_distance_bps(z, event.m0_remaining_volatility_bps).map_err(|_| ())
            }),
        M2Candidate::M3DistanceShadow => {
            m3_signed_distance_bps(&prediction.feature_values).map_err(|_| ())
        }
        M2Candidate::M2ZMomentum => return None,
    };
    let Ok(signed_distance_to_strike_bps) = distance else {
        reasons.push(InputReasonV1::InvalidProbability);
        return None;
    };
    Some(PricingPhaseInputV1 {
        phase: wanted.phase(),
        model_version: prediction.model_version.clone(),
        // The snapshot can be captured milliseconds before the phase
        // boundary.  The causal prediction decision belongs to its scheduled
        // M2/M3 boundary; keep the source snapshot timestamp in the M2 audit
        // record rather than corrupting the joint Future OOS decision time.
        observation_time_ms: prediction.scheduled_observation_ms,
        target_settlement_ms: event.target_settlement_ms,
        up_probability: prediction.up_probability,
        signed_distance_to_strike_bps,
        actionable: false,
    })
}

fn adapt_path(
    event: &PathRiskV2FutureOosEventV2,
    identity: &str,
    reasons: &mut Vec<InputReasonV1>,
) -> Option<PathPhaseInputV1> {
    let prediction = &event.prediction;
    if event.actionable || prediction.actionable {
        reasons.push(InputReasonV1::ActionableUpstream);
        return None;
    }
    if prediction.schema_version != PATH_RISK_V2_RAW_PREDICTION_SCHEMA {
        reasons.push(InputReasonV1::UnsupportedSchema);
        return None;
    }
    let input = PathPhaseInputV1 {
        phase: prediction.phase,
        source_identity_sha256: identity.into(),
        observation_time_ms: prediction.observation_time_ms,
        target_settlement_ms: prediction.target_settlement_ms,
        predicted_scale_bps: prediction.predicted_scale_bps,
        regime: prediction.regime,
        upper_bps: prediction.upper_bps,
        lower_bps: prediction.lower_bps,
        actionable: false,
    };
    if input.validate().is_err() {
        reasons.push(InputReasonV1::InvalidPathQuantiles);
        None
    } else {
        Some(input)
    }
}

#[allow(clippy::too_many_arguments)]
fn add_absence_reason(
    reasons: &mut Vec<InputReasonV1>,
    present: bool,
    now_ms: i64,
    scheduled_ms: i64,
    grace_ms: i64,
    awaiting: InputReasonV1,
    missing: InputReasonV1,
) {
    if !present {
        reasons.push(if now_ms <= scheduled_ms + grace_ms {
            awaiting
        } else {
            missing
        });
    }
}

fn contains_invalid_reason(reasons: &[InputReasonV1]) -> bool {
    reasons.iter().any(|reason| {
        matches!(
            reason,
            InputReasonV1::StaleInput
                | InputReasonV1::DuplicateConflict
                | InputReasonV1::IdentityMismatch
                | InputReasonV1::PhaseMismatch
                | InputReasonV1::SettlementMismatch
                | InputReasonV1::InvalidProbability
                | InputReasonV1::InvalidPathQuantiles
                | InputReasonV1::ActionableUpstream
                | InputReasonV1::UnsupportedSchema
        )
    })
}

fn input_status(input: &JointWindowInputV1, reasons: &[InputReasonV1]) -> InputStatusV1 {
    if contains_invalid_reason(reasons) {
        return InputStatusV1::Invalid;
    }
    let count = [
        input.m2.is_some(),
        input.m3.is_some(),
        input.path_m2.is_some(),
        input.path_m3.is_some(),
    ]
    .into_iter()
    .filter(|present| *present)
    .count();
    if count == 4 {
        InputStatusV1::Complete
    } else if reasons.iter().any(|reason| {
        matches!(
            reason,
            InputReasonV1::AwaitingM2
                | InputReasonV1::AwaitingM3
                | InputReasonV1::AwaitingPathM2
                | InputReasonV1::AwaitingPathM3
        )
    }) {
        InputStatusV1::Awaiting
    } else if count == 0 {
        InputStatusV1::Unavailable
    } else {
        InputStatusV1::Partial
    }
}

fn evaluate(
    input: JointWindowInputV1,
    status: InputStatusV1,
    reasons: Vec<InputReasonV1>,
    policy: &JointShadowPolicyV1,
) -> JointEvaluationV1 {
    let pricing_relation = classify_pricing_relation(
        input.m2.as_ref().map(|x| x.up_probability),
        input.m3.as_ref().map(|x| x.up_probability),
        policy,
    );
    let path_geometry =
        classify_path_geometry(input.path_m2.as_ref(), input.path_m3.as_ref(), policy);
    let m2_direction = input
        .m2
        .as_ref()
        .map_or(PricingDirectionV1::Uncertain, |x| {
            pricing_direction(x.up_probability, policy)
        });
    let m3_direction = input
        .m3
        .as_ref()
        .map_or(PricingDirectionV1::Uncertain, |x| {
            pricing_direction(x.up_probability, policy)
        });
    let m2_survival = input
        .m2
        .as_ref()
        .map_or(StrikeSurvivalV1::PathUnavailable, |x| {
            classify_strike_survival(
                m2_direction,
                x.signed_distance_to_strike_bps,
                input.path_m2.as_ref(),
                policy,
            )
        });
    let m3_survival = input
        .m3
        .as_ref()
        .map_or(StrikeSurvivalV1::PathUnavailable, |x| {
            classify_strike_survival(
                m3_direction,
                x.signed_distance_to_strike_bps,
                input.path_m3.as_ref(),
                policy,
            )
        });
    let interpretation = interpret(
        status,
        pricing_relation,
        path_geometry,
        m2_survival,
        m3_survival,
    );
    JointEvaluationV1 {
        input,
        status,
        reasons,
        pricing_relation,
        path_geometry,
        m2_survival,
        m3_survival,
        interpretation,
        adjusted_up_probability: None,
        actionable: false,
    }
}

fn interpret(
    status: InputStatusV1,
    pricing: PricingRelationV1,
    geometry: PathGeometryV1,
    m2: StrikeSurvivalV1,
    m3: StrikeSurvivalV1,
) -> JointInterpretationV1 {
    if status == InputStatusV1::Invalid || geometry == PathGeometryV1::Invalid {
        return JointInterpretationV1::InvalidJoin;
    }
    if status != InputStatusV1::Complete {
        return JointInterpretationV1::InsufficientEvidence;
    }
    if matches!(
        pricing,
        PricingRelationV1::FlipUpToDown | PricingRelationV1::FlipDownToUp
    ) {
        return match survival_rank(m2).cmp(&survival_rank(m3)) {
            std::cmp::Ordering::Greater => JointInterpretationV1::PricingConflictPathSupportsM2,
            std::cmp::Ordering::Less => JointInterpretationV1::PricingConflictPathSupportsM3,
            std::cmp::Ordering::Equal => JointInterpretationV1::PricingConflictPathNeutral,
        };
    }
    if pricing == PricingRelationV1::BothUncertain {
        return match geometry {
            PathGeometryV1::UpperDominant => JointInterpretationV1::UncertainUpperAsymmetry,
            PathGeometryV1::LowerDominant => JointInterpretationV1::UncertainLowerAsymmetry,
            PathGeometryV1::WideTwoSided | PathGeometryV1::Expanding => {
                JointInterpretationV1::ExtremeTwoSidedRisk
            }
            _ => JointInterpretationV1::InsufficientEvidence,
        };
    }
    match m3 {
        StrikeSurvivalV1::ProtectedP95 | StrikeSurvivalV1::ProtectedP80 => {
            JointInterpretationV1::DirectionalAndProtected
        }
        StrikeSurvivalV1::FragileP50ToP80 => JointInterpretationV1::DirectionalButFragile,
        StrikeSurvivalV1::ExposedInsideP50 | StrikeSurvivalV1::AlreadyWrongSide => {
            JointInterpretationV1::DirectionalButExposed
        }
        _ => JointInterpretationV1::InsufficientEvidence,
    }
}

fn survival_rank(value: StrikeSurvivalV1) -> u8 {
    match value {
        StrikeSurvivalV1::ProtectedP95 => 4,
        StrikeSurvivalV1::ProtectedP80 => 3,
        StrikeSurvivalV1::FragileP50ToP80 => 2,
        StrikeSurvivalV1::ExposedInsideP50 => 1,
        StrikeSurvivalV1::AlreadyWrongSide => 0,
        _ => 0,
    }
}
