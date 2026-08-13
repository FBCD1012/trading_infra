mod dataset;
mod metrics;
mod model;
mod training;

pub use dataset::{
    M2Dataset, M2DatasetConfig, M2DatasetManifest, M2DatasetRow, M2Phase, M2SourceProvenance,
    build_m2_dataset,
};
pub use metrics::{M2ProbabilityMetrics, m2_probability_metrics};
pub use model::{
    FrozenM2ProbabilityModel, M2_MODEL_SCHEMA_VERSION, M2Candidate, M2ModelState,
    M2ModelTrainingSummary, M2ProbabilityPrediction, candidate_feature_names, freeze_m2_model,
    predict_m2_probability, validate_m2_model,
};
pub use training::{
    M2CandidateTrainingOutput, M2CandidateTrainingReport, M2Coverage, M2EventSplit, M2GateEvidence,
    M2TrainingConfig, M2WalkForwardFold, chronological_event_split, m2_release_blockers,
    train_m2_candidate,
};
