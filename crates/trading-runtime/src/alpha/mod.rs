pub mod assessment;
pub mod cross_market_fusion;
pub mod cross_market_probability;
pub mod expectancy;
pub mod liquidity;
pub mod matchers;
pub mod metadata;
pub mod poly_markov;
pub mod position;
pub mod registry;
pub mod retail_trap;
pub mod rule;
pub mod rules;
pub mod ten_minute_fair_value;
pub mod ten_minute_m0_probability;
pub mod ten_minute_pricing;
pub mod timing;
pub mod types;
pub mod window_event;

pub use assessment::{AlphaFinalAssessment, AlphaFinalGrade, assess_alpha_decision};
pub use cross_market_fusion::{
    CROSS_MARKET_FUSION_SCHEMA_VERSION, FrozenCrossMarketFusionModelV1, FrozenFusionValidation,
    FrozenLikelihoodTable, FusedProbabilityV1, FusionFilterStateV1, FusionObservationV1,
    load_frozen_cross_market_fusion_model, update_fused_probability,
};
pub use cross_market_probability::{
    ConsensusCalibrationConfig, ConsensusCalibrationObservation, CrossMarketAction,
    CrossMarketDecision, CrossMarketInput, CrossMarketState, CrossMarketThresholds,
    DirectionalContractQuote, FairProbabilityContext, FairProbabilityEstimatorConfig,
    FusedResearchGuidance, FusedResearchGuidanceInput, MarketConsensusEstimate, OrderBookEvidence,
    ProbabilityEstimate, ProbabilityQuality, ProbabilityRelationshipState, RawTenMinuteConsensus,
    SettledProbabilityObservation, TargetProbabilityKind, TargetProbabilityPoint,
    build_raw_ten_minute_consensus, calibrate_market_consensus, estimate_fair_probability,
    evaluate_cross_market_probability, evaluate_fused_research_guidance,
    normalize_binary_probability,
};
pub use liquidity::{confirm_alpha_liquidity, confirm_alpha_liquidity_with_wall_v2};
pub use metadata::{AlphaRuleMetadata, alpha_rule_metadata};
pub use poly_markov::{
    DistanceState, FrozenPolyMarkovModelV1, FrozenTransitionTable, MarkovLeg,
    POLY_MARKOV_SCHEMA_VERSION, PolyMarkovObservation, PolyPathProjectionV1,
    load_frozen_poly_markov_model, project_poly_path,
};
pub use position::build_alpha_position_plan;
pub use registry::{
    AlphaRegistry, evaluate_all_alpha_candidates_with_config, evaluate_alpha_candidates,
    evaluate_alpha_candidates_with_config, evaluate_alpha_signal,
    evaluate_alpha_signal_with_config, select_best_alpha_decision,
    select_best_alpha_decision_for_stage, select_best_alpha_decision_for_stage_with_wall_v2,
    select_best_alpha_decision_with_wall_v2,
};
pub use retail_trap::{RetailTrapAssessment, RetailTrapSide, assess_retail_trap};
pub use rule::{AlphaContext, AlphaRule, AlphaRuleConfig};
pub use ten_minute_fair_value::{
    FAIR_MODEL_SCHEMA_VERSION, FairModelTrainingSummary, FairProbabilityPrediction,
    FrozenGamFeature, FrozenTenMinuteFairModel, encode_model_input, load_frozen_fair_model,
    predict_fair_probability, sigmoid,
};
pub use ten_minute_m0_probability::{
    FrozenM0Feature, FrozenM0ProbabilityModelV1, M0CandidateFamily, M0ModelFeature, M0ModelKind,
    M0ProbabilityInput, M0ProbabilityPrediction, M0TrainingSummary, encode_m0_feature_specs,
    encode_m0_input, predict_m0_probability, validate_m0_model,
};
pub use ten_minute_pricing::{
    BinanceTenMinuteProbabilityV1, TenMinuteCrossMarketFeaturesV1, TenMinuteOrderBookFeaturesV1,
    TenMinutePricingContextV1, TenMinutePricingEstimateV1, build_binance_ten_minute_probability,
    estimate_pricing_probability, estimate_structural_probability, project_order_book_features,
    structural_up_probability_from_z,
};
pub use timing::{AlphaTimingAssessment, AlphaTimingState, assess_alpha_timing};
pub use types::{
    AlphaCandidate, AlphaDecision, AlphaExpectancyGrade, AlphaLiquidityConfirmation,
    AlphaPositionPlan, AlphaRuleId, AlphaSignal,
};
pub use window_event::{
    ALPHA_WINDOW_MS, AlphaTriggerKey, AlphaTriggerRelation, AlphaWindowEvent,
    AlphaWindowEventTracker, AlphaWindowObservation, AlphaWindowTrigger, StagedAlphaCandidate,
    aligned_window_end_ms, aligned_window_start_ms, alpha_trigger_id, alpha_window_event_id,
};
