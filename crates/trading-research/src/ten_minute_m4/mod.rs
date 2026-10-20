mod dual_head_dataset;
mod dual_head_model;
mod future_oos;
mod metrics;
mod recovery;
pub use dual_head_dataset::{
    build_m4_dual_head_datasets, build_m4_dual_head_datasets_with_weights,
    validate_m4_dual_head_dataset, M4DualHeadDataset, M4DualHeadDatasetKind, M4DualHeadDatasetPair,
    M4DualHeadDatasetRow, M4_DUAL_HEAD_DATASET_SCHEMA_VERSION,
};
pub use dual_head_model::{
    fit_m4_dual_head_model, predict_m4_dual_head_probability, validate_m4_dual_head_model,
    M4DualHeadLinearModel, M4DualHeadProbabilityModel, M4DualHeadProbabilityPrediction,
    M4FitConfig, M4_DUAL_HEAD_MODEL_SCHEMA_VERSION,
};
pub use future_oos::{
    initialize_m4_future_oos, initialize_m4_future_oos_at, load_m4_future_identity,
    load_m4_future_report, load_m4_future_state, update_m4_future_oos, update_m4_future_oos_at,
    M4FutureOosEvent, M4FutureOosIdentity, M4FutureOosReport, M4FutureOosState,
    M4FutureOosUpdateResult, M4_FUTURE_EVENTS_FILE, M4_FUTURE_IDENTITY_FILE, M4_FUTURE_MODEL_FILE,
    M4_FUTURE_REPORT_FILE, M4_FUTURE_STATE_FILE,
};
pub use metrics::{
    m4_probability_diagnostics, M4ProbabilityDiagnostics, M4ProbabilityMetrics, M4ReliabilityBin,
    M4ScoredRow,
};
pub use recovery::{
    build_recovery_ledger, recover_frozen_probability_features, recovery_row_is_trainable_for_head,
    validate_recovery_ledger, M4FrozenProbabilityRecovery, M4RecoveredFeatures, M4RecoveryAudit,
    M4RecoveryHead, M4RecoveryInputRow, M4RecoveryLedger, M4RecoveryLedgerRow, M4RecoveryMethod,
    M4RecoveryQuality, M4_RECOVERY_LEDGER_SCHEMA_VERSION,
};
