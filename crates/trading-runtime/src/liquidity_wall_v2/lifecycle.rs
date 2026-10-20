use trading_core::liquidity_wall_v2::{
    WallEvidenceReasonV2, WallInterpretationV2, WallLifecycleStateV2,
};

use super::candidates::WallCandidateV2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttributionCompletionV2 {
    Pending,
    Complete,
    Unresolved,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WallLifecycleFactsV2 {
    pub relative_size_qualified: bool,
    pub currently_qualified: bool,
    pub age_ms: u64,
    pub peak_quantity: f64,
    pub current_quantity: f64,
    pub matched_trade_quantity: f64,
    pub cumulative_matched_trade_quantity: f64,
    pub estimated_cancelled_quantity: f64,
    pub refilled_quantity: f64,
    pub execution_refill_cycles: u32,
    pub initial_distance_bps: f64,
    pub current_distance_bps: f64,
    pub minimum_distance_bps: f64,
    pub price_crossed_wall: bool,
    pub consecutive_updates: u32,
    pub currently_visible: bool,
    pub attribution: AttributionCompletionV2,
    pub depth_sequence_continuous: bool,
    pub depth_fresh: bool,
    pub book_ticker_fresh: bool,
    pub agg_trade_fresh: bool,
    pub reconnected_during_lifecycle: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WallLifecyclePolicyV2 {
    pub minimum_candidate_updates: u32,
    pub spoof_max_lifetime_ms: u64,
    pub spoof_withdrawal_ratio: f64,
    pub spoof_approach_ratio: f64,
    pub spoof_max_execution_ratio: f64,
    pub execution_ratio: f64,
    pub refill_ratio: f64,
    pub iceberg_min_cycles: u32,
    pub iceberg_cumulative_execution_ratio: f64,
    pub confirmed_liquidity_ms: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WallLifecycleDecisionV2 {
    pub state: WallLifecycleStateV2,
    pub interpretation: WallInterpretationV2,
    pub evidence: Vec<WallEvidenceReasonV2>,
}

pub fn evaluate_wall_lifecycle(
    facts: &WallLifecycleFactsV2,
    policy: &WallLifecyclePolicyV2,
) -> WallLifecycleDecisionV2 {
    if !facts.depth_fresh || !facts.book_ticker_fresh || !facts.agg_trade_fresh {
        return WallLifecycleDecisionV2 {
            state: WallLifecycleStateV2::Unavailable,
            interpretation: WallInterpretationV2::Unavailable,
            evidence: vec![WallEvidenceReasonV2::SourceStale],
        };
    }
    if !facts.depth_sequence_continuous
        || facts.reconnected_during_lifecycle
        || facts.attribution == AttributionCompletionV2::Unresolved
    {
        let mut evidence = Vec::new();
        if !facts.depth_sequence_continuous {
            evidence.push(WallEvidenceReasonV2::DepthSequenceGap);
        }
        if facts.reconnected_during_lifecycle {
            evidence.push(WallEvidenceReasonV2::ReconnectedDuringLifecycle);
        }
        if facts.attribution == AttributionCompletionV2::Unresolved {
            evidence.push(WallEvidenceReasonV2::RemovalUnmatched);
        }
        return WallLifecycleDecisionV2 {
            state: WallLifecycleStateV2::Unresolved,
            interpretation: WallInterpretationV2::Unresolved,
            evidence,
        };
    }

    let peak = facts.peak_quantity.max(f64::EPSILON);
    let execution_ratio = (facts.matched_trade_quantity / peak).max(0.0);
    let cumulative_execution_ratio = (facts.cumulative_matched_trade_quantity / peak).max(0.0);
    let withdrawal_ratio = (facts.estimated_cancelled_quantity / peak).max(0.0);
    let refill_ratio = if facts.matched_trade_quantity > f64::EPSILON {
        (facts.refilled_quantity / facts.matched_trade_quantity).max(0.0)
    } else {
        0.0
    };
    let approach_ratio = if facts.initial_distance_bps > f64::EPSILON {
        ((facts.initial_distance_bps - facts.minimum_distance_bps) / facts.initial_distance_bps)
            .clamp(0.0, 1.0)
    } else {
        0.0
    };

    let mut evidence = Vec::new();
    if facts.currently_qualified {
        evidence.push(WallEvidenceReasonV2::RelativeSizeThresholdMet);
    }
    if facts.consecutive_updates >= policy.minimum_candidate_updates {
        evidence.push(WallEvidenceReasonV2::ConsecutiveUpdatesMet);
    }

    // A candidate that disappeared before confirmation is still withdrawn (or
    // consumed), not an indefinitely active Forming wall. Quality checks above
    // retain precedence and pending attribution is interpreted below.
    if facts.currently_visible
        && facts.currently_qualified
        && facts.consecutive_updates < policy.minimum_candidate_updates
    {
        return WallLifecycleDecisionV2 {
            state: WallLifecycleStateV2::Forming,
            interpretation: WallInterpretationV2::Unclassified,
            evidence,
        };
    }

    let residual_ratio = (facts.current_quantity / peak).max(0.0);
    let state = if execution_ratio >= 0.80 && residual_ratio <= 0.20 {
        WallLifecycleStateV2::Consumed
    } else if !facts.currently_visible {
        WallLifecycleStateV2::Withdrawn
    } else if facts.matched_trade_quantity > 0.0 && refill_ratio >= policy.refill_ratio {
        WallLifecycleStateV2::Refilling
    } else if execution_ratio >= policy.execution_ratio {
        WallLifecycleStateV2::Executing
    } else if approach_ratio >= policy.spoof_approach_ratio {
        WallLifecycleStateV2::Approached
    } else {
        WallLifecycleStateV2::Standing
    };

    let strict_spoof = facts.relative_size_qualified
        && facts.age_ms <= policy.spoof_max_lifetime_ms
        && withdrawal_ratio >= policy.spoof_withdrawal_ratio
        && approach_ratio >= policy.spoof_approach_ratio
        && !facts.price_crossed_wall
        && execution_ratio <= policy.spoof_max_execution_ratio
        && facts.depth_sequence_continuous
        && facts.depth_fresh
        && facts.book_ticker_fresh
        && facts.agg_trade_fresh
        && !facts.reconnected_during_lifecycle
        && facts.attribution == AttributionCompletionV2::Complete;

    let interpretation = if strict_spoof {
        evidence.extend([
            WallEvidenceReasonV2::LifetimeWithinSpoofLimit,
            WallEvidenceReasonV2::CancellationAboveSpoofThreshold,
            WallEvidenceReasonV2::ApproachAboveSpoofThreshold,
            WallEvidenceReasonV2::PriceStayedBeforeWall,
            WallEvidenceReasonV2::MatchedExecutionBelowSpoofLimit,
            WallEvidenceReasonV2::AllRequiredFeedsFresh,
            WallEvidenceReasonV2::AttributionComplete,
        ]);
        WallInterpretationV2::SuspectedSpoof
    } else if facts.execution_refill_cycles >= policy.iceberg_min_cycles
        && facts.currently_qualified
        && cumulative_execution_ratio > policy.iceberg_cumulative_execution_ratio
        && refill_ratio >= policy.refill_ratio
        && facts.currently_visible
    {
        evidence.extend([
            WallEvidenceReasonV2::MultipleExecutionRefillCycles,
            WallEvidenceReasonV2::VisibleQuantityRestored,
        ]);
        WallInterpretationV2::PossibleIceberg
    } else if facts.matched_trade_quantity > 0.0
        && facts.currently_qualified
        && refill_ratio >= policy.refill_ratio
        && facts.currently_visible
    {
        evidence.extend([
            WallEvidenceReasonV2::MatchedExecutionAboveThreshold,
            WallEvidenceReasonV2::ExecutionRefillCycleObserved,
            WallEvidenceReasonV2::VisibleQuantityRestored,
        ]);
        WallInterpretationV2::AbsorbingLiquidity
    } else if facts.currently_visible
        && facts.currently_qualified
        && facts.age_ms >= policy.confirmed_liquidity_ms
    {
        evidence.push(WallEvidenceReasonV2::PersistentAboveConfirmationThreshold);
        WallInterpretationV2::ConfirmedLiquidity
    } else if !facts.currently_visible && facts.attribution == AttributionCompletionV2::Pending {
        evidence.push(WallEvidenceReasonV2::AttributionPending);
        WallInterpretationV2::Unresolved
    } else {
        WallInterpretationV2::Unclassified
    };

    WallLifecycleDecisionV2 {
        state,
        interpretation,
        evidence,
    }
}

#[derive(Debug, Clone)]
pub struct WallLifecycleTrackerV2 {
    wall_id: String,
    current: WallCandidateV2,
    first_update_id: u64,
    last_update_id: u64,
    first_seen_ms: i64,
    last_seen_ms: i64,
    moved_count: u32,
}

impl WallLifecycleTrackerV2 {
    pub fn new(candidate: WallCandidateV2, update_id: u64, observed_at_ms: i64) -> Self {
        let wall_id = format!(
            "wall-v2:{:?}:{update_id}:{:016x}:{:016x}",
            candidate.side,
            candidate.inner_price.to_bits(),
            candidate.outer_price.to_bits()
        );
        Self {
            wall_id,
            current: candidate,
            first_update_id: update_id,
            last_update_id: update_id,
            first_seen_ms: observed_at_ms,
            last_seen_ms: observed_at_ms,
            moved_count: 0,
        }
    }

    pub fn wall_id(&self) -> &str {
        &self.wall_id
    }

    pub fn moved_count(&self) -> u32 {
        self.moved_count
    }

    pub fn observe(
        &mut self,
        candidate: &WallCandidateV2,
        update_id: u64,
        observed_at_ms: i64,
        maximum_gap_bps: f64,
    ) -> bool {
        if candidate.side != self.current.side
            || !candidate_ranges_match(&self.current, candidate, maximum_gap_bps)
        {
            return false;
        }
        if candidate.inner_price.to_bits() != self.current.inner_price.to_bits()
            || candidate.outer_price.to_bits() != self.current.outer_price.to_bits()
        {
            self.moved_count = self.moved_count.saturating_add(1);
        }
        self.current = candidate.clone();
        self.last_update_id = update_id;
        self.last_seen_ms = observed_at_ms;
        true
    }

    pub fn first_update_id(&self) -> u64 {
        self.first_update_id
    }

    pub fn last_update_id(&self) -> u64 {
        self.last_update_id
    }

    pub fn first_seen_ms(&self) -> i64 {
        self.first_seen_ms
    }

    pub fn last_seen_ms(&self) -> i64 {
        self.last_seen_ms
    }
}

fn candidate_ranges_match(
    previous: &WallCandidateV2,
    current: &WallCandidateV2,
    maximum_gap_bps: f64,
) -> bool {
    let previous_low = previous.inner_price.min(previous.outer_price);
    let previous_high = previous.inner_price.max(previous.outer_price);
    let current_low = current.inner_price.min(current.outer_price);
    let current_high = current.inner_price.max(current.outer_price);
    if previous_low <= current_high && current_low <= previous_high {
        return true;
    }
    let price_gap = if current_low > previous_high {
        current_low - previous_high
    } else {
        previous_low - current_high
    };
    let reference_price = ((previous_low + previous_high + current_low + current_high) / 4.0).abs();
    reference_price > f64::EPSILON && 10_000.0 * price_gap / reference_price <= maximum_gap_bps
}

#[cfg(test)]
mod tests {
    use trading_core::{
        liquidity_domain::LiquiditySide,
        liquidity_wall_v2::{WallInterpretationV2, WallLifecycleStateV2},
    };

    use crate::liquidity_wall_v2::candidates::WallCandidateV2;

    use super::{
        AttributionCompletionV2, WallLifecycleFactsV2, WallLifecyclePolicyV2,
        WallLifecycleTrackerV2, evaluate_wall_lifecycle,
    };

    fn policy() -> WallLifecyclePolicyV2 {
        WallLifecyclePolicyV2 {
            minimum_candidate_updates: 3,
            spoof_max_lifetime_ms: 10_000,
            spoof_withdrawal_ratio: 0.80,
            spoof_approach_ratio: 0.50,
            spoof_max_execution_ratio: 0.10,
            execution_ratio: 0.20,
            refill_ratio: 0.60,
            iceberg_min_cycles: 2,
            iceberg_cumulative_execution_ratio: 1.0,
            confirmed_liquidity_ms: 30_000,
        }
    }

    fn facts() -> WallLifecycleFactsV2 {
        WallLifecycleFactsV2 {
            relative_size_qualified: true,
            currently_qualified: true,
            age_ms: 5_000,
            peak_quantity: 100.0,
            current_quantity: 100.0,
            matched_trade_quantity: 0.0,
            cumulative_matched_trade_quantity: 0.0,
            estimated_cancelled_quantity: 0.0,
            refilled_quantity: 0.0,
            execution_refill_cycles: 0,
            initial_distance_bps: 10.0,
            current_distance_bps: 10.0,
            minimum_distance_bps: 10.0,
            price_crossed_wall: false,
            consecutive_updates: 3,
            currently_visible: true,
            attribution: AttributionCompletionV2::Complete,
            depth_sequence_continuous: true,
            depth_fresh: true,
            book_ticker_fresh: true,
            agg_trade_fresh: true,
            reconnected_during_lifecycle: false,
        }
    }

    #[test]
    fn candidate_remains_forming_until_three_consecutive_updates() {
        let mut input = facts();
        input.consecutive_updates = 2;
        let decision = evaluate_wall_lifecycle(&input, &policy());
        assert_eq!(decision.state, WallLifecycleStateV2::Forming);
        assert_eq!(decision.interpretation, WallInterpretationV2::Unclassified);
    }

    #[test]
    fn disappeared_early_candidate_is_not_an_active_forming_wall() {
        for updates in [1, 2] {
            for attribution in [
                AttributionCompletionV2::Complete,
                AttributionCompletionV2::Pending,
            ] {
                let mut input = facts();
                input.consecutive_updates = updates;
                input.currently_visible = false;
                input.current_quantity = 0.0;
                input.attribution = attribution;
                let decision = evaluate_wall_lifecycle(&input, &policy());
                assert_eq!(decision.state, WallLifecycleStateV2::Withdrawn);
                if attribution == AttributionCompletionV2::Pending {
                    assert_eq!(decision.interpretation, WallInterpretationV2::Unresolved);
                }
            }
        }
    }

    #[test]
    fn consumed_early_candidate_is_not_an_active_forming_wall() {
        let mut input = facts();
        input.consecutive_updates = 1;
        input.currently_visible = false;
        input.current_quantity = 0.0;
        input.matched_trade_quantity = 100.0;
        input.cumulative_matched_trade_quantity = 100.0;
        assert_eq!(
            evaluate_wall_lifecycle(&input, &policy()).state,
            WallLifecycleStateV2::Consumed
        );
        input.depth_fresh = false;
        assert_eq!(
            evaluate_wall_lifecycle(&input, &policy()).state,
            WallLifecycleStateV2::Unavailable
        );
    }

    #[test]
    fn pure_execution_consumption_is_consumed_and_never_spoof() {
        let mut input = facts();
        input.current_quantity = 5.0;
        input.matched_trade_quantity = 95.0;
        input.cumulative_matched_trade_quantity = 95.0;
        input.minimum_distance_bps = 2.0;
        input.current_distance_bps = 2.0;
        let decision = evaluate_wall_lifecycle(&input, &policy());
        assert_eq!(decision.state, WallLifecycleStateV2::Consumed);
        assert_ne!(
            decision.interpretation,
            WallInterpretationV2::SuspectedSpoof
        );
    }

    #[test]
    fn far_away_ordinary_withdrawal_is_not_spoof() {
        let mut input = facts();
        input.current_quantity = 10.0;
        input.estimated_cancelled_quantity = 90.0;
        input.currently_visible = false;
        input.minimum_distance_bps = 8.0;
        input.current_distance_bps = 8.0;
        let decision = evaluate_wall_lifecycle(&input, &policy());
        assert_eq!(decision.state, WallLifecycleStateV2::Withdrawn);
        assert_ne!(
            decision.interpretation,
            WallInterpretationV2::SuspectedSpoof
        );
    }

    #[test]
    fn suspected_spoof_requires_the_complete_strict_evidence_conjunction() {
        let mut strict = facts();
        strict.current_quantity = 10.0;
        strict.estimated_cancelled_quantity = 90.0;
        strict.matched_trade_quantity = 5.0;
        strict.cumulative_matched_trade_quantity = 5.0;
        strict.minimum_distance_bps = 4.0;
        strict.current_distance_bps = 4.0;
        strict.currently_visible = false;

        let decision = evaluate_wall_lifecycle(&strict, &policy());
        assert_eq!(decision.state, WallLifecycleStateV2::Withdrawn);
        assert_eq!(
            decision.interpretation,
            WallInterpretationV2::SuspectedSpoof
        );

        let mut variants = Vec::new();
        let mut missing_approach = strict.clone();
        missing_approach.minimum_distance_bps = 6.0;
        variants.push(missing_approach);
        let mut too_much_execution = strict.clone();
        too_much_execution.matched_trade_quantity = 11.0;
        variants.push(too_much_execution);
        let mut crossed = strict.clone();
        crossed.price_crossed_wall = true;
        variants.push(crossed);
        let mut pending = strict.clone();
        pending.attribution = AttributionCompletionV2::Pending;
        variants.push(pending);
        let mut stale = strict.clone();
        stale.agg_trade_fresh = false;
        variants.push(stale);

        assert!(variants.into_iter().all(|variant| {
            evaluate_wall_lifecycle(&variant, &policy()).interpretation
                != WallInterpretationV2::SuspectedSpoof
        }));
    }

    #[test]
    fn execution_refill_is_absorption_and_two_cycles_can_confirm_possible_iceberg() {
        let mut absorption = facts();
        absorption.matched_trade_quantity = 30.0;
        absorption.cumulative_matched_trade_quantity = 30.0;
        absorption.refilled_quantity = 20.0;
        absorption.current_quantity = 90.0;
        let decision = evaluate_wall_lifecycle(&absorption, &policy());
        assert_eq!(decision.state, WallLifecycleStateV2::Refilling);
        assert_eq!(
            decision.interpretation,
            WallInterpretationV2::AbsorbingLiquidity
        );

        absorption.execution_refill_cycles = 2;
        absorption.cumulative_matched_trade_quantity = 120.0;
        let decision = evaluate_wall_lifecycle(&absorption, &policy());
        assert_eq!(
            decision.interpretation,
            WallInterpretationV2::PossibleIceberg
        );
    }

    #[test]
    fn standing_wall_becomes_confirmed_only_after_thirty_seconds() {
        let mut input = facts();
        input.age_ms = 29_999;
        assert_eq!(
            evaluate_wall_lifecycle(&input, &policy()).interpretation,
            WallInterpretationV2::Unclassified
        );
        input.age_ms = 30_000;
        assert_eq!(
            evaluate_wall_lifecycle(&input, &policy()).interpretation,
            WallInterpretationV2::ConfirmedLiquidity
        );
    }

    #[test]
    fn stale_sources_are_unavailable_while_gaps_and_reconnects_are_unresolved() {
        let mut stale = facts();
        stale.depth_fresh = false;
        let decision = evaluate_wall_lifecycle(&stale, &policy());
        assert_eq!(decision.state, WallLifecycleStateV2::Unavailable);
        assert_eq!(decision.interpretation, WallInterpretationV2::Unavailable);

        let mut gap = facts();
        gap.depth_sequence_continuous = false;
        assert_eq!(
            evaluate_wall_lifecycle(&gap, &policy()).state,
            WallLifecycleStateV2::Unresolved
        );
        let mut reconnect = facts();
        reconnect.reconnected_during_lifecycle = true;
        assert_eq!(
            evaluate_wall_lifecycle(&reconnect, &policy()).state,
            WallLifecycleStateV2::Unresolved
        );
    }

    fn candidate(inner_price: f64, outer_price: f64) -> WallCandidateV2 {
        WallCandidateV2 {
            side: LiquiditySide::Below,
            inner_price,
            outer_price,
            inner_distance_bps: 2.0,
            outer_distance_bps: 3.0,
            level_count: 2,
            quantity: 100.0,
            notional_usdt: 1_000_000.0,
            side_notional_share: 0.10,
            segment_notional_share: 0.50,
            local_median_multiple: 5.0,
            side_notional_rank: 1,
            side_notional_percentile: 0.99,
            notional_before_wall: 100_000.0,
            notional_after_wall: 2_000_000.0,
            opposite_cumulative_notional_ratio: Some(2.0),
        }
    }

    #[test]
    fn identity_tracks_real_overlapping_prices_without_fixed_band_or_bucket_key() {
        let mut tracker = WallLifecycleTrackerV2::new(candidate(99.98, 99.97), 100, 1_000);
        let original_id = tracker.wall_id().to_string();
        assert!(tracker.observe(&candidate(99.979, 99.969), 101, 1_100, 1.5));
        assert_eq!(tracker.wall_id(), original_id);
        assert_eq!(tracker.moved_count(), 1);
        assert!(!tracker.observe(&candidate(99.90, 99.89), 102, 1_200, 1.5));
    }
}
