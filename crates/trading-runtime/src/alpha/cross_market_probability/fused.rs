use super::*;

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

pub(super) fn classify_probability_relationship(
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

pub(super) fn valid_optional_probability(value: Option<f64>) -> Option<f64> {
    value.filter(|value| value.is_finite() && (0.0..=1.0).contains(value))
}

pub(super) fn probability_logit(probability: f64) -> f64 {
    let probability = probability.clamp(1e-6, 1.0 - 1e-6);
    (probability / (1.0 - probability)).ln()
}
