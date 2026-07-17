use serde::Serialize;

use crate::liquidity::domain::types::{
    CvdTrend, DepthPressure, MultiWindowFlowState, VolumeProfilePosition,
};

const MAX_RESEARCH_LATENCY_MS: i64 = 2_000;
const MIN_PRICE_CONFIRM_BPS: f64 = 1.5;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub enum ThreeStateAction {
    Continuation,
    AbsorptionReversal,
    NoTrade,
}

impl ThreeStateAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Continuation => "CONTINUATION",
            Self::AbsorptionReversal => "ABSORPTION_REVERSAL",
            Self::NoTrade => "NO_TRADE",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub enum ResearchDirection {
    Up,
    Down,
    None,
}

impl ResearchDirection {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Up => "Up",
            Self::Down => "Down",
            Self::None => "None",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum ThreeStateReason {
    ContinuationConfirmed,
    AbsorptionConfirmed,
    MeanReversionWithOpposingDepth,
    MissingContext,
    LateChase,
    ExhaustedContinuation,
    NoConfirmedEdge,
}

impl ThreeStateReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ContinuationConfirmed => "continuation_confirmed",
            Self::AbsorptionConfirmed => "absorption_confirmed",
            Self::MeanReversionWithOpposingDepth => "mean_reversion_opposing_depth",
            Self::MissingContext => "missing_context",
            Self::LateChase => "late_chase",
            Self::ExhaustedContinuation => "exhausted_continuation",
            Self::NoConfirmedEdge => "no_confirmed_edge",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThreeStateInput {
    pub flow_state: MultiWindowFlowState,
    pub cvd_trend: CvdTrend,
    pub depth_pressure: DepthPressure,
    pub data_ready: bool,
    pub execution_grade: bool,
    pub latency_ms: Option<i64>,
    pub orderbook_age_ms: Option<i64>,
    pub price_change_60s_bps: Option<f64>,
    pub price_change_300s_bps: Option<f64>,
    pub price_change_600s_bps: Option<f64>,
    pub vp_position: VolumeProfilePosition,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ThreeStateDecision {
    pub action: ThreeStateAction,
    pub direction: ResearchDirection,
    pub reason: ThreeStateReason,
}

impl ThreeStateDecision {
    fn no_trade(reason: ThreeStateReason) -> Self {
        Self {
            action: ThreeStateAction::NoTrade,
            direction: ResearchDirection::None,
            reason,
        }
    }
}

pub fn classify_three_state(input: ThreeStateInput) -> ThreeStateDecision {
    if !input.data_ready
        || !input.execution_grade
        || input
            .latency_ms
            .is_none_or(|value| !(0..=MAX_RESEARCH_LATENCY_MS).contains(&value))
        || input
            .orderbook_age_ms
            .is_none_or(|value| !(0..=MAX_RESEARCH_LATENCY_MS).contains(&value))
        || matches!(input.cvd_trend, CvdTrend::Unavailable | CvdTrend::Flat)
        || matches!(input.flow_state, MultiWindowFlowState::Unavailable)
        || matches!(input.vp_position, VolumeProfilePosition::Unknown)
    {
        return ThreeStateDecision::no_trade(ThreeStateReason::MissingContext);
    }

    match input.flow_state {
        MultiWindowFlowState::LateChaseRisk => {
            ThreeStateDecision::no_trade(ThreeStateReason::LateChase)
        }
        MultiWindowFlowState::ExhaustedContinuation => {
            ThreeStateDecision::no_trade(ThreeStateReason::ExhaustedContinuation)
        }
        MultiWindowFlowState::ValidContinuation
            if directionally_confirmed(&input) && input.price_change_600s_bps.is_some() =>
        {
            ThreeStateDecision {
                action: ThreeStateAction::Continuation,
                direction: direction_from_cvd(input.cvd_trend),
                reason: ThreeStateReason::ContinuationConfirmed,
            }
        }
        MultiWindowFlowState::AbsorptionConfirmed => ThreeStateDecision {
            action: ThreeStateAction::AbsorptionReversal,
            direction: reverse_direction_from_cvd(input.cvd_trend),
            reason: ThreeStateReason::AbsorptionConfirmed,
        },
        MultiWindowFlowState::MeanReversionRisk
            if opposing_depth(input.cvd_trend, input.depth_pressure) =>
        {
            ThreeStateDecision {
                action: ThreeStateAction::AbsorptionReversal,
                direction: reverse_direction_from_cvd(input.cvd_trend),
                reason: ThreeStateReason::MeanReversionWithOpposingDepth,
            }
        }
        _ => ThreeStateDecision::no_trade(ThreeStateReason::NoConfirmedEdge),
    }
}

pub fn research_filter_blocker(
    input: ThreeStateInput,
    candidate_direction: ResearchDirection,
) -> Option<ThreeStateReason> {
    if matches!(input.flow_state, MultiWindowFlowState::Unavailable)
        || matches!(input.cvd_trend, CvdTrend::Unavailable | CvdTrend::Flat)
    {
        return None;
    }

    if !input.data_ready
        || !input.execution_grade
        || input
            .latency_ms
            .is_none_or(|value| !(0..=MAX_RESEARCH_LATENCY_MS).contains(&value))
        || input
            .orderbook_age_ms
            .is_none_or(|value| !(0..=MAX_RESEARCH_LATENCY_MS).contains(&value))
        || matches!(input.vp_position, VolumeProfilePosition::Unknown)
    {
        return Some(ThreeStateReason::MissingContext);
    }

    match input.flow_state {
        MultiWindowFlowState::LateChaseRisk => Some(ThreeStateReason::LateChase),
        MultiWindowFlowState::ExhaustedContinuation => {
            Some(ThreeStateReason::ExhaustedContinuation)
        }
        MultiWindowFlowState::AbsorbedFlow
        | MultiWindowFlowState::AbsorptionConfirmed
        | MultiWindowFlowState::MeanReversionRisk
            if candidate_direction == direction_from_cvd(input.cvd_trend) =>
        {
            Some(ThreeStateReason::NoConfirmedEdge)
        }
        _ => None,
    }
}

fn directionally_confirmed(input: &ThreeStateInput) -> bool {
    let Some(price_change) = input.price_change_60s_bps else {
        return false;
    };
    price_change.abs() >= MIN_PRICE_CONFIRM_BPS
        && price_change.signum() == cvd_sign(input.cvd_trend)
        && input
            .price_change_300s_bps
            .is_some_and(|value| value.signum() == price_change.signum())
}

fn opposing_depth(cvd_trend: CvdTrend, depth_pressure: DepthPressure) -> bool {
    matches!(
        (cvd_trend, depth_pressure),
        (CvdTrend::Down, DepthPressure::BuyStrengthening)
            | (CvdTrend::Up, DepthPressure::SellStrengthening)
    )
}

fn cvd_sign(cvd_trend: CvdTrend) -> f64 {
    match cvd_trend {
        CvdTrend::Up => 1.0,
        CvdTrend::Down => -1.0,
        CvdTrend::Flat | CvdTrend::Unavailable => 0.0,
    }
}

fn direction_from_cvd(cvd_trend: CvdTrend) -> ResearchDirection {
    match cvd_trend {
        CvdTrend::Up => ResearchDirection::Up,
        CvdTrend::Down => ResearchDirection::Down,
        CvdTrend::Flat | CvdTrend::Unavailable => ResearchDirection::None,
    }
}

fn reverse_direction_from_cvd(cvd_trend: CvdTrend) -> ResearchDirection {
    match cvd_trend {
        CvdTrend::Up => ResearchDirection::Down,
        CvdTrend::Down => ResearchDirection::Up,
        CvdTrend::Flat | CvdTrend::Unavailable => ResearchDirection::None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input() -> ThreeStateInput {
        ThreeStateInput {
            flow_state: MultiWindowFlowState::ValidContinuation,
            cvd_trend: CvdTrend::Down,
            depth_pressure: DepthPressure::SellStrengthening,
            data_ready: true,
            execution_grade: true,
            latency_ms: Some(100),
            orderbook_age_ms: Some(100),
            price_change_60s_bps: Some(-3.0),
            price_change_300s_bps: Some(-5.0),
            price_change_600s_bps: Some(-8.0),
            vp_position: VolumeProfilePosition::InsideValueArea,
        }
    }

    #[test]
    fn classifies_confirmed_continuation_without_changing_live_alpha() {
        let decision = classify_three_state(input());

        assert_eq!(decision.action, ThreeStateAction::Continuation);
        assert_eq!(decision.direction, ResearchDirection::Down);
        assert_eq!(decision.reason, ThreeStateReason::ContinuationConfirmed);
    }

    #[test]
    fn classifies_confirmed_absorption_as_reverse_direction() {
        let mut input = input();
        input.flow_state = MultiWindowFlowState::AbsorptionConfirmed;
        input.cvd_trend = CvdTrend::Down;

        let decision = classify_three_state(input);

        assert_eq!(decision.action, ThreeStateAction::AbsorptionReversal);
        assert_eq!(decision.direction, ResearchDirection::Up);
        assert_eq!(decision.reason, ThreeStateReason::AbsorptionConfirmed);
    }

    #[test]
    fn mean_reversion_requires_opposing_depth_confirmation() {
        let mut input = input();
        input.flow_state = MultiWindowFlowState::MeanReversionRisk;
        input.depth_pressure = DepthPressure::Mixed;

        assert_eq!(
            classify_three_state(input).action,
            ThreeStateAction::NoTrade
        );

        input.depth_pressure = DepthPressure::BuyStrengthening;
        let decision = classify_three_state(input);
        assert_eq!(decision.action, ThreeStateAction::AbsorptionReversal);
        assert_eq!(decision.direction, ResearchDirection::Up);
    }

    #[test]
    fn missing_context_late_chase_and_exhaustion_are_no_trade() {
        let mut features = input();
        features.vp_position = VolumeProfilePosition::Unknown;
        assert_eq!(
            classify_three_state(features).reason,
            ThreeStateReason::MissingContext
        );

        features = input();
        features.flow_state = MultiWindowFlowState::LateChaseRisk;
        assert_eq!(
            classify_three_state(features).reason,
            ThreeStateReason::LateChase
        );

        features.flow_state = MultiWindowFlowState::ExhaustedContinuation;
        assert_eq!(
            classify_three_state(features).reason,
            ThreeStateReason::ExhaustedContinuation
        );
    }

    #[test]
    fn risk_filter_blocks_follow_cvd_but_allows_reverse_candidate_in_absorption() {
        let mut features = input();
        features.flow_state = MultiWindowFlowState::AbsorptionConfirmed;
        features.cvd_trend = CvdTrend::Down;

        assert_eq!(
            research_filter_blocker(features, ResearchDirection::Down),
            Some(ThreeStateReason::NoConfirmedEdge)
        );
        assert_eq!(
            research_filter_blocker(features, ResearchDirection::Up),
            None
        );
    }

    #[test]
    fn risk_filter_does_not_add_a_blocker_when_flow_is_unavailable() {
        let mut features = input();
        features.flow_state = MultiWindowFlowState::Unavailable;
        features.cvd_trend = CvdTrend::Unavailable;

        assert_eq!(
            research_filter_blocker(features, ResearchDirection::Down),
            None
        );
    }
}
