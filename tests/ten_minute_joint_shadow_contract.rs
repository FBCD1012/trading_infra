use trading_research::{
    ten_minute_joint_shadow::{
        JOINT_SHADOW_SCHEMA, JointShadowPolicyV1, JointWindowInputV1, PathPhaseInputV1,
        PricingPhaseInputV1,
    },
    ten_minute_m2::M2Phase,
    ten_minute_path_risk_v2::{PathRiskV2Phase, VolatilityRegimeV1},
};

#[test]
fn frozen_policy_is_valid_and_rejects_unsafe_thresholds() {
    let policy = JointShadowPolicyV1::default();
    assert_eq!(policy.schema_version, JOINT_SHADOW_SCHEMA);
    policy.validate().unwrap();

    let mut invalid = policy.clone();
    invalid.uncertain_probability_width = 0.5;
    assert!(invalid.validate().is_err());
    let mut invalid = policy.clone();
    invalid.path_dominance_ratio = 1.0;
    assert!(invalid.validate().is_err());
    let mut invalid = policy;
    invalid.m2_max_observation_lag_ms = -1;
    assert!(invalid.validate().is_err());
}

#[test]
fn pricing_and_path_inputs_validate_causality_probability_and_quantiles() {
    pricing(M2Phase::M2, 120_000, 0.61).validate().unwrap();
    path(PathRiskV2Phase::M2, 120_000, [4.0, 8.0, 12.0])
        .validate()
        .unwrap();

    let mut invalid_probability = pricing(M2Phase::M2, 120_000, 1.01);
    assert!(invalid_probability.validate().is_err());
    invalid_probability.up_probability = f64::NAN;
    assert!(invalid_probability.validate().is_err());

    let mut actionable = pricing(M2Phase::M2, 120_000, 0.61);
    actionable.actionable = true;
    assert!(actionable.validate().is_err());

    let mut crossing = path(PathRiskV2Phase::M2, 120_000, [4.0, 3.0, 12.0]);
    assert!(crossing.validate().is_err());
    crossing.upper_bps = [4.0, f64::INFINITY, 12.0];
    assert!(crossing.validate().is_err());
}

#[test]
fn joint_window_requires_exact_ten_minute_identity_and_phase_times() {
    let window = JointWindowInputV1 {
        schema_version: JOINT_SHADOW_SCHEMA.into(),
        window_start_ms: 0,
        target_settlement_ms: 600_000,
        m2: Some(pricing(M2Phase::M2, 120_000, 0.61)),
        m3: Some(pricing(M2Phase::M3, 180_000, 0.64)),
        path_m2: Some(path(PathRiskV2Phase::M2, 120_000, [4.0, 8.0, 12.0])),
        path_m3: Some(path(PathRiskV2Phase::M3, 180_000, [3.0, 7.0, 11.0])),
        actionable: false,
    };
    window.validate(&JointShadowPolicyV1::default()).unwrap();

    let mut wrong_target = window.clone();
    wrong_target.target_settlement_ms += 1;
    assert!(
        wrong_target
            .validate(&JointShadowPolicyV1::default())
            .is_err()
    );

    let mut wrong_phase = window;
    wrong_phase.m3.as_mut().unwrap().observation_time_ms = 120_000;
    assert!(
        wrong_phase
            .validate(&JointShadowPolicyV1::default())
            .is_err()
    );
}

#[test]
fn persisted_contracts_deny_unknown_fields() {
    let json = serde_json::to_value(pricing(M2Phase::M2, 120_000, 0.61)).unwrap();
    let mut object = json.as_object().unwrap().clone();
    object.insert("unknown".into(), serde_json::json!(true));
    assert!(serde_json::from_value::<PricingPhaseInputV1>(object.into()).is_err());
}

fn pricing(phase: M2Phase, observation_time_ms: i64, up_probability: f64) -> PricingPhaseInputV1 {
    PricingPhaseInputV1 {
        phase,
        model_version: format!("{phase:?}-test"),
        observation_time_ms,
        target_settlement_ms: 600_000,
        up_probability,
        signed_distance_to_strike_bps: 6.0,
        actionable: false,
    }
}

fn path(phase: PathRiskV2Phase, observation_time_ms: i64, upper_bps: [f64; 3]) -> PathPhaseInputV1 {
    PathPhaseInputV1 {
        phase,
        source_identity_sha256: "sha256:path-test".into(),
        observation_time_ms,
        target_settlement_ms: 600_000,
        predicted_scale_bps: 5.0,
        regime: VolatilityRegimeV1::Low,
        upper_bps,
        lower_bps: [5.0, 9.0, 13.0],
        actionable: false,
    }
}
