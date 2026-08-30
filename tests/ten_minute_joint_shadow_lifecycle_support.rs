use trading_research::ten_minute_joint_shadow::{
    InputStatusV1, JOINT_SHADOW_SCHEMA, JointEvaluationV1, JointInterpretationV1,
    JointWindowInputV1, PathGeometryV1, PricingPhaseInputV1, PricingRelationV1, StrikeSurvivalV1,
};
use trading_research::ten_minute_m2::M2Phase;

pub fn evaluation_for(window: i64) -> JointEvaluationV1 {
    let phase = |phase, time, probability| PricingPhaseInputV1 {
        phase,
        model_version: "frozen".into(),
        observation_time_ms: time,
        target_settlement_ms: window + 600_000,
        up_probability: probability,
        signed_distance_to_strike_bps: 5.0,
        actionable: false,
    };
    JointEvaluationV1 {
        input: JointWindowInputV1 {
            schema_version: JOINT_SHADOW_SCHEMA.into(),
            window_start_ms: window,
            target_settlement_ms: window + 600_000,
            m2: Some(phase(M2Phase::M2, window + 120_000, 0.60)),
            m3: Some(phase(M2Phase::M3, window + 180_000, 0.65)),
            path_m2: None,
            path_m3: None,
            actionable: false,
        },
        status: InputStatusV1::Complete,
        reasons: vec![],
        pricing_relation: PricingRelationV1::StrengtheningUp,
        path_geometry: PathGeometryV1::Unavailable,
        m2_survival: StrikeSurvivalV1::PathUnavailable,
        m3_survival: StrikeSurvivalV1::PathUnavailable,
        interpretation: JointInterpretationV1::DirectionalButFragile,
        adjusted_up_probability: None,
        actionable: false,
    }
}
