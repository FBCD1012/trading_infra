mod artifact;
mod dataset;
mod model;

pub use artifact::{
    build_m4_dataset_from_sources, persist_m4_dataset_atomic, verify_m4_source_snapshot,
};
pub use dataset::{
    M4_DATASET_SCHEMA_VERSION, M4_FEATURE_NAMES, M4Dataset, M4DatasetConfig, M4DatasetRow,
    M4SourceFile, M4SourceProvenance, build_m4_dataset_from_m2_rows, validate_m4_dataset,
};
pub use model::{
    M4_MODEL_SCHEMA_VERSION, M4FitConfig, M4ProbabilityModel, M4ProbabilityPrediction,
    fit_m4_model, predict_m4_probability, validate_m4_model,
};
