mod artifact;
mod dataset;
mod dynamic_features;
mod future_oos;
mod l2_sweep;
mod metrics;
mod model;
mod reconstructed_pretrain;
mod shape_calibration;
mod structural_sweep;
mod training;

pub use artifact::{load_path_risk_artifact, persist_path_risk_artifact_atomic};

pub use dataset::{
    PATH_RISK_DATASET_SCHEMA_VERSION, PATH_RISK_FEATURE_NAMES, PathRiskDataset,
    PathRiskDatasetConfig, PathRiskDatasetManifest, PathRiskDatasetRow, PathRiskPathPoint,
    PathRiskPhase, PathRiskSourceProvenance, build_path_risk_dataset,
};
pub use dynamic_features::{
    DynamicPathFeatureRecipe, DynamicPathFeatureRow, DynamicPathFeatureVector,
    DynamicPathPricePoint, derive_dynamic_path_features,
};
pub use future_oos::{
    PATH_RISK_COVERAGE_SETTLEMENTS_FILE, PATH_RISK_IDENTITY_FILE, PATH_RISK_OOS_REPORT_FILE,
    PATH_RISK_PREDICTIONS_FILE, PATH_RISK_RUNTIME_SCHEMA_VERSION, PATH_RISK_RUNTIME_STATE_FILE,
    PATH_RISK_SETTLEMENTS_FILE, PATH_RISK_STRUCTURAL_FROZEN_ARTIFACT_FILE, PathRiskFutureConfig,
    PathRiskFutureUpdateResult, PathRiskLiveAnchor, PathRiskLiveLifecycle, PathRiskLiveSnapshot,
    PathRiskOosReport, PathRiskPhaseOosReport, PathRiskRuntimeEvent, PathRiskRuntimeIdentity,
    PathRiskRuntimePhaseState, PathRiskRuntimePrediction, PathRiskRuntimeSettlement,
    PathRiskRuntimeState, advance_path_risk_runtime_event,
    advance_path_risk_structural_runtime_event, build_path_risk_oos_report,
    initialize_path_risk_future_oos, initialize_path_risk_runtime_event,
    initialize_path_risk_structural_future_oos, initialize_path_risk_structural_future_oos_at,
    load_path_risk_oos_report, load_path_risk_runtime_identity, load_path_risk_runtime_state,
    settle_path_risk_runtime_event, update_path_risk_future_oos, update_path_risk_future_oos_at,
};
pub use l2_sweep::{
    PATH_RISK_L2_SWEEP_SCHEMA_VERSION, PathRiskL2Candidate, PathRiskL2PairwiseDifference,
    PathRiskL2SweepOutput, persist_path_risk_l2_sweep_atomic, train_path_risk_l2_sweep,
};
pub use metrics::pinball_loss;
pub use model::{
    FrozenPathRiskModel, LinearPathHead, PATH_RISK_MODEL_SCHEMA_VERSION,
    PathDistributionPrediction, PathQuantileModel, PathRiskFirstSideModel, PathRiskModelState,
    PathRiskPhaseModel, PathTouchCurveModel, PredictedPathQuantiles, PredictedTouchCurve,
    predict_path_distribution, validate_path_risk_model,
};
pub use reconstructed_pretrain::{
    RECONSTRUCTED_PATH_PROTOCOL_VERSION, load_reconstructed_path_risk_dataset,
};
pub use shape_calibration::{
    ExcursionCalibrationSample, ExcursionQuantileOffsets, PATH_SHAPE_CALIBRATION_SCHEMA_VERSION,
    PathShapeCalibrationConfig, PathShapeCalibrationFoldReport, PathShapeCalibrationOutput,
    PathShapeCalibrationPhaseReport, PathShapeCalibrationSlice, PathShapePhaseCalibration,
    apply_excursion_calibration, evaluate_path_shape_calibration_folds,
    fit_excursion_calibration_offsets, path_shape_calibration_selection_blockers,
    persist_path_shape_calibration_atomic, plan_path_shape_calibration_slice,
    train_path_shape_calibration,
};
pub use structural_sweep::{
    PATH_RISK_STRUCTURAL_SWEEP_SCHEMA_VERSION, PathRiskFeatureRecipe,
    PathRiskStructuralCandidateOutput, PathRiskStructuralFold, PathRiskStructuralFoldReport,
    PathRiskStructuralPhaseReport, PathRiskStructuralSweepOutput, PathRiskStructuralTrainingConfig,
    PathRiskVariantKind, load_path_risk_structural_candidate,
    path_risk_structural_selection_blockers, persist_path_risk_structural_sweep_atomic,
    plan_path_risk_structural_folds, predict_path_risk_structural_candidate,
    train_path_risk_structural_candidate, train_path_risk_structural_sweep,
    transform_path_risk_features,
};
pub use training::{
    PATH_RISK_TRAINING_REPORT_SCHEMA_VERSION, PathRiskCoverage, PathRiskPhaseTrainingReport,
    PathRiskTrainingConfig, PathRiskTrainingOutput, PathRiskTrainingReport, PathRiskWindowSplit,
    chronological_window_split, train_path_risk_model, train_path_risk_model_with_blockers,
};

#[cfg(test)]
mod reconstructed_pretrain_contract_tests {
    use std::{fs, path::PathBuf, time::SystemTime};

    use super::*;

    fn temporary_file(name: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        std::env::temp_dir().join(format!(
            "path-risk-{name}-{}-{nonce}.json",
            std::process::id()
        ))
    }

    fn dataset_json(actionable: bool, duplicate: bool) -> String {
        let event = |id: &str, start: i64| {
            serde_json::json!({
                "event_cluster_id": id,
                "window_start_ms": start,
                "target_settlement_ms": start + 600_000,
                "source_quality": "reconstructed",
                "actionable": false,
                "phases": {
                    "m2": phase("m2", start + 119_900, 101.0, 480_100),
                    "m3": phase("m3", start + 179_900, 102.0, 420_100)
                }
            })
        };
        let mut events = vec![event("event-1", 1_200_000)];
        if duplicate {
            events.push(event("event-duplicate", 1_200_000));
        }
        serde_json::json!({
            "schema_version": "ten_minute_binance_vision_path_replay.v1",
            "source_quality": "reconstructed",
            "actionable": actionable,
            "events": events
        })
        .to_string()
    }

    fn phase(name: &str, observation_ms: i64, price: f64, final_offset: i64) -> serde_json::Value {
        serde_json::json!({
            "phase": name,
            "observation_time_ms": observation_ms,
            "current_price": price,
            "price_change_bps": {"10": 1.0, "30": 2.0, "60": 3.0, "180": 4.0},
            "max_up_bps": 5.0,
            "max_down_bps": 2.0,
            "max_up_offset_ms": 1_000,
            "max_down_offset_ms": 2_000,
            "path_points": [
                {"offset_ms": 0, "return_bps": 0.0},
                {"offset_ms": final_offset, "return_bps": 1.0}
            ]
        })
    }

    #[test]
    fn reconstructed_loader_preserves_live_feature_shape_without_fabricating_liquidity() {
        let path = temporary_file("valid");
        fs::write(&path, dataset_json(false, false)).expect("write fixture");

        let dataset = load_reconstructed_path_risk_dataset(&path).expect("load dataset");

        fs::remove_file(path).ok();
        assert_eq!(dataset.manifest.independent_windows, 1);
        assert_eq!(dataset.rows.len(), 2);
        assert_eq!(dataset.rows[0].feature_names, PATH_RISK_FEATURE_NAMES);
        assert_eq!(
            dataset.rows[0].feature_values,
            vec![
                Some(1.0),
                Some(2.0),
                Some(3.0),
                Some(4.0),
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None
            ]
        );
        assert!(!dataset.rows[0].actionable);
    }

    #[test]
    fn reconstructed_loader_rejects_actionable_dataset() {
        let path = temporary_file("actionable");
        fs::write(&path, dataset_json(true, false)).expect("write fixture");

        let error = load_reconstructed_path_risk_dataset(&path).expect_err("must reject");

        fs::remove_file(path).ok();
        assert!(error.to_string().contains("non-actionable"));
    }

    #[test]
    fn reconstructed_loader_rejects_duplicate_windows() {
        let path = temporary_file("duplicate");
        fs::write(&path, dataset_json(false, true)).expect("write fixture");

        let error = load_reconstructed_path_risk_dataset(&path).expect_err("must reject");

        fs::remove_file(path).ok();
        assert!(error.to_string().contains("duplicate"));
    }
}
