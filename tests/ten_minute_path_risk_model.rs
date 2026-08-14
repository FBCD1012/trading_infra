use trading_system::research::ten_minute_path_risk::{
    FrozenPathRiskModel, LinearPathHead, PathQuantileModel, PathRiskFirstSideModel,
    PathRiskModelState, PathRiskPhase, PathRiskPhaseModel, PathTouchCurveModel,
    predict_path_distribution, validate_path_risk_model,
};

#[test]
fn prediction_is_direction_neutral_monotone_and_non_crossing() {
    let model = frozen_model();
    let prediction =
        predict_path_distribution(&model, PathRiskPhase::Seconds120, &[Some(0.2), None])
            .expect("predict path distribution");

    assert!(prediction.upper_excursion.p50 <= prediction.upper_excursion.p80);
    assert!(prediction.upper_excursion.p80 <= prediction.upper_excursion.p95);
    assert!(prediction.lower_excursion.p50 <= prediction.lower_excursion.p80);
    assert!(prediction.lower_excursion.p80 <= prediction.lower_excursion.p95);
    assert!(prediction.upper_time.p50 <= prediction.upper_time.p80);
    assert!(prediction.upper_time.p95 <= 480_000.0);

    assert!(
        prediction.upper_touch.probability_at(4.0).unwrap()
            >= prediction.upper_touch.probability_at(10.0).unwrap()
    );
    assert!(
        prediction.lower_touch.probability_at(4.0).unwrap()
            >= prediction.lower_touch.probability_at(10.0).unwrap()
    );
    let probability_sum = prediction.first_upper_probability
        + prediction.first_lower_probability
        + prediction.neither_probability;
    assert!((probability_sum - 1.0).abs() < 1e-12);
    assert!(!prediction.actionable);

    let serialized = serde_json::to_string(&prediction).expect("serialize prediction");
    assert!(!serialized.contains("settlement_direction"));
    assert!(!serialized.contains("up_probability"));
    assert!(!serialized.contains("down_probability"));
    assert!(!serialized.contains("majority"));
}

#[test]
fn touch_probability_interpolates_and_clamps_to_learned_curve() {
    let prediction = predict_path_distribution(
        &frozen_model(),
        PathRiskPhase::Seconds120,
        &[Some(0.0), Some(0.0)],
    )
    .expect("predict path distribution");
    let curve = prediction.upper_touch;

    assert_eq!(curve.probability_at(1.0).unwrap(), curve.probabilities[0]);
    assert_eq!(
        curve.probability_at(100.0).unwrap(),
        *curve.probabilities.last().unwrap()
    );
    let between = curve.probability_at(7.5).unwrap();
    assert!(between <= curve.probabilities[0]);
    assert!(between >= *curve.probabilities.last().unwrap());
    assert!(curve.probability_at(f64::NAN).is_err());
}

#[test]
fn validation_fails_closed_on_actionable_or_malformed_models() {
    let mut actionable = frozen_model();
    actionable.actionable = true;
    assert!(validate_path_risk_model(&actionable).is_err());

    let mut bad_scale = frozen_model();
    bad_scale.phase_models[0].feature_scales[0] = 0.0;
    assert!(validate_path_risk_model(&bad_scale).is_err());

    let mut bad_touch = frozen_model();
    bad_touch.phase_models[0].upper_touch.barriers_bps = vec![5.0, 4.0, 8.0];
    assert!(validate_path_risk_model(&bad_touch).is_err());

    let mut bad_coefficients = frozen_model();
    bad_coefficients.phase_models[0]
        .upper_excursion
        .p50
        .coefficients
        .pop();
    assert!(validate_path_risk_model(&bad_coefficients).is_err());
}

fn frozen_model() -> FrozenPathRiskModel {
    FrozenPathRiskModel {
        schema_version: "ten-minute-path-risk-model.v1".into(),
        model_version: "path-risk-test.v1".into(),
        training_cutoff_ms: 1_800_000_000_000,
        source_identity_sha256: "sha256:test".into(),
        phase_models: vec![phase_model(PathRiskPhase::Seconds120, 480_000)],
        state: PathRiskModelState::CollectingOos,
        blockers: vec!["future OOS not complete".into()],
        actionable: false,
    }
}

fn phase_model(phase: PathRiskPhase, horizon_ms: i64) -> PathRiskPhaseModel {
    PathRiskPhaseModel {
        phase,
        horizon_ms,
        feature_names: vec!["return_60s".into(), "flow_decay".into()],
        feature_means: vec![0.0, 0.0],
        feature_scales: vec![1.0, 2.0],
        material_move_bps: 4.5,
        upper_excursion: quantiles(8.0, 4.0, 12.0),
        lower_excursion: quantiles(6.0, 10.0, 15.0),
        upper_time: quantiles(200_000.0, 100_000.0, 600_000.0),
        lower_time: quantiles(120_000.0, 240_000.0, 400_000.0),
        upper_touch: PathTouchCurveModel {
            barriers_bps: vec![4.0, 8.0, 14.0],
            logit_heads: vec![constant_head(1.4), constant_head(2.0), constant_head(-1.0)],
        },
        lower_touch: PathTouchCurveModel {
            barriers_bps: vec![3.0, 7.0, 13.0],
            logit_heads: vec![constant_head(1.0), constant_head(0.2), constant_head(-1.4)],
        },
        first_side: PathRiskFirstSideModel {
            upper: constant_head(0.0),
            lower: constant_head(1.0),
            neither: constant_head(-1.0),
        },
        actionable: false,
    }
}

fn quantiles(p50: f64, p80: f64, p95: f64) -> PathQuantileModel {
    PathQuantileModel {
        p50: constant_head(p50),
        p80: constant_head(p80),
        p95: constant_head(p95),
    }
}

fn constant_head(intercept: f64) -> LinearPathHead {
    LinearPathHead {
        intercept,
        coefficients: vec![0.0; 4],
    }
}
