use std::{
    collections::{HashMap, HashSet},
    str::FromStr,
};

use tracing::warn;

use crate::{
    config::{AlphaRuleStage, Config},
    types::{FeatureSnapshot, LiquidityApiSnapshotV1},
};

use super::{
    liquidity::{confirm_alpha_liquidity, confirm_alpha_liquidity_with_wall_v2},
    metadata::{AlphaRuleMetadata, default_rule_config},
    rule::{AlphaContext, AlphaRule, AlphaRuleConfig, apply_liquidity_ranking},
    rules::{
        E3rLongPbConfirmRule, E3rLongRule, E3rShortPbConfirmRule, E3rShortRule, MsrRevLongRule,
        R2lHqPbDeepConfirmRule, R2lHqPbDeepRule, R2lHqStUpperRule, R2lPbDeepRule, R2lStFarRule,
        R2sHqRule, R2sStFarRule, S2cShortOiDepthCvdRule, SseLongContRule, SseShortBreakRule,
    },
    types::{AlphaCandidate, AlphaDecision, AlphaRuleId, AlphaSignal},
};

pub struct AlphaRegistry {
    rules: Vec<Box<dyn AlphaRule>>,
}

impl AlphaRegistry {
    pub fn new(rules: Vec<Box<dyn AlphaRule>>) -> Self {
        Self { rules }
    }

    pub fn default_rules() -> Self {
        Self::new(vec![Box::<R2sHqRule>::default()])
    }

    pub fn from_config(config: &Config) -> Self {
        Self::from_labels(config, config.alpha.active_rule_labels())
    }

    pub fn research_from_config(config: &Config) -> Self {
        Self::from_labels(config, config.alpha.research_rule_labels())
    }

    pub fn all_from_config(config: &Config) -> Self {
        let mut labels = config.alpha.active_rule_labels();
        labels.extend(config.alpha.research_rule_labels());
        Self::from_labels(config, labels)
    }

    fn from_labels(config: &Config, labels: Vec<String>) -> Self {
        let overrides = config.alpha.rule_overrides_by_id();
        let mut rules: Vec<Box<dyn AlphaRule>> = Vec::new();
        let mut seen = HashSet::new();
        for raw_id in labels {
            let Ok(rule_id) = AlphaRuleId::from_str(raw_id.as_str()) else {
                warn!("unknown alpha rule id in config: {raw_id}; skipping");
                continue;
            };
            if !seen.insert(rule_id) {
                continue;
            }
            let rule_config = default_rule_config(rule_id).with_override(
                overrides
                    .get(&rule_id)
                    .and_then(|config| config.min_liquidity_score),
            );
            if let Some(rule) = build_rule(rule_id, rule_config) {
                rules.push(rule);
            }
        }
        Self::new(rules)
    }

    pub fn rule_ids(&self) -> Vec<AlphaRuleId> {
        self.rules.iter().map(|rule| rule.id()).collect()
    }

    pub fn rule_metadata(&self) -> Vec<AlphaRuleMetadata> {
        self.rules.iter().map(|rule| rule.metadata()).collect()
    }

    pub fn evaluate_candidates(&self, features: &FeatureSnapshot) -> Vec<AlphaCandidate> {
        let context = AlphaContext { features };
        self.rules
            .iter()
            .map(|rule| rule.evaluate(&context))
            .collect()
    }

    pub fn evaluate_signal(&self, features: &FeatureSnapshot) -> Option<AlphaSignal> {
        select_alpha_signal(self.evaluate_candidates(features))
    }
}

impl Default for AlphaRegistry {
    fn default() -> Self {
        Self::default_rules()
    }
}

pub fn evaluate_alpha_signal(features: &FeatureSnapshot) -> Option<AlphaSignal> {
    AlphaRegistry::default().evaluate_signal(features)
}

pub fn evaluate_alpha_signal_with_config(
    config: &Config,
    features: &FeatureSnapshot,
) -> Option<AlphaSignal> {
    AlphaRegistry::from_config(config).evaluate_signal(features)
}

pub fn evaluate_alpha_candidates(features: &FeatureSnapshot) -> Vec<AlphaCandidate> {
    AlphaRegistry::default().evaluate_candidates(features)
}

pub fn evaluate_alpha_candidates_with_config(
    config: &Config,
    features: &FeatureSnapshot,
) -> Vec<AlphaCandidate> {
    AlphaRegistry::from_config(config).evaluate_candidates(features)
}

pub fn evaluate_all_alpha_candidates_with_config(
    config: &Config,
    features: &FeatureSnapshot,
) -> Vec<AlphaCandidate> {
    AlphaRegistry::all_from_config(config).evaluate_candidates(features)
}

pub fn select_best_alpha_decision(
    candidates: &[AlphaCandidate],
    snapshot: &LiquidityApiSnapshotV1,
    current_price: f64,
    strategy_ready: bool,
    strategy_blockers: &[String],
) -> Option<AlphaDecision> {
    select_best_alpha_decision_with_wall_v2(
        candidates,
        snapshot,
        None,
        current_price,
        strategy_ready,
        strategy_blockers,
    )
}

pub fn select_best_alpha_decision_with_wall_v2(
    candidates: &[AlphaCandidate],
    snapshot: &LiquidityApiSnapshotV1,
    wall_v2: Option<&trading_core::liquidity_wall_v2::LiquidityApiSnapshotV2>,
    current_price: f64,
    strategy_ready: bool,
    strategy_blockers: &[String],
) -> Option<AlphaDecision> {
    candidates
        .iter()
        .filter(|candidate| candidate.matched)
        .filter_map(|candidate| {
            let probe_signal = candidate.clone().into_signal()?;
            let confirmation = if wall_v2.is_some() {
                confirm_alpha_liquidity_with_wall_v2(&probe_signal, snapshot, wall_v2)
            } else {
                confirm_alpha_liquidity(&probe_signal, snapshot)
            };
            let candidate = apply_liquidity_ranking(candidate, &confirmation);
            let signal = candidate.clone().into_signal()?;
            let mut decision =
                AlphaDecision::from_signal(signal).with_liquidity(confirmation, current_price);
            if !strategy_ready {
                if strategy_blockers.is_empty() {
                    decision
                        .blockers
                        .push("策略数据未就绪：原因未明".to_string());
                } else {
                    decision.blockers.extend(
                        strategy_blockers
                            .iter()
                            .map(|blocker| format!("策略数据未就绪：{blocker}")),
                    );
                }
            }
            Some((alpha_decision_rank(candidate.score, &decision), decision))
        })
        .max_by_key(|(rank, _)| *rank)
        .map(|(_, decision)| decision)
}

pub fn select_best_alpha_decision_for_stage(
    config: &Config,
    stage: AlphaRuleStage,
    candidates: &[AlphaCandidate],
    snapshot: &LiquidityApiSnapshotV1,
    current_price: f64,
    strategy_ready: bool,
    strategy_blockers: &[String],
) -> Option<AlphaDecision> {
    select_best_alpha_decision_for_stage_with_wall_v2(
        config,
        stage,
        candidates,
        snapshot,
        None,
        current_price,
        strategy_ready,
        strategy_blockers,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn select_best_alpha_decision_for_stage_with_wall_v2(
    config: &Config,
    stage: AlphaRuleStage,
    candidates: &[AlphaCandidate],
    snapshot: &LiquidityApiSnapshotV1,
    wall_v2: Option<&trading_core::liquidity_wall_v2::LiquidityApiSnapshotV2>,
    current_price: f64,
    strategy_ready: bool,
    strategy_blockers: &[String],
) -> Option<AlphaDecision> {
    let stage_candidates = candidates
        .iter()
        .filter(|candidate| config.alpha.stage_for_rule_id(candidate.rule_id) == Some(stage))
        .cloned()
        .collect::<Vec<_>>();
    select_best_alpha_decision_with_wall_v2(
        &stage_candidates,
        snapshot,
        wall_v2,
        current_price,
        strategy_ready,
        strategy_blockers,
    )
}

fn alpha_decision_rank(base_score: u32, decision: &AlphaDecision) -> u32 {
    let liquidity_bonus = decision.liquidity.as_ref().is_some_and(|liquidity| {
        liquidity.confirmed && liquidity.score >= decision.signal.min_liquidity_score
    }) as u32
        * 1_000;
    liquidity_bonus + base_score
}

fn select_alpha_signal(candidates: Vec<AlphaCandidate>) -> Option<AlphaSignal> {
    candidates
        .into_iter()
        .filter(|candidate| candidate.matched)
        .max_by_key(|candidate| candidate.score)
        .and_then(AlphaCandidate::into_signal)
}

fn build_rule(rule_id: AlphaRuleId, config: AlphaRuleConfig) -> Option<Box<dyn AlphaRule>> {
    let rule: Box<dyn AlphaRule> = match rule_id {
        AlphaRuleId::E3rLong => Box::new(E3rLongRule::new(config)),
        AlphaRuleId::E3rLongPbConfirm => Box::new(E3rLongPbConfirmRule::new(config)),
        AlphaRuleId::E3rShort => Box::new(E3rShortRule::new(config)),
        AlphaRuleId::E3rShortPbConfirm => Box::new(E3rShortPbConfirmRule::new(config)),
        AlphaRuleId::R2lHqPbDeep => Box::new(R2lHqPbDeepRule::new(config)),
        AlphaRuleId::R2lHqPbDeepConfirm => Box::new(R2lHqPbDeepConfirmRule::new(config)),
        AlphaRuleId::R2lHqStUpper => Box::new(R2lHqStUpperRule::new(config)),
        AlphaRuleId::R2lPbDeep => Box::new(R2lPbDeepRule::new(config)),
        AlphaRuleId::R2lStFar => Box::new(R2lStFarRule::new(config)),
        AlphaRuleId::MsrRevLong => Box::new(MsrRevLongRule::new(config)),
        AlphaRuleId::R2sHq => Box::new(R2sHqRule::new(config)),
        AlphaRuleId::R2sStFar => Box::new(R2sStFarRule::new(config)),
        AlphaRuleId::S2cShortOiDepthCvd => Box::new(S2cShortOiDepthCvdRule::new(config)),
        AlphaRuleId::SseLongCont => Box::new(SseLongContRule::new(config)),
        AlphaRuleId::SseShortBreak => Box::new(SseShortBreakRule::new(config)),
    };
    Some(rule)
}

pub fn default_alpha_rule_labels() -> Vec<&'static str> {
    AlphaRuleId::default_order()
        .into_iter()
        .map(AlphaRuleId::label)
        .collect()
}

pub fn alpha_rule_id_lookup() -> HashMap<&'static str, AlphaRuleId> {
    AlphaRuleId::default_order()
        .into_iter()
        .map(|rule_id| (rule_id.label(), rule_id))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::alpha::metadata::alpha_rule_metadata;

    #[test]
    fn every_rule_uses_its_canonical_metadata_direction() {
        for rule_id in AlphaRuleId::default_order() {
            let rule = build_rule(rule_id, default_rule_config(rule_id)).expect("registered rule");
            assert_eq!(rule.direction(), alpha_rule_metadata(rule_id).direction);
        }
    }
}
