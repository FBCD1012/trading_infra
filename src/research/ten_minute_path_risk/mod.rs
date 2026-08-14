mod artifact;
mod dataset;
mod metrics;
mod model;
mod training;

pub use artifact::{load_path_risk_artifact, persist_path_risk_artifact_atomic};

pub use dataset::{
    PATH_RISK_DATASET_SCHEMA_VERSION, PATH_RISK_FEATURE_NAMES, PathRiskDataset,
    PathRiskDatasetConfig, PathRiskDatasetManifest, PathRiskDatasetRow, PathRiskPathPoint,
    PathRiskPhase, PathRiskSourceProvenance, build_path_risk_dataset,
};
pub use metrics::pinball_loss;
pub use model::{
    FrozenPathRiskModel, LinearPathHead, PATH_RISK_MODEL_SCHEMA_VERSION,
    PathDistributionPrediction, PathQuantileModel, PathRiskFirstSideModel, PathRiskModelState,
    PathRiskPhaseModel, PathTouchCurveModel, PredictedPathQuantiles, PredictedTouchCurve,
    predict_path_distribution, validate_path_risk_model,
};
pub use training::{
    PATH_RISK_TRAINING_REPORT_SCHEMA_VERSION, PathRiskCoverage, PathRiskPhaseTrainingReport,
    PathRiskTrainingConfig, PathRiskTrainingOutput, PathRiskTrainingReport, PathRiskWindowSplit,
    chronological_window_split, train_path_risk_model,
};
