use trading_system::research::ten_minute_m4::{
    M4FitConfig, M4PostPairDatasetRow, M4PostPairInferenceInput, M4PostPairModelSpec,
    fit_m4_post_pair_model, post_pair_features, predict_m4_post_pair_probability,
    validate_m4_post_pair_model,
};

#[test]
fn joint_candidate_uses_finite_clipped_phase_logits() {
    let features = post_pair_features(M4PostPairModelSpec::JointWithDisagreement, 0.0, 1.0, 0.75)
        .expect("derive clipped features");

    assert_eq!(features.len(), 3);
    assert!(features.iter().all(|value| value.is_finite()));
    assert!(features[2].abs() <= 1.0);
}

#[test]
fn prediction_after_training_cutoff_is_research_only() {
    let rows = training_rows();
    let model = fit_m4_post_pair_model(
        "sha256:dataset",
        &rows,
        M4PostPairModelSpec::M2ZAndM3,
        &M4FitConfig::default(),
    )
    .expect("fit post-pair model");
    validate_m4_post_pair_model(&model).expect("validate post-pair model");
    let prediction = predict_m4_post_pair_probability(
        &model,
        &M4PostPairInferenceInput {
            event_cluster_id: "future-event".to_string(),
            activated_at_ms: model.training_cutoff_ms + 1,
            m2_z_up_probability: Some(0.55),
            m2_momentum_up_probability: None,
            m3_up_probability: Some(0.60),
            actionable: false,
        },
    )
    .expect("predict future event");

    assert!((0.0..=1.0).contains(&prediction.up_probability));
    assert_eq!(prediction.down_probability, 1.0 - prediction.up_probability);
    assert!(!prediction.actionable);
}

#[test]
fn prediction_at_or_before_training_cutoff_is_rejected() {
    let rows = training_rows();
    let model = fit_m4_post_pair_model(
        "sha256:dataset",
        &rows,
        M4PostPairModelSpec::M2MomentumAndM3,
        &M4FitConfig::default(),
    )
    .expect("fit post-pair model");
    let error = predict_m4_post_pair_probability(
        &model,
        &M4PostPairInferenceInput {
            event_cluster_id: "leaking-event".to_string(),
            activated_at_ms: model.training_cutoff_ms,
            m2_z_up_probability: None,
            m2_momentum_up_probability: Some(0.55),
            m3_up_probability: Some(0.60),
            actionable: false,
        },
    )
    .expect_err("reject non-causal prediction");

    assert!(error.to_string().contains("strictly causal"));
}

fn training_rows() -> Vec<M4PostPairDatasetRow> {
    [
        ("event-1", 1_000_000, 0.20, 0.25, 0.30, false),
        ("event-2", 2_000_000, 0.35, 0.40, 0.45, false),
        ("event-3", 3_000_000, 0.65, 0.60, 0.55, true),
        ("event-4", 4_000_000, 0.80, 0.75, 0.70, true),
    ]
    .into_iter()
    .map(
        |(event, activated, z, momentum, m3, actual_up)| M4PostPairDatasetRow {
            event_cluster_id: event.to_string(),
            activated_at_ms: activated,
            target_settlement_ms: activated + 600_000,
            strike_price: 64_000.0,
            settlement_price: if actual_up { 64_100.0 } else { 63_900.0 },
            activation_price_source_id: format!("{event}-activation"),
            settlement_price_source_id: format!("{event}-settlement"),
            m2_observation_time_ms: activated - 60_000,
            m3_observation_time_ms: activated,
            m2_z_model_version: "m2-z".to_string(),
            m2_momentum_model_version: "m2-momentum".to_string(),
            m3_model_version: "m3".to_string(),
            m2_z_up_probability: z,
            m2_momentum_up_probability: momentum,
            m3_up_probability: m3,
            actual_up,
            session: "asia".to_string(),
            volatility_regime: "low".to_string(),
            actionable: false,
        },
    )
    .collect()
}
