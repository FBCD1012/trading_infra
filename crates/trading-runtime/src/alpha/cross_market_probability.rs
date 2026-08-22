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

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DirectionalContractQuote {
    pub horizon_secs: u64,
    pub remaining_secs: i64,
    pub up_probability: f64,
    pub down_probability: f64,
    pub probability_change_10s: Option<f64>,
    pub probability_change_30s: Option<f64>,
    pub fresh: bool,
    pub spread: f64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum TargetProbabilityKind {
    TerminalAbove,
    TerminalBelow,
    Touch,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TargetProbabilityPoint {
    pub kind: TargetProbabilityKind,
    pub strike_price: f64,
    pub yes_probability: f64,
    pub remaining_secs: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RawTenMinuteConsensus {
    pub raw_up_probability: f64,
    pub probability_change_10s: Option<f64>,
    pub probability_change_30s: Option<f64>,
    pub quality: ProbabilityQuality,
    pub terminal_targets: Vec<TargetProbabilityPoint>,
    pub touch_targets: Vec<TargetProbabilityPoint>,
    pub terminal_ladder_monotone: bool,
    pub nearest_upper_target_probability: Option<f64>,
    pub nearest_lower_target_probability: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ConsensusCalibrationObservation {
    pub event_cluster_id: String,
    pub settled_ts_ms: i64,
    pub raw_up_probability: f64,
    pub up_win: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct ConsensusCalibrationConfig {
    pub min_independent_samples: usize,
    pub probability_bin_width: f64,
    pub prior_strength: f64,
}

impl Default for ConsensusCalibrationConfig {
    fn default() -> Self {
        Self {
            min_independent_samples: 80,
            probability_bin_width: 0.10,
            prior_strength: 12.0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MarketConsensusEstimate {
    pub raw_up_probability: f64,
    pub calibrated_up_probability: f64,
    pub independent_samples: usize,
    pub ready: bool,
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
    pub market_calibration_ready: bool,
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

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum ProbabilityRelationshipState {
    ConsensusUp,
    ConsensusDown,
    PolyLeading,
    BinanceLeading,
    DivergenceReversal,
    ConflictNoEdge,
    Unavailable,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FusedResearchGuidanceInput {
    pub poly_up_probability: Option<f64>,
    pub binance_up_probability: Option<f64>,
    pub fused_up_probability: Option<f64>,
    pub fused_ci_lower: Option<f64>,
    pub fused_ci_upper: Option<f64>,
    pub posterior_ready: bool,
    pub poly_probability_change: Option<f64>,
    pub binance_probability_change: Option<f64>,
    pub divergence_reversal_supported: bool,
    pub poly_model_version: Option<String>,
    pub binance_model_version: Option<String>,
    pub fusion_model_version: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FusedResearchGuidance {
    pub state: ProbabilityRelationshipState,
    pub action: CrossMarketAction,
    pub direction: Option<MarketDirection>,
    pub point_expectancy_r: f64,
    pub confidence_bound_expectancy_r: Option<f64>,
    pub raw_probability_gap: Option<f64>,
    pub logit_probability_gap: Option<f64>,
    pub paper_eligible: bool,
    pub live_eligible: bool,
    pub poly_model_version: Option<String>,
    pub binance_model_version: Option<String>,
    pub fusion_model_version: Option<String>,
    pub blockers: Vec<String>,
}

pub fn evaluate_fused_research_guidance(
    input: &FusedResearchGuidanceInput,
) -> FusedResearchGuidance {
    let poly = valid_optional_probability(input.poly_up_probability);
    let binance = valid_optional_probability(input.binance_up_probability);
    let fused = valid_optional_probability(input.fused_up_probability);
    let lower = valid_optional_probability(input.fused_ci_lower);
    let upper = valid_optional_probability(input.fused_ci_upper);
    let raw_probability_gap = poly.zip(binance).map(|(poly, binance)| poly - binance);
    let logit_probability_gap = poly
        .zip(binance)
        .map(|(poly, binance)| probability_logit(poly) - probability_logit(binance));
    let state = classify_probability_relationship(input, poly, binance, fused);
    let payoff = EventContractPayoff::standard();
    let break_even = payoff.break_even_probability();
    let down_break_even = 1.0 - break_even;
    let point_expectancy_r = fused
        .map(|probability| {
            payoff.expectancy_r(if probability >= 0.5 {
                probability
            } else {
                1.0 - probability
            })
        })
        .unwrap_or(0.0);
    let mut blockers = Vec::new();
    let actionable_state = !matches!(
        state,
        ProbabilityRelationshipState::Unavailable | ProbabilityRelationshipState::ConflictNoEdge
    );
    let (action, direction, confidence_bound_expectancy_r) = if !actionable_state {
        blockers.push(
            match state {
                ProbabilityRelationshipState::Unavailable => "posterior_unavailable",
                _ => "cross_market_conflict",
            }
            .to_string(),
        );
        (CrossMarketAction::NoTrade, None, None)
    } else if fused.is_some_and(|probability| probability > break_even)
        && lower.is_some_and(|bound| bound > break_even)
        && upper.is_some_and(|bound| lower.is_some_and(|lower| bound >= lower))
    {
        (
            CrossMarketAction::Long,
            Some(MarketDirection::Long),
            lower.map(|bound| payoff.expectancy_r(bound)),
        )
    } else if fused.is_some_and(|probability| probability < down_break_even)
        && upper.is_some_and(|bound| bound < down_break_even)
        && lower.is_some_and(|bound| upper.is_some_and(|upper| bound <= upper))
    {
        (
            CrossMarketAction::Short,
            Some(MarketDirection::Short),
            upper.map(|bound| payoff.expectancy_r(1.0 - bound)),
        )
    } else {
        blockers.push("confidence_interval_crosses_break_even".to_string());
        (CrossMarketAction::NoTrade, None, None)
    };
    if !input.posterior_ready {
        blockers.push("posterior_not_ready".to_string());
    }
    blockers.sort();
    blockers.dedup();
    FusedResearchGuidance {
        state,
        action: if input.posterior_ready {
            action
        } else {
            CrossMarketAction::NoTrade
        },
        direction: if input.posterior_ready {
            direction
        } else {
            None
        },
        point_expectancy_r,
        confidence_bound_expectancy_r: if input.posterior_ready {
            confidence_bound_expectancy_r
        } else {
            None
        },
        raw_probability_gap,
        logit_probability_gap,
        paper_eligible: false,
        live_eligible: false,
        poly_model_version: input.poly_model_version.clone(),
        binance_model_version: input.binance_model_version.clone(),
        fusion_model_version: input.fusion_model_version.clone(),
        blockers,
    }
}

fn classify_probability_relationship(
    input: &FusedResearchGuidanceInput,
    poly: Option<f64>,
    binance: Option<f64>,
    fused: Option<f64>,
) -> ProbabilityRelationshipState {
    let (Some(poly), Some(binance), Some(_)) = (poly, binance, fused) else {
        return ProbabilityRelationshipState::Unavailable;
    };
    if !input.posterior_ready {
        return ProbabilityRelationshipState::Unavailable;
    }
    let gap = (poly - binance).abs();
    let opposite_sides = (poly > 0.5 && binance < 0.5) || (poly < 0.5 && binance > 0.5);
    if opposite_sides && gap >= 0.15 {
        return if input.divergence_reversal_supported {
            ProbabilityRelationshipState::DivergenceReversal
        } else {
            ProbabilityRelationshipState::ConflictNoEdge
        };
    }
    let poly_change = input.poly_probability_change.unwrap_or(0.0).abs();
    let binance_change = input.binance_probability_change.unwrap_or(0.0).abs();
    if poly_change > binance_change + 0.02 {
        return ProbabilityRelationshipState::PolyLeading;
    }
    if binance_change > poly_change + 0.02 {
        return ProbabilityRelationshipState::BinanceLeading;
    }
    if poly >= 0.55 && binance >= 0.55 {
        ProbabilityRelationshipState::ConsensusUp
    } else if poly <= 0.45 && binance <= 0.45 {
        ProbabilityRelationshipState::ConsensusDown
    } else {
        ProbabilityRelationshipState::ConflictNoEdge
    }
}

fn valid_optional_probability(value: Option<f64>) -> Option<f64> {
    value.filter(|value| value.is_finite() && (0.0..=1.0).contains(value))
}

fn probability_logit(probability: f64) -> f64 {
    let probability = probability.clamp(1e-6, 1.0 - 1e-6);
    (probability / (1.0 - probability)).ln()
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

pub fn build_raw_ten_minute_consensus(
    directional_quotes: &[DirectionalContractQuote],
    targets: &[TargetProbabilityPoint],
    current_price: f64,
    max_spread: f64,
) -> Option<RawTenMinuteConsensus> {
    let usable = directional_quotes
        .iter()
        .filter_map(|quote| {
            if !quote.fresh
                || !quote.spread.is_finite()
                || quote.spread < 0.0
                || quote.spread > max_spread
                || quote.remaining_secs <= 0
            {
                return None;
            }
            let normalized =
                normalize_binary_probability(quote.up_probability, quote.down_probability)?;
            let overlap = quote.remaining_secs.clamp(0, 600) as f64 / 600.0;
            let horizon = quote.horizon_secs.max(1) as f64;
            let horizon_alignment = 1.0 - (horizon - 600.0).abs() / horizon.max(600.0);
            let weight = overlap * horizon_alignment.max(0.10);
            (weight > 0.0).then_some((quote, normalized, weight))
        })
        .collect::<Vec<_>>();
    let total_weight = usable.iter().map(|(_, _, weight)| weight).sum::<f64>();
    if total_weight <= f64::EPSILON {
        return None;
    }
    let raw_up_probability = usable
        .iter()
        .map(|(_, probability, weight)| probability * weight)
        .sum::<f64>()
        / total_weight;
    let probability_change_10s =
        weighted_optional_change(&usable, |quote| quote.probability_change_10s);
    let probability_change_30s =
        weighted_optional_change(&usable, |quote| quote.probability_change_30s);

    let mut terminal_targets = targets
        .iter()
        .filter(|point| {
            matches!(
                point.kind,
                TargetProbabilityKind::TerminalAbove | TargetProbabilityKind::TerminalBelow
            ) && valid_target(point)
        })
        .cloned()
        .collect::<Vec<_>>();
    let mut touch_targets = targets
        .iter()
        .filter(|point| point.kind == TargetProbabilityKind::Touch && valid_target(point))
        .cloned()
        .collect::<Vec<_>>();
    terminal_targets.sort_by(|left, right| left.strike_price.total_cmp(&right.strike_price));
    touch_targets.sort_by(|left, right| left.strike_price.total_cmp(&right.strike_price));
    let terminal_ladder_monotone = terminal_ladder_is_monotone(&terminal_targets);
    let nearest_upper_target_probability = terminal_targets
        .iter()
        .filter(|point| {
            point.kind == TargetProbabilityKind::TerminalAbove && point.strike_price > current_price
        })
        .min_by(|left, right| left.strike_price.total_cmp(&right.strike_price))
        .map(|point| point.yes_probability);
    let nearest_lower_target_probability = terminal_targets
        .iter()
        .filter(|point| {
            point.kind == TargetProbabilityKind::TerminalBelow && point.strike_price < current_price
        })
        .max_by(|left, right| left.strike_price.total_cmp(&right.strike_price))
        .map(|point| point.yes_probability);

    Some(RawTenMinuteConsensus {
        raw_up_probability: raw_up_probability.clamp(0.0, 1.0),
        probability_change_10s,
        probability_change_30s,
        quality: ProbabilityQuality {
            fresh: true,
            horizon_aligned: usable.iter().any(|(quote, _, _)| {
                matches!(quote.horizon_secs, 300 | 600 | 900) && quote.remaining_secs <= 900
            }),
            binary_closed: true,
            spread_acceptable: true,
            near_expiry_locked: usable
                .iter()
                .all(|(quote, _, _)| quote.remaining_secs <= 60),
        },
        terminal_targets,
        touch_targets,
        terminal_ladder_monotone,
        nearest_upper_target_probability,
        nearest_lower_target_probability,
    })
}

pub fn calibrate_market_consensus(
    raw_up_probability: f64,
    observations: &[ConsensusCalibrationObservation],
    decision_ts_ms: i64,
    config: ConsensusCalibrationConfig,
) -> MarketConsensusEstimate {
    let half_width = config.probability_bin_width.clamp(0.001, 1.0) / 2.0;
    let mut eligible = observations
        .iter()
        .filter(|row| row.settled_ts_ms <= decision_ts_ms)
        .filter(|row| row.raw_up_probability.is_finite())
        .filter(|row| (row.raw_up_probability - raw_up_probability).abs() <= half_width)
        .collect::<Vec<_>>();
    eligible.sort_by(|left, right| {
        left.settled_ts_ms
            .cmp(&right.settled_ts_ms)
            .then_with(|| left.event_cluster_id.cmp(&right.event_cluster_id))
    });
    let mut clusters = HashSet::new();
    eligible.retain(|row| clusters.insert(row.event_cluster_id.as_str()));
    if eligible.len() < config.min_independent_samples.max(1) {
        return MarketConsensusEstimate {
            raw_up_probability,
            calibrated_up_probability: raw_up_probability,
            independent_samples: eligible.len(),
            ready: false,
        };
    }
    let wins = eligible.iter().filter(|row| row.up_win).count() as f64;
    let prior_strength = config.prior_strength.max(0.0);
    let calibrated =
        (wins + prior_strength * raw_up_probability) / (eligible.len() as f64 + prior_strength);
    MarketConsensusEstimate {
        raw_up_probability,
        calibrated_up_probability: calibrated.clamp(0.0, 1.0),
        independent_samples: eligible.len(),
        ready: true,
    }
}

fn weighted_optional_change(
    usable: &[(&DirectionalContractQuote, f64, f64)],
    value: impl Fn(&DirectionalContractQuote) -> Option<f64>,
) -> Option<f64> {
    let available = usable
        .iter()
        .filter_map(|(quote, _, weight)| value(quote).map(|change| (change, *weight)))
        .collect::<Vec<_>>();
    let weight = available.iter().map(|(_, weight)| weight).sum::<f64>();
    (weight > f64::EPSILON).then(|| {
        available
            .iter()
            .map(|(change, weight)| change * weight)
            .sum::<f64>()
            / weight
    })
}

fn valid_target(point: &TargetProbabilityPoint) -> bool {
    point.strike_price.is_finite()
        && point.strike_price > 0.0
        && point.yes_probability.is_finite()
        && (0.0..=1.0).contains(&point.yes_probability)
        && point.remaining_secs > 0
}

fn terminal_ladder_is_monotone(points: &[TargetProbabilityPoint]) -> bool {
    for kind in [
        TargetProbabilityKind::TerminalAbove,
        TargetProbabilityKind::TerminalBelow,
    ] {
        let selected = points
            .iter()
            .filter(|point| point.kind == kind)
            .collect::<Vec<_>>();
        for pair in selected.windows(2) {
            let monotone = match kind {
                TargetProbabilityKind::TerminalAbove => {
                    pair[0].yes_probability >= pair[1].yes_probability
                }
                TargetProbabilityKind::TerminalBelow => {
                    pair[0].yes_probability <= pair[1].yes_probability
                }
                TargetProbabilityKind::Touch => true,
            };
            if !monotone {
                return false;
            }
        }
    }
    true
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
    let levels: [(
        &str,
        fn(&SettledProbabilityObservation, &FairProbabilityContext) -> bool,
    ); 5] = [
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

fn exact_match(row: &SettledProbabilityObservation, context: &FairProbabilityContext) -> bool {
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

fn alpha_flow_match(row: &SettledProbabilityObservation, context: &FairProbabilityContext) -> bool {
    alpha_match(row, context) && row.flow_state == context.flow_state
}

fn alpha_match(row: &SettledProbabilityObservation, context: &FairProbabilityContext) -> bool {
    row.alpha_rule_id == context.alpha_rule_id
}

fn baseline_match(_row: &SettledProbabilityObservation, _context: &FairProbabilityContext) -> bool {
    true
}

pub fn evaluate_cross_market_probability(
    input: &CrossMarketInput,
    thresholds: CrossMarketThresholds,
) -> CrossMarketDecision {
    if !input.market_calibration_ready {
        return blocked_decision(
            CrossMarketState::Calibrating,
            "market_probability_not_calibrated",
        );
    }
    if !input.fair_probability.ready {
        return blocked_decision(CrossMarketState::Calibrating, "fair_probability_not_ready");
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
        MarketDirection::Long => input.market_up_probability >= thresholds.extreme_probability,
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
