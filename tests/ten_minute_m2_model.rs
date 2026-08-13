use trading_system::research::ten_minute_m2::{
    M2Candidate, M2DatasetRow, M2ModelState, M2Phase, candidate_feature_names, freeze_m2_model,
    predict_m2_probability,
};

#[test]
fn candidate_feature_contracts_are_frozen_and_internal_only() {
    assert_eq!(
        candidate_feature_names(M2Candidate::M2ZOnly),
        &["z_remaining"]
    );
    assert_eq!(
        candidate_feature_names(M2Candidate::M2ZMomentum),
        &["z_remaining", "price_change_60s_bps"]
    );
    assert_eq!(
        candidate_feature_names(M2Candidate::M3DistanceShadow),
        &["distance_to_strike_bps"]
    );
    for candidate in M2Candidate::ALL {
        assert!(!candidate.name().contains("poly"));
    }
}

#[test]
fn preprocessing_is_fit_from_training_rows_and_prediction_is_deterministic() {
    let rows = vec![
        row(1_000, M2Phase::M2, 1.0, 10.0),
        row(2_000, M2Phase::M2, 3.0, 14.0),
    ];
    let first = freeze_m2_model(
        M2Candidate::M2ZMomentum,
        "protocol-v1",
        500_000,
        &rows,
        vec![0.0, 1.0, 0.0],
        0.03,
    )
    .expect("freeze model");
    let second = freeze_m2_model(
        M2Candidate::M2ZMomentum,
        "protocol-v1",
        500_000,
        &rows,
        vec![0.0, 1.0, 0.0],
        0.03,
    )
    .expect("freeze model again");

    assert_eq!(
        first.feature_names,
        vec!["z_remaining", "price_change_60s_bps"]
    );
    assert_eq!(first.feature_means, vec![2.0, 12.0]);
    assert_eq!(first.feature_scales, vec![1.0, 2.0]);
    assert_eq!(first.model_version, second.model_version);
    assert_eq!(
        serde_json::to_vec(&first).unwrap(),
        serde_json::to_vec(&second).unwrap()
    );
    assert!(!first.actionable);
    assert_eq!(first.state, M2ModelState::CollectingOos);

    let prediction =
        predict_m2_probability(&first, &row(600_000, M2Phase::M2, 3.0, 12.0)).expect("predict");
    assert!((prediction.up_probability - 0.731_058_578_630_004_9).abs() < 1e-12);
    assert!((prediction.down_probability - (1.0 - prediction.up_probability)).abs() < 1e-12);
    assert!(!prediction.actionable);
}

#[test]
fn inference_rejects_incompatible_or_non_causal_inputs() {
    let training = vec![
        row(1_000, M2Phase::M2, -1.0, 1.0),
        row(2_000, M2Phase::M2, 1.0, 2.0),
    ];
    let model = freeze_m2_model(
        M2Candidate::M2ZOnly,
        "protocol-v1",
        500_000,
        &training,
        vec![0.0, 1.0],
        0.01,
    )
    .expect("freeze model");

    let mut bad_schema = model.clone();
    bad_schema.schema_version = "unknown".to_string();
    assert!(predict_m2_probability(&bad_schema, &row(600_000, M2Phase::M2, 0.0, 0.0)).is_err());

    let mut bad_features = model.clone();
    bad_features.feature_names = vec!["distance_to_strike_bps".to_string()];
    assert!(predict_m2_probability(&bad_features, &row(600_000, M2Phase::M2, 0.0, 0.0)).is_err());

    assert!(predict_m2_probability(&model, &row(500_000, M2Phase::M2, 0.0, 0.0)).is_err());

    let mut non_finite = row(600_000, M2Phase::M2, f64::NAN, 0.0);
    non_finite.z_remaining = f64::NAN;
    assert!(predict_m2_probability(&model, &non_finite).is_err());

    assert!(predict_m2_probability(&model, &row(600_000, M2Phase::M3, 0.0, 0.0)).is_err());
}

#[test]
fn freezing_rejects_wrong_feature_width_and_missing_momentum() {
    let rows = vec![
        row(1_000, M2Phase::M2, 1.0, 10.0),
        row(2_000, M2Phase::M2, 2.0, 20.0),
    ];
    assert!(
        freeze_m2_model(
            M2Candidate::M2ZOnly,
            "protocol-v1",
            500_000,
            &rows,
            vec![0.0, 1.0, 2.0],
            0.01,
        )
        .is_err()
    );

    let mut missing = rows;
    missing[1].price_change_60s_bps = None;
    assert!(
        freeze_m2_model(
            M2Candidate::M2ZMomentum,
            "protocol-v1",
            500_000,
            &missing,
            vec![0.0, 1.0, 1.0],
            0.01,
        )
        .is_err()
    );
}

fn row(observation_time_ms: i64, phase: M2Phase, z_remaining: f64, momentum: f64) -> M2DatasetRow {
    M2DatasetRow {
        event_cluster_id: format!("event-{observation_time_ms}"),
        phase,
        window_start_ms: observation_time_ms - phase_offset(phase),
        observation_time_ms,
        observation_id: format!("observation-{observation_time_ms}"),
        target_settlement_ms: observation_time_ms + 480_000,
        strike_price: 100.0,
        current_price: 100.0,
        distance_to_strike_bps: z_remaining * 10.0,
        m0_remaining_volatility_bps: 10.0,
        remaining_secs: if phase == M2Phase::M2 { 480 } else { 420 },
        z_remaining,
        price_change_60s_bps: Some(momentum),
        actual_up: z_remaining >= 0.0,
    }
}

fn phase_offset(phase: M2Phase) -> i64 {
    if phase == M2Phase::M2 {
        120_000
    } else {
        180_000
    }
}
