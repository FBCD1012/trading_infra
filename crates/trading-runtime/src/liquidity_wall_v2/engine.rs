use std::collections::VecDeque;

use chrono::{TimeZone, Utc};
use sha2::{Digest, Sha256};
use trading_core::{
    liquidity_domain::LiquiditySide,
    liquidity_wall_v2::{
        EmpiricalLiquiditySegmentV1, LiquidityApiSnapshotV2, LiquidityVacuumRegionV1,
        NearBookEvidenceV1, WallBookPresenceV1, WallEvidenceReasonV2, WallInterpretationV2,
        WallLifecycleStateV2, WallObservationV2,
    },
};
use trading_infra::liquidity_wall_topology_v2::TopologyDerivationContextV2;

use super::{
    attribution::{
        AttributionDataQualityV2, AttributionResultV2, ExecutionEvidenceV1,
        ProvisionalDepthRemovalV2, attribute_depth_removal,
    },
    candidates::{
        WallCandidatePolicyV2, WallCandidateV2, detect_wall_candidates_with_statistics,
        prepare_candidate_statistics,
    },
    lifecycle::{
        AttributionCompletionV2, WallLifecycleFactsV2, WallLifecyclePolicyV2,
        evaluate_wall_lifecycle,
    },
    topology::{
        EmpiricalSideTopologyV1, EmpiricalTopologyPolicy, EmpiricalVacuumRegionV1, TopologyLevel,
        build_empirical_side_topology_with_vacuum,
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
    pub freshness_state_retention_ms: i64,
    pub attribution_wait_ms: u64,
    pub vacuum_min_persistent_snapshots: u32,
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
                local_peer_levels: config.local_peer_levels,
                minimum_peer_levels: config.minimum_peer_levels,
                density_recovery_ratio: config.vacuum_density_recovery_ratio,
                vacuum_max_density_ratio: config.vacuum_max_density_ratio,
                vacuum_min_span_local_medians: config.vacuum_min_span_local_medians,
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
            freshness_state_retention_ms: i64::try_from(config.freshness_state_retention_ms)
                .unwrap_or(i64::MAX),
            attribution_wait_ms: config.attribution_wait_ms,
            vacuum_min_persistent_snapshots: config.vacuum_min_persistent_snapshots,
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
                local_peer_levels: 50,
                minimum_peer_levels: 20,
                density_recovery_ratio: 0.60,
                vacuum_max_density_ratio: 0.50,
                vacuum_min_span_local_medians: 6.0,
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
            freshness_state_retention_ms: 3_000,
            attribution_wait_ms: 250,
            vacuum_min_persistent_snapshots: 3,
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
    /// True while the aggregate-trade stream is inside its websocket idle
    /// timeout. A quiet market can have an old last trade without a broken feed.
    pub agg_trade_stream_healthy: bool,
}

#[derive(Debug, Clone, Default)]
pub struct WallEngineSnapshotV2 {
    pub adaptive_depth: Option<trading_core::adaptive_depth::AdaptiveDepthV1>,
    pub aggregate_depth: Option<trading_core::range_depth::RangeDepthV1>,
    pub near_book: Option<NearBookEvidenceV1>,
    pub warmed_up: bool,
    pub depth_sequence_continuous: bool,
    pub depth_age_ms: Option<i64>,
    pub book_ticker_age_ms: Option<i64>,
    pub agg_trade_age_ms: Option<i64>,
    pub topology_observed_at_ms: Option<i64>,
    pub trustworthy_bid_coverage_bps: f64,
    pub trustworthy_ask_coverage_bps: f64,
    pub bid_segments: Vec<EmpiricalLiquiditySegmentV1>,
    pub ask_segments: Vec<EmpiricalLiquiditySegmentV1>,
    pub vacuum_regions: Vec<LiquidityVacuumRegionV1>,
    pub walls: Vec<WallObservationV2>,
    pub pending_attributions: usize,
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
            trade_input: None,
            adaptive_depth: self.adaptive_depth.clone(),
            aggregate_depth: self.aggregate_depth.clone(),
            near_book: self.near_book.clone(),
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
            depth_age_ms: self.depth_age_ms,
            book_ticker_age_ms: self.book_ticker_age_ms,
            agg_trade_age_ms: self.agg_trade_age_ms,
            pending_attributions: self.pending_attributions,
            persistence_paused_low_disk,
            persistence_worker_running: false,
            persistence_topology_rows_rejected: 0,
            persistence_available_bytes: None,
            persistence_last_error: None,
            persistence_topology_logical_bytes: 0,
            persistence_topology_compressed_bytes: 0,
            persistence_topology_compression_ratio: None,
            persistence_topology_projected_bytes_per_day: None,
            bid_segments: self.bid_segments.clone(),
            ask_segments: self.ask_segments.clone(),
            vacuum_regions: self.vacuum_regions.clone(),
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
    last_qualified_ms: i64,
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
    currently_qualified: bool,
    current_quantity: f64,
    current_notional: f64,
    matched_trade_quantity: f64,
    estimated_cancelled_quantity: f64,
    refilled_quantity: f64,
    execution_refill_cycles: u32,
    refill_cycle_counted: bool,
    first_aggregate_trade_id: Option<u64>,
    last_aggregate_trade_id: Option<u64>,
    attribution_unresolved: bool,
    price_crossed_wall: bool,
}

impl TrackedWall {
    fn new(candidate: WallCandidateV2, update_id: u64, observed_at_ms: i64) -> Self {
        let current_quantity = candidate.quantity;
        let current_notional = candidate.notional_usdt;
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
            last_qualified_ms: observed_at_ms,
            first_update_id: update_id,
            last_update_id: update_id,
            added_quantity: 0.0,
            appeared_count: 1,
            disappeared_count: 0,
            reappeared_count: 0,
            moved_count: 0,
            consecutive_updates: 1,
            currently_visible: true,
            currently_qualified: true,
            current_quantity,
            current_notional,
            matched_trade_quantity: 0.0,
            estimated_cancelled_quantity: 0.0,
            refilled_quantity: 0.0,
            execution_refill_cycles: 0,
            refill_cycle_counted: false,
            first_aggregate_trade_id: None,
            last_aggregate_trade_id: None,
            attribution_unresolved: false,
            price_crossed_wall: false,
        }
    }

    fn observe(&mut self, candidate: WallCandidateV2, update_id: u64, observed_at_ms: i64) {
        let previous_quantity = self.current_quantity;
        if !self.currently_visible {
            self.reappeared_count = self.reappeared_count.saturating_add(1);
            self.appeared_count = self.appeared_count.saturating_add(1);
        }
        if self.candidate.inner_price.to_bits() != candidate.inner_price.to_bits()
            || self.candidate.outer_price.to_bits() != candidate.outer_price.to_bits()
        {
            self.moved_count = self.moved_count.saturating_add(1);
        }
        let added = (candidate.quantity - previous_quantity).max(0.0);
        self.added_quantity += added;
        if self.matched_trade_quantity > 0.0 && added > 0.0 {
            self.refilled_quantity += added;
            if !self.refill_cycle_counted
                && self.refilled_quantity >= self.matched_trade_quantity * 0.60
            {
                self.execution_refill_cycles = self.execution_refill_cycles.saturating_add(1);
                self.refill_cycle_counted = true;
            }
        }
        self.min_quantity = self.min_quantity.min(candidate.quantity);
        self.max_quantity = self.max_quantity.max(candidate.quantity);
        self.peak_quantity = self.peak_quantity.max(candidate.quantity);
        self.min_notional = self.min_notional.min(candidate.notional_usdt);
        self.max_notional = self.max_notional.max(candidate.notional_usdt);
        self.peak_notional = self.peak_notional.max(candidate.notional_usdt);
        self.min_distance_bps = self.min_distance_bps.min(candidate.inner_distance_bps);
        self.candidate = candidate;
        self.current_quantity = self.candidate.quantity;
        self.current_notional = self.candidate.notional_usdt;
        self.last_update_id = update_id;
        self.last_seen_ms = observed_at_ms;
        self.consecutive_updates = self.consecutive_updates.saturating_add(1);
        self.currently_visible = true;
        self.currently_qualified = true;
    }
}

#[derive(Debug, Clone)]
struct PendingWallRemovalV2 {
    wall_id: String,
    removal: ProvisionalDepthRemovalV2,
}

pub struct LiquidityWallV2Engine {
    adaptive_quality_epoch: u64,
    adaptive_local_clock: trading_core::adaptive_depth::LocalDepthClockV1,
    last_adaptive_received_at_ms: Option<i64>,
    last_adaptive_event_at_ms: Option<i64>,
    adaptive_depth: Option<trading_core::adaptive_depth::AdaptiveDepthV1>,
    aggregate_depth: Option<trading_core::range_depth::RangeDepthV1>,
    last_compute: WallDepthComputeTimings,
    policy: LiquidityWallV2EnginePolicy,
    healthy_since_ms: Option<i64>,
    freshness_stale_since_ms: Option<i64>,
    freshness_hard_invalidated: bool,
    last_observed_at_ms: Option<i64>,
    freshness_checked_at_ms: Option<i64>,
    sequence_continuous: bool,
    sources_fresh: bool,
    depth_age_ms: Option<i64>,
    book_ticker_age_ms: Option<i64>,
    agg_trade_age_ms: Option<i64>,
    topology_observed_at_ms: Option<i64>,
    near_book: Option<NearBookEvidenceV1>,
    bid_topology: Option<EmpiricalSideTopologyV1>,
    ask_topology: Option<EmpiricalSideTopologyV1>,
    tracked_vacuums: Vec<TrackedVacuum>,
    tracked: Vec<TrackedWall>,
    pending_removals: Vec<PendingWallRemovalV2>,
    trades: VecDeque<ExecutionEvidenceV1>,
    require_trade_progress: bool,
    trade_progress_ms: Option<i64>,
    trade_evidence_floor_ms: Option<i64>,
    last_vacuum_computed: bool,
}

#[derive(Debug, Clone)]
struct TrackedVacuum {
    region: EmpiricalVacuumRegionV1,
    consecutive_snapshots: u32,
}

#[derive(Debug, Clone, Copy, Default, serde::Serialize)]
pub struct WallDepthComputeTimings {
    pub attribution_us: u64,
    pub topology_us: u64,
    pub topology_cpu_us: Option<u64>,
    pub candidates_us: u64,
    pub lifecycle_us: u64,
    pub vacuum_computed: bool,
}

fn elapsed_us(started: std::time::Instant) -> u64 {
    started.elapsed().as_micros().min(u64::MAX as u128) as u64
}

impl LiquidityWallV2Engine {
    pub fn last_compute_timings(&self) -> WallDepthComputeTimings {
        self.last_compute
    }
    pub fn depth_source_timing(&self, now_ms: i64) -> (Option<i64>, bool) {
        (
            self.age_at(self.depth_age_ms, now_ms),
            self.sequence_continuous,
        )
    }
    /// Live attribution must wait for a consumed, gap-free trade frontier.
    pub fn require_trade_progress(&mut self) {
        self.require_trade_progress = true;
    }

    pub fn certify_trade_progress(&mut self, through_ms: i64) {
        self.trade_progress_ms = Some(
            self.trade_progress_ms
                .map_or(through_ms, |old| old.max(through_ms)),
        );
    }

    pub fn topology_derivation_context(&self) -> Option<TopologyDerivationContextV2> {
        let bids = self.bid_topology.as_ref()?;
        let asks = self.ask_topology.as_ref()?;
        if bids.mid_price.to_bits() != asks.mid_price.to_bits()
            || bids.total_notional_usdt <= 0.0
            || asks.total_notional_usdt <= 0.0
        {
            return None;
        }
        Some(TopologyDerivationContextV2 {
            mid_price: bids.mid_price,
            bid_total_notional_usdt: bids.total_notional_usdt,
            ask_total_notional_usdt: asks.total_notional_usdt,
        })
    }

    pub fn new(policy: LiquidityWallV2EnginePolicy) -> Self {
        Self {
            aggregate_depth: None,
            adaptive_depth: None,
            adaptive_quality_epoch: 0,
            adaptive_local_clock: Default::default(),
            last_adaptive_received_at_ms: None,
            last_adaptive_event_at_ms: None,
            last_compute: Default::default(),
            policy,
            healthy_since_ms: None,
            freshness_stale_since_ms: None,
            freshness_hard_invalidated: false,
            last_observed_at_ms: None,
            freshness_checked_at_ms: None,
            sequence_continuous: false,
            sources_fresh: false,
            depth_age_ms: None,
            book_ticker_age_ms: None,
            agg_trade_age_ms: None,
            topology_observed_at_ms: None,
            near_book: None,
            bid_topology: None,
            ask_topology: None,
            tracked_vacuums: Vec::new(),
            tracked: Vec::new(),
            pending_removals: Vec::new(),
            trades: VecDeque::new(),
            require_trade_progress: false,
            trade_progress_ms: None,
            trade_evidence_floor_ms: None,
            last_vacuum_computed: true,
        }
    }

    pub fn observe_depth(&mut self, frame: WallDepthFrameV2) {
        let observed_at_ms = frame.observed_at_ms;
        self.observe_depth_internal(frame, observed_at_ms, false);
    }

    /// Replay uses factual time; live workers must supply their current clock.
    pub fn observe_depth_at(&mut self, frame: WallDepthFrameV2, checked_at_ms: i64) {
        self.observe_depth_internal(frame, checked_at_ms, true);
    }

    /// Add independently certified cumulative depth without changing wall inputs.
    pub fn observe_depth_with_coverage_at(
        &mut self,
        frame: WallDepthFrameV2,
        checked_at_ms: i64,
        exchange_event_at_ms: Option<i64>,
        coverage: Option<trading_core::range_depth::SnapshotDepthCoverageV1>,
    ) {
        let aggregate = {
            let _stage = trading_infra::observability::compute::DiagnosticStage::start(
                "depth.range_aggregate",
                None,
            );
            if frame.depth_sequence_continuous && checked_at_ms >= frame.observed_at_ms {
                exchange_event_at_ms.and_then(|event_ms| {
                    trading_core::range_depth::RangeDepthV1::from_book(
                        frame.update_id,
                        frame.observed_at_ms,
                        event_ms,
                        coverage,
                        frame.bids.iter().copied(),
                        frame.asks.iter().copied(),
                    )
                })
            } else {
                None
            }
        };
        let adaptive = {
            let _stage = trading_infra::observability::compute::DiagnosticStage::start(
                "depth.adaptive_aggregate",
                None,
            );
            if aggregate.is_none()
                || exchange_event_at_ms.is_none_or(|event| {
                    trading_core::adaptive_depth::clock_quality_barrier(
                        self.last_adaptive_event_at_ms,
                        frame.observed_at_ms,
                        event,
                    )
                })
            {
                self.adaptive_quality_epoch = self.adaptive_quality_epoch.saturating_add(1);
            }
            // Different machines' clocks do not prove receipt causality.
            // Keep the old epoch above intact for frozen models/replay. The
            // collection epoch tracks actual local/sequence/time regressions.
            if aggregate.is_none()
                || frame.observed_at_ms <= 0
                || checked_at_ms.saturating_sub(frame.observed_at_ms)
                    > trading_core::adaptive_depth::MAX_FEATURE_AGE_MS
                || self.last_adaptive_received_at_ms.is_some_and(|t| {
                    frame.observed_at_ms < t
                        || frame.observed_at_ms.saturating_sub(t)
                            > trading_core::adaptive_depth::MAX_FEATURE_AGE_MS
                })
                || exchange_event_at_ms.is_none_or(|event| {
                    event <= 0
                        || frame.observed_at_ms.saturating_sub(event)
                            > trading_core::adaptive_depth::MAX_FEATURE_AGE_MS
                        || checked_at_ms.saturating_sub(event)
                            > trading_core::adaptive_depth::MAX_FEATURE_AGE_MS
                        || self.last_adaptive_event_at_ms.is_some_and(|t| event < t)
                })
            {
                self.adaptive_local_clock.quality_epoch =
                    self.adaptive_local_clock.quality_epoch.saturating_add(1);
            }
            if let Some(event) = exchange_event_at_ms.filter(|&e| e > frame.observed_at_ms) {
                self.adaptive_local_clock.ahead_count =
                    self.adaptive_local_clock.ahead_count.saturating_add(1);
                self.adaptive_local_clock.last_ahead =
                    Some(trading_core::adaptive_depth::DepthClockPair {
                        depth_update_id: frame.update_id,
                        received_at_ms: frame.observed_at_ms,
                        exchange_event_at_ms: event,
                    });
            }
            self.last_adaptive_received_at_ms = Some(frame.observed_at_ms);
            self.last_adaptive_event_at_ms = exchange_event_at_ms;
            aggregate
                .as_ref()
                .and_then(|d| {
                    trading_core::adaptive_depth::AdaptiveDepthV1::from_book(
                        frame.update_id,
                        frame.observed_at_ms,
                        d.exchange_event_at_ms,
                        coverage,
                        frame.bids.iter().copied(),
                        frame.asks.iter().copied(),
                    )
                })
                .map(|mut d| {
                    d.quality_epoch = self.adaptive_quality_epoch;
                    d.local_clock = Some(self.adaptive_local_clock.clone());
                    d
                })
        };
        self.observe_depth_at(frame, checked_at_ms);
        self.aggregate_depth = aggregate;
        self.adaptive_depth = adaptive;
    }

    fn observe_depth_internal(
        &mut self,
        mut frame: WallDepthFrameV2,
        checked_at_ms: i64,
        live: bool,
    ) {
        self.aggregate_depth = None;
        self.adaptive_depth = None;
        if live {
            let clock_regressed = self
                .last_observed_at_ms
                .is_some_and(|last| frame.observed_at_ms < last)
                || self
                    .freshness_checked_at_ms
                    .is_some_and(|last| checked_at_ms < last);
            if clock_regressed {
                self.healthy_since_ms = None;
                self.freshness_stale_since_ms = None;
                self.freshness_hard_invalidated = false;
                self.tracked_vacuums.clear();
                tracing::warn!(
                    event_code = "wall.freshness.clock_regressed",
                    "Wall warmup reset after local clock regression"
                );
            } else if self.sources_fresh {
                // A silent interval may have no depth task to run the stale
                // branch. Infer its first stale instant from the previous
                // facts, not from the newly arrived (possibly fresh) frame.
                if let (Some(checked), Some(depth), Some(book)) = (
                    self.freshness_checked_at_ms,
                    self.depth_age_ms,
                    self.book_ticker_age_ms,
                ) {
                    let stale_at = checked
                        .saturating_add(
                            self.policy
                                .source_freshness_ms
                                .saturating_sub(depth.max(book)),
                        )
                        .saturating_add(1);
                    if checked_at_ms >= stale_at {
                        self.freshness_stale_since_ms = Some(
                            self.freshness_stale_since_ms
                                .map_or(stale_at, |old| old.min(stale_at)),
                        );
                    }
                }
            }
            if let Some(last) = self.last_observed_at_ms
                && frame.observed_at_ms.saturating_sub(last) > self.policy.source_freshness_ms
            {
                // Do not claim persistent vacuum observations across a pause.
                // Sequence/attribution validity is checked independently below.
                self.tracked_vacuums.clear();
                tracing::info!(
                    event_code = "wall.freshness.receipt_gap",
                    receipt_gap_ms = frame.observed_at_ms.saturating_sub(last),
                    depth_sequence_continuous = frame.depth_sequence_continuous,
                    "Depth receipt pause evaluated against bounded freshness retention"
                );
            }
        }
        let elapsed = checked_at_ms.saturating_sub(frame.observed_at_ms);
        frame.depth_age_ms = frame.depth_age_ms.saturating_add(elapsed);
        frame.book_ticker_age_ms = frame.book_ticker_age_ms.saturating_add(elapsed);
        frame.agg_trade_age_ms = frame.agg_trade_age_ms.saturating_add(elapsed);
        self.freshness_checked_at_ms = Some(checked_at_ms);
        self.last_observed_at_ms = Some(frame.observed_at_ms);
        self.depth_age_ms = Some(frame.depth_age_ms);
        self.book_ticker_age_ms = Some(frame.book_ticker_age_ms);
        self.agg_trade_age_ms = Some(frame.agg_trade_age_ms);
        self.sources_fresh = checked_at_ms >= frame.observed_at_ms
            && [frame.depth_age_ms, frame.book_ticker_age_ms]
                .into_iter()
                .all(|age| age >= 0 && age <= self.policy.source_freshness_ms)
            && frame.agg_trade_stream_healthy;

        if !frame.depth_sequence_continuous {
            self.invalidate_sequence(frame.observed_at_ms);
            return;
        }
        self.sequence_continuous = true;
        // Check expiry even when the first post-pause frame is fresh. Polling
        // frequency must not decide whether a long outage gets a full warmup.
        self.expire_freshness_retention(checked_at_ms);
        if self.sources_fresh {
            if let Some(stale_since_ms) = self.freshness_stale_since_ms.take() {
                tracing::info!(
                    event_code = "wall.freshness.recovered",
                    freshness_state = "HEALTHY",
                    stale_duration_ms = checked_at_ms.saturating_sub(stale_since_ms),
                    required_full_warmup = self.freshness_hard_invalidated,
                    "Wall source freshness recovered"
                );
            }
            self.freshness_hard_invalidated = false;
            self.healthy_since_ms.get_or_insert(frame.observed_at_ms);
        } else {
            let transient_started = self.freshness_stale_since_ms.is_none();
            self.freshness_stale_since_ms.get_or_insert(checked_at_ms);
            if transient_started {
                tracing::warn!(
                    event_code = "wall.freshness.transient_stale",
                    freshness_state = "TRANSIENT_STALE",
                    depth_age_ms = frame.depth_age_ms,
                    book_ticker_age_ms = frame.book_ticker_age_ms,
                    agg_trade_stream_healthy = frame.agg_trade_stream_healthy,
                    retention_ms = self.policy.freshness_state_retention_ms,
                    "Wall source freshness entered bounded retention"
                );
            }
            self.expire_freshness_retention(checked_at_ms);
        }
        let attribution_started = std::time::Instant::now();
        let attribution_stage =
            trading_infra::observability::compute::DiagnosticStage::start("wall.attribution", None);
        self.resolve_pending_attributions(frame.observed_at_ms);
        // Terminal facts have already been emitted/persisted. They need not
        // participate forever in candidate matching and snapshot projection.
        const INACTIVE_RETENTION_MS: i64 = 600_000;
        self.tracked.retain(|wall| {
            wall.currently_qualified
                || frame.observed_at_ms.saturating_sub(wall.last_qualified_ms)
                    <= INACTIVE_RETENTION_MS
                || self
                    .pending_removals
                    .iter()
                    .any(|pending| pending.wall_id == wall.wall_id)
        });

        let attribution_us = elapsed_us(attribution_started);
        drop(attribution_stage);
        let topology_started = std::time::Instant::now();
        let topology_stage =
            trading_infra::observability::compute::DiagnosticStage::start("wall.topology", None);
        let topology_cpu = trading_infra::observability::compute::ThreadCpuTimer::start();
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
        let topology_due = self.topology_observed_at_ms.is_none_or(|last| {
            frame.observed_at_ms.saturating_sub(last) >= self.policy.topology_interval_ms
        });
        self.last_vacuum_computed = topology_due;
        let bids = build_empirical_side_topology_with_vacuum(
            LiquiditySide::Below,
            frame.mid_price,
            &bid_levels,
            &self.policy.topology,
            topology_due,
        );
        let asks = build_empirical_side_topology_with_vacuum(
            LiquiditySide::Above,
            frame.mid_price,
            &ask_levels,
            &self.policy.topology,
            topology_due,
        );
        self.near_book =
            (frame.mid_price.is_finite() && frame.mid_price > 0.0).then(|| NearBookEvidenceV1 {
                candidate_admission: None,
                schema_version: "near_book_evidence.v1".into(),
                observed_at_ms: frame.observed_at_ms,
                depth_update_id: frame.update_id,
                reference_mid_price: frame.mid_price,
                bid: super::near_book::summarize(bids.as_ref()),
                ask: super::near_book::summarize(asks.as_ref()),
            });
        let topology_us = elapsed_us(topology_started);
        let topology_cpu_us = topology_cpu.elapsed_us();
        drop(topology_stage);
        let candidates_started = std::time::Instant::now();
        let candidates_stage =
            trading_infra::observability::compute::DiagnosticStage::start("wall.candidates", None);
        let bid_statistics = bids
            .as_ref()
            .map(|book| prepare_candidate_statistics(book, &self.policy.candidates));
        let ask_statistics = asks
            .as_ref()
            .map(|book| prepare_candidate_statistics(book, &self.policy.candidates));
        if let Some(near_book) = self.near_book.as_mut() {
            near_book.candidate_admission = Some(super::near_book::candidate_evidence(
                bids.as_ref().zip(bid_statistics.as_ref()),
                asks.as_ref().zip(ask_statistics.as_ref()),
                &self.policy.candidates,
            ));
        }
        let mut candidates = Vec::new();
        if let Some((bids, statistics)) = bids.as_ref().zip(bid_statistics.as_ref()) {
            candidates.extend(detect_wall_candidates_with_statistics(
                bids,
                asks.as_ref(),
                &self.policy.candidates,
                statistics,
            ));
        }
        if let Some((asks, statistics)) = asks.as_ref().zip(ask_statistics.as_ref()) {
            candidates.extend(detect_wall_candidates_with_statistics(
                asks,
                bids.as_ref(),
                &self.policy.candidates,
                statistics,
            ));
        }

        let candidates_us = elapsed_us(candidates_started);
        drop(candidates_stage);
        let lifecycle_started = std::time::Instant::now();
        let _lifecycle_stage =
            trading_infra::observability::compute::DiagnosticStage::start("wall.lifecycle", None);
        let mut matched = vec![false; self.tracked.len()];
        let mut removals = Vec::new();
        for candidate in candidates {
            let existing = self.tracked.iter().enumerate().find_map(|(index, wall)| {
                (!matched[index] && wall_matches(&wall.candidate, &candidate)).then_some(index)
            });
            if let Some(index) = existing {
                matched[index] = true;
                if !self.tracked[index].currently_qualified {
                    self.tracked[index].consecutive_updates = 0;
                }
                let removed_quantity =
                    (self.tracked[index].current_quantity - candidate.quantity).max(0.0);
                if removed_quantity > f64::EPSILON {
                    removals.push(removal_for(
                        &self.tracked[index],
                        removed_quantity,
                        frame.observed_at_ms,
                        frame.update_id,
                    ));
                }
                self.tracked[index].observe(candidate, frame.update_id, frame.observed_at_ms);
                self.tracked[index].last_qualified_ms = frame.observed_at_ms;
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
            if !matched.get(index).copied().unwrap_or(false) {
                let (residual_quantity, residual_notional) =
                    quantity_in_candidate_range(wall, bids.as_ref(), asks.as_ref());
                let removed_quantity = (wall.current_quantity - residual_quantity).max(0.0);
                if removed_quantity > f64::EPSILON {
                    if wall.candidate.inner_price.to_bits() != wall.candidate.outer_price.to_bits()
                    {
                        // The residual is an aggregate across prices. The legacy
                        // matcher accepts one price, so using inner_price would
                        // fabricate cancels for executions at the outer levels.
                        // Keep quantity facts, but never guess this attribution.
                        wall.attribution_unresolved = true;
                    } else {
                        removals.push(removal_for(
                            wall,
                            removed_quantity,
                            frame.observed_at_ms,
                            frame.update_id,
                        ));
                    }
                }
                if residual_quantity > f64::EPSILON {
                    // Qualification is not physical visibility. Keep tracking
                    // removals/refills even below the original candidate gate.
                    let mut residual = wall.candidate.clone();
                    residual.quantity = residual_quantity;
                    residual.notional_usdt = residual_notional;
                    residual.inner_distance_bps =
                        10_000.0 * (residual.inner_price - frame.mid_price).abs() / frame.mid_price;
                    residual.outer_distance_bps =
                        10_000.0 * (residual.outer_price - frame.mid_price).abs() / frame.mid_price;
                    wall.observe(residual, frame.update_id, frame.observed_at_ms);
                } else {
                    if wall.currently_visible {
                        wall.disappeared_count = wall.disappeared_count.saturating_add(1);
                    }
                    wall.currently_visible = false;
                    wall.current_quantity = 0.0;
                    wall.current_notional = 0.0;
                    wall.min_quantity = 0.0;
                    wall.min_notional = 0.0;
                    wall.last_update_id = frame.update_id;
                }
                wall.currently_qualified = false;
                wall.consecutive_updates = 0;
            }
            wall.price_crossed_wall |= match wall.candidate.side {
                LiquiditySide::Above => frame.mid_price >= wall.candidate.inner_price,
                LiquiditySide::Below => frame.mid_price <= wall.candidate.inner_price,
            };
        }
        self.pending_removals.extend(removals);

        if topology_due {
            if self.sources_fresh {
                let regions = bids
                    .iter()
                    .chain(asks.iter())
                    .flat_map(|topology| topology.vacuum_regions.iter().cloned())
                    .collect::<Vec<_>>();
                self.observe_vacuum_candidates(regions);
            }
            self.bid_topology = bids;
            self.ask_topology = asks;
            self.topology_observed_at_ms = Some(frame.observed_at_ms);
        }
        self.last_compute = WallDepthComputeTimings {
            attribution_us,
            topology_us,
            topology_cpu_us,
            candidates_us,
            lifecycle_us: elapsed_us(lifecycle_started),
            vacuum_computed: topology_due,
        };
    }

    pub fn invalidate_sequence(&mut self, observed_at_ms: i64) {
        self.adaptive_quality_epoch = self.adaptive_quality_epoch.saturating_add(1);
        self.adaptive_local_clock.quality_epoch =
            self.adaptive_local_clock.quality_epoch.saturating_add(1);
        self.last_adaptive_received_at_ms = None;
        self.last_adaptive_event_at_ms = None;
        self.adaptive_depth = None;
        self.aggregate_depth = None;
        self.last_observed_at_ms = Some(observed_at_ms);
        self.sequence_continuous = false;
        self.near_book = None;
        self.healthy_since_ms = None;
        self.freshness_stale_since_ms = None;
        self.freshness_hard_invalidated = false;
        for wall in &mut self.tracked {
            if wall.currently_visible {
                wall.disappeared_count = wall.disappeared_count.saturating_add(1);
            }
            wall.currently_visible = false;
            wall.currently_qualified = false;
            wall.consecutive_updates = 0;
            wall.attribution_unresolved = true;
        }
        self.pending_removals.clear();
        self.tracked_vacuums.clear();
    }

    pub fn reset_after_reconnect(&mut self, observed_at_ms: i64) {
        self.adaptive_quality_epoch = self.adaptive_quality_epoch.saturating_add(1);
        self.adaptive_local_clock.quality_epoch =
            self.adaptive_local_clock.quality_epoch.saturating_add(1);
        self.last_adaptive_received_at_ms = None;
        self.last_adaptive_event_at_ms = None;
        self.adaptive_depth = None;
        self.aggregate_depth = None;
        self.last_observed_at_ms = Some(observed_at_ms);
        self.healthy_since_ms = None;
        self.freshness_stale_since_ms = None;
        self.freshness_hard_invalidated = false;
        self.freshness_checked_at_ms = None;
        self.sequence_continuous = false;
        self.sources_fresh = false;
        self.depth_age_ms = None;
        self.book_ticker_age_ms = None;
        self.agg_trade_age_ms = None;
        self.topology_observed_at_ms = None;
        self.near_book = None;
        self.bid_topology = None;
        self.ask_topology = None;
        self.tracked_vacuums.clear();
        self.tracked.clear();
        self.pending_removals.clear();
        self.trades.clear();
        self.trade_progress_ms = None;
        self.trade_evidence_floor_ms = None;
    }

    pub fn observe_trade(&mut self, trade: ExecutionEvidenceV1) {
        self.trade_evidence_floor_ms
            .get_or_insert(trade.trade_time_ms);
        let cutoff = trade
            .trade_time_ms
            .saturating_sub(if self.require_trade_progress {
                5_000
            } else {
                2_000
            });
        self.trades.push_back(trade);
        while self
            .trades
            .front()
            .is_some_and(|candidate| candidate.trade_time_ms < cutoff)
            || self.trades.len() > 65_536
        {
            if let Some(evicted) = self.trades.pop_front() {
                self.trade_evidence_floor_ms = Some(
                    self.trade_evidence_floor_ms
                        .unwrap_or(evicted.trade_time_ms)
                        .max(evicted.trade_time_ms.saturating_add(1)),
                );
            }
        }
    }

    fn resolve_pending_attributions(&mut self, now_ms: i64) {
        let quality = AttributionDataQualityV2 {
            depth_sequence_continuous: self.sequence_continuous,
            depth_fresh: self.sources_fresh,
            book_ticker_fresh: self.sources_fresh,
            agg_trade_fresh: self.sources_fresh,
            reconnected_during_window: false,
        };
        let trades = self.trades.iter().cloned().collect::<Vec<_>>();
        let mut still_pending = Vec::new();
        for pending in self.pending_removals.drain(..) {
            let frontier = pending
                .removal
                .observed_at_ms
                .saturating_add(i64::try_from(self.policy.attribution_wait_ms).unwrap_or(i64::MAX));
            if self.require_trade_progress
                && self
                    .trade_progress_ms
                    .is_none_or(|through| through < frontier)
            {
                // A bounded wait may end unresolved, never as fabricated cancellation.
                if now_ms.saturating_sub(frontier) > 2_000 || !self.sources_fresh {
                    if let Some(wall) = self
                        .tracked
                        .iter_mut()
                        .find(|wall| wall.wall_id == pending.wall_id)
                    {
                        wall.attribution_unresolved = true;
                    }
                } else {
                    still_pending.push(pending);
                }
                continue;
            }
            match attribute_depth_removal(
                &pending.removal,
                &trades,
                now_ms,
                self.policy.attribution_wait_ms,
                quality,
            ) {
                AttributionResultV2::Pending { .. } => still_pending.push(pending),
                AttributionResultV2::Unresolved { .. } => {
                    if let Some(wall) = self
                        .tracked
                        .iter_mut()
                        .find(|wall| wall.wall_id == pending.wall_id)
                    {
                        wall.attribution_unresolved = true;
                    }
                }
                AttributionResultV2::Final(result) => {
                    if let Some(wall) = self
                        .tracked
                        .iter_mut()
                        .find(|wall| wall.wall_id == pending.wall_id)
                    {
                        wall.matched_trade_quantity += result.matched_trade_quantity;
                        if self.require_trade_progress
                            && result.estimated_cancelled_quantity > 0.0
                            && self.trade_evidence_floor_ms.is_none_or(|floor| {
                                floor > pending.removal.observed_at_ms.saturating_sub(1_000)
                            })
                        {
                            wall.attribution_unresolved = true;
                        } else {
                            wall.estimated_cancelled_quantity +=
                                result.estimated_cancelled_quantity;
                        }
                        wall.first_aggregate_trade_id = wall
                            .first_aggregate_trade_id
                            .or(result.first_aggregate_trade_id);
                        wall.last_aggregate_trade_id = result
                            .last_aggregate_trade_id
                            .or(wall.last_aggregate_trade_id);
                        if result.matched_trade_quantity > 0.0 {
                            wall.refill_cycle_counted = false;
                        }
                    }
                }
            }
        }
        self.pending_removals = still_pending;
    }

    /// Coverage does not require projecting/cloning all tracked walls.
    pub(crate) fn trustworthy_coverage_bps(&self) -> (f64, f64) {
        (
            self.bid_topology
                .as_ref()
                .map_or(0.0, |book| book.trustworthy_coverage_bps),
            self.ask_topology
                .as_ref()
                .map_or(0.0, |book| book.trustworthy_coverage_bps),
        )
    }

    pub fn snapshot(&self, now_ms: i64) -> WallEngineSnapshotV2 {
        let warmed_up = self.sources_fresh_at(now_ms)
            && self.sequence_continuous
            && self
                .healthy_since_ms
                .is_some_and(|start| now_ms.saturating_sub(start) >= self.policy.warmup_ms);
        WallEngineSnapshotV2 {
            adaptive_depth: self.adaptive_depth.clone(),
            aggregate_depth: self.aggregate_depth.clone(),
            near_book: self.near_book.clone(),
            warmed_up,
            depth_sequence_continuous: self.sequence_continuous,
            depth_age_ms: self.age_at(self.depth_age_ms, now_ms),
            book_ticker_age_ms: self.age_at(self.book_ticker_age_ms, now_ms),
            agg_trade_age_ms: self.age_at(self.agg_trade_age_ms, now_ms),
            topology_observed_at_ms: self.topology_observed_at_ms,
            trustworthy_bid_coverage_bps: self.trustworthy_coverage_bps().0,
            trustworthy_ask_coverage_bps: self.trustworthy_coverage_bps().1,
            bid_segments: self
                .bid_topology
                .as_ref()
                .map_or_else(Vec::new, |book| book.segments.clone()),
            ask_segments: self
                .ask_topology
                .as_ref()
                .map_or_else(Vec::new, |book| book.segments.clone()),
            vacuum_regions: self
                .tracked_vacuums
                .iter()
                .filter(|tracked| {
                    tracked.consecutive_snapshots >= self.policy.vacuum_min_persistent_snapshots
                })
                .filter_map(|tracked| self.public_vacuum_region(&tracked.region))
                .collect(),
            walls: self
                .tracked
                .iter()
                .map(|wall| self.wall_observation(wall, now_ms))
                .collect(),
            pending_attributions: self.pending_removals.len(),
        }
    }

    fn expire_freshness_retention(&mut self, now_ms: i64) {
        if let Some(since) = self.freshness_stale_since_ms
            && now_ms.saturating_sub(since) >= self.policy.freshness_state_retention_ms
            && !self.freshness_hard_invalidated
        {
            self.healthy_since_ms = None;
            self.tracked_vacuums.clear();
            self.freshness_hard_invalidated = true;
            tracing::warn!(
                event_code = "wall.freshness.hard_stale",
                freshness_state = "HARD_STALE",
                stale_duration_ms = now_ms.saturating_sub(since),
                retention_ms = self.policy.freshness_state_retention_ms,
                "Wall source freshness retention expired"
            );
        }
    }

    fn age_at(&self, age: Option<i64>, now_ms: i64) -> Option<i64> {
        let checked_at = self.freshness_checked_at_ms?;
        if now_ms < checked_at {
            return None;
        }
        age.map(|value| value.saturating_add(now_ms.saturating_sub(checked_at)))
    }

    fn sources_fresh_at(&self, now_ms: i64) -> bool {
        self.sources_fresh
            && [self.depth_age_ms, self.book_ticker_age_ms]
                .into_iter()
                .all(|age| {
                    self.age_at(age, now_ms)
                        .is_some_and(|value| value >= 0 && value <= self.policy.source_freshness_ms)
                })
    }

    fn observe_vacuum_candidates(&mut self, regions: Vec<EmpiricalVacuumRegionV1>) {
        let mut previous = std::mem::take(&mut self.tracked_vacuums);
        let mut matched = vec![false; previous.len()];
        let mut next = Vec::with_capacity(regions.len());
        for region in regions {
            let existing = previous.iter().enumerate().find_map(|(index, tracked)| {
                (!matched[index] && vacuum_regions_overlap(&tracked.region, &region))
                    .then_some(index)
            });
            if let Some(index) = existing {
                matched[index] = true;
                next.push(TrackedVacuum {
                    region,
                    consecutive_snapshots: previous[index].consecutive_snapshots.saturating_add(1),
                });
            } else {
                next.push(TrackedVacuum {
                    region,
                    consecutive_snapshots: 1,
                });
            }
        }
        previous.clear();
        self.tracked_vacuums = next;
    }

    fn public_vacuum_region(
        &self,
        region: &EmpiricalVacuumRegionV1,
    ) -> Option<LiquidityVacuumRegionV1> {
        let observed_at = Utc
            .timestamp_millis_opt(self.topology_observed_at_ms?)
            .single()?;
        Some(LiquidityVacuumRegionV1 {
            side: region.side,
            observed_at,
            inner_level_index: region.inner_level_index,
            outer_level_index: region.outer_level_index,
            inner_price: region.inner_price,
            outer_price: region.outer_price,
            inner_bps: region.inner_bps,
            outer_bps: region.outer_bps,
            abnormal_gap_count: region.abnormal_gap_count,
            maximum_gap_bps: region.maximum_gap_bps,
            cumulative_gap_bps: region.cumulative_gap_bps,
            density_before_levels_per_bps: region.density_before_levels_per_bps,
            density_after_levels_per_bps: region.density_after_levels_per_bps,
            local_median_gap_bps: region.local_median_gap_bps,
            local_gap_threshold_bps: region.local_gap_threshold_bps,
            config_hash: self.policy.config_hash.clone(),
        })
    }

    fn wall_observation(&self, wall: &TrackedWall, now_ms: i64) -> WallObservationV2 {
        let sources_fresh = self.sources_fresh_at(now_ms);
        let unavailable = !sources_fresh;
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
                    currently_qualified: wall.currently_qualified,
                    age_ms: now_ms.saturating_sub(wall.first_seen_ms).max(0) as u64,
                    peak_quantity: wall.peak_quantity,
                    current_quantity: wall.current_quantity,
                    matched_trade_quantity: wall.matched_trade_quantity,
                    cumulative_matched_trade_quantity: wall.matched_trade_quantity,
                    estimated_cancelled_quantity: wall.estimated_cancelled_quantity,
                    refilled_quantity: wall.refilled_quantity,
                    execution_refill_cycles: wall.execution_refill_cycles,
                    initial_distance_bps: wall.initial_distance_bps,
                    current_distance_bps: wall.candidate.inner_distance_bps,
                    minimum_distance_bps: wall.min_distance_bps,
                    price_crossed_wall: wall.price_crossed_wall,
                    consecutive_updates: wall.consecutive_updates,
                    currently_visible: wall.currently_visible,
                    attribution: if wall.attribution_unresolved {
                        AttributionCompletionV2::Unresolved
                    } else if self
                        .pending_removals
                        .iter()
                        .any(|pending| pending.wall_id == wall.wall_id)
                    {
                        AttributionCompletionV2::Pending
                    } else {
                        AttributionCompletionV2::Complete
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
            book_presence: Some(WallBookPresenceV1 {
                observed_at_ms: self.last_observed_at_ms.unwrap_or(wall.last_seen_ms),
                depth_update_id: wall.last_update_id,
                visible: wall.currently_visible,
                qualified_as_wall: wall.currently_qualified,
            }),
            wall_id: wall.wall_id.clone(),
            observed_at,
            side: wall.candidate.side,
            inner_price: wall.candidate.inner_price,
            outer_price: wall.candidate.outer_price,
            current_quantity: wall.current_quantity,
            min_quantity: wall.min_quantity,
            max_quantity: wall.max_quantity,
            peak_quantity: wall.peak_quantity,
            current_notional_usdt: wall.current_notional,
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
            estimated_cancelled_quantity: wall.estimated_cancelled_quantity,
            matched_trade_quantity: wall.matched_trade_quantity,
            refilled_quantity: wall.refilled_quantity,
            appeared_count: wall.appeared_count,
            disappeared_count: wall.disappeared_count,
            reappeared_count: wall.reappeared_count,
            moved_count: wall.moved_count,
            consecutive_updates: wall.consecutive_updates,
            first_depth_update_id: wall.first_update_id,
            last_depth_update_id: wall.last_update_id,
            first_aggregate_trade_id: wall.first_aggregate_trade_id,
            last_aggregate_trade_id: wall.last_aggregate_trade_id,
            state: decision.state,
            interpretation: decision.interpretation,
            evidence: decision.evidence,
            attribution_pending: self
                .pending_removals
                .iter()
                .any(|pending| pending.wall_id == wall.wall_id),
            sources_fresh,
            depth_sequence_continuous: self.sequence_continuous,
            config_hash: self.policy.config_hash.clone(),
        }
    }
}

fn removal_for(
    wall: &TrackedWall,
    removed_quantity: f64,
    observed_at_ms: i64,
    update_id: u64,
) -> PendingWallRemovalV2 {
    PendingWallRemovalV2 {
        wall_id: wall.wall_id.clone(),
        removal: ProvisionalDepthRemovalV2 {
            removal_id: format!("{}:removal:{update_id}", wall.wall_id),
            side: wall.candidate.side,
            price: wall.candidate.inner_price,
            removed_quantity,
            observed_at_ms,
            depth_first_update_id: update_id,
            depth_final_update_id: update_id,
        },
    }
}

fn quantity_in_candidate_range(
    wall: &TrackedWall,
    bids: Option<&EmpiricalSideTopologyV1>,
    asks: Option<&EmpiricalSideTopologyV1>,
) -> (f64, f64) {
    let low = wall.candidate.inner_price.min(wall.candidate.outer_price);
    let high = wall.candidate.inner_price.max(wall.candidate.outer_price);
    let book = match wall.candidate.side {
        LiquiditySide::Above => asks,
        LiquiditySide::Below => bids,
    };
    let Some(book) = book else {
        return (0.0, 0.0);
    };
    // Reuse sorted topology; do not scan the entire depth for every retained wall.
    let (start, end) = match wall.candidate.side {
        LiquiditySide::Above => (
            book.levels.partition_point(|l| l.price < low - 1e-9),
            book.levels.partition_point(|l| l.price <= high + 1e-9),
        ),
        LiquiditySide::Below => (
            book.levels.partition_point(|l| l.price > high + 1e-9),
            book.levels.partition_point(|l| l.price >= low - 1e-9),
        ),
    };
    book.levels[start..end]
        .iter()
        .fold((0.0, 0.0), |(quantity, notional), level| {
            (quantity + level.quantity, notional + level.notional_usdt)
        })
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

fn vacuum_regions_overlap(
    previous: &EmpiricalVacuumRegionV1,
    current: &EmpiricalVacuumRegionV1,
) -> bool {
    previous.side == current.side
        && previous.inner_bps <= current.outer_bps
        && current.inner_bps <= previous.outer_bps
}

#[cfg(test)]
mod tests {
    use trading_core::{
        liquidity_domain::LiquiditySide,
        liquidity_wall_v2::{WallInterpretationV2, WallLifecycleStateV2},
    };

    use crate::liquidity_wall_v2::attribution::ExecutionEvidenceV1;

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
            agg_trade_stream_healthy: true,
        }
    }

    #[test]
    fn residual_tracking_is_bounded_and_sequence_gap_removes_near_book_evidence() {
        let mut engine = LiquidityWallV2Engine::new(LiquidityWallV2EnginePolicy::test_policy());
        engine.observe_depth(ask_wall_frame(1_000, 1, 100.0, 2_000.0));
        engine.observe_depth(ask_wall_frame(1_100, 2, 100.0, 500.0));
        engine.observe_depth(ask_wall_frame(301_000, 3, 100.0, 500.0));
        engine.observe_depth(ask_wall_frame(602_000, 4, 100.0, 500.0));
        assert!(engine.snapshot(602_000).walls.is_empty());
        let mut gap = frame(603_000, 5);
        gap.depth_sequence_continuous = false;
        engine.observe_depth(gap);
        let api = serde_json::to_value(
            engine
                .snapshot(603_000)
                .to_api_snapshot("BTCUSDT", "test", "test", false, 603_000),
        )
        .unwrap();
        assert!(api["near_book"].is_null());
    }

    #[test]
    fn subthreshold_wall_keeps_physical_presence_and_tracks_later_changes() {
        let mut engine = LiquidityWallV2Engine::new(LiquidityWallV2EnginePolicy::test_policy());
        engine.observe_depth(ask_wall_frame(1_000, 1, 100.0, 2_000.0));
        let id = engine.snapshot(1_000).walls[0].wall_id.clone();
        engine.observe_depth(ask_wall_frame(1_100, 2, 100.0, 500.0));
        let residual = engine.snapshot(1_100).walls[0].clone();
        assert_eq!(residual.wall_id, id);
        assert_ne!(residual.state, WallLifecycleStateV2::Withdrawn);
        assert_eq!(residual.current_quantity, 500.0);
        assert_eq!(residual.disappeared_count, 0);
        let presence = residual.book_presence.as_ref().unwrap();
        assert!(presence.visible);
        assert!(!presence.qualified_as_wall);
        engine.observe_depth(ask_wall_frame(1_400, 3, 100.0, 300.0));
        let reduced = engine.snapshot(1_400).walls[0].clone();
        assert_eq!(reduced.current_quantity, 300.0);
        assert_eq!(reduced.last_depth_update_id, 3);
        engine.observe_depth(ask_wall_frame(1_700, 4, 100.0, 400.0));
        let refilled = engine.snapshot(1_700).walls[0].clone();
        assert_eq!(refilled.current_quantity, 400.0);
        assert_eq!(refilled.added_quantity, 100.0);
        assert_eq!(refilled.estimated_cancelled_quantity, 1_700.0);
        assert!(!refilled.confirms_liquidity_for_downstream());
        engine.observe_depth(ask_wall_frame(2_000, 5, 100.0, 0.0));
        let gone = engine.snapshot(2_000).walls[0].clone();
        assert_eq!(gone.current_quantity, 0.0);
        assert_eq!(gone.state, WallLifecycleStateV2::Withdrawn);
        assert_eq!(gone.disappeared_count, 1);
    }

    #[test]
    fn multi_price_residual_removal_is_unresolved_not_a_guessed_cancel() {
        let mut engine = LiquidityWallV2Engine::new(LiquidityWallV2EnginePolicy::test_policy());
        let two_levels = |at_ms, update_id, quantity| {
            let mut input = ask_wall_frame(at_ms, update_id, 100.0, quantity);
            input.asks[5].1 = quantity;
            input
        };
        engine.observe_depth(two_levels(1_000, 1, 2_000.0));
        let initial = engine.snapshot(1_000);
        assert_eq!(initial.walls.len(), 1);
        assert!(initial.walls[0].outer_price > initial.walls[0].inner_price);
        engine.observe_trade(ExecutionEvidenceV1 {
            aggregate_trade_id: 42,
            first_trade_id: Some(1001),
            last_trade_id: Some(1200),
            price: initial.walls[0].outer_price,
            quantity: 3_000.0,
            trade_time_ms: 1_090,
            is_buyer_maker: false,
        });
        engine.observe_depth(two_levels(1_100, 2, 500.0));
        engine.observe_depth(two_levels(1_400, 3, 500.0));
        let residual = engine.snapshot(1_400);
        let wall = &residual.walls[0];
        assert_eq!(wall.current_quantity, 1_000.0);
        assert!(wall.book_presence.as_ref().unwrap().visible);
        assert!(!wall.book_presence.as_ref().unwrap().qualified_as_wall);
        assert_eq!(wall.estimated_cancelled_quantity, 0.0);
        assert_eq!(wall.matched_trade_quantity, 0.0);
        assert_eq!(residual.pending_attributions, 0);
        assert_eq!(wall.interpretation, WallInterpretationV2::Unresolved);
        assert!(!wall.confirms_liquidity_for_downstream());
        // Requalification cannot retroactively certify ambiguous attribution.
        engine.observe_depth(two_levels(1_500, 4, 2_000.0));
        let restored = engine.snapshot(1_500);
        assert_eq!(restored.walls[0].current_quantity, 4_000.0);
        assert_eq!(
            restored.walls[0].interpretation,
            WallInterpretationV2::Unresolved
        );
    }

    #[test]
    fn v3_admission_keeps_large_local_level_without_changing_legacy_expert_walls() {
        let mut engine = LiquidityWallV2Engine::new(LiquidityWallV2EnginePolicy::test_policy());
        let mut input = frame(1_000, 1);
        input.bids.push((50.0, 1_000_000.0));
        engine.observe_depth(input);
        let snapshot = engine.snapshot(1_000);
        assert!(
            snapshot.walls.is_empty(),
            "legacy expert channel must not change"
        );
        let api =
            serde_json::to_value(snapshot.to_api_snapshot("BTCUSDT", "test", "test", false, 1_000))
                .unwrap();
        let candidates = &api["near_book"]["candidate_admission"];
        assert_eq!(
            candidates["policy_version"],
            "absolute_or_local_with_adjacent_bands.v3"
        );
        assert_eq!(candidates["bid"]["total_single_levels"], 1);
        assert_eq!(candidates["peer_statistics"]["local_peer_levels"], 50);
        assert_eq!(candidates["peer_statistics"]["minimum_peer_levels"], 20);
        assert_eq!(
            candidates["peer_statistics"]["method"],
            "nearest_price_excluding_self_linear_median.v1"
        );
        assert_eq!(candidates["bid"]["single_levels"][0]["quantity"], 2_000.0);
        assert!(
            candidates["bid"]["single_levels"][0]["side_notional_share"]
                .as_f64()
                .unwrap()
                < 0.01
        );
        assert_eq!(api["near_book"]["observed_at_ms"], 1_000);
        let later = serde_json::to_value(
            engine
                .snapshot(1_500)
                .to_api_snapshot("BTCUSDT", "test", "test", false, 1_500),
        )
        .unwrap();
        assert_eq!(
            later["near_book"], api["near_book"],
            "polling must not restamp evidence"
        );
        engine.reset_after_reconnect(1_600);
        assert!(engine.snapshot(1_600).near_book.is_none());
    }

    #[test]
    fn near_book_retains_large_local_orders_even_when_global_wall_gate_rejects_them() {
        let mut engine = LiquidityWallV2Engine::new(LiquidityWallV2EnginePolicy::test_policy());
        let mut input = frame(1_000, 1);
        // The local 200k order is under one percent of this deep side.
        input.bids.push((50.0, 1_000_000.0));
        engine.observe_depth(input);
        let snapshot = engine.snapshot(1_000);
        assert!(snapshot.walls.is_empty());
        let api =
            serde_json::to_value(snapshot.to_api_snapshot("BTCUSDT", "test", "test", false, 1_000))
                .unwrap();
        assert_eq!(api["near_book"]["observed_at_ms"], 1_000);
        assert_eq!(api["near_book"]["depth_update_id"], 1);
        assert_eq!(
            api["near_book"]["bid"]["largest_levels"][0]["quantity"],
            2_000.0
        );
        assert_eq!(
            api["near_book"]["bid"]["largest_levels"]
                .as_array()
                .unwrap()
                .len(),
            8
        );
        assert_eq!(api["near_book"]["bid"]["bands"][4]["level_count"], 30);
        // A distant delta is an observed extent, not proof of a complete book.
        assert!(api["near_book"]["ask"]["bands"][4]["coverage_complete"].is_null());
        assert!(api["near_book"]["bid"]["bands"][4]["coverage_complete"].is_null());
        assert!(
            api["near_book"]["bid"]["bands"][2]["notional_usdt"]
                .as_f64()
                .unwrap()
                > 199_000.0
        );
        // Polling must not refresh the evidence timestamp.
        let old = serde_json::to_value(
            engine
                .snapshot(9_000)
                .to_api_snapshot("BTCUSDT", "test", "test", false, 9_000),
        )
        .unwrap();
        assert_eq!(old["near_book"]["observed_at_ms"], 1_000);
    }

    #[test]
    fn coverage_only_matches_full_snapshot_before_after_and_between_updates() {
        let mut engine = LiquidityWallV2Engine::new(LiquidityWallV2EnginePolicy::test_policy());
        for at_ms in [0, 1_000, 1_100, 2_000] {
            if at_ms > 0 {
                engine.observe_depth(frame(at_ms, at_ms as u64));
            }
            let snapshot = engine.snapshot(at_ms + 5_000);
            assert_eq!(
                engine.trustworthy_coverage_bps(),
                (
                    snapshot.trustworthy_bid_coverage_bps,
                    snapshot.trustworthy_ask_coverage_bps,
                )
            );
        }
    }

    #[test]
    fn quiet_snapshot_ages_sources_and_never_finishes_warmup_without_input() {
        let mut engine = LiquidityWallV2Engine::new(LiquidityWallV2EnginePolicy::test_policy());
        engine.observe_depth(frame(1_000, 1));
        let quiet = engine.snapshot(32_000);
        assert_eq!(quiet.depth_age_ms, Some(31_000));
        assert!(!quiet.warmed_up);
        assert!(quiet.walls.iter().all(|wall| !wall.sources_fresh));
    }

    #[test]
    fn vacuum_work_follows_cadence_but_candidates_still_update_every_frame() {
        let mut engine = LiquidityWallV2Engine::new(LiquidityWallV2EnginePolicy::test_policy());
        engine.observe_depth(frame(1_000, 1));
        assert!(engine.last_vacuum_computed);
        engine.observe_depth(frame(1_100, 2));
        assert!(!engine.last_vacuum_computed);
        assert_eq!(engine.snapshot(1_100).walls[0].last_depth_update_id, 2);
        assert_eq!(engine.snapshot(1_100).topology_observed_at_ms, Some(1_000));
        engine.observe_depth(frame(2_000, 3));
        assert!(engine.last_vacuum_computed);
    }

    #[test]
    fn old_removed_walls_leave_hot_state_without_reconnect() {
        let mut engine = LiquidityWallV2Engine::new(LiquidityWallV2EnginePolicy::test_policy());
        engine.observe_depth(frame(1_000, 1));
        let mut removed = frame(2_000, 2);
        for (_, quantity) in &mut removed.bids {
            *quantity = 10.0;
        }
        engine.observe_depth(removed.clone());
        removed.observed_at_ms = 1_000_000;
        removed.update_id = 3;
        engine.observe_depth(removed);
        assert!(engine.snapshot(1_000_000).walls.is_empty());
    }

    #[test]
    fn disappeared_early_candidate_leaves_active_state_and_can_reappear() {
        let mut engine = LiquidityWallV2Engine::new(LiquidityWallV2EnginePolicy::test_policy());
        engine.observe_depth(ask_wall_frame(1_000, 1, 100.0, 2_000.0));
        let first = engine.snapshot(1_000).walls[0].clone();
        assert_eq!(first.state, WallLifecycleStateV2::Forming);
        engine.observe_depth(ask_wall_frame(1_100, 2, 100.0, 0.0));
        let removed = engine.snapshot(1_100).walls[0].clone();
        assert_eq!(removed.wall_id, first.wall_id);
        assert_eq!(removed.state, WallLifecycleStateV2::Withdrawn);
        assert!(removed.attribution_pending);
        engine.observe_depth(ask_wall_frame(1_400, 3, 100.0, 0.0));
        assert_eq!(
            engine.snapshot(1_400).walls[0].state,
            WallLifecycleStateV2::Withdrawn
        );
        engine.observe_depth(ask_wall_frame(1_500, 4, 100.0, 2_000.0));
        let reappeared = engine.snapshot(1_500).walls[0].clone();
        assert_eq!(reappeared.wall_id, first.wall_id);
        assert_eq!(reappeared.state, WallLifecycleStateV2::Forming);
        assert_eq!(reappeared.reappeared_count, 1);
    }

    #[test]
    fn strict_live_attribution_waits_for_trade_progress_instead_of_inventing_cancels() {
        let mut engine = LiquidityWallV2Engine::new(LiquidityWallV2EnginePolicy::test_policy());
        engine.require_trade_progress();
        engine.observe_depth(ask_wall_frame(0, 1, 100.0, 2_000.0));
        engine.observe_depth(ask_wall_frame(1_000, 2, 100.0, 0.0));
        engine.observe_depth(ask_wall_frame(1_250, 3, 100.0, 0.0));
        assert_eq!(engine.snapshot(1_250).pending_attributions, 1);
        assert_eq!(
            engine.snapshot(1_250).walls[0].estimated_cancelled_quantity,
            0.0
        );
        engine.observe_trade(ExecutionEvidenceV1 {
            aggregate_trade_id: 1,
            first_trade_id: Some(1),
            last_trade_id: Some(1),
            price: 100.05,
            quantity: 2_000.0,
            trade_time_ms: 990,
            is_buyer_maker: false,
        });
        engine.certify_trade_progress(1_500);
        engine.observe_depth(ask_wall_frame(1_500, 4, 100.0, 0.0));
        let final_snapshot = engine.snapshot(1_500);
        assert_eq!(final_snapshot.pending_attributions, 0);
        assert_eq!(final_snapshot.walls[0].estimated_cancelled_quantity, 0.0);
        assert_eq!(final_snapshot.walls[0].matched_trade_quantity, 2_000.0);
    }

    #[test]
    fn strict_attribution_does_not_infer_cancellation_without_interval_coverage() {
        let mut engine = LiquidityWallV2Engine::new(LiquidityWallV2EnginePolicy::test_policy());
        engine.require_trade_progress();
        engine.observe_depth(ask_wall_frame(0, 1, 100.0, 2_000.0));
        engine.observe_depth(ask_wall_frame(1_000, 2, 100.0, 0.0));
        engine.certify_trade_progress(1_500);
        engine.observe_depth(ask_wall_frame(1_500, 3, 100.0, 0.0));
        let snapshot = engine.snapshot(1_500);
        assert_eq!(snapshot.walls[0].estimated_cancelled_quantity, 0.0);
        assert_eq!(snapshot.walls[0].state, WallLifecycleStateV2::Unresolved);
    }

    #[test]
    fn live_depth_gap_restarts_warmup_even_when_new_frame_is_fresh() {
        let mut engine = LiquidityWallV2Engine::new(LiquidityWallV2EnginePolicy::test_policy());
        engine.observe_depth_at(frame(1_000, 1), 1_000);
        engine.observe_depth_at(frame(31_000, 2), 31_000);
        assert!(!engine.snapshot(31_000).warmed_up);
    }

    #[test]
    fn continuous_short_receipt_gap_recovers_without_new_full_warmup() {
        let mut policy = LiquidityWallV2EnginePolicy::test_policy();
        policy.warmup_ms = 1_000;
        policy.freshness_state_retention_ms = 3_000;
        let mut engine = LiquidityWallV2Engine::new(policy);
        engine.observe_depth_at(frame(1_000, 1), 1_000);
        engine.observe_depth_at(frame(2_000, 2), 2_000);
        assert!(engine.snapshot(2_000).warmed_up);
        assert!(
            !engine.snapshot(3_001).warmed_up,
            "stale interval stays closed"
        );
        engine.observe_depth_at(frame(3_200, 3), 3_200);
        assert!(
            engine.snapshot(3_200).warmed_up,
            "continuous fresh recovery within retention"
        );
    }

    #[test]
    fn receipt_pause_retention_expires_without_intermediate_stale_frames() {
        for (recovery, ready) in [(6_000, true), (6_001, false), (9_000, false)] {
            let mut policy = LiquidityWallV2EnginePolicy::test_policy();
            policy.warmup_ms = 1_000;
            let mut engine = LiquidityWallV2Engine::new(policy);
            engine.observe_depth_at(frame(1_000, 1), 1_000);
            engine.observe_depth_at(frame(2_000, 2), 2_000);
            // Fresh through 3000; first stale instant 3001; retention 3000.
            engine.observe_depth_at(frame(recovery, 3), recovery);
            assert_eq!(engine.snapshot(recovery).warmed_up, ready, "{recovery}");
        }
    }

    #[test]
    fn recovery_does_not_erase_an_older_stale_interval() {
        let mut policy = LiquidityWallV2EnginePolicy::test_policy();
        policy.warmup_ms = 1_000;
        let mut engine = LiquidityWallV2Engine::new(policy);
        engine.observe_depth_at(frame(0, 1), 0);
        engine.observe_depth_at(frame(1_000, 2), 1_000);
        let mut stale = frame(1_100, 3);
        stale.book_ticker_age_ms = 1_100;
        engine.observe_depth_at(stale, 1_100);
        engine.observe_depth_at(frame(4_100, 4), 4_100);
        assert!(!engine.snapshot(4_100).warmed_up);
        engine.observe_depth_at(frame(5_100, 5), 5_100);
        assert!(engine.snapshot(5_100).warmed_up);
    }

    #[test]
    fn paused_backlog_and_clock_regression_are_not_fresh_recovery() {
        for regression in [false, true] {
            let mut policy = LiquidityWallV2EnginePolicy::test_policy();
            policy.warmup_ms = 1_000;
            let mut engine = LiquidityWallV2Engine::new(policy);
            engine.observe_depth_at(frame(1_000, 1), 1_000);
            engine.observe_depth_at(frame(2_000, 2), 2_000);
            if regression {
                engine.observe_depth_at(frame(1_999, 3), 2_100);
                assert!(!engine.snapshot(2_100).warmed_up);
            } else {
                engine.observe_depth_at(frame(2_100, 3), 3_200);
                assert!(!engine.snapshot(3_200).warmed_up);
            }
        }
    }

    fn ask_wall_frame(
        at_ms: i64,
        update_id: u64,
        mid_price: f64,
        wall_quantity: f64,
    ) -> WallDepthFrameV2 {
        let bids = (0..30)
            .map(|index| (99.99 - index as f64 * 0.01, 10.0))
            .collect();
        let asks = (0..30)
            .map(|index| {
                let price = 100.01 + index as f64 * 0.01;
                let quantity = if index == 4 { wall_quantity } else { 10.0 };
                (price, quantity)
            })
            .collect();
        WallDepthFrameV2 {
            observed_at_ms: at_ms,
            update_id,
            mid_price,
            bids,
            asks,
            depth_sequence_continuous: true,
            depth_age_ms: 0,
            book_ticker_age_ms: 0,
            agg_trade_age_ms: 0,
            agg_trade_stream_healthy: true,
        }
    }

    fn vacuum_frame(at_ms: i64, update_id: u64) -> WallDepthFrameV2 {
        let bids = (1..=80)
            .map(|index| (100.0 - index as f64 * 0.01, 10.0))
            .collect();
        let asks = (1..=80)
            .map(|index| {
                let shift = if index > 40 { 0.40 } else { 0.0 };
                (100.0 + index as f64 * 0.01 + shift, 10.0)
            })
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
            agg_trade_stream_healthy: true,
        }
    }

    #[test]
    fn one_material_topology_snapshot_does_not_publish_a_vacuum() {
        let mut engine = LiquidityWallV2Engine::new(LiquidityWallV2EnginePolicy::test_policy());
        engine.observe_depth(vacuum_frame(1_000, 1));

        assert!(engine.snapshot(1_000).vacuum_regions.is_empty());
    }

    #[test]
    fn three_overlapping_topology_snapshots_publish_one_vacuum() {
        let mut engine = LiquidityWallV2Engine::new(LiquidityWallV2EnginePolicy::test_policy());
        engine.observe_depth(vacuum_frame(1_000, 1));
        engine.observe_depth(vacuum_frame(2_000, 2));
        assert!(engine.snapshot(2_000).vacuum_regions.is_empty());
        engine.observe_depth(vacuum_frame(3_000, 3));

        assert_eq!(engine.snapshot(3_000).vacuum_regions.len(), 1);
    }

    #[test]
    fn transient_disappearance_removes_confirmation_and_restarts_persistence() {
        let mut engine = LiquidityWallV2Engine::new(LiquidityWallV2EnginePolicy::test_policy());
        for update in 1..=3 {
            engine.observe_depth(vacuum_frame(update * 1_000, update as u64));
        }
        assert_eq!(engine.snapshot(3_000).vacuum_regions.len(), 1);

        engine.observe_depth(frame(4_000, 4));
        assert!(engine.snapshot(4_000).vacuum_regions.is_empty());
        engine.observe_depth(vacuum_frame(5_000, 5));
        assert!(engine.snapshot(5_000).vacuum_regions.is_empty());
    }

    #[test]
    fn sequence_break_discards_confirmed_vacuum_identity() {
        let mut engine = LiquidityWallV2Engine::new(LiquidityWallV2EnginePolicy::test_policy());
        for update in 1..=3 {
            engine.observe_depth(vacuum_frame(update * 1_000, update as u64));
        }
        assert_eq!(engine.snapshot(3_000).vacuum_regions.len(), 1);

        let mut broken = vacuum_frame(4_000, 5);
        broken.depth_sequence_continuous = false;
        engine.observe_depth(broken);
        assert!(engine.snapshot(4_000).vacuum_regions.is_empty());

        engine.observe_depth(vacuum_frame(5_000, 6));
        assert!(engine.snapshot(5_000).vacuum_regions.is_empty());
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
    fn stale_book_ticker_makes_wall_output_unavailable() {
        let mut engine = LiquidityWallV2Engine::new(LiquidityWallV2EnginePolicy::test_policy());
        let mut stale = frame(1_000, 1);
        stale.book_ticker_age_ms = 1_001;
        engine.observe_depth(stale);
        let snapshot = engine.snapshot(1_000);
        assert!(!snapshot.warmed_up);
        assert!(snapshot.walls.iter().all(|wall| {
            wall.state == WallLifecycleStateV2::Unavailable
                && wall.interpretation == WallInterpretationV2::Unavailable
        }));
    }

    #[test]
    fn transient_source_staleness_rejects_samples_without_restarting_warmup() {
        let mut policy = LiquidityWallV2EnginePolicy::test_policy();
        policy.warmup_ms = 1_000;
        policy.freshness_state_retention_ms = 3_000;
        let mut engine = LiquidityWallV2Engine::new(policy);
        engine.observe_depth_at(frame(0, 1), 0);
        engine.observe_depth_at(frame(1_000, 2), 1_000);
        assert!(engine.snapshot(1_000).warmed_up);

        let mut stale = frame(1_100, 3);
        stale.book_ticker_age_ms = 1_194;
        engine.observe_depth_at(stale, 1_100);
        assert!(!engine.snapshot(1_100).warmed_up);

        let mut update_id = 4;
        for at_ms in (1_200..=4_000).step_by(100) {
            let mut stale = frame(at_ms, update_id);
            stale.book_ticker_age_ms = 1_194;
            engine.observe_depth_at(stale, at_ms);
            update_id += 1;
        }
        let mut still_stale = frame(4_098, update_id);
        still_stale.book_ticker_age_ms = 1_194;
        engine.observe_depth_at(still_stale, 4_098);
        assert!(!engine.snapshot(4_098).warmed_up);

        engine.observe_depth_at(frame(4_099, update_id + 1), 4_099);
        assert!(engine.snapshot(4_099).warmed_up);
    }

    #[test]
    fn source_staleness_at_retention_limit_restarts_full_warmup() {
        let mut policy = LiquidityWallV2EnginePolicy::test_policy();
        policy.warmup_ms = 1_000;
        policy.freshness_state_retention_ms = 3_000;
        let mut engine = LiquidityWallV2Engine::new(policy);
        engine.observe_depth_at(frame(0, 1), 0);
        engine.observe_depth_at(frame(1_000, 2), 1_000);
        assert!(engine.snapshot(1_000).warmed_up);

        let mut stale = frame(1_100, 3);
        stale.book_ticker_age_ms = 1_194;
        engine.observe_depth_at(stale, 1_100);
        let mut update_id = 4;
        for at_ms in (1_200..=4_100).step_by(100) {
            let mut timed_out = frame(at_ms, update_id);
            timed_out.book_ticker_age_ms = 1_194;
            engine.observe_depth_at(timed_out, at_ms);
            update_id += 1;
        }
        engine.observe_depth_at(frame(4_101, update_id), 4_101);

        assert!(!engine.snapshot(4_101).warmed_up);
        engine.observe_depth_at(frame(5_101, update_id + 1), 5_101);
        assert!(engine.snapshot(5_101).warmed_up);
    }

    #[test]
    fn quiet_but_healthy_aggregate_trade_stream_does_not_block_wall_warmup() {
        let mut policy = LiquidityWallV2EnginePolicy::test_policy();
        policy.warmup_ms = 1_000;
        let mut engine = LiquidityWallV2Engine::new(policy);
        let mut quiet = frame(1_000, 1);
        quiet.agg_trade_age_ms = 3_817;
        engine.observe_depth(quiet.clone());
        quiet.observed_at_ms = 2_000;
        quiet.update_id = 2;
        engine.observe_depth(quiet);
        assert!(engine.snapshot(2_000).warmed_up);
    }

    #[test]
    fn unhealthy_aggregate_trade_stream_keeps_wall_output_unavailable() {
        let mut engine = LiquidityWallV2Engine::new(LiquidityWallV2EnginePolicy::test_policy());
        let mut disconnected = frame(1_000, 1);
        disconnected.agg_trade_stream_healthy = false;
        engine.observe_depth(disconnected);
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

    #[test]
    fn qualifying_approached_wall_becomes_suspected_spoof_only_after_250ms_attribution() {
        let mut engine = LiquidityWallV2Engine::new(LiquidityWallV2EnginePolicy::test_policy());
        engine.observe_depth(ask_wall_frame(0, 1, 100.0, 2_000.0));
        engine.observe_depth(ask_wall_frame(100, 2, 100.0, 2_000.0));
        engine.observe_depth(ask_wall_frame(200, 3, 100.03, 2_000.0));
        engine.observe_depth(ask_wall_frame(1_000, 4, 100.03, 0.0));

        let pending = engine.snapshot(1_249);
        assert_eq!(pending.pending_attributions, 1);
        assert_ne!(
            pending.walls[0].interpretation,
            WallInterpretationV2::SuspectedSpoof
        );

        engine.observe_depth(ask_wall_frame(1_250, 5, 100.03, 0.0));
        let final_snapshot = engine.snapshot(1_250);
        assert_eq!(final_snapshot.pending_attributions, 0);
        assert_eq!(
            final_snapshot.walls[0].interpretation,
            WallInterpretationV2::SuspectedSpoof
        );
        assert!(final_snapshot.walls[0].estimated_cancelled_quantity >= 1_600.0);
        assert_eq!(final_snapshot.walls[0].matched_trade_quantity, 0.0);
    }

    #[test]
    fn matching_execution_consumes_wall_without_spoof_interpretation() {
        let mut engine = LiquidityWallV2Engine::new(LiquidityWallV2EnginePolicy::test_policy());
        engine.observe_depth(ask_wall_frame(0, 1, 100.0, 2_000.0));
        engine.observe_depth(ask_wall_frame(100, 2, 100.0, 2_000.0));
        engine.observe_depth(ask_wall_frame(200, 3, 100.03, 2_000.0));
        engine.observe_trade(ExecutionEvidenceV1 {
            aggregate_trade_id: 42,
            first_trade_id: Some(1001),
            last_trade_id: Some(1200),
            price: 100.05,
            quantity: 2_000.0,
            trade_time_ms: 990,
            is_buyer_maker: false,
        });
        engine.observe_depth(ask_wall_frame(1_000, 4, 100.03, 0.0));
        engine.observe_depth(ask_wall_frame(1_250, 5, 100.03, 0.0));

        let snapshot = engine.snapshot(1_250);
        assert_eq!(snapshot.pending_attributions, 0);
        assert_eq!(snapshot.walls[0].matched_trade_quantity, 2_000.0);
        assert_eq!(snapshot.walls[0].estimated_cancelled_quantity, 0.0);
        assert_eq!(snapshot.walls[0].state, WallLifecycleStateV2::Consumed);
        assert_ne!(
            snapshot.walls[0].interpretation,
            WallInterpretationV2::SuspectedSpoof
        );
        assert_eq!(snapshot.walls[0].first_aggregate_trade_id, Some(42));
        assert_eq!(snapshot.walls[0].last_aggregate_trade_id, Some(42));
    }

    #[test]
    fn reconnect_discards_old_identity_and_requires_a_fresh_warmup_without_reappearance() {
        let mut policy = LiquidityWallV2EnginePolicy::test_policy();
        policy.warmup_ms = 1_000;
        let mut engine = LiquidityWallV2Engine::new(policy);
        engine.observe_depth(frame(0, 1));
        engine.observe_depth(frame(1_000, 2));
        let old_wall_id = engine.snapshot(1_000).walls[0].wall_id.clone();

        engine.reset_after_reconnect(1_100);
        let reset = engine.snapshot(1_100);
        assert!(!reset.warmed_up);
        assert!(!reset.depth_sequence_continuous);
        assert!(reset.walls.is_empty());
        assert_eq!(reset.pending_attributions, 0);

        engine.observe_depth(frame(1_200, 100));
        engine.observe_depth(frame(2_200, 101));
        let recovered = engine.snapshot(2_200);
        assert!(recovered.warmed_up);
        assert_ne!(recovered.walls[0].wall_id, old_wall_id);
        assert_eq!(recovered.walls[0].appeared_count, 1);
        assert_eq!(recovered.walls[0].reappeared_count, 0);
    }

    #[test]
    fn matched_execution_followed_by_sixty_percent_refill_becomes_absorbing_liquidity() {
        let mut engine = LiquidityWallV2Engine::new(LiquidityWallV2EnginePolicy::test_policy());
        engine.observe_depth(ask_wall_frame(0, 1, 100.0, 2_000.0));
        engine.observe_depth(ask_wall_frame(100, 2, 100.0, 2_000.0));
        engine.observe_depth(ask_wall_frame(200, 3, 100.0, 2_000.0));
        engine.observe_trade(ExecutionEvidenceV1 {
            aggregate_trade_id: 43,
            first_trade_id: Some(1201),
            last_trade_id: Some(1250),
            price: 100.05,
            quantity: 500.0,
            trade_time_ms: 990,
            is_buyer_maker: false,
        });
        engine.observe_depth(ask_wall_frame(1_000, 4, 100.0, 1_500.0));
        engine.observe_depth(ask_wall_frame(1_250, 5, 100.0, 1_500.0));
        engine.observe_depth(ask_wall_frame(1_400, 6, 100.0, 1_800.0));

        let wall = &engine.snapshot(1_400).walls[0];
        assert_eq!(wall.matched_trade_quantity, 500.0);
        assert_eq!(wall.refilled_quantity, 300.0);
        assert_eq!(
            wall.interpretation,
            WallInterpretationV2::AbsorbingLiquidity
        );
        assert_eq!(wall.state, WallLifecycleStateV2::Refilling);
    }
}
