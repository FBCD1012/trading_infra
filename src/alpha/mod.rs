pub mod assessment;
pub mod cross_market_probability;
pub mod expectancy;
pub mod liquidity;
pub mod matchers;
pub mod metadata;
pub mod position;
pub mod registry;
pub mod retail_trap;
pub mod rule;
pub mod rules;
pub mod timing;
pub mod types;

pub use assessment::{AlphaFinalAssessment, AlphaFinalGrade, assess_alpha_decision};
pub use cross_market_probability::{
    ConsensusCalibrationConfig, ConsensusCalibrationObservation, CrossMarketAction,
    CrossMarketDecision, CrossMarketInput, CrossMarketState, CrossMarketThresholds,
    DirectionalContractQuote, FairProbabilityContext, FairProbabilityEstimatorConfig,
    MarketConsensusEstimate, OrderBookEvidence, ProbabilityEstimate, ProbabilityQuality,
    RawTenMinuteConsensus, SettledProbabilityObservation, TargetProbabilityKind,
    TargetProbabilityPoint, build_raw_ten_minute_consensus, calibrate_market_consensus,
    estimate_fair_probability, evaluate_cross_market_probability, normalize_binary_probability,
};
pub use liquidity::confirm_alpha_liquidity;
pub use metadata::{AlphaRuleMetadata, alpha_rule_metadata};
pub use position::build_alpha_position_plan;
pub use registry::{
    AlphaRegistry, evaluate_all_alpha_candidates_with_config, evaluate_alpha_candidates,
    evaluate_alpha_candidates_with_config, evaluate_alpha_signal,
    evaluate_alpha_signal_with_config, select_best_alpha_decision,
    select_best_alpha_decision_for_stage,
};
pub use retail_trap::{RetailTrapAssessment, RetailTrapSide, assess_retail_trap};
pub use rule::{AlphaContext, AlphaRule, AlphaRuleConfig};
pub use timing::{AlphaTimingAssessment, AlphaTimingState, assess_alpha_timing};
pub use types::{
    AlphaCandidate, AlphaDecision, AlphaExpectancyGrade, AlphaLiquidityConfirmation,
    AlphaPositionPlan, AlphaRuleId, AlphaSignal,
};
