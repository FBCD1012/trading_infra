use trading_research::ten_minute_m2::{
    M2DatasetRow, M2Phase, RebuiltProbabilityArtifactV1, predict_rebuilt_probability,
    validate_rebuilt_probability_artifact,
};

fn row(phase: M2Phase, z_remaining: f64, volatility_bps: f64) -> M2DatasetRow {
    M2DatasetRow {
        event_cluster_id: "rebuild-contract-event".to_string(),
        phase,
        window_start_ms: 2_000_000,
        observation_time_ms: 2_180_000,
        observation_id: "rebuild-contract-observation".to_string(),
        target_settlement_ms: 2_600_000,
        strike_price: 100_000.0,
        current_price: 100_100.0,
        distance_to_strike_bps: 10.0,
        m0_remaining_volatility_bps: volatility_bps,
        remaining_secs: phase.remaining_secs(),
        z_remaining,
        price_change_60s_bps: Some(1.0),
        actual_up: true,
    }
}

fn artifact(phase: M2Phase) -> RebuiltProbabilityArtifactV1 {
    RebuiltProbabilityArtifactV1 {
        schema_version: "ten-minute-m2-m3-probability-rebuild.v1".to_string(),
        model_version: "contract-fixture-v1".to_string(),
        protocol_hash: "fixture-protocol".to_string(),
        phase,
        trained_through_ms: 1_000_000,
        sigma_reference_bps: 15.0,
        volatility_support_bps: [5.0, 45.0],
        feature_means: [0.0, 0.0],
        feature_scales: [1.0, 1.0],
        coefficients: [0.0, 1.0, 0.0],
        temperature_intercept: 0.0,
        temperature_slope: 1.0,
        blockers: vec!["future_oos_required".to_string()],
        actionable: false,
    }
}

#[test]
fn contract_predicts_with_phase_specific_volatility_features() -> anyhow::Result<()> {
    let model = artifact(M2Phase::M3);
    validate_rebuilt_probability_artifact(&model)?;

    let prediction = predict_rebuilt_probability(&model, &row(M2Phase::M3, 0.75, 15.0))?;

    assert_eq!(
        model.schema_version,
        "ten-minute-m2-m3-probability-rebuild.v1"
    );
    assert!(prediction.up_probability > 0.5);
    assert_eq!(prediction.down_probability, 1.0 - prediction.up_probability);
    assert!(!prediction.actionable);
    Ok(())
}

#[test]
fn contract_rejects_phase_mismatch_and_invalid_probability_scale() {
    let model = artifact(M2Phase::M2);
    let error = predict_rebuilt_probability(&model, &row(M2Phase::M3, 0.5, 15.0))
        .expect_err("phase mismatch must fail");
    assert!(error.to_string().contains("phase"));

    let mut negative_temperature = model.clone();
    negative_temperature.temperature_slope = -0.1;
    let error = validate_rebuilt_probability_artifact(&negative_temperature)
        .expect_err("negative temperature slope must fail");
    assert!(error.to_string().contains("temperature"));

    let error = predict_rebuilt_probability(&model, &row(M2Phase::M2, 0.5, 0.0))
        .expect_err("non-positive volatility must fail");
    assert!(error.to_string().contains("volatility"));
}

#[test]
fn contract_rejects_non_monotone_distance_response_inside_support() {
    let mut model = artifact(M2Phase::M3);
    model.coefficients = [0.0, 0.1, 1.0];

    let error = validate_rebuilt_probability_artifact(&model)
        .expect_err("negative distance derivative at low volatility must fail");

    assert!(error.to_string().contains("monotone"));
}
