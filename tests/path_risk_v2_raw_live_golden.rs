//! Opt-in read-only audit against a user's immutable V1 artifact and recorded
//! predictions. This is numerical compatibility evidence, not new Future OOS.
use std::{collections::BTreeMap, fs, path::PathBuf};

use serde_json::Value;
use trading_infra::storage::csv::parse_line;
use trading_research::ten_minute_path_risk_v2::{
    PathRiskV2LiveInputV1, PathRiskV2LivePredictionV1, V2VolatilityHeadOutput,
    predict_path_risk_v2_raw_live,
};

#[test]
#[ignore = "requires PATH_RISK_V2_GOLDEN_OOS_DIR and PATH_RISK_V2_GOLDEN_FEATURE_TAPE"]
fn raw_only_matches_recorded_live_predictions_bit_for_bit() {
    let root = PathBuf::from(std::env::var_os("PATH_RISK_V2_GOLDEN_OOS_DIR").unwrap());
    let tape = PathBuf::from(std::env::var_os("PATH_RISK_V2_GOLDEN_FEATURE_TAPE").unwrap());
    let model_bytes = fs::read(root.join("frozen/path_risk_v2_volatility_head_v1.json")).unwrap();
    let mut artifact: V2VolatilityHeadOutput = serde_json::from_slice(&model_bytes).unwrap();
    // Demonstrate independence from the corrections, not just from their display.
    artifact
        .coverage_calibration
        .phase_side_calibrations
        .clear();
    let ledger = fs::read_to_string(root.join("path_risk_v2_future_oos_events_v1.csv")).unwrap();
    let mut recorded = BTreeMap::<String, PathRiskV2LivePredictionV1>::new();
    for line in ledger.lines().skip(1) {
        let fields = parse_line(line);
        assert_eq!(fields.len(), 9);
        let prediction = serde_json::from_str(&fields[7]).unwrap();
        assert!(recorded.insert(fields[0].clone(), prediction).is_none());
    }
    assert!(!recorded.is_empty(), "golden ledger must not be empty");
    let features = fs::read_to_string(tape).unwrap();
    let mut compared = 0;
    let mut phases = std::collections::BTreeSet::new();
    for line in features.lines().skip(1) {
        let fields = parse_line(line);
        assert_eq!(fields.len(), 11);
        let Some(expected) = recorded.get(&fields[0]) else {
            continue;
        };
        assert_eq!(fields[7], "accepted");
        let mut input: Value = serde_json::from_str(&fields[9]).unwrap();
        input["event_cluster_id"] = fields[0].clone().into();
        input["phase"] = fields[3].clone().into();
        input["window_start_ms"] = fields[2].parse::<i64>().unwrap().into();
        input["target_settlement_ms"] = fields[5].parse::<i64>().unwrap().into();
        input["remaining_volatility_bps"] = fields[6].parse::<f64>().unwrap().into();
        let input: PathRiskV2LiveInputV1 = serde_json::from_value(input).unwrap();
        let actual = predict_path_risk_v2_raw_live(&artifact, &input).unwrap();
        assert_eq!(
            actual.upper_bps.map(f64::to_bits),
            expected.raw_upper_bps.map(f64::to_bits),
            "{} upper",
            fields[0]
        );
        assert_eq!(
            actual.lower_bps.map(f64::to_bits),
            expected.raw_lower_bps.map(f64::to_bits),
            "{} lower",
            fields[0]
        );
        assert_eq!(
            actual.predicted_scale_bps.to_bits(),
            expected.predicted_scale_bps.to_bits()
        );
        assert_eq!(actual.regime, expected.regime);
        assert_eq!(actual.observation_time_ms, expected.observation_time_ms);
        assert_eq!(actual.target_settlement_ms, expected.target_settlement_ms);
        assert!(!actual.actionable);
        phases.insert(actual.phase);
        compared += 1;
    }
    assert_eq!(
        compared,
        recorded.len(),
        "every captured prediction needs its input"
    );
    assert_eq!(phases.len(), 2, "audit both M2 and M3");
    println!(
        "Bit-identical raw quantiles for {compared} recorded phase predictions; no labels used, no files written."
    );
}
