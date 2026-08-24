mod boosting;
mod calibration;
mod coverage;
mod coverage_training;
mod dataset;
mod quantile;
mod regime;
mod scale;
mod split;
mod volatility;
mod volatility_head;

pub use boosting::{
    QuantileBoostConfig, QuantileBoostModel, QuantileStump, fit_quantile_boosted_stumps,
};
pub use calibration::{
    PathCalibrationObservationV1, PathRiskV2CoverageCalibrationV1, PathSideV1,
    PhaseSideCalibrationV1, QuantileCorrectionV1, RegimeQuantileCorrectionV1,
    calibrate_path_quantiles, fit_path_risk_v2_coverage_calibration,
};
pub use coverage::{
    CoverageIntervalV1, PathQuantileCoverageMetricsV1, PathQuantileObservationV1,
    audit_path_quantile_coverage,
};
pub use coverage_training::{V2CoverageComparisonV1, V2CoverageTrainingReportV1};
pub use dataset::{
    PATH_RISK_V2_DATASET_SCHEMA_VERSION, PathRiskV2Dataset, PathRiskV2HistoricalVariation,
    PathRiskV2Phase, PathRiskV2Row, load_path_risk_v2_historical_dataset,
};
pub use quantile::{
    LinearQuantileModelV2, fit_linear_quantile, pinball_loss_v2, project_non_crossing_quantiles,
};
pub use regime::{
    PhaseVolatilityRegimeBoundariesV1, VolatilityRegimeV1, classify_phase_regime,
    fit_phase_regime_boundaries,
};
pub use scale::{
    RemainingVolatilityScaleModel, VolatilityScaleKind, fit_remaining_volatility_scale,
    predict_remaining_volatility_bps,
};
pub use split::{PathRiskV2WindowSplit, chronological_v2_window_split};
pub use volatility::{RealizedVariationV1, realized_variation};
pub use volatility_head::{
    FittedQuantileModelV2, PathRiskV2LiveInputV1, PathRiskV2LivePredictionV1, V2PathQuantileModels,
    V2PhaseVolatilityModel, V2VolatilityHeadOutput, V2VolatilityPhaseReport,
    V2VolatilityTrainingConfig, V2VolatilityTrainingReport, predict_path_risk_v2_live,
    predict_path_risk_v2_row, train_v2_volatility_head,
};
