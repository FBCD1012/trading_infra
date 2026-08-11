use std::collections::BTreeMap;

use trading_system::{
    alpha::ten_minute_m0_probability::{
        FrozenM0Feature, FrozenM0ProbabilityModelV1, M0ModelFeature, M0ModelKind,
        M0ProbabilityInput, M0TrainingSummary, encode_m0_input, predict_m0_probability,
    },
    features::ten_minute_m0_probability::{
        M0FeatureValue, M0InternalFeature, M0InternalInput, M0Lead5mFeature, M0Lead5mInput,
        M0PolyInput,
    },
};

fn internal_input(generated_at_ms: i64, z: Option<f64>) -> M0InternalInput {
    let mut values = BTreeMap::new();
    if let Some(z) = z {
        values.insert(M0InternalFeature::ZToStrike, M0FeatureValue::Numeric(z));
    }
    M0InternalInput {
        generated_at_ms,
        values,
    }
}

fn internal_model() -> FrozenM0ProbabilityModelV1 {
    FrozenM0ProbabilityModelV1 {
        schema_version: "ten-minute-m0-probability-model.v1".to_string(),
        model_version: "m0-internal-test".to_string(),
        model_kind: M0ModelKind::Internal,
        protocol_hash: "sha256:protocol".to_string(),
        trained_through_ms: 100,
        feature_specs: vec![FrozenM0Feature::Numeric {
            feature: M0ModelFeature::Internal(M0InternalFeature::ZToStrike),
            median: 0.0,
            scale: 1.0,
            knots: vec![0.0],
        }],
        coefficients: vec![0.0, 1.0, 0.5, 2.0],
        platt_intercept: 0.0,
        platt_slope: 1.0,
        training_summary: M0TrainingSummary::default(),
    }
}

#[test]
fn internal_inference_is_deterministic_and_strictly_prior() {
    let model = internal_model();
    let input = internal_input(200, Some(1.0));

    let first = predict_m0_probability(
        &model,
        M0ProbabilityInput::Internal(&input),
        input.generated_at_ms,
    )
    .expect("prediction");
    let second = predict_m0_probability(
        &model,
        M0ProbabilityInput::Internal(&input),
        input.generated_at_ms,
    )
    .expect("prediction");

    assert_eq!(first, second);
    assert_eq!(first.down_probability, 1.0 - first.up_probability);
    assert!(first.up_probability.is_finite());
    assert!(
        predict_m0_probability(
            &model,
            M0ProbabilityInput::Internal(&input),
            model.trained_through_ms,
        )
        .is_err()
    );
}

#[test]
fn numeric_encoding_marks_missing_values_explicitly() {
    let model = internal_model();
    let present = internal_input(200, Some(0.0));
    let missing = internal_input(200, None);

    let present_encoded = encode_m0_input(
        &model,
        M0ProbabilityInput::Internal(&present),
        present.generated_at_ms,
    )
    .expect("present encoding");
    let missing_encoded = encode_m0_input(
        &model,
        M0ProbabilityInput::Internal(&missing),
        missing.generated_at_ms,
    )
    .expect("missing encoding");

    assert_eq!(present_encoded, vec![1.0, 0.0, 0.0, 0.0]);
    assert_eq!(missing_encoded, vec![1.0, 0.0, 0.0, 1.0]);
}

#[test]
fn model_kind_must_match_input_channel() {
    let model = internal_model();
    let poly = M0PolyInput {
        internal: internal_input(200, Some(0.0)),
        market_up_probability: 0.61,
        probability_change_10s: None,
        probability_change_30s: None,
        spread: None,
        quote_age_ms: 100,
        window_start_alignment_ms: 0,
        settlement_alignment_ms: 0,
    };

    let error = predict_m0_probability(
        &model,
        M0ProbabilityInput::Poly(&poly),
        poly.internal.generated_at_ms,
    )
    .expect_err("Internal artifact must reject Poly channel input");

    assert!(error.to_string().contains("model kind"));
}

#[test]
fn malformed_calibration_or_coefficients_fail_closed() {
    let input = internal_input(200, Some(0.0));
    let mut model = internal_model();
    model.platt_slope = 0.0;
    assert!(
        predict_m0_probability(
            &model,
            M0ProbabilityInput::Internal(&input),
            input.generated_at_ms,
        )
        .is_err()
    );

    let mut model = internal_model();
    model.coefficients[0] = f64::NAN;
    assert!(
        predict_m0_probability(
            &model,
            M0ProbabilityInput::Internal(&input),
            input.generated_at_ms,
        )
        .is_err()
    );
}

fn lead5m_input(generated_at_ms: i64) -> M0Lead5mInput {
    M0Lead5mInput {
        internal: internal_input(generated_at_ms, Some(0.25)),
        active_leg_up_probability: 0.63,
        probability_change_10s: None,
        probability_change_30s: None,
        spread: 0.02,
        quote_age_ms: 200,
        max_quote_age_ms: 2_000,
    }
}

fn lead5m_model() -> FrozenM0ProbabilityModelV1 {
    FrozenM0ProbabilityModelV1 {
        schema_version: "ten-minute-m0-probability-model.v1".to_string(),
        model_version: "m0-lead5m-test".to_string(),
        model_kind: M0ModelKind::Lead5mChallenger,
        protocol_hash: "sha256:lead5m-protocol".to_string(),
        trained_through_ms: 100,
        feature_specs: vec![
            FrozenM0Feature::Numeric {
                feature: M0ModelFeature::Lead5m(M0Lead5mFeature::ActiveLegUpProbability),
                median: 0.5,
                scale: 0.1,
                knots: Vec::new(),
            },
            FrozenM0Feature::Numeric {
                feature: M0ModelFeature::Lead5m(M0Lead5mFeature::ProbabilityChange10s),
                median: 0.0,
                scale: 0.1,
                knots: Vec::new(),
            },
        ],
        coefficients: vec![0.0, 20.0, 0.0, 1.0, 0.0],
        platt_intercept: 0.0,
        platt_slope: 1.0,
        training_summary: M0TrainingSummary::default(),
    }
}

#[test]
fn lead5m_identity_serializes_separately_without_changing_old_kinds() {
    assert_eq!(
        serde_json::to_string(&M0ModelKind::Lead5mChallenger).unwrap(),
        "\"lead5m_challenger\""
    );
    assert_eq!(
        serde_json::from_str::<M0ModelKind>("\"internal\"").unwrap(),
        M0ModelKind::Internal
    );
    assert_eq!(
        serde_json::from_str::<M0ModelKind>("\"poly_challenger\"").unwrap(),
        M0ModelKind::PolyChallenger
    );
}

#[test]
fn lead5m_optional_changes_remain_missing_and_prediction_is_finite() {
    let model = lead5m_model();
    let input = lead5m_input(200);

    let encoded = encode_m0_input(
        &model,
        M0ProbabilityInput::Lead5m(&input),
        input.internal.generated_at_ms,
    )
    .expect("Lead5m encoding");
    assert_eq!(encoded[4], 1.0, "missing 10s change must stay explicit");

    let prediction = predict_m0_probability(
        &model,
        M0ProbabilityInput::Lead5m(&input),
        input.internal.generated_at_ms,
    )
    .expect("Lead5m prediction");
    assert!(prediction.up_probability.is_finite());
    assert!((0.0..=1.0).contains(&prediction.up_probability));
}

#[test]
fn lead5m_rejects_stale_invalid_or_poly_presented_inputs() {
    let model = lead5m_model();
    let mut stale = lead5m_input(200);
    stale.quote_age_ms = stale.max_quote_age_ms + 1;
    assert!(
        predict_m0_probability(
            &model,
            M0ProbabilityInput::Lead5m(&stale),
            stale.internal.generated_at_ms,
        )
        .unwrap_err()
        .to_string()
        .contains("quote")
    );

    let mut invalid = lead5m_input(200);
    invalid.spread = f64::NAN;
    assert!(
        predict_m0_probability(
            &model,
            M0ProbabilityInput::Lead5m(&invalid),
            invalid.internal.generated_at_ms,
        )
        .is_err()
    );

    let poly = M0PolyInput {
        internal: internal_input(200, Some(0.0)),
        market_up_probability: 0.63,
        probability_change_10s: None,
        probability_change_30s: None,
        spread: Some(0.02),
        quote_age_ms: 200,
        window_start_alignment_ms: 0,
        settlement_alignment_ms: 0,
    };
    assert!(
        predict_m0_probability(
            &model,
            M0ProbabilityInput::Poly(&poly),
            poly.internal.generated_at_ms,
        )
        .is_err()
    );
}
