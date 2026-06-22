pub mod expectancy;
pub mod liquidity;
pub mod matchers;
pub mod metadata;
pub mod position;
pub mod registry;
pub mod rule;
pub mod rules;
pub mod types;

pub use liquidity::confirm_alpha_liquidity;
pub use metadata::{AlphaRuleMetadata, alpha_rule_metadata};
pub use position::build_alpha_position_plan;
pub use registry::{
    AlphaRegistry, evaluate_alpha_candidates, evaluate_alpha_candidates_with_config,
    evaluate_alpha_signal, evaluate_alpha_signal_with_config, select_best_alpha_decision,
};
pub use rule::{AlphaContext, AlphaRule, AlphaRuleConfig};
pub use types::{
    AlphaCandidate, AlphaDecision, AlphaExpectancyGrade, AlphaLiquidityConfirmation,
    AlphaPositionPlan, AlphaRuleId, AlphaSignal,
};
