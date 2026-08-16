mod artifact;
mod dataset;

pub use artifact::{
    build_m4_dataset_from_sources, persist_m4_dataset_atomic, verify_m4_source_snapshot,
};
pub use dataset::{
    M4_DATASET_SCHEMA_VERSION, M4_FEATURE_NAMES, M4Dataset, M4DatasetConfig, M4DatasetRow,
    M4SourceFile, M4SourceProvenance, build_m4_dataset_from_m2_rows, validate_m4_dataset,
};
