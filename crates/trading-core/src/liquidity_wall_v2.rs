use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::liquidity_domain::LiquiditySide;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WallLifecycleStateV2 {
    Forming,
    Standing,
    Approached,
    Executing,
    Refilling,
    Withdrawn,
    Consumed,
    Unresolved,
    Unavailable,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WallInterpretationV2 {
    Unclassified,
    ConfirmedLiquidity,
    AbsorbingLiquidity,
    PossibleIceberg,
    SuspectedSpoof,
    Unresolved,
    Unavailable,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WallEvidenceReasonV2 {
    RelativeSizeThresholdMet,
    InsufficientPeerLevels,
    ConsecutiveUpdatesMet,
    PriceApproachedWall,
    PriceCrossedWall,
    PriceStayedBeforeWall,
    LifetimeWithinSpoofLimit,
    MatchedExecutionAboveThreshold,
    MatchedExecutionBelowSpoofLimit,
    CancellationAboveSpoofThreshold,
    ApproachAboveSpoofThreshold,
    AllRequiredFeedsFresh,
    AttributionPending,
    AttributionComplete,
    RefillAboveThreshold,
    MultipleExecutionRefillCycles,
    ExecutionRefillCycleObserved,
    VisibleQuantityRestored,
    PersistentAboveConfirmationThreshold,
    DepthSequenceGap,
    SourceStale,
    SourceUnavailable,
    ReconnectedDuringLifecycle,
    RemovalUnmatched,
    InsufficientTrustworthyCoverage,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LiquiditySegmentBoundaryReasonV1 {
    CumulativeNotionalShare,
    LiquidityGap,
    ActualCoverageEnd,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EmpiricalLiquiditySegmentV1 {
    pub side: LiquiditySide,
    pub inner_bps: f64,
    pub outer_bps: f64,
    pub inner_price: f64,
    pub outer_price: f64,
    pub level_count: usize,
    pub quantity: f64,
    pub notional_usdt: f64,
    pub side_notional_share: f64,
    pub cumulative_notional_share: f64,
    pub boundary_reasons: Vec<LiquiditySegmentBoundaryReasonV1>,
    pub boundary_target_shares: Vec<f64>,
    pub boundary_gap_bps: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LiquidityVacuumRegionV1 {
    pub side: LiquiditySide,
    pub observed_at: DateTime<Utc>,
    pub inner_level_index: usize,
    pub outer_level_index: usize,
    pub inner_price: f64,
    pub outer_price: f64,
    pub inner_bps: f64,
    pub outer_bps: f64,
    pub abnormal_gap_count: usize,
    pub maximum_gap_bps: f64,
    pub cumulative_gap_bps: f64,
    pub density_before_levels_per_bps: f64,
    pub density_after_levels_per_bps: f64,
    pub local_median_gap_bps: f64,
    pub local_gap_threshold_bps: f64,
    pub config_hash: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WallBookPresenceV1 {
    pub observed_at_ms: i64,
    pub depth_update_id: u64,
    pub visible: bool,
    pub qualified_as_wall: bool,
}

/// Descriptive depth scales, independent of wall qualification. None on legacy
/// producers is unknown evidence, never a zero-depth observation.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct NearBookEvidenceV1 {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate_admission: Option<crate::liquidity_candidates_v3::LiquidityCandidateEvidenceV3>,
    pub schema_version: String,
    pub observed_at_ms: i64,
    pub depth_update_id: u64,
    pub reference_mid_price: f64,
    pub bid: NearBookSideV1,
    pub ask: NearBookSideV1,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct NearBookSideV1 {
    pub observed_extent_bps: f64,
    pub bands: Vec<NearBookBandV1>,
    pub largest_levels: Vec<NearBookLevelV1>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct NearBookBandV1 {
    pub radius_bps: f64,
    /// None until a certified snapshot boundary is propagated. The furthest
    /// observed delta alone does not prove complete coverage of the interval.
    pub coverage_complete: Option<bool>,
    pub level_count: usize,
    pub quantity: f64,
    pub notional_usdt: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct NearBookLevelV1 {
    pub price: f64,
    pub distance_bps: f64,
    pub quantity: f64,
    pub notional_usdt: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WallObservationV2 {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub book_presence: Option<WallBookPresenceV1>,
    pub wall_id: String,
    pub observed_at: DateTime<Utc>,
    pub side: LiquiditySide,
    pub inner_price: f64,
    pub outer_price: f64,
    pub current_quantity: f64,
    pub min_quantity: f64,
    pub max_quantity: f64,
    pub peak_quantity: f64,
    pub current_notional_usdt: f64,
    pub min_notional_usdt: f64,
    pub max_notional_usdt: f64,
    pub peak_notional_usdt: f64,
    pub side_notional_share: f64,
    pub segment_notional_share: f64,
    pub local_median_multiple: f64,
    pub side_notional_rank: usize,
    pub side_notional_percentile: f64,
    pub notional_before_wall: f64,
    pub notional_after_wall: f64,
    pub opposite_cumulative_notional_ratio: Option<f64>,
    pub initial_distance_bps: f64,
    pub current_distance_bps: f64,
    pub minimum_distance_bps: f64,
    pub added_quantity: f64,
    pub estimated_cancelled_quantity: f64,
    pub matched_trade_quantity: f64,
    pub refilled_quantity: f64,
    pub appeared_count: u32,
    pub disappeared_count: u32,
    pub reappeared_count: u32,
    pub moved_count: u32,
    pub consecutive_updates: u32,
    pub first_depth_update_id: u64,
    pub last_depth_update_id: u64,
    pub first_aggregate_trade_id: Option<u64>,
    pub last_aggregate_trade_id: Option<u64>,
    pub state: WallLifecycleStateV2,
    pub interpretation: WallInterpretationV2,
    pub evidence: Vec<WallEvidenceReasonV2>,
    pub attribution_pending: bool,
    pub sources_fresh: bool,
    pub depth_sequence_continuous: bool,
    pub config_hash: String,
}

impl WallObservationV2 {
    fn evidence_complete_for_downstream(&self) -> bool {
        self.sources_fresh && self.depth_sequence_continuous && !self.attribution_pending
    }

    pub fn confirms_liquidity_for_downstream(&self) -> bool {
        self.evidence_complete_for_downstream()
            && self
                .book_presence
                .as_ref()
                .is_none_or(|p| p.visible && p.qualified_as_wall)
            && matches!(
                self.interpretation,
                WallInterpretationV2::ConfirmedLiquidity
                    | WallInterpretationV2::AbsorbingLiquidity
                    | WallInterpretationV2::PossibleIceberg
            )
    }

    pub fn vetoes_liquidity_for_downstream(&self) -> bool {
        self.evidence_complete_for_downstream()
            && self.interpretation == WallInterpretationV2::SuspectedSpoof
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WallLifecycleEventV2 {
    pub event_id: String,
    pub observed_at: DateTime<Utc>,
    pub wall_id: String,
    pub previous_state: Option<WallLifecycleStateV2>,
    pub current_state: WallLifecycleStateV2,
    pub previous_interpretation: Option<WallInterpretationV2>,
    pub current_interpretation: WallInterpretationV2,
    pub evidence: Vec<WallEvidenceReasonV2>,
    pub observation: WallObservationV2,
}

/// As-of local processing evidence bound to the ordered wall worker's trade
/// frontier. It does not certify remote silence or complete trade attribution.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WallTradeInputV1 {
    pub schema_version: String,
    pub applied_trade_id: Option<u64>,
    pub transport: crate::liquidity_service::AggTradeTransportV1,
}

impl WallTradeInputV1 {
    pub fn locally_caught_up_at(&self, now_ms: i64) -> bool {
        let t = &self.transport;
        self.schema_version == "wall_trade_input.v1"
            && t.schema_version == "agg_trade_transport.v1"
            && t.connected
            && t.outage_started_ms.is_none()
            && t.observed_at_ms > 0
            && t.observed_at_ms <= now_ms
            && now_ms.saturating_sub(t.observed_at_ms) <= 2_000
            && t.ingestion.as_ref().is_some_and(|i| {
                i.observed_at_ms > 0
                    && i.observed_at_ms <= t.observed_at_ms
                    && t.connected_at_ms
                        .is_some_and(|c| c > 0 && c <= i.observed_at_ms)
                    && i.caught_up(now_ms, self.applied_trade_id)
            })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LiquidityApiSnapshotV2 {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trade_input: Option<WallTradeInputV1>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adaptive_depth: Option<crate::adaptive_depth::AdaptiveDepthV1>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aggregate_depth: Option<crate::range_depth::RangeDepthV1>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub near_book: Option<NearBookEvidenceV1>,
    pub schema_version: String,
    pub generated_at: DateTime<Utc>,
    pub symbol: String,
    pub run_id: String,
    pub config_hash: String,
    pub warmed_up: bool,
    pub trustworthy_bid_coverage_bps: f64,
    pub trustworthy_ask_coverage_bps: f64,
    pub topology_observed_at: Option<DateTime<Utc>>,
    pub depth_sequence_continuous: bool,
    #[serde(default)]
    pub depth_age_ms: Option<i64>,
    #[serde(default)]
    pub book_ticker_age_ms: Option<i64>,
    #[serde(default)]
    pub agg_trade_age_ms: Option<i64>,
    pub pending_attributions: usize,
    pub persistence_paused_low_disk: bool,
    #[serde(default)]
    pub persistence_available_bytes: Option<u64>,
    #[serde(default)]
    pub persistence_last_error: Option<String>,
    #[serde(default)]
    pub persistence_worker_running: bool,
    #[serde(default)]
    pub persistence_topology_rows_rejected: u64,
    #[serde(default)]
    pub persistence_topology_logical_bytes: u64,
    #[serde(default)]
    pub persistence_topology_compressed_bytes: u64,
    #[serde(default)]
    pub persistence_topology_compression_ratio: Option<f64>,
    #[serde(default)]
    pub persistence_topology_projected_bytes_per_day: Option<u64>,
    pub bid_segments: Vec<EmpiricalLiquiditySegmentV1>,
    pub ask_segments: Vec<EmpiricalLiquiditySegmentV1>,
    #[serde(default)]
    pub vacuum_regions: Vec<LiquidityVacuumRegionV1>,
    pub walls: Vec<WallObservationV2>,
}

impl LiquidityApiSnapshotV2 {
    pub fn ready_for_wall_consumers(&self) -> bool {
        self.warmed_up && self.depth_sequence_continuous
    }

    pub fn has_confirmed_wall(&self, side: LiquiditySide) -> bool {
        self.ready_for_wall_consumers()
            && self
                .walls
                .iter()
                .any(|wall| wall.side == side && wall.confirms_liquidity_for_downstream())
    }

    pub fn has_suspected_spoof(&self, side: LiquiditySide) -> bool {
        self.ready_for_wall_consumers()
            && self
                .walls
                .iter()
                .any(|wall| wall.side == side && wall.vetoes_liquidity_for_downstream())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LiquidityHealthV2 {
    pub schema_version: String,
    pub generated_at: DateTime<Utc>,
    pub symbol: String,
    pub run_id: String,
    pub config_hash: String,
    pub wall_engine_warmed_up: bool,
    pub trustworthy_bid_coverage_bps: f64,
    pub trustworthy_ask_coverage_bps: f64,
    pub latest_topology_observed_at: Option<DateTime<Utc>>,
    pub depth_sequence_continuous: bool,
    pub depth_age_ms: Option<i64>,
    pub book_ticker_age_ms: Option<i64>,
    pub agg_trade_age_ms: Option<i64>,
    pub pending_attributions: usize,
    pub persistence_paused_low_disk: bool,
    pub persistence_available_bytes: Option<u64>,
    pub persistence_last_error: Option<String>,
    #[serde(default)]
    pub persistence_worker_running: bool,
    #[serde(default)]
    pub persistence_topology_rows_rejected: u64,
    #[serde(default)]
    pub persistence_topology_logical_bytes: u64,
    #[serde(default)]
    pub persistence_topology_compressed_bytes: u64,
    #[serde(default)]
    pub persistence_topology_compression_ratio: Option<f64>,
    #[serde(default)]
    pub persistence_topology_projected_bytes_per_day: Option<u64>,
}

impl From<&LiquidityApiSnapshotV2> for LiquidityHealthV2 {
    fn from(snapshot: &LiquidityApiSnapshotV2) -> Self {
        Self {
            schema_version: "liquidity_health.v2".into(),
            generated_at: snapshot.generated_at,
            symbol: snapshot.symbol.clone(),
            run_id: snapshot.run_id.clone(),
            config_hash: snapshot.config_hash.clone(),
            wall_engine_warmed_up: snapshot.warmed_up,
            trustworthy_bid_coverage_bps: snapshot.trustworthy_bid_coverage_bps,
            trustworthy_ask_coverage_bps: snapshot.trustworthy_ask_coverage_bps,
            latest_topology_observed_at: snapshot.topology_observed_at,
            depth_sequence_continuous: snapshot.depth_sequence_continuous,
            depth_age_ms: snapshot.depth_age_ms,
            book_ticker_age_ms: snapshot.book_ticker_age_ms,
            agg_trade_age_ms: snapshot.agg_trade_age_ms,
            pending_attributions: snapshot.pending_attributions,
            persistence_paused_low_disk: snapshot.persistence_paused_low_disk,
            persistence_available_bytes: snapshot.persistence_available_bytes,
            persistence_last_error: snapshot.persistence_last_error.clone(),
            persistence_worker_running: snapshot.persistence_worker_running,
            persistence_topology_rows_rejected: snapshot.persistence_topology_rows_rejected,
            persistence_topology_logical_bytes: snapshot.persistence_topology_logical_bytes,
            persistence_topology_compressed_bytes: snapshot.persistence_topology_compressed_bytes,
            persistence_topology_compression_ratio: snapshot.persistence_topology_compression_ratio,
            persistence_topology_projected_bytes_per_day: snapshot
                .persistence_topology_projected_bytes_per_day,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LiquidityApiEventV2 {
    pub schema_version: String,
    pub generated_at: DateTime<Utc>,
    pub symbol: String,
    pub event: WallLifecycleEventV2,
}
