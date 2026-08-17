mod artifact;
mod baseline;
mod dataset;
mod dataset_v2;
mod dual_head_dataset;
mod dual_head_model;
mod dual_head_training;
mod metrics;
mod model;
mod phase_structure;
mod post_pair_dataset;
mod post_pair_model;
mod post_pair_shadow;
mod post_pair_training;
mod recovery;
mod recovery_artifact;
mod recovery_training;
mod report;
mod training;

pub use baseline::{
    M3V3BaselineArtifact, M3V3BaselineParameters, M4FrozenBaselines, M4MatchedBaselineScores,
    load_m4_frozen_baselines, score_m4_matched_baselines, validate_m3_v3_baseline,
};

pub use artifact::{
    build_m4_dataset_from_sources, persist_m4_dataset_atomic, verify_m4_source_snapshot,
};
pub use dataset::{
    M4_DATASET_SCHEMA_VERSION, M4_FEATURE_NAMES, M4Dataset, M4DatasetConfig, M4DatasetRow,
    M4SourceFile, M4SourceProvenance, build_m4_dataset_from_m2_rows, validate_m4_dataset,
};
pub use dataset_v2::{
    M4_RECOVERY_DATASET_SCHEMA_VERSION, M4RecoveryDataset, M4RecoveryDatasetKind,
    M4RecoveryDatasetPair, M4RecoveryDatasetRow, materialize_m4_recovery_datasets,
    persist_m4_recovery_datasets, validate_m4_recovery_dataset,
};
pub use dual_head_dataset::{
    M4_DUAL_HEAD_DATASET_SCHEMA_VERSION, M4DualHeadDataset, M4DualHeadDatasetKind,
    M4DualHeadDatasetPair, M4DualHeadDatasetRow, build_m4_dual_head_datasets,
    build_m4_dual_head_datasets_with_weights, validate_m4_dual_head_dataset,
};
pub use dual_head_model::{
    M4_DUAL_HEAD_MODEL_SCHEMA_VERSION, M4DualHeadLinearModel, M4DualHeadProbabilityModel,
    M4DualHeadProbabilityPrediction, fit_m4_dual_head_model, predict_m4_dual_head_probability,
    validate_m4_dual_head_model,
};
pub use dual_head_training::{
    M4_DUAL_HEAD_BLENDED_DATASET_FILE, M4_DUAL_HEAD_BLENDED_MODEL_FILE,
    M4_DUAL_HEAD_EXACT_DATASET_FILE, M4_DUAL_HEAD_EXACT_MODEL_FILE,
    M4_DUAL_HEAD_TRAINING_COMPARISON_FILE, M4DualHeadDevelopmentTraining,
    M4DualHeadTrainingComparison, M4DualHeadTrainingConfig, load_m4_dual_head_training_comparison,
    persist_m4_dual_head_training_outputs, train_m4_dual_head_recovery_comparison,
};
pub use metrics::{
    M4ProbabilityDiagnostics, M4ProbabilityMetrics, M4ReliabilityBin, M4ScoredRow,
    m4_probability_diagnostics,
};
pub use model::{
    M4_MODEL_SCHEMA_VERSION, M4FitConfig, M4ProbabilityModel, M4ProbabilityPrediction,
    fit_m4_model, predict_m4_probability, validate_m4_model,
};
pub use phase_structure::{
    M4_PHASE_STRUCTURE_REPORT_FILE, M4PhaseStructure, M4PhaseStructureComparison,
    M4PhaseStructureDevelopmentReport, M4PhaseStructureResult, M4PhaseStructureSummary,
    compare_m4_phase_structures, load_m4_phase_structure_report, persist_m4_phase_structure_report,
};
pub use post_pair_dataset::{
    M4_POST_PAIR_DATASET_SCHEMA_VERSION, M4PostPairDataset, M4PostPairDatasetConfig,
    M4PostPairDatasetManifest, M4PostPairDatasetRow, M4PostPairSource, build_m4_post_pair_dataset,
    validate_m4_post_pair_dataset,
};
pub use post_pair_model::{
    M4_POST_PAIR_MODEL_SCHEMA_VERSION, M4PostPairInferenceInput, M4PostPairModelSpec,
    M4PostPairProbabilityModel, M4PostPairProbabilityPrediction, fit_m4_post_pair_model,
    post_pair_features, predict_m4_post_pair_probability, validate_m4_post_pair_model,
};
pub use post_pair_shadow::{
    M4_POST_PAIR_SHADOW_EVENTS_FILE, M4_POST_PAIR_SHADOW_IDENTITY_FILE,
    M4_POST_PAIR_SHADOW_REPORT_FILE, M4_POST_PAIR_SHADOW_SCHEMA_VERSION,
    M4_POST_PAIR_SHADOW_STATE_FILE, M4PostPairShadowActivation, M4PostPairShadowAnchor,
    M4PostPairShadowArtifactIdentity, M4PostPairShadowEvent, M4PostPairShadowIdentity,
    M4PostPairShadowLifecycle, M4PostPairShadowReport, M4PostPairShadowSettlement,
    M4PostPairShadowSnapshot, M4PostPairShadowState, M4PostPairShadowUpdateResult,
    initialize_m4_post_pair_shadow, initialize_m4_post_pair_shadow_event,
    load_m4_post_pair_shadow_identity, load_m4_post_pair_shadow_report,
    load_m4_post_pair_shadow_state, update_m4_post_pair_shadow, update_m4_post_pair_shadow_at,
    update_m4_post_pair_shadow_event,
};
pub use post_pair_training::{
    M4_POST_PAIR_CANDIDATE_FILE, M4_POST_PAIR_DATASET_FILE, M4_POST_PAIR_RESEARCH_MODEL_FILE,
    M4_POST_PAIR_TRAINING_REPORT_FILE, M4PostPairBaselineMetrics, M4PostPairDevelopmentCandidate,
    M4PostPairTrainingConfig, M4PostPairTrainingOutput, M4PostPairTrainingReport,
    M4PostPairWalkForwardFold, load_m4_post_pair_research_model, load_m4_post_pair_training_report,
    m4_post_pair_output_paths, persist_m4_post_pair_training_outputs, train_m4_post_pair,
};
pub use recovery::{
    M4_RECOVERY_LEDGER_SCHEMA_VERSION, M4FrozenProbabilityRecovery, M4RecoveredFeatures,
    M4RecoveryAudit, M4RecoveryHead, M4RecoveryInputRow, M4RecoveryLedger, M4RecoveryLedgerRow,
    M4RecoveryMethod, M4RecoveryQuality, build_recovery_ledger,
    recover_frozen_probability_features, recovery_row_is_trainable_for_head,
    validate_recovery_ledger,
};
pub use recovery_artifact::{
    M4_RECOVERY_AUDIT_FILE, M4_RECOVERY_LEDGER_FILE, M4_RECOVERY_LEDGER_JSON_FILE,
    M4_RECOVERY_MANIFEST_FILE, M4LegacyTrainingSummary, M4RecoveryArtifactConfig,
    M4RecoveryArtifacts, M4RecoverySourceFile, M4RecoverySourceManifest, M4RecoverySources,
    build_m4_recovery_artifacts, load_m4_recovery_artifacts, verify_m4_recovery_source_snapshot,
};
pub use recovery_training::{
    M4_RECOVERY_TRAINING_COMPARISON_FILE, M4RecoveryTrainingComparison, M4RecoveryTrainingConfig,
    load_m4_recovery_training_comparison, m4_recovery_comparison_blockers,
    persist_m4_recovery_training_comparison, train_m4_recovery_comparison,
};
pub use report::{
    M4_CANDIDATE_FILE, M4_RELIABILITY_FILE, M4_TRAINING_REPORT_FILE, M4CandidateArtifact,
    M4EvaluationOutput, M4PreflightRejection, M4ReleaseRequirements, M4TrainingReport,
    evaluate_m4_holdout, load_m4_preflight_rejection, load_m4_training_report, m4_release_blockers,
    persist_m4_evaluation, persist_m4_preflight_rejection,
};
pub use training::{
    M4DevelopmentTraining, M4TrainingConfig, M4WalkForwardFold, m4_preflight_blockers,
    train_m4_development,
};
