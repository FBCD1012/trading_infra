mod artifact;
mod dataset;
mod dynamic_features;
mod future_oos;
mod l2_sweep;
mod metrics;
mod model;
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
    chronological_window_split, train_path_risk_model,
};
