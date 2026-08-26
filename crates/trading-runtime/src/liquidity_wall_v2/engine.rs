use chrono::{TimeZone, Utc};
use sha2::{Digest, Sha256};
use trading_core::{
    liquidity_domain::LiquiditySide,
    liquidity_wall_v2::{
        EmpiricalLiquiditySegmentV1, LiquidityApiSnapshotV2, WallEvidenceReasonV2,
        WallInterpretationV2, WallLifecycleStateV2, WallObservationV2,
    },
};

use super::{
    candidates::{WallCandidatePolicyV2, WallCandidateV2, detect_wall_candidates},
    lifecycle::{
        AttributionCompletionV2, WallLifecycleFactsV2, WallLifecyclePolicyV2,
        evaluate_wall_lifecycle,
    },
    topology::{
        EmpiricalSideTopologyV1, EmpiricalTopologyPolicy, TopologyLevel,
        build_empirical_side_topology,
    },
};
use crate::config::WallV2Config;

#[derive(Debug, Clone)]
pub struct LiquidityWallV2EnginePolicy {
    pub topology: EmpiricalTopologyPolicy,
    pub candidates: WallCandidatePolicyV2,
    pub lifecycle: WallLifecyclePolicyV2,
    pub warmup_ms: i64,
    pub topology_interval_ms: i64,
    pub source_freshness_ms: i64,
    pub config_hash: String,
}

impl LiquidityWallV2EnginePolicy {
    pub fn from_config(config: &WallV2Config) -> anyhow::Result<Self> {
        config.validate()?;
        let config_hash = format!("sha256:{:x}", Sha256::digest(serde_json::to_vec(config)?));
        Ok(Self {
            topology: EmpiricalTopologyPolicy {
                cumulative_notional_shares: config.cumulative_notional_shares.clone(),
                gap_median_multiplier: config.gap_median_multiplier,
                gap_quantile: config.gap_quantile,
            },
            candidates: WallCandidatePolicyV2 {
                local_peer_levels: config.local_peer_levels,
                minimum_peer_levels: config.minimum_peer_levels,
                minimum_local_median_multiple: config.minimum_local_median_multiple,
                minimum_side_notional_share: config.minimum_side_notional_share,
                minimum_notional_usdt: config.minimum_notional_usdt,
                maximum_candidate_distance_bps: config.maximum_candidate_distance_bps,
                cluster_gap_quantile: config.cluster_gap_quantile,
            },
            lifecycle: WallLifecyclePolicyV2 {
                minimum_candidate_updates: config.minimum_candidate_updates,
                spoof_max_lifetime_ms: config.spoof_max_lifetime_secs.saturating_mul(1_000),
                spoof_withdrawal_ratio: config.spoof_withdrawal_ratio,
                spoof_approach_ratio: config.spoof_approach_ratio,
                spoof_max_execution_ratio: config.spoof_max_execution_ratio,
                execution_ratio: config.execution_ratio,
                refill_ratio: config.refill_ratio,
                iceberg_min_cycles: config.iceberg_min_cycles,
                iceberg_cumulative_execution_ratio: config.iceberg_cumulative_execution_ratio,
                confirmed_liquidity_ms: config.confirmed_liquidity_secs.saturating_mul(1_000),
            },
            warmup_ms: i64::try_from(config.warmup_secs.saturating_mul(1_000)).unwrap_or(i64::MAX),
            topology_interval_ms: i64::try_from(config.topology_interval_ms).unwrap_or(i64::MAX),
            source_freshness_ms: i64::try_from(config.source_freshness_ms).unwrap_or(i64::MAX),
            config_hash,
        })
    }

    #[cfg(test)]
    fn test_policy() -> Self {
        Self {
            topology: EmpiricalTopologyPolicy {
                cumulative_notional_shares: vec![0.05, 0.15, 0.30, 0.50, 0.70, 0.85, 0.95, 1.0],
                gap_median_multiplier: 3.0,
                gap_quantile: 0.95,
            },
            candidates: WallCandidatePolicyV2 {
                local_peer_levels: 50,
                minimum_peer_levels: 20,
                minimum_local_median_multiple: 4.0,
                minimum_side_notional_share: 0.01,
                minimum_notional_usdt: 100_000.0,
                maximum_candidate_distance_bps: 50.0,
                cluster_gap_quantile: 0.75,
            },
            lifecycle: WallLifecyclePolicyV2 {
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
            },
            warmup_ms: 30_000,
            topology_interval_ms: 1_000,
            source_freshness_ms: 1_000,
            config_hash: "sha256:test".into(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct WallDepthFrameV2 {
    pub observed_at_ms: i64,
    pub update_id: u64,
    pub mid_price: f64,
    pub bids: Vec<(f64, f64)>,
    pub asks: Vec<(f64, f64)>,
    pub depth_sequence_continuous: bool,
    pub depth_age_ms: i64,
    pub book_ticker_age_ms: i64,
    pub agg_trade_age_ms: i64,
}

#[derive(Debug, Clone, Default)]
pub struct WallEngineSnapshotV2 {
    pub warmed_up: bool,
    pub depth_sequence_continuous: bool,
    pub topology_observed_at_ms: Option<i64>,
    pub trustworthy_bid_coverage_bps: f64,
    pub trustworthy_ask_coverage_bps: f64,
    pub bid_segments: Vec<EmpiricalLiquiditySegmentV1>,
    pub ask_segments: Vec<EmpiricalLiquiditySegmentV1>,
    pub walls: Vec<WallObservationV2>,
}

impl WallEngineSnapshotV2 {
    pub fn to_api_snapshot(
        &self,
        symbol: impl Into<String>,
        run_id: impl Into<String>,
        config_hash: impl Into<String>,
        persistence_paused_low_disk: bool,
        now_ms: i64,
    ) -> LiquidityApiSnapshotV2 {
        let generated_at = Utc
            .timestamp_millis_opt(now_ms)
            .single()
            .unwrap_or_else(Utc::now);
        LiquidityApiSnapshotV2 {
            schema_version: "liquidity_api_snapshot.v2".into(),
            generated_at,
            symbol: symbol.into(),
            run_id: run_id.into(),
            config_hash: config_hash.into(),
            warmed_up: self.warmed_up,
            trustworthy_bid_coverage_bps: self.trustworthy_bid_coverage_bps,
            trustworthy_ask_coverage_bps: self.trustworthy_ask_coverage_bps,
            topology_observed_at: self
                .topology_observed_at_ms
                .and_then(|value| Utc.timestamp_millis_opt(value).single()),
            depth_sequence_continuous: self.depth_sequence_continuous,
            pending_attributions: self
                .walls
                .iter()
                .filter(|wall| wall.attribution_pending)
                .count(),
            persistence_paused_low_disk,
            persistence_available_bytes: None,
            persistence_last_error: None,
            bid_segments: self.bid_segments.clone(),
            ask_segments: self.ask_segments.clone(),
            walls: self.walls.clone(),
        }
    }
}

#[derive(Debug, Clone)]
struct TrackedWall {
    wall_id: String,
    candidate: WallCandidateV2,
    first_seen_ms: i64,
    last_seen_ms: i64,
    first_update_id: u64,
    last_update_id: u64,
    min_quantity: f64,
    max_quantity: f64,
    peak_quantity: f64,
    min_notional: f64,
    max_notional: f64,
    peak_notional: f64,
    min_distance_bps: f64,
    initial_distance_bps: f64,
    added_quantity: f64,
    appeared_count: u32,
    disappeared_count: u32,
    reappeared_count: u32,
    moved_count: u32,
    consecutive_updates: u32,
    currently_visible: bool,
}

impl TrackedWall {
    fn new(candidate: WallCandidateV2, update_id: u64, observed_at_ms: i64) -> Self {
        Self {
            wall_id: format!(
                "wall-v2:{:?}:{update_id}:{:016x}:{:016x}",
                candidate.side,
                candidate.inner_price.to_bits(),
                candidate.outer_price.to_bits()
            ),
            min_quantity: candidate.quantity,
            max_quantity: candidate.quantity,
            peak_quantity: candidate.quantity,
            min_notional: candidate.notional_usdt,
            max_notional: candidate.notional_usdt,
            peak_notional: candidate.notional_usdt,
            min_distance_bps: candidate.inner_distance_bps,
            initial_distance_bps: candidate.inner_distance_bps,
            candidate,
            first_seen_ms: observed_at_ms,
            last_seen_ms: observed_at_ms,
            first_update_id: update_id,
            last_update_id: update_id,
            added_quantity: 0.0,
            appeared_count: 1,
            disappeared_count: 0,
            reappeared_count: 0,
            moved_count: 0,
            consecutive_updates: 1,
            currently_visible: true,
        }
    }

    fn observe(&mut self, candidate: WallCandidateV2, update_id: u64, observed_at_ms: i64) {
        let previous_quantity = self.candidate.quantity;
        if !self.currently_visible {
            self.reappeared_count = self.reappeared_count.saturating_add(1);
            self.appeared_count = self.appeared_count.saturating_add(1);
        }
        if self.candidate.inner_price.to_bits() != candidate.inner_price.to_bits()
            || self.candidate.outer_price.to_bits() != candidate.outer_price.to_bits()
        {
            self.moved_count = self.moved_count.saturating_add(1);
        }
        self.added_quantity += (candidate.quantity - previous_quantity).max(0.0);
        self.min_quantity = self.min_quantity.min(candidate.quantity);
        self.max_quantity = self.max_quantity.max(candidate.quantity);
        self.peak_quantity = self.peak_quantity.max(candidate.quantity);
        self.min_notional = self.min_notional.min(candidate.notional_usdt);
        self.max_notional = self.max_notional.max(candidate.notional_usdt);
        self.peak_notional = self.peak_notional.max(candidate.notional_usdt);
        self.min_distance_bps = self.min_distance_bps.min(candidate.inner_distance_bps);
        self.candidate = candidate;
        self.last_update_id = update_id;
        self.last_seen_ms = observed_at_ms;
        self.consecutive_updates = self.consecutive_updates.saturating_add(1);
        self.currently_visible = true;
    }
}

pub struct LiquidityWallV2Engine {
    policy: LiquidityWallV2EnginePolicy,
    healthy_since_ms: Option<i64>,
    last_observed_at_ms: Option<i64>,
    sequence_continuous: bool,
    sources_fresh: bool,
    topology_observed_at_ms: Option<i64>,
    bid_topology: Option<EmpiricalSideTopologyV1>,
    ask_topology: Option<EmpiricalSideTopologyV1>,
    tracked: Vec<TrackedWall>,
}

impl LiquidityWallV2Engine {
    pub fn new(policy: LiquidityWallV2EnginePolicy) -> Self {
        Self {
            policy,
            healthy_since_ms: None,
            last_observed_at_ms: None,
            sequence_continuous: false,
            sources_fresh: false,
            topology_observed_at_ms: None,
            bid_topology: None,
            ask_topology: None,
            tracked: Vec::new(),
        }
    }

    pub fn observe_depth(&mut self, frame: WallDepthFrameV2) {
        self.last_observed_at_ms = Some(frame.observed_at_ms);
        self.sources_fresh = [
            frame.depth_age_ms,
            frame.book_ticker_age_ms,
            frame.agg_trade_age_ms,
        ]
        .into_iter()
        .all(|age| age >= 0 && age <= self.policy.source_freshness_ms);

        if !frame.depth_sequence_continuous {
            self.invalidate_sequence(frame.observed_at_ms);
            return;
        }
        self.sequence_continuous = true;
        if self.sources_fresh {
            self.healthy_since_ms.get_or_insert(frame.observed_at_ms);
        } else {
            self.healthy_since_ms = None;
        }

        let bid_levels = frame
            .bids
            .iter()
            .map(|(price, quantity)| TopologyLevel {
                price: *price,
                quantity: *quantity,
            })
            .collect::<Vec<_>>();
        let ask_levels = frame
            .asks
            .iter()
            .map(|(price, quantity)| TopologyLevel {
                price: *price,
                quantity: *quantity,
            })
            .collect::<Vec<_>>();
        let bids = build_empirical_side_topology(
            LiquiditySide::Below,
            frame.mid_price,
            &bid_levels,
            &self.policy.topology,
        );
        let asks = build_empirical_side_topology(
            LiquiditySide::Above,
            frame.mid_price,
            &ask_levels,
            &self.policy.topology,
        );
        let mut candidates = Vec::new();
        if let Some(bids) = bids.as_ref() {
            candidates.extend(detect_wall_candidates(
                bids,
                asks.as_ref(),
                &self.policy.candidates,
            ));
        }
        if let Some(asks) = asks.as_ref() {
            candidates.extend(detect_wall_candidates(
                asks,
                bids.as_ref(),
                &self.policy.candidates,
            ));
        }

        let mut matched = vec![false; self.tracked.len()];
        for candidate in candidates {
            let existing = self.tracked.iter().enumerate().find_map(|(index, wall)| {
                (!matched[index] && wall_matches(&wall.candidate, &candidate)).then_some(index)
            });
            if let Some(index) = existing {
                matched[index] = true;
                self.tracked[index].observe(candidate, frame.update_id, frame.observed_at_ms);
            } else {
                self.tracked.push(TrackedWall::new(
                    candidate,
                    frame.update_id,
                    frame.observed_at_ms,
                ));
                matched.push(true);
            }
        }
        for (index, wall) in self.tracked.iter_mut().enumerate() {
            if !matched.get(index).copied().unwrap_or(false) && wall.currently_visible {
                wall.currently_visible = false;
                wall.disappeared_count = wall.disappeared_count.saturating_add(1);
                wall.consecutive_updates = 0;
            }
        }

        if self.topology_observed_at_ms.is_none_or(|last| {
            frame.observed_at_ms.saturating_sub(last) >= self.policy.topology_interval_ms
        }) {
            self.bid_topology = bids;
            self.ask_topology = asks;
            self.topology_observed_at_ms = Some(frame.observed_at_ms);
        }
    }

    pub fn invalidate_sequence(&mut self, observed_at_ms: i64) {
        self.last_observed_at_ms = Some(observed_at_ms);
        self.sequence_continuous = false;
        self.healthy_since_ms = None;
        for wall in &mut self.tracked {
            if wall.currently_visible {
                wall.disappeared_count = wall.disappeared_count.saturating_add(1);
            }
            wall.currently_visible = false;
            wall.consecutive_updates = 0;
        }
    }

    pub fn snapshot(&self, now_ms: i64) -> WallEngineSnapshotV2 {
        let warmed_up = self.sources_fresh
            && self.sequence_continuous
            && self
                .healthy_since_ms
                .is_some_and(|start| now_ms.saturating_sub(start) >= self.policy.warmup_ms);
        WallEngineSnapshotV2 {
            warmed_up,
            depth_sequence_continuous: self.sequence_continuous,
            topology_observed_at_ms: self.topology_observed_at_ms,
            trustworthy_bid_coverage_bps: self
                .bid_topology
                .as_ref()
                .map_or(0.0, |book| book.trustworthy_coverage_bps),
            trustworthy_ask_coverage_bps: self
                .ask_topology
                .as_ref()
                .map_or(0.0, |book| book.trustworthy_coverage_bps),
            bid_segments: self
                .bid_topology
                .as_ref()
                .map_or_else(Vec::new, |book| book.segments.clone()),
            ask_segments: self
                .ask_topology
                .as_ref()
                .map_or_else(Vec::new, |book| book.segments.clone()),
            walls: self
                .tracked
                .iter()
                .map(|wall| self.wall_observation(wall, now_ms))
                .collect(),
        }
    }

    fn wall_observation(&self, wall: &TrackedWall, now_ms: i64) -> WallObservationV2 {
        let unavailable = !self.sources_fresh;
        let unresolved = !self.sequence_continuous;
        let decision = if unavailable {
            super::lifecycle::WallLifecycleDecisionV2 {
                state: WallLifecycleStateV2::Unavailable,
                interpretation: WallInterpretationV2::Unavailable,
                evidence: vec![WallEvidenceReasonV2::SourceStale],
            }
        } else if unresolved {
            super::lifecycle::WallLifecycleDecisionV2 {
                state: WallLifecycleStateV2::Unresolved,
                interpretation: WallInterpretationV2::Unresolved,
                evidence: vec![WallEvidenceReasonV2::DepthSequenceGap],
            }
        } else {
            evaluate_wall_lifecycle(
                &WallLifecycleFactsV2 {
                    relative_size_qualified: true,
                    age_ms: now_ms.saturating_sub(wall.first_seen_ms).max(0) as u64,
                    peak_quantity: wall.peak_quantity,
                    current_quantity: if wall.currently_visible {
                        wall.candidate.quantity
                    } else {
                        0.0
                    },
                    matched_trade_quantity: 0.0,
                    cumulative_matched_trade_quantity: 0.0,
                    estimated_cancelled_quantity: 0.0,
                    refilled_quantity: 0.0,
                    execution_refill_cycles: 0,
                    initial_distance_bps: wall.initial_distance_bps,
                    current_distance_bps: wall.candidate.inner_distance_bps,
                    minimum_distance_bps: wall.min_distance_bps,
                    price_crossed_wall: false,
                    consecutive_updates: wall.consecutive_updates,
                    currently_visible: wall.currently_visible,
                    attribution: if wall.currently_visible {
                        AttributionCompletionV2::Complete
                    } else {
                        AttributionCompletionV2::Pending
                    },
                    depth_sequence_continuous: true,
                    depth_fresh: true,
                    book_ticker_fresh: true,
                    agg_trade_fresh: true,
                    reconnected_during_lifecycle: false,
                },
                &self.policy.lifecycle,
            )
        };
        let observed_at = Utc
            .timestamp_millis_opt(now_ms)
            .single()
            .unwrap_or_else(Utc::now);
        WallObservationV2 {
            wall_id: wall.wall_id.clone(),
            observed_at,
            side: wall.candidate.side,
            inner_price: wall.candidate.inner_price,
            outer_price: wall.candidate.outer_price,
            current_quantity: if wall.currently_visible {
                wall.candidate.quantity
            } else {
                0.0
            },
            min_quantity: wall.min_quantity,
            max_quantity: wall.max_quantity,
            peak_quantity: wall.peak_quantity,
            current_notional_usdt: if wall.currently_visible {
                wall.candidate.notional_usdt
            } else {
                0.0
            },
            min_notional_usdt: wall.min_notional,
            max_notional_usdt: wall.max_notional,
            peak_notional_usdt: wall.peak_notional,
            side_notional_share: wall.candidate.side_notional_share,
            segment_notional_share: wall.candidate.segment_notional_share,
            local_median_multiple: wall.candidate.local_median_multiple,
            side_notional_rank: wall.candidate.side_notional_rank,
            side_notional_percentile: wall.candidate.side_notional_percentile,
            notional_before_wall: wall.candidate.notional_before_wall,
            notional_after_wall: wall.candidate.notional_after_wall,
            opposite_cumulative_notional_ratio: wall.candidate.opposite_cumulative_notional_ratio,
            initial_distance_bps: wall.initial_distance_bps,
            current_distance_bps: wall.candidate.inner_distance_bps,
            minimum_distance_bps: wall.min_distance_bps,
            added_quantity: wall.added_quantity,
            estimated_cancelled_quantity: 0.0,
            matched_trade_quantity: 0.0,
            refilled_quantity: 0.0,
            appeared_count: wall.appeared_count,
            disappeared_count: wall.disappeared_count,
            reappeared_count: wall.reappeared_count,
            moved_count: wall.moved_count,
            consecutive_updates: wall.consecutive_updates,
            first_depth_update_id: wall.first_update_id,
            last_depth_update_id: wall.last_update_id,
            first_aggregate_trade_id: None,
            last_aggregate_trade_id: None,
            state: decision.state,
            interpretation: decision.interpretation,
            evidence: decision.evidence,
            attribution_pending: !wall.currently_visible,
            sources_fresh: self.sources_fresh,
            depth_sequence_continuous: self.sequence_continuous,
            config_hash: self.policy.config_hash.clone(),
        }
    }
}

fn wall_matches(previous: &WallCandidateV2, current: &WallCandidateV2) -> bool {
    if previous.side != current.side {
        return false;
    }
    let previous_low = previous.inner_price.min(previous.outer_price);
    let previous_high = previous.inner_price.max(previous.outer_price);
    let current_low = current.inner_price.min(current.outer_price);
    let current_high = current.inner_price.max(current.outer_price);
    previous_low <= current_high && current_low <= previous_high
}

#[cfg(test)]
mod tests {
    use trading_core::{
        liquidity_domain::LiquiditySide,
        liquidity_wall_v2::{WallInterpretationV2, WallLifecycleStateV2},
    };

    use super::{LiquidityWallV2Engine, LiquidityWallV2EnginePolicy, WallDepthFrameV2};

    fn frame(at_ms: i64, update_id: u64) -> WallDepthFrameV2 {
        let bids = (0..30)
            .map(|index| {
                let price = 99.99 - index as f64 * 0.01;
                let quantity = if index == 4 { 2_000.0 } else { 10.0 };
                (price, quantity)
            })
            .collect();
        let asks = (0..30)
            .map(|index| (100.01 + index as f64 * 0.01, 10.0))
            .collect();
        WallDepthFrameV2 {
            observed_at_ms: at_ms,
            update_id,
            mid_price: 100.0,
            bids,
            asks,
            depth_sequence_continuous: true,
            depth_age_ms: 0,
            book_ticker_age_ms: 0,
            agg_trade_age_ms: 0,
        }
    }

    #[test]
    fn candidates_are_tracked_during_warmup_but_not_published_as_confirmed() {
        let mut engine = LiquidityWallV2Engine::new(LiquidityWallV2EnginePolicy::test_policy());
        for update in 1..=3 {
            engine.observe_depth(frame(update * 100, update as u64));
        }
        let snapshot = engine.snapshot(300);
        assert!(!snapshot.warmed_up);
        assert_eq!(snapshot.walls.len(), 1);
        assert_eq!(snapshot.walls[0].side, LiquiditySide::Below);
        assert_ne!(
            snapshot.walls[0].interpretation,
            WallInterpretationV2::ConfirmedLiquidity
        );
    }

    #[test]
    fn healthy_engine_becomes_ready_only_after_full_warmup() {
        let mut policy = LiquidityWallV2EnginePolicy::test_policy();
        policy.warmup_ms = 30_000;
        let mut engine = LiquidityWallV2Engine::new(policy);
        engine.observe_depth(frame(1_000, 1));
        engine.observe_depth(frame(30_999, 2));
        assert!(!engine.snapshot(30_999).warmed_up);
        engine.observe_depth(frame(31_000, 3));
        assert!(engine.snapshot(31_000).warmed_up);
    }

    #[test]
    fn sequence_gap_invalidates_walls_and_restarts_warmup() {
        let mut policy = LiquidityWallV2EnginePolicy::test_policy();
        policy.warmup_ms = 1_000;
        let mut engine = LiquidityWallV2Engine::new(policy);
        engine.observe_depth(frame(1_000, 1));
        engine.observe_depth(frame(2_000, 2));
        assert!(engine.snapshot(2_000).warmed_up);

        let mut broken = frame(2_100, 4);
        broken.depth_sequence_continuous = false;
        engine.observe_depth(broken);
        let unavailable = engine.snapshot(2_100);
        assert!(!unavailable.warmed_up);
        assert!(unavailable.walls.iter().all(|wall| {
            wall.state == WallLifecycleStateV2::Unresolved
                && wall.interpretation == WallInterpretationV2::Unresolved
        }));

        engine.observe_depth(frame(2_200, 5));
        assert!(!engine.snapshot(2_200).warmed_up);
    }

    #[test]
    fn stale_required_source_makes_wall_output_unavailable() {
        let mut engine = LiquidityWallV2Engine::new(LiquidityWallV2EnginePolicy::test_policy());
        let mut stale = frame(1_000, 1);
        stale.agg_trade_age_ms = 1_001;
        engine.observe_depth(stale);
        let snapshot = engine.snapshot(1_000);
        assert!(!snapshot.warmed_up);
        assert!(snapshot.walls.iter().all(|wall| {
            wall.state == WallLifecycleStateV2::Unavailable
                && wall.interpretation == WallInterpretationV2::Unavailable
        }));
    }

    #[test]
    fn topology_publication_is_throttled_to_one_second() {
        let mut engine = LiquidityWallV2Engine::new(LiquidityWallV2EnginePolicy::test_policy());
        engine.observe_depth(frame(1_000, 1));
        assert_eq!(engine.snapshot(1_000).topology_observed_at_ms, Some(1_000));
        engine.observe_depth(frame(1_500, 2));
        assert_eq!(engine.snapshot(1_500).topology_observed_at_ms, Some(1_000));
        engine.observe_depth(frame(2_000, 3));
        assert_eq!(engine.snapshot(2_000).topology_observed_at_ms, Some(2_000));
    }
}
