mod artifact;
mod calibration_v3;
mod dataset;
mod future_oos;
mod live_shadow;
mod metrics;
mod model;
mod probability_rebuild;
mod reconstructed_pretrain;
mod training;

pub use artifact::{
    load_m2_dataset, load_m2_model, persist_m2_dataset_atomic, persist_m2_model_atomic,
    persist_m2_report_atomic,
};
pub use calibration_v3::{
    build_m3_v3_future_report, calibrate_m3_probability, calibrate_m3_v3_1_probability,
    fit_m3_v3_1_from_v2_source, fit_m3_v3_1_method, fit_m3_v3_1_nested, fit_m3_v3_calibrator,
    fit_m3_v3_from_v2_source, freeze_m3_v3_1_calibration_artifact,
    freeze_m3_v3_calibration_artifact, initialize_m3_v3_future_oos, load_m3_v3_future_report,
    load_m3_v3_future_state, m3_v3_1_candidate_blockers, m3_v3_future_release_blockers,
    update_m3_v3_future_oos, validate_m3_v3_1_calibration_artifact,
    validate_m3_v3_calibration_artifact, M3V31BetaParameters, M3V31CalibrationArtifact,
    M3V31CalibrationMethod, M3V31CandidateEvaluation, M3V31MethodSpec, M3V31NestedConfig,
    M3V31NestedFitOutput, M3V31NestedTrainingReport, M3V31OuterFold, M3V31PiecewiseParameters,
    M3V31ReliabilityBin, M3V3CalibrationArtifact, M3V3CalibrationParameters, M3V3FitConfig,
    M3V3FitOutput, M3V3FutureEvent, M3V3FutureGateEvidence, M3V3FutureIdentity, M3V3FutureInterval,
    M3V3FutureReadiness, M3V3FutureReport, M3V3FutureRequirements, M3V3FutureState,
    M3V3FutureUpdateResult, M3V3OofFold, M3V3TrainingReport, M3_V3_1_CALIBRATION_SCHEMA_VERSION,
    M3_V3_1_CANDIDATE_FILE, M3_V3_1_TRAINING_REPORT_FILE, M3_V3_CALIBRATION_SCHEMA_VERSION,
    M3_V3_CANDIDATE_FILE, M3_V3_FUTURE_EVENTS_FILE, M3_V3_FUTURE_IDENTITY_FILE,
    M3_V3_FUTURE_LOCK_FILE, M3_V3_FUTURE_REPORT_FILE, M3_V3_FUTURE_STATE_FILE,
    M3_V3_TRAINING_REPORT_FILE,
};
pub use dataset::{
    build_m2_dataset, M2Dataset, M2DatasetConfig, M2DatasetManifest, M2DatasetRow, M2Phase,
    M2SourceProvenance, M2_DATASET_SCHEMA_VERSION,
};
pub use future_oos::{
    build_m2_future_identity, build_m2_future_report, initialize_m2_future_oos,
    load_m2_future_report, load_m2_future_state, m2_future_release_blockers, score_m2_future_rows,
    update_m2_future_oos, update_m2_future_oos_with_dataset, M2FutureBaselineMetrics,
    M2FutureCandidateReport, M2FutureConfig, M2FutureEvent, M2FutureGateEvidence, M2FutureIdentity,
    M2FutureInterval, M2FutureModelIdentity, M2FutureReadiness, M2FutureReport,
    M2FutureRequirements, M2FutureState, M2FutureUpdateResult, M2_FUTURE_EVENTS_FILE,
    M2_FUTURE_FEATURE_LEDGER_FILE, M2_FUTURE_REPORT_FILE, M2_FUTURE_STATE_FILE,
};
pub use live_shadow::{
    initialize_m2_live_event, load_latest_m2_live_anchor, load_m2_live_snapshots,
    load_m2_live_state, reconcile_m2_live_settlement, update_m2_live_event, update_m2_live_shadow,
    update_m2_live_shadow_at, M2LiveAnchor, M2LiveCandidateState, M2LiveEvent, M2LiveLifecycle,
    M2LiveOutcome, M2LivePrediction, M2LiveResult, M2LiveSettlement, M2LiveSnapshot, M2LiveState,
    M2LiveUpdateResult, M2_LIVE_EVENTS_FILE, M2_LIVE_SCHEMA_VERSION, M2_LIVE_STATE_FILE,
};
pub use metrics::{m2_probability_metrics, M2ProbabilityMetrics};
pub use model::{
    candidate_feature_names, freeze_m2_model, predict_m2_probability, validate_m2_model,
    FrozenM2ProbabilityModel, M2Candidate, M2ModelState, M2ModelTrainingSummary,
    M2ProbabilityPrediction, M2_MODEL_SCHEMA_VERSION,
};
pub use probability_rebuild::{
    evaluate_probability_rebuild_gates, fit_rebuilt_phase_probability,
    persist_probability_rebuild_report_atomic, predict_rebuilt_probability,
    run_probability_rebuild, validate_rebuilt_phase_probability,
    validate_rebuilt_probability_artifact, ProbabilityRebuildCalibrationChoice,
    ProbabilityRebuildGateDecision, ProbabilityRebuildGateEvidence,
    ProbabilityRebuildGateThresholds, ProbabilityRebuildPhaseFit, ProbabilityRebuildRunOutput,
    ProbabilityRebuildRunReportV1, ProbabilityRebuildTrainingConfig,
    ProbabilityRebuildValidationConfig, ProbabilityRebuildValidationFold,
    ProbabilityRebuildValidationOutput, ProbabilityRebuildValidationReport,
    RebuiltProbabilityArtifactV1, RebuiltProbabilityPrediction,
    PROBABILITY_REBUILD_REPORT_SCHEMA_VERSION, PROBABILITY_REBUILD_SCHEMA_VERSION,
};
pub use reconstructed_pretrain::{
    load_reconstructed_pretraining_rows, pretrain_reconstructed_candidates,
    ReconstructedCandidatePretraining, ReconstructedMetricSlices, ReconstructedPretrainingInput,
    ReconstructedPretrainingOutput, ReconstructedPretrainingPolicy,
    RECONSTRUCTED_PRETRAIN_PROTOCOL_VERSION,
};
pub use training::{
    chronological_event_split, m2_release_blockers, train_m2_candidate, M2CandidateTrainingOutput,
    M2CandidateTrainingReport, M2Coverage, M2EventSplit, M2GateEvidence, M2TrainingConfig,
    M2WalkForwardFold,
};
