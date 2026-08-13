mod dataset;
mod model;

pub use dataset::{
    M2Dataset, M2DatasetConfig, M2DatasetManifest, M2DatasetRow, M2Phase, M2SourceProvenance,
    build_m2_dataset,
};
pub use model::{
    FrozenM2ProbabilityModel, M2_MODEL_SCHEMA_VERSION, M2Candidate, M2ModelState,
    M2ModelTrainingSummary, M2ProbabilityPrediction, candidate_feature_names, freeze_m2_model,
    predict_m2_probability, validate_m2_model,
};
