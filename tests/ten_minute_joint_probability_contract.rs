use trading_research::ten_minute_joint_probability::{
    JOINT_PROBABILITY_SCHEMA_V1, JointProbabilityArtifactV1, JointProbabilityRowV1,
    JointProbabilitySourceTierV1, JointProbabilityTrainingProgress, format_joint_training_progress,
    joint_probability_features,
};

fn valid_row() -> JointProbabilityRowV1 {
    JointProbabilityRowV1 {
        schema_version: JOINT_PROBABILITY_SCHEMA_V1.into(),
        event_id: "joint:1200000".into(),
        window_start_ms: 1_200_000,
        target_settlement_ms: 1_800_000,
        m2_observation_ms: 1_320_000,
        m3_observation_ms: 1_380_000,
        m2_up_probability: 0.61,
        m3_up_probability: 0.64,
        m2_upper_p80_bps: 12.0,
        m2_lower_p80_bps: 9.0,
        m2_predicted_scale_bps: 4.0,
        m3_upper_p80_bps: 10.0,
        m3_lower_p80_bps: 11.0,
        m3_predicted_scale_bps: 3.5,
        volatility_regime: "medium".into(),
        actual_up: true,
        source_tier: JointProbabilitySourceTierV1::HistoricalReconstructed,
        actionable: false,
    }
}

fn valid_artifact() -> JointProbabilityArtifactV1 {
    JointProbabilityArtifactV1 {
        schema_version: JOINT_PROBABILITY_SCHEMA_V1.into(),
        model_version: "joint-probability-v1-test".into(),
        protocol_hash: "sha256:test".into(),
        trained_through_ms: 1_200_000,
        feature_names: JointProbabilityArtifactV1::FEATURE_NAMES
            .iter()
            .map(|value| (*value).to_string())
            .collect(),
        feature_means: vec![0.0; JointProbabilityArtifactV1::FEATURE_NAMES.len() - 1],
        feature_scales: vec![1.0; JointProbabilityArtifactV1::FEATURE_NAMES.len() - 1],
        coefficients: vec![0.0; JointProbabilityArtifactV1::FEATURE_NAMES.len()],
        source_tier: JointProbabilitySourceTierV1::HistoricalReconstructed,
        blockers: vec!["historical_reconstructed_not_future_oos".into()],
        actionable: false,
    }
}

#[test]
fn contracts_accept_causal_reconstructed_rows_and_research_artifacts() {
    valid_row().validate().unwrap();
    valid_artifact().validate().unwrap();
}

#[test]
fn contracts_reject_noncausal_invalid_or_actionable_inputs() {
    let mut row = valid_row();
    row.m3_observation_ms = row.target_settlement_ms;
    assert!(row.validate().is_err());

    let mut row = valid_row();
    row.m2_predicted_scale_bps = 0.0;
    assert!(row.validate().is_err());

    let mut row = valid_row();
    row.actionable = true;
    assert!(row.validate().is_err());

    let mut artifact = valid_artifact();
    artifact.trained_through_ms = 0;
    assert!(artifact.validate().is_err());

    let mut artifact = valid_artifact();
    artifact.blockers.clear();
    assert!(artifact.validate().is_err());

    let mut artifact = valid_artifact();
    artifact.actionable = true;
    assert!(artifact.validate().is_err());
}

#[test]
fn reconstructed_rows_allow_two_second_asof_lag_but_future_oos_does_not() {
    let mut reconstructed = valid_row();
    reconstructed.m2_observation_ms = reconstructed.window_start_ms + 118_001;
    reconstructed.m3_observation_ms = reconstructed.window_start_ms + 178_001;
    reconstructed.validate().unwrap();

    let mut too_early = reconstructed.clone();
    too_early.m2_observation_ms = too_early.window_start_ms + 117_999;
    assert!(too_early.validate().is_err());

    let mut future = reconstructed;
    future.source_tier = JointProbabilitySourceTierV1::FutureOos;
    assert!(future.validate().is_err());
}

#[test]
fn joint_rows_treat_zero_path_p80_as_neutral_but_reject_negative_paths() {
    let mut one_sided_zero = valid_row();
    one_sided_zero.m3_lower_p80_bps = 0.0;
    one_sided_zero.validate().unwrap();

    let mut both_zero = valid_row();
    both_zero.m3_upper_p80_bps = 0.0;
    both_zero.m3_lower_p80_bps = 0.0;
    both_zero.validate().unwrap();
    let features = joint_probability_features(&both_zero).unwrap();
    assert_eq!(features[3], 0.0);
    assert!(features.iter().all(|value| value.is_finite()));

    let mut negative = valid_row();
    negative.m2_upper_p80_bps = -0.1;
    let error = negative.validate().unwrap_err().to_string();
    assert!(error.contains("M2 P80"), "unexpected error: {error}");
}

#[test]
fn joint_features_do_not_read_the_realized_direction() {
    let mut up = valid_row();
    up.actual_up = true;
    let mut down = up.clone();
    down.actual_up = false;
    assert_eq!(
        joint_probability_features(&up).unwrap(),
        joint_probability_features(&down).unwrap()
    );
}

#[test]
fn progress_reports_fold_stage_and_monotonic_completion() {
    let first = JointProbabilityTrainingProgress::new(1, 3, "路径模型");
    let last = JointProbabilityTrainingProgress::new(3, 3, "写入结果");
    assert_eq!(first.completed_steps, 1);
    assert_eq!(last.completed_steps, 3);
    assert!(last.fraction() > first.fraction());
    assert!(last.render().contains("3/3"));
    assert!(last.render().contains("写入结果"));
}

#[test]
fn progress_line_includes_live_elapsed_seconds_and_operation() {
    let progress = JointProbabilityTrainingProgress::new(1, 6, "第1折：训练 PathRisk P80");
    let rendered = format_joint_training_progress(&progress, 17);
    assert!(rendered.contains("17s"));
    assert!(rendered.contains("训练 PathRisk P80"));
}
