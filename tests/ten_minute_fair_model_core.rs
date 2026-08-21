use std::collections::BTreeMap;

use trading_core::{
    ten_minute_fair_value::{
        FAIR_MODEL_SCHEMA_VERSION, FairModelTrainingSummary, FrozenGamFeature,
        FrozenTenMinuteFairModel, predict_fair_probability,
    },
    ten_minute_model::{TenMinuteModelFeature, TenMinuteModelInput, TenMinuteModelValue},
};

fn frozen_model() -> FrozenTenMinuteFairModel {
    FrozenTenMinuteFairModel {
        schema_version: FAIR_MODEL_SCHEMA_VERSION.to_string(),
        model_version: "fair-core-golden".to_string(),
        protocol_hash: "sha256:golden".to_string(),
        trained_through_ms: 100,
        feature_specs: vec![FrozenGamFeature::Numeric {
            feature: TenMinuteModelFeature::ZToStrike,
            median: 0.0,
            scale: 2.0,
            knots: vec![0.0],
        }],
        coefficients: vec![0.1, 0.8, 0.4, -0.2],
        platt_intercept: -0.05,
        platt_slope: 0.9,
        training_summary: FairModelTrainingSummary {
            independent_events: 12,
            rows: 24,
            out_of_fold_rows: 8,
            raw_oof_brier: Some(0.23),
            calibrated_oof_brier: Some(0.22),
        },
        actionable_sample_minutes: vec![2, 3],
        shadow_actionable: true,
    }
}

#[test]
fn core_fair_model_preserves_serialized_contract_and_fixed_prediction() {
    let model = frozen_model();
    let serialized = serde_json::to_string(&model).expect("serialize fair model");
    assert_eq!(
        serialized,
        r#"{"schema_version":"ten-minute-fair-model.v2","model_version":"fair-core-golden","protocol_hash":"sha256:golden","trained_through_ms":100,"feature_specs":[{"kind":"numeric","feature":"z_to_strike","median":0.0,"scale":2.0,"knots":[0.0]}],"coefficients":[0.1,0.8,0.4,-0.2],"platt_intercept":-0.05,"platt_slope":0.9,"training_summary":{"independent_events":12,"rows":24,"out_of_fold_rows":8,"raw_oof_brier":0.23,"calibrated_oof_brier":0.22},"actionable_sample_minutes":[2,3],"shadow_actionable":true}"#
    );

    let input = TenMinuteModelInput {
        generated_at_ms: 180_000,
        values: BTreeMap::from([
            (
                TenMinuteModelFeature::SampleMinute,
                TenMinuteModelValue::Category("M3".to_string()),
            ),
            (
                TenMinuteModelFeature::ZToStrike,
                TenMinuteModelValue::Numeric(2.0),
            ),
        ]),
    };
    let prediction = predict_fair_probability(&model, &input).expect("predict fair probability");
    assert_eq!(prediction.raw_logit.to_bits(), 1.3_f64.to_bits());
    assert_eq!(
        prediction.up_probability.to_bits(),
        0.7539887164489482_f64.to_bits()
    );
    assert!(prediction.shadow_actionable);
}
