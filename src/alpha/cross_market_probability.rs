use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::{event_contract::EventContractPayoff, types::MarketDirection};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum CrossMarketAction {
    Long,
    Short,
    NoTrade,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum CrossMarketState {
    ConsensusFollow,
    DivergenceWatch,
    ContrarianConfirmed,
    NoTrade,
    Calibrating,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProbabilityEstimate {
    pub up_probability: f64,
    pub independent_samples: usize,
    pub effective_samples: f64,
    pub ready: bool,
    pub backoff_level: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FairProbabilityContext {
    pub alpha_rule_id: String,
    pub flow_state: String,
    pub cvd_trend: String,
    pub depth_pressure: String,
    pub vp_position: String,
    pub market_regime: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SettledProbabilityObservation {
    pub event_cluster_id: String,
    pub signal_ts_ms: i64,
    pub settled_ts_ms: i64,
    pub up_win: bool,
    pub alpha_rule_id: String,
    pub flow_state: String,
    pub cvd_trend: String,
    pub depth_pressure: String,
    pub vp_position: String,
    pub market_regime: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct FairProbabilityEstimatorConfig {
    pub min_independent_samples: usize,
    pub prior_strength: f64,
}

impl Default for FairProbabilityEstimatorConfig {
    fn default() -> Self {
        Self {
            min_independent_samples: 80,
            prior_strength: 12.0,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProbabilityQuality {
    pub fresh: bool,
    pub horizon_aligned: bool,
    pub binary_closed: bool,
    pub spread_acceptable: bool,
    pub near_expiry_locked: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct OrderBookEvidence {
    pub execution_grade: bool,
    pub direction: MarketDirection,
    pub persistent: bool,
    pub absorption: bool,
    pub late_chase: bool,
    pub price_change_bps: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CrossMarketInput {
    pub market_up_probability: f64,
    pub market_probability_change_10s: Option<f64>,
    pub market_probability_change_30s: Option<f64>,
    pub probability_quality: ProbabilityQuality,
    pub fair_probability: ProbabilityEstimate,
    pub order_book: OrderBookEvidence,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct CrossMarketThresholds {
    pub min_fair_probability: f64,
    pub min_edge: f64,
    pub min_expectancy_r: f64,
    pub extreme_probability: f64,
}

impl Default for CrossMarketThresholds {
    fn default() -> Self {
        Self {
            min_fair_probability: 0.60,
            min_edge: 0.05,
            min_expectancy_r: 0.08,
            extreme_probability: 0.95,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CrossMarketDecision {
    pub state: CrossMarketState,
    pub action: CrossMarketAction,
    pub direction: Option<MarketDirection>,
    pub directional_market_probability: f64,
    pub directional_fair_probability: f64,
    pub edge: f64,
    pub expectancy_r: f64,
    pub blockers: Vec<String>,
}

pub fn normalize_binary_probability(up: f64, down: f64) -> Option<f64> {
    if !up.is_finite() || !down.is_finite() || up < 0.0 || down < 0.0 {
        return None;
    }
    let total = up + down;
    if total <= f64::EPSILON {
        return None;
    }
    Some((up / total).clamp(0.0, 1.0))
}

pub fn estimate_fair_probability(
    observations: &[SettledProbabilityObservation],
    context: &FairProbabilityContext,
    decision_ts_ms: i64,
    config: FairProbabilityEstimatorConfig,
) -> ProbabilityEstimate {
    let mut eligible = observations
        .iter()
        .filter(|row| row.settled_ts_ms <= decision_ts_ms)
        .collect::<Vec<_>>();
    eligible.sort_by(|left, right| {
        left.settled_ts_ms
            .cmp(&right.settled_ts_ms)
            .then_with(|| left.signal_ts_ms.cmp(&right.signal_ts_ms))
            .then_with(|| left.event_cluster_id.cmp(&right.event_cluster_id))
    });
    let mut seen_clusters = HashSet::new();
    eligible.retain(|row| seen_clusters.insert(row.event_cluster_id.as_str()));

    if eligible.is_empty() {
        return ProbabilityEstimate {
            up_probability: 0.5,
            independent_samples: 0,
            effective_samples: 0.0,
            ready: false,
            backoff_level: "unavailable".into(),
        };
    }

    let global_wins = eligible.iter().filter(|row| row.up_win).count();
    let global_probability = global_wins as f64 / eligible.len() as f64;
    let levels: [(&str, fn(&SettledProbabilityObservation, &FairProbabilityContext) -> bool); 5] = [
        ("exact", exact_match),
        ("alpha_flow_cvd_depth", alpha_flow_cvd_depth_match),
        ("alpha_flow", alpha_flow_match),
        ("alpha", alpha_match),
        ("baseline", baseline_match),
    ];
    for (level, predicate) in levels {
        let matching = eligible
            .iter()
            .copied()
            .filter(|row| predicate(row, context))
            .collect::<Vec<_>>();
        if matching.len() < config.min_independent_samples.max(1) {
            continue;
        }
        let wins = matching.iter().filter(|row| row.up_win).count() as f64;
        let prior_strength = config.prior_strength.max(0.0);
        let denominator = matching.len() as f64 + prior_strength;
        let up_probability = if denominator <= f64::EPSILON {
            global_probability
        } else {
            (wins + prior_strength * global_probability) / denominator
        };
        let effective_samples = if prior_strength <= f64::EPSILON {
            matching.len() as f64
        } else {
            matching.len() as f64 * matching.len() as f64 / denominator
        };
        return ProbabilityEstimate {
            up_probability: up_probability.clamp(0.0, 1.0),
            independent_samples: matching.len(),
            effective_samples,
            ready: true,
            backoff_level: level.into(),
        };
    }

    ProbabilityEstimate {
        up_probability: global_probability,
        independent_samples: eligible.len(),
        effective_samples: eligible.len() as f64,
        ready: false,
        backoff_level: "baseline_insufficient".into(),
    }
}

fn exact_match(
    row: &SettledProbabilityObservation,
    context: &FairProbabilityContext,
) -> bool {
    alpha_flow_cvd_depth_match(row, context)
        && row.vp_position == context.vp_position
        && row.market_regime == context.market_regime
}

fn alpha_flow_cvd_depth_match(
    row: &SettledProbabilityObservation,
    context: &FairProbabilityContext,
) -> bool {
    alpha_flow_match(row, context)
        && row.cvd_trend == context.cvd_trend
        && row.depth_pressure == context.depth_pressure
}

fn alpha_flow_match(
    row: &SettledProbabilityObservation,
    context: &FairProbabilityContext,
) -> bool {
    alpha_match(row, context) && row.flow_state == context.flow_state
}

fn alpha_match(
    row: &SettledProbabilityObservation,
    context: &FairProbabilityContext,
) -> bool {
    row.alpha_rule_id == context.alpha_rule_id
}

fn baseline_match(
    _row: &SettledProbabilityObservation,
    _context: &FairProbabilityContext,
) -> bool {
    true
}

pub fn evaluate_cross_market_probability(
    input: &CrossMarketInput,
    thresholds: CrossMarketThresholds,
) -> CrossMarketDecision {
    if !input.fair_probability.ready {
        return blocked_decision(
            CrossMarketState::Calibrating,
            "fair_probability_not_ready",
        );
    }

    let mut quality_blockers = Vec::new();
    if !input.market_up_probability.is_finite()
        || !(0.0..=1.0).contains(&input.market_up_probability)
    {
        quality_blockers.push("market_probability_invalid");
    }
    if !input.probability_quality.fresh {
        quality_blockers.push("market_probability_stale");
    }
    if !input.probability_quality.horizon_aligned {
        quality_blockers.push("market_horizon_misaligned");
    }
    if !input.probability_quality.binary_closed {
        quality_blockers.push("binary_probability_not_closed");
    }
    if !input.probability_quality.spread_acceptable {
        quality_blockers.push("market_spread_too_wide");
    }
    if input.probability_quality.near_expiry_locked {
        quality_blockers.push("near_expiry_probability_locked");
    }
    if !input.order_book.execution_grade {
        quality_blockers.push("order_book_not_execution_grade");
    }
    if !quality_blockers.is_empty() {
        return CrossMarketDecision {
            blockers: quality_blockers.into_iter().map(str::to_string).collect(),
            ..blocked_decision(CrossMarketState::NoTrade, "input_quality_gate_failed")
        };
    }

    let fair_up = input.fair_probability.up_probability.clamp(0.0, 1.0);
    let fair_direction = if fair_up >= 0.5 {
        MarketDirection::Long
    } else {
        MarketDirection::Short
    };
    let market_direction = if input.market_up_probability >= 0.5 {
        MarketDirection::Long
    } else {
        MarketDirection::Short
    };
    let candidate_direction = fair_direction;
    let directional_fair_probability = directional_probability(fair_up, candidate_direction);
    let directional_market_probability =
        directional_probability(input.market_up_probability, candidate_direction);
    let edge = directional_fair_probability - directional_market_probability;
    let expectancy_r = EventContractPayoff::standard().expectancy_r(directional_fair_probability);
    let value_gate = directional_fair_probability >= thresholds.min_fair_probability
        && edge >= thresholds.min_edge
        && expectancy_r >= thresholds.min_expectancy_r;
    let book_confirms_candidate = input.order_book.direction == candidate_direction
        && input.order_book.persistent
        && price_confirms(input.order_book);
    let book_safe = !input.order_book.absorption && !input.order_book.late_chase;

    if market_direction == candidate_direction {
        if value_gate && book_confirms_candidate && book_safe {
            return decision(
                CrossMarketState::ConsensusFollow,
                candidate_direction,
                directional_market_probability,
                directional_fair_probability,
                edge,
                expectancy_r,
            );
        }
        return no_trade_with_metrics(
            directional_market_probability,
            directional_fair_probability,
            edge,
            expectancy_r,
            value_blockers(value_gate, book_confirms_candidate, book_safe),
        );
    }

    let consensus_extreme = match market_direction {
        MarketDirection::Long => {
            input.market_up_probability >= thresholds.extreme_probability
        }
        MarketDirection::Short => {
            input.market_up_probability <= 1.0 - thresholds.extreme_probability
        }
        MarketDirection::Range => false,
    };
    let consensus_is_reversing = match candidate_direction {
        MarketDirection::Short => changes_confirm(input, |change| change < 0.0),
        MarketDirection::Long => changes_confirm(input, |change| change > 0.0),
        MarketDirection::Range => false,
    };
    if consensus_extreme
        && consensus_is_reversing
        && value_gate
        && book_confirms_candidate
        && book_safe
    {
        return decision(
            CrossMarketState::ContrarianConfirmed,
            candidate_direction,
            directional_market_probability,
            directional_fair_probability,
            edge,
            expectancy_r,
        );
    }

    CrossMarketDecision {
        state: CrossMarketState::DivergenceWatch,
        action: CrossMarketAction::NoTrade,
        direction: Some(candidate_direction),
        directional_market_probability,
        directional_fair_probability,
        edge,
        expectancy_r,
        blockers: value_blockers(value_gate, book_confirms_candidate, book_safe),
    }
}

fn directional_probability(up_probability: f64, direction: MarketDirection) -> f64 {
    match direction {
        MarketDirection::Long => up_probability,
        MarketDirection::Short => 1.0 - up_probability,
        MarketDirection::Range => 0.0,
    }
}

fn price_confirms(book: OrderBookEvidence) -> bool {
    match book.direction {
        MarketDirection::Long => book.price_change_bps > 0.0,
        MarketDirection::Short => book.price_change_bps < 0.0,
        MarketDirection::Range => false,
    }
}

fn changes_confirm(input: &CrossMarketInput, predicate: impl Fn(f64) -> bool) -> bool {
    input.market_probability_change_10s.is_some_and(&predicate)
        && input.market_probability_change_30s.is_some_and(predicate)
}

fn value_blockers(value_gate: bool, book_confirms: bool, book_safe: bool) -> Vec<String> {
    let mut blockers = Vec::new();
    if !value_gate {
        blockers.push("probability_or_ev_below_threshold".into());
    }
    if !book_confirms {
        blockers.push("order_book_not_persistently_confirmed".into());
    }
    if !book_safe {
        blockers.push("absorption_or_late_chase_risk".into());
    }
    blockers
}

fn decision(
    state: CrossMarketState,
    direction: MarketDirection,
    directional_market_probability: f64,
    directional_fair_probability: f64,
    edge: f64,
    expectancy_r: f64,
) -> CrossMarketDecision {
    CrossMarketDecision {
        state,
        action: match direction {
            MarketDirection::Long => CrossMarketAction::Long,
            MarketDirection::Short => CrossMarketAction::Short,
            MarketDirection::Range => CrossMarketAction::NoTrade,
        },
        direction: Some(direction),
        directional_market_probability,
        directional_fair_probability,
        edge,
        expectancy_r,
        blockers: Vec::new(),
    }
}

fn no_trade_with_metrics(
    directional_market_probability: f64,
    directional_fair_probability: f64,
    edge: f64,
    expectancy_r: f64,
    blockers: Vec<String>,
) -> CrossMarketDecision {
    CrossMarketDecision {
        state: CrossMarketState::NoTrade,
        action: CrossMarketAction::NoTrade,
        direction: None,
        directional_market_probability,
        directional_fair_probability,
        edge,
        expectancy_r,
        blockers,
    }
}

fn blocked_decision(state: CrossMarketState, blocker: &str) -> CrossMarketDecision {
    CrossMarketDecision {
        state,
        action: CrossMarketAction::NoTrade,
        direction: None,
        directional_market_probability: 0.0,
        directional_fair_probability: 0.0,
        edge: 0.0,
        expectancy_r: 0.0,
        blockers: vec![blocker.into()],
    }
}
