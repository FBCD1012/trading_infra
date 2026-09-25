//! Causal failed-retest episode protocol for research-only Future OOS.

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
};

use crate::absorption_episode::{AggressivePressureSide, PriceSide};
use crate::shock_candidate_oos::DynamicWallFrameV1;
use crate::shock_response::TradeEvent;

pub const FAILED_RETEST_EPISODE_SCHEMA_V1: &str = "failed_retest_episode.v1";
pub const FAILED_RETEST_EVENT_SEED_PROTOCOL_V1: &str = "failed_retest_event_seed.v1";
pub const FAILED_RETEST_FEATURE_PROTOCOL_V2: &str = "failed_retest_features.v2";
pub const FAILED_RETEST_OOS_PROTOCOL_V6: &str = "shock_candidate_future_oos.v6";

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct FailedRetestHistoricalReplayManifestV1 {
    pub schema_version: String,
    pub source_tier: String,
    pub source_path: String,
    pub source_snapshot_bytes: u64,
    pub source_first_time_ms: i64,
    pub source_last_time_ms: i64,
    pub replayed_at_ms: i64,
    pub thresholds_sha256: String,
    pub build_sha: String,
    pub future_oos: bool,
    pub actionable: bool,
}

impl FailedRetestHistoricalReplayManifestV1 {
    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.schema_version == "failed_retest_historical_replay_manifest.v1"
                && self.source_tier == "exact_local_agg_trade_replay"
                && !self.source_path.trim().is_empty()
                && self.source_snapshot_bytes > 0
                && self.source_first_time_ms > 0
                && self.source_last_time_ms >= self.source_first_time_ms
                && self.replayed_at_ms >= self.source_last_time_ms
                && valid_sha256(&self.thresholds_sha256)
                && valid_sha256(&self.build_sha)
                && !self.future_oos
                && !self.actionable,
            "invalid failed-retest historical replay manifest"
        );
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct FailedRetestOosIdentityV1 {
    pub schema_version: String,
    pub seed_protocol: String,
    pub episode_protocol: String,
    pub checkpoint_protocol: String,
    pub settlement_protocol: String,
    pub thresholds_sha256: String,
    pub source_candidate_sha256: String,
    pub build_sha: String,
    pub actionable: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum RecoveryDirection {
    Up,
    Down,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum FailedRetestEvidenceTierV1 {
    TradeOnly,
    DynamicWall,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum FailedRetestStateV1 {
    Waiting,
    InitialShock,
    AbsorptionCandidate,
    Reclaimed,
    Retesting,
    FailedRetest,
    Breakthrough,
    Expired,
}

impl FailedRetestStateV1 {
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::FailedRetest | Self::Breakthrough | Self::Expired
        )
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum TransitionRejectionV1 {
    IllegalStateTransition,
    TerminalStateImmutable,
    FactAfterCutoff,
    SourceQualityRejected,
    InvalidThresholds,
    InvalidEvidence,
    NoStateChange,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct FailedRetestThresholdsV1 {
    pub schema_version: String,
    pub feature_protocol: String,
    pub fit_policy: String,
    pub training_dataset_sha256: String,
    pub training_manifest_sha256: String,
    pub trainer_build_sha: String,
    pub trained_through_ms: i64,
    pub training_rows: usize,
    pub minimum_attack_quote: f64,
    pub minimum_attack_trades: usize,
    pub maximum_absorption_efficiency_ratio: f64,
    pub minimum_reclaim_bps: f64,
    pub minimum_second_attack_quote_ratio: f64,
    pub maximum_failed_retest_efficiency_ratio: f64,
    pub acceptance_penetration_bps: f64,
    pub acceptance_duration_ms: i64,
    pub acceptance_quote_ratio: f64,
    pub minimum_post_retest_reclaim_bps: f64,
    pub maximum_episode_ms: i64,
}

impl FailedRetestThresholdsV1 {
    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.schema_version == "failed_retest_thresholds.v1"
                && self.feature_protocol == "failed_retest_features.v1"
                && self.fit_policy == "prior_exact_local_quantiles.v1"
                && valid_sha256(&self.training_dataset_sha256)
                && valid_sha256(&self.training_manifest_sha256)
                && valid_sha256(&self.trainer_build_sha)
                && self.trained_through_ms > 0
                && self.training_rows > 0
                && positive_finite(self.minimum_attack_quote)
                && self.minimum_attack_trades > 0
                && positive_finite(self.maximum_absorption_efficiency_ratio)
                && positive_finite(self.minimum_reclaim_bps)
                && positive_finite(self.minimum_second_attack_quote_ratio)
                && positive_finite(self.maximum_failed_retest_efficiency_ratio)
                && nonnegative_finite(self.acceptance_penetration_bps)
                && self.acceptance_duration_ms >= 0
                && nonnegative_finite(self.acceptance_quote_ratio)
                && positive_finite(self.minimum_post_retest_reclaim_bps)
                && self.maximum_episode_ms > 0,
            "invalid failed-retest thresholds"
        );
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct AttackWaveFactsV1 {
    pub started_at_ms: i64,
    pub ended_at_ms: i64,
    pub first_trade_id: u64,
    pub last_trade_id: u64,
    pub trade_count: usize,
    pub aggressive_quote: f64,
    /// Price movement aligned with the attacking side.
    pub aligned_displacement_bps: f64,
    pub path_length_bps: f64,
    pub extreme_price: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EventShockSeedV1 {
    pub cutoff_ms: i64,
    pub reference_price: f64,
    pub pressure_side: AggressivePressureSide,
    pub attack: AttackWaveFactsV1,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct WallSupportFactsV1 {
    pub observed_at_ms: i64,
    pub sources_fresh: bool,
    pub depth_sequence_continuous: bool,
    pub impacted_capacity_change_ratio: f64,
    pub refill_resilience: f64,
    pub cancellation_ratio: f64,
    pub retreat_elasticity_per_bps: f64,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct FailedRetestTransitionFactsV1 {
    pub cutoff_ms: i64,
    pub latest_event_ms: i64,
    pub reference_price: f64,
    pub source_frontier_trade_id: u64,
    pub source_fresh: bool,
    pub trade_frontier_complete: bool,
    pub initial_attack: AttackWaveFactsV1,
    pub continuing_pressure_quote: f64,
    pub continuing_aligned_displacement_bps: f64,
    pub reclaim_bps: f64,
    pub second_attack: Option<AttackWaveFactsV1>,
    pub extreme_penetration_bps: f64,
    pub outside_extreme_duration_ms: i64,
    pub outside_extreme_quote: f64,
    pub post_retest_reclaim_bps: f64,
    pub wall: Option<WallSupportFactsV1>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct FailedRetestEpisodeIdentityV1 {
    pub schema_version: String,
    pub episode_id: String,
    pub symbol: String,
    pub source_observation_id: String,
    pub source_cutoff_ms: i64,
    pub source_first_trade_id: u64,
    pub source_last_trade_id: u64,
    pub feature_protocol: String,
    pub thresholds_sha256: String,
    pub build_sha: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct FailedRetestStateEvidenceV1 {
    pub state: FailedRetestStateV1,
    pub first_observed_at_ms: i64,
    pub reference_price: f64,
    pub source_frontier_trade_id: u64,
    pub evidence_tier: FailedRetestEvidenceTierV1,
    pub quality_reasons: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct FailedRetestEpisodeV1 {
    pub identity: FailedRetestEpisodeIdentityV1,
    pub pressure_side: AggressivePressureSide,
    pub impacted_side: PriceSide,
    pub recovery_direction: RecoveryDirection,
    pub state: FailedRetestStateV1,
    pub state_history: Vec<FailedRetestStateEvidenceV1>,
    pub actionable: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct FailedRetestCheckpointV1 {
    pub schema_version: String,
    pub checkpoint_id: String,
    pub episode_id: String,
    pub state: FailedRetestStateV1,
    pub recovery_direction: RecoveryDirection,
    pub observed_at_ms: i64,
    pub reference_price: f64,
    pub state_age_ms: i64,
    pub source_frontier_trade_id: u64,
    pub evidence_tier: FailedRetestEvidenceTierV1,
    pub transition_facts: FailedRetestTransitionFactsV1,
    pub dynamic_wall: Option<DynamicWallFrameV1>,
    pub quality_reasons: Vec<String>,
    pub actionable: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum SettlementDirectionV1 {
    Up,
    Down,
    Flat,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct FailedRetestSettlementV1 {
    pub schema_version: String,
    pub checkpoint_id: String,
    pub episode_id: String,
    pub checkpoint_state: FailedRetestStateV1,
    pub observed_at_ms: i64,
    pub target_ms: i64,
    pub recorded_at_ms: i64,
    pub recovery_direction: RecoveryDirection,
    pub terminal_direction: SettlementDirectionV1,
    pub terminal_trade_id: u64,
    pub terminal_price: f64,
    pub terminal_return_bps: f64,
    pub aligned_terminal_return_bps: f64,
    pub recovery_correct: bool,
    pub mfe_bps: f64,
    pub mfe_at_ms: i64,
    pub mae_bps: f64,
    pub mae_at_ms: i64,
    pub actionable: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct FailedRetestRejectionV1 {
    pub rejection_id: String,
    pub episode_id: Option<String>,
    pub recorded_at_ms: i64,
    pub last_state: Option<FailedRetestStateV1>,
    pub reason: String,
    pub actionable: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct FailedRetestTerminationV1 {
    pub rejection_id: String,
    pub episode_id: String,
    pub terminated_at_ms: i64,
    pub last_state: FailedRetestStateV1,
    pub reason: String,
    pub actionable: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct FailedRetestReportV1 {
    pub schema_version: String,
    pub episode_rows: usize,
    #[serde(default)]
    pub settled_episodes: usize,
    pub non_overlapping_ten_minute_episodes: usize,
    pub non_overlapping_ten_minute_settled_episodes: usize,
    pub active_episodes: usize,
    pub checkpoints: usize,
    pub settlements: usize,
    pub pending_settlements: usize,
    pub unavailable_settlements: usize,
    pub checkpoints_by_state: BTreeMap<String, usize>,
    pub checkpoints_by_evidence_tier: BTreeMap<String, usize>,
    pub checkpoints_by_recovery_direction: BTreeMap<String, usize>,
    pub settlements_by_state_and_recovery_direction:
        BTreeMap<String, FailedRetestSettlementMetricsV1>,
    pub rejections_by_reason: BTreeMap<String, usize>,
    pub calibrated: bool,
    pub probability_metrics_available: bool,
    pub actionable: bool,
    pub release_ready: bool,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct FailedRetestSettlementMetricsV1 {
    pub settlements: usize,
    pub correct: usize,
    pub hit_rate: Option<f64>,
    pub mean_aligned_terminal_return_bps: Option<f64>,
}

pub fn failed_retest_unavailable_checkpoint_ids(
    checkpoints: &[FailedRetestCheckpointV1],
    rejections: &[FailedRetestRejectionV1],
) -> BTreeSet<String> {
    checkpoints
        .iter()
        .filter(|checkpoint| {
            let prefix = format!("{}:", checkpoint.checkpoint_id);
            rejections.iter().any(|rejection| {
                matches!(
                    rejection.reason.as_str(),
                    "SETTLEMENT_DEADLINE_MISSED"
                        | "SETTLEMENT_SOURCE_RANGE_ENDED"
                        | "AGGTRADE_TRANSPORT_DISCONTINUITY"
                        | "SOURCE_RUN_CHANGED"
                        | "TRADE_CONTINUITY_REJECTED"
                ) && rejection.episode_id.as_deref() == Some(checkpoint.episode_id.as_str())
                    && rejection.last_state == Some(checkpoint.state)
                    && rejection.rejection_id.starts_with(&prefix)
            })
        })
        .map(|checkpoint| checkpoint.checkpoint_id.clone())
        .collect()
}

fn non_overlapping_episode_count(episodes: &[FailedRetestEpisodeV1], horizon_ms: i64) -> usize {
    let mut cutoffs = episodes
        .iter()
        .map(|episode| episode.identity.source_cutoff_ms)
        .collect::<Vec<_>>();
    cutoffs.sort_unstable();
    let mut last_admitted = None;
    let mut count = 0;
    for cutoff in cutoffs {
        if last_admitted.is_none_or(|last| cutoff.saturating_sub(last) >= horizon_ms) {
            last_admitted = Some(cutoff);
            count += 1;
        }
    }
    count
}

pub fn failed_retest_non_overlapping_settled_episode_count(
    episodes: &[FailedRetestEpisodeV1],
    settlements: &[FailedRetestSettlementV1],
) -> usize {
    let settled_episode_ids = settlements
        .iter()
        .map(|settlement| settlement.episode_id.as_str())
        .collect::<BTreeSet<_>>();
    let settled_episodes = episodes
        .iter()
        .filter(|episode| settled_episode_ids.contains(episode.identity.episode_id.as_str()))
        .cloned()
        .collect::<Vec<_>>();
    non_overlapping_episode_count(&settled_episodes, 600_000)
}

pub fn build_failed_retest_report(
    episodes: &[FailedRetestEpisodeV1],
    checkpoints: &[FailedRetestCheckpointV1],
    settlements: &[FailedRetestSettlementV1],
    rejections: &[FailedRetestRejectionV1],
    active_episodes: usize,
) -> FailedRetestReportV1 {
    let mut checkpoints_by_state = BTreeMap::new();
    let mut checkpoints_by_evidence_tier = BTreeMap::new();
    let mut checkpoints_by_recovery_direction = BTreeMap::new();
    for checkpoint in checkpoints {
        *checkpoints_by_state
            .entry(state_code(checkpoint.state).to_string())
            .or_default() += 1;
        let tier = match checkpoint.evidence_tier {
            FailedRetestEvidenceTierV1::TradeOnly => "TRADE_ONLY",
            FailedRetestEvidenceTierV1::DynamicWall => "DYNAMIC_WALL",
        };
        *checkpoints_by_evidence_tier
            .entry(tier.to_string())
            .or_default() += 1;
        let direction = match checkpoint.recovery_direction {
            RecoveryDirection::Up => "UP",
            RecoveryDirection::Down => "DOWN",
        };
        *checkpoints_by_recovery_direction
            .entry(direction.to_string())
            .or_default() += 1;
    }
    let mut rejections_by_reason = BTreeMap::new();
    let mut rejection_facts = BTreeSet::new();
    for rejection in rejections {
        let subject = if rejection.reason == "SETTLEMENT_DEADLINE_MISSED" {
            checkpoints
                .iter()
                .find(|checkpoint| {
                    rejection.episode_id.as_deref() == Some(checkpoint.episode_id.as_str())
                        && rejection.last_state == Some(checkpoint.state)
                        && rejection
                            .rejection_id
                            .starts_with(&format!("{}:", checkpoint.checkpoint_id))
                })
                .map(|checkpoint| checkpoint.checkpoint_id.clone())
                .unwrap_or_else(|| rejection.rejection_id.clone())
        } else {
            rejection.rejection_id.clone()
        };
        if !rejection_facts.insert((rejection.reason.clone(), subject)) {
            continue;
        }
        *rejections_by_reason
            .entry(rejection.reason.clone())
            .or_default() += 1;
    }
    let settled_ids = settlements
        .iter()
        .map(|settlement| &settlement.checkpoint_id)
        .collect::<BTreeSet<_>>();
    let unavailable_ids = failed_retest_unavailable_checkpoint_ids(checkpoints, rejections);
    let mut direction_accumulators = BTreeMap::<String, (usize, usize, f64)>::new();
    for settlement in settlements {
        let direction = match settlement.recovery_direction {
            RecoveryDirection::Up => "UP",
            RecoveryDirection::Down => "DOWN",
        };
        let key = format!("{}:{direction}", state_code(settlement.checkpoint_state));
        let entry = direction_accumulators.entry(key).or_default();
        entry.0 += 1;
        entry.1 += usize::from(settlement.recovery_correct);
        entry.2 += settlement.aligned_terminal_return_bps;
    }
    let settlements_by_state_and_recovery_direction = direction_accumulators
        .into_iter()
        .map(|(key, (count, correct, aligned_sum))| {
            (
                key,
                FailedRetestSettlementMetricsV1 {
                    settlements: count,
                    correct,
                    hit_rate: (count > 0).then_some(correct as f64 / count as f64),
                    mean_aligned_terminal_return_bps: (count > 0)
                        .then_some(aligned_sum / count as f64),
                },
            )
        })
        .collect();
    FailedRetestReportV1 {
        schema_version: "failed_retest_oos_report.v3".into(),
        episode_rows: episodes.len(),
        settled_episodes: settlements
            .iter()
            .map(|settlement| settlement.episode_id.as_str())
            .collect::<BTreeSet<_>>()
            .len(),
        non_overlapping_ten_minute_episodes: non_overlapping_episode_count(episodes, 600_000),
        non_overlapping_ten_minute_settled_episodes:
            failed_retest_non_overlapping_settled_episode_count(episodes, settlements),
        active_episodes,
        checkpoints: checkpoints.len(),
        settlements: settlements.len(),
        pending_settlements: checkpoints
            .iter()
            .filter(|checkpoint| {
                !settled_ids.contains(&checkpoint.checkpoint_id)
                    && !unavailable_ids.contains(&checkpoint.checkpoint_id)
            })
            .count(),
        unavailable_settlements: unavailable_ids.len(),
        checkpoints_by_state,
        checkpoints_by_evidence_tier,
        checkpoints_by_recovery_direction,
        settlements_by_state_and_recovery_direction,
        rejections_by_reason,
        calibrated: false,
        probability_metrics_available: false,
        actionable: false,
        release_ready: false,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FailedRetestHistoricalReplayRowsV1 {
    pub episodes: Vec<FailedRetestEpisodeV1>,
    pub checkpoints: Vec<FailedRetestCheckpointV1>,
    pub settlements: Vec<FailedRetestSettlementV1>,
    pub rejections: Vec<FailedRetestRejectionV1>,
}

/// Deterministic, event-time replay of the V6 state machine.
///
/// This engine deliberately has no wall input. Historical rows are therefore
/// `TRADE_ONLY` unless a future replay protocol can reconstruct the exact
/// causal wall snapshot independently.
pub struct FailedRetestHistoricalReplayEngineV1 {
    thresholds: FailedRetestThresholdsV1,
    thresholds_sha256: String,
    build_sha: String,
    registry: FailedRetestEpisodeRegistryV1,
    events: VecDeque<TradeEvent>,
    episodes: Vec<FailedRetestEpisodeV1>,
    checkpoints: Vec<FailedRetestCheckpointV1>,
    settlements: Vec<FailedRetestSettlementV1>,
    rejections: Vec<FailedRetestRejectionV1>,
    pending_checkpoint_indexes: VecDeque<usize>,
    last_aggregate_id: Option<u64>,
    last_event_frontier: Option<(i64, u64)>,
    last_seed_evaluated_trade_id: Option<u64>,
    last_seeded_cutoff_ms: Option<i64>,
    segment_started_at_ms: Option<i64>,
    next_tick_ms: Option<i64>,
}

impl FailedRetestHistoricalReplayEngineV1 {
    const TICK_MS: i64 = 250;
    const SEED_WINDOW_MS: i64 = 5_000;
    const SETTLEMENT_HORIZON_MS: i64 = 600_000;
    const RETENTION_MS: i64 = 605_000;

    pub fn new(
        thresholds: FailedRetestThresholdsV1,
        thresholds_sha256: String,
        build_sha: String,
    ) -> anyhow::Result<Self> {
        thresholds.validate()?;
        anyhow::ensure!(
            valid_sha256(&thresholds_sha256) && valid_sha256(&build_sha),
            "invalid historical replay identity"
        );
        Ok(Self {
            thresholds,
            thresholds_sha256,
            build_sha,
            registry: FailedRetestEpisodeRegistryV1::default(),
            events: VecDeque::new(),
            episodes: Vec::new(),
            checkpoints: Vec::new(),
            settlements: Vec::new(),
            rejections: Vec::new(),
            pending_checkpoint_indexes: VecDeque::new(),
            last_aggregate_id: None,
            last_event_frontier: None,
            last_seed_evaluated_trade_id: None,
            last_seeded_cutoff_ms: None,
            segment_started_at_ms: None,
            next_tick_ms: None,
        })
    }

    pub fn ingest(&mut self, event: TradeEvent) -> anyhow::Result<()> {
        anyhow::ensure!(
            event.aggregate_id > 0
                && event.time_ms > 0
                && positive_finite(event.price)
                && positive_finite(event.quantity),
            "invalid historical aggTrade"
        );
        if self
            .last_event_frontier
            .is_some_and(|frontier| (event.time_ms, event.aggregate_id) <= frontier)
        {
            anyhow::bail!("historical aggTrade order regressed");
        }
        if self
            .last_aggregate_id
            .is_some_and(|last| last.checked_add(1) != Some(event.aggregate_id))
        {
            self.reset_segment(event.time_ms, "AGGTRADE_SEQUENCE_DISCONTINUITY");
        }
        if self.segment_started_at_ms.is_none() {
            self.segment_started_at_ms = Some(event.time_ms);
            self.next_tick_ms = Some(
                event
                    .time_ms
                    .div_euclid(Self::TICK_MS)
                    .saturating_mul(Self::TICK_MS)
                    .saturating_add(Self::TICK_MS),
            );
        }
        while self.next_tick_ms.is_some_and(|tick| tick < event.time_ms) {
            let tick = self.next_tick_ms.expect("checked");
            self.process_tick(tick)?;
            self.next_tick_ms = Some(tick.saturating_add(Self::TICK_MS));
        }
        self.last_aggregate_id = Some(event.aggregate_id);
        self.last_event_frontier = Some((event.time_ms, event.aggregate_id));
        let event_time_ms = event.time_ms;
        self.events.push_back(event);
        if self.next_tick_ms == Some(event_time_ms) {
            self.process_tick(event_time_ms)?;
            self.next_tick_ms = Some(event_time_ms.saturating_add(Self::TICK_MS));
        }
        Ok(())
    }

    pub fn finish(
        mut self,
        source_last_time_ms: i64,
    ) -> anyhow::Result<FailedRetestHistoricalReplayRowsV1> {
        while self
            .next_tick_ms
            .is_some_and(|tick| tick <= source_last_time_ms)
        {
            let tick = self.next_tick_ms.expect("checked");
            self.process_tick(tick)?;
            self.next_tick_ms = Some(tick.saturating_add(Self::TICK_MS));
        }
        self.terminate_active(source_last_time_ms, "HISTORICAL_SOURCE_RANGE_ENDED");
        while let Some(index) = self.pending_checkpoint_indexes.pop_front() {
            let checkpoint = &self.checkpoints[index];
            self.rejections.push(FailedRetestRejectionV1 {
                rejection_id: format!("{}:SETTLEMENT_SOURCE_RANGE_ENDED", checkpoint.checkpoint_id),
                episode_id: Some(checkpoint.episode_id.clone()),
                recorded_at_ms: source_last_time_ms,
                last_state: Some(checkpoint.state),
                reason: "SETTLEMENT_SOURCE_RANGE_ENDED".into(),
                actionable: false,
            });
        }
        Ok(FailedRetestHistoricalReplayRowsV1 {
            episodes: self.episodes,
            checkpoints: self.checkpoints,
            settlements: self.settlements,
            rejections: self.rejections,
        })
    }

    fn reset_segment(&mut self, at_ms: i64, reason: &str) {
        self.terminate_active(at_ms, reason);
        self.events.clear();
        self.last_seed_evaluated_trade_id = None;
        self.last_seeded_cutoff_ms = None;
        self.segment_started_at_ms = None;
        self.next_tick_ms = None;
    }

    fn terminate_active(&mut self, at_ms: i64, reason: &str) {
        self.rejections
            .extend(
                self.registry
                    .terminate_all(at_ms, reason)
                    .into_iter()
                    .map(|terminated| FailedRetestRejectionV1 {
                        rejection_id: terminated.rejection_id,
                        episode_id: Some(terminated.episode_id),
                        recorded_at_ms: terminated.terminated_at_ms,
                        last_state: Some(terminated.last_state),
                        reason: terminated.reason,
                        actionable: false,
                    }),
            );
    }

    fn process_tick(&mut self, cutoff_ms: i64) -> anyhow::Result<()> {
        let mut events = std::mem::take(&mut self.events);
        let result = self.process_tick_with_events(events.make_contiguous(), cutoff_ms);
        self.events = events;
        while self
            .events
            .front()
            .is_some_and(|event| event.time_ms < cutoff_ms.saturating_sub(Self::RETENTION_MS))
        {
            self.events.pop_front();
        }
        result
    }

    fn process_tick_with_events(
        &mut self,
        events: &[TradeEvent],
        cutoff_ms: i64,
    ) -> anyhow::Result<()> {
        let Some(frontier) = events.last() else {
            return Ok(());
        };
        let warmed_up = self.segment_started_at_ms.is_some_and(|started| {
            frontier.time_ms.saturating_sub(started) >= Self::SEED_WINDOW_MS
        });
        let should_seed = warmed_up
            && self.registry.is_empty()
            && self.last_seed_evaluated_trade_id != Some(frontier.aggregate_id)
            && self.last_seeded_cutoff_ms.is_none_or(|seeded| {
                frontier.time_ms.saturating_sub(seeded) >= Self::SEED_WINDOW_MS
            });
        self.last_seed_evaluated_trade_id = Some(frontier.aggregate_id);
        if should_seed {
            if let Some(seed) = detect_event_shock(events, frontier.time_ms, &self.thresholds)? {
                let tracker = seed_tracker_from_event_shock(
                    seed,
                    None,
                    self.thresholds_sha256.clone(),
                    self.build_sha.clone(),
                )?;
                self.last_seeded_cutoff_ms = Some(tracker.episode().identity.source_cutoff_ms);
                self.episodes.push(tracker.episode().clone());
                self.registry.insert(tracker).map_err(|error| {
                    anyhow::anyhow!("historical replay registry rejected seed: {error:?}")
                })?;
            }
        }
        self.advance_active(events, cutoff_ms)?;
        self.settle_due(events, cutoff_ms);
        Ok(())
    }

    fn advance_active(&mut self, events: &[TradeEvent], cutoff_ms: i64) -> anyhow::Result<()> {
        let source_fresh = events
            .last()
            .is_some_and(|event| cutoff_ms.saturating_sub(event.time_ms) <= 2_000);
        for episode_id in self.registry.active_ids() {
            let expired = self.registry.get_mut(&episode_id).is_some_and(|tracker| {
                cutoff_ms.saturating_sub(tracker.episode().identity.source_cutoff_ms)
                    > self.thresholds.maximum_episode_ms
            });
            if expired {
                if let Some(tracker) = self.registry.remove(&episode_id) {
                    self.rejections.push(FailedRetestRejectionV1 {
                        rejection_id: format!("{episode_id}:{cutoff_ms}:EPISODE_EXPIRED"),
                        episode_id: Some(episode_id),
                        recorded_at_ms: cutoff_ms,
                        last_state: Some(tracker.episode().state),
                        reason: "EPISODE_EXPIRED".into(),
                        actionable: false,
                    });
                }
                continue;
            }
            let outcome = {
                let Some(tracker) = self.registry.get_mut(&episode_id) else {
                    continue;
                };
                let facts = match build_transition_facts_from_events(
                    tracker,
                    events,
                    cutoff_ms,
                    None,
                    source_fresh,
                    true,
                ) {
                    Ok(facts) => facts,
                    Err(_) => continue,
                };
                match tracker.observe(
                    FailedRetestEvidenceTierV1::TradeOnly,
                    &facts,
                    &self.thresholds,
                    None,
                ) {
                    Ok(checkpoint) => Some((checkpoint, tracker.episode().state)),
                    Err(_) => None,
                }
            };
            let Some((checkpoint, state)) = outcome else {
                continue;
            };
            if let Some(checkpoint) = checkpoint {
                self.checkpoints.push(checkpoint);
                self.pending_checkpoint_indexes
                    .push_back(self.checkpoints.len() - 1);
            }
            if state.is_terminal() {
                self.registry.remove(&episode_id);
                if state == FailedRetestStateV1::Breakthrough {
                    self.rejections.push(FailedRetestRejectionV1 {
                        rejection_id: format!("{episode_id}:{cutoff_ms}:BREAKTHROUGH"),
                        episode_id: Some(episode_id),
                        recorded_at_ms: cutoff_ms,
                        last_state: Some(state),
                        reason: "BREAKTHROUGH".into(),
                        actionable: false,
                    });
                }
            }
        }
        Ok(())
    }

    fn settle_due(&mut self, events: &[TradeEvent], cutoff_ms: i64) {
        while self
            .pending_checkpoint_indexes
            .front()
            .is_some_and(|index| {
                self.checkpoints[*index]
                    .observed_at_ms
                    .saturating_add(Self::SETTLEMENT_HORIZON_MS)
                    <= cutoff_ms
            })
        {
            let index = self
                .pending_checkpoint_indexes
                .pop_front()
                .expect("checked");
            let checkpoint = &self.checkpoints[index];
            match settle_checkpoint(checkpoint, checkpoint.recovery_direction, events, cutoff_ms) {
                Ok(settlement) => self.settlements.push(settlement),
                Err(_) => self.rejections.push(FailedRetestRejectionV1 {
                    rejection_id: format!(
                        "{}:SETTLEMENT_DEADLINE_MISSED",
                        checkpoint.checkpoint_id
                    ),
                    episode_id: Some(checkpoint.episode_id.clone()),
                    recorded_at_ms: cutoff_ms,
                    last_state: Some(checkpoint.state),
                    reason: "SETTLEMENT_DEADLINE_MISSED".into(),
                    actionable: false,
                }),
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct FailedRetestEpisodeTrackerV1 {
    episode: FailedRetestEpisodeV1,
    initial_attack: Option<AttackWaveFactsV1>,
    emitted_checkpoint_states: Vec<FailedRetestStateV1>,
    last_evaluated_frontier: (i64, u64),
}

impl FailedRetestEpisodeTrackerV1 {
    pub fn new(
        identity: FailedRetestEpisodeIdentityV1,
        pressure_side: AggressivePressureSide,
        initial: FailedRetestStateEvidenceV1,
    ) -> Result<Self, TransitionRejectionV1> {
        let valid_identity = identity.schema_version == FAILED_RETEST_EPISODE_SCHEMA_V1
            && identity.symbol == "BTCUSDT"
            && !identity.episode_id.is_empty()
            && !identity.source_observation_id.is_empty()
            && identity.source_first_trade_id <= identity.source_last_trade_id
            && !identity.feature_protocol.is_empty()
            && identity.thresholds_sha256.len() == 64
            && identity
                .thresholds_sha256
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            && !identity.build_sha.is_empty();
        let valid_initial = initial.state == FailedRetestStateV1::InitialShock
            && initial.first_observed_at_ms >= identity.source_cutoff_ms
            && positive_finite(initial.reference_price)
            && initial.source_frontier_trade_id >= identity.source_last_trade_id;
        if !valid_identity || !valid_initial {
            return Err(TransitionRejectionV1::InvalidEvidence);
        }
        let (impacted_side, recovery_direction) = direction_projection(pressure_side);
        let frontier = (
            initial.first_observed_at_ms,
            initial.source_frontier_trade_id,
        );
        Ok(Self {
            episode: FailedRetestEpisodeV1 {
                identity,
                pressure_side,
                impacted_side,
                recovery_direction,
                state: FailedRetestStateV1::InitialShock,
                state_history: vec![initial],
                actionable: false,
            },
            initial_attack: None,
            emitted_checkpoint_states: Vec::new(),
            last_evaluated_frontier: frontier,
        })
    }

    pub fn episode(&self) -> &FailedRetestEpisodeV1 {
        &self.episode
    }

    pub fn with_initial_attack(
        mut self,
        attack: AttackWaveFactsV1,
    ) -> Result<Self, TransitionRejectionV1> {
        let valid = self.initial_attack.is_none()
            && attack.started_at_ms <= attack.ended_at_ms
            && attack.ended_at_ms <= self.episode.identity.source_cutoff_ms
            && attack.first_trade_id == self.episode.identity.source_first_trade_id
            && attack.last_trade_id == self.episode.identity.source_last_trade_id
            && attack.trade_count > 0
            && positive_finite(attack.aggressive_quote)
            && attack.aligned_displacement_bps.is_finite()
            && nonnegative_finite(attack.path_length_bps)
            && positive_finite(attack.extreme_price);
        if !valid {
            return Err(TransitionRejectionV1::InvalidEvidence);
        }
        self.initial_attack = Some(attack);
        Ok(self)
    }

    pub fn initial_attack(&self) -> Option<&AttackWaveFactsV1> {
        self.initial_attack.as_ref()
    }

    pub fn observe(
        &mut self,
        tier: FailedRetestEvidenceTierV1,
        facts: &FailedRetestTransitionFactsV1,
        thresholds: &FailedRetestThresholdsV1,
        dynamic_wall: Option<DynamicWallFrameV1>,
    ) -> Result<Option<FailedRetestCheckpointV1>, TransitionRejectionV1> {
        let frontier = (facts.latest_event_ms, facts.source_frontier_trade_id);
        if frontier <= self.last_evaluated_frontier {
            return Ok(None);
        }
        self.last_evaluated_frontier = frontier;
        let next = match evaluate_transition(self.episode.state, tier, facts, thresholds) {
            Ok(next) => next,
            Err(TransitionRejectionV1::NoStateChange) => return Ok(None),
            Err(error) => return Err(error),
        };
        let quality_reasons = dynamic_wall
            .as_ref()
            .map(|wall| wall.quality_reasons.clone())
            .unwrap_or_default();
        self.episode.state = next;
        self.episode
            .state_history
            .push(FailedRetestStateEvidenceV1 {
                state: next,
                first_observed_at_ms: facts.cutoff_ms,
                reference_price: facts.reference_price,
                source_frontier_trade_id: facts.source_frontier_trade_id,
                evidence_tier: tier,
                quality_reasons: quality_reasons.clone(),
            });
        if !is_checkpoint_state(next) || self.emitted_checkpoint_states.contains(&next) {
            return Ok(None);
        }
        self.emitted_checkpoint_states.push(next);
        Ok(Some(FailedRetestCheckpointV1 {
            schema_version: "failed_retest_checkpoint.v1".into(),
            checkpoint_id: format!("{}:{}", self.episode.identity.episode_id, state_code(next)),
            episode_id: self.episode.identity.episode_id.clone(),
            state: next,
            recovery_direction: self.episode.recovery_direction,
            observed_at_ms: facts.cutoff_ms,
            reference_price: facts.reference_price,
            state_age_ms: facts
                .cutoff_ms
                .saturating_sub(facts.initial_attack.started_at_ms),
            source_frontier_trade_id: facts.source_frontier_trade_id,
            evidence_tier: tier,
            transition_facts: facts.clone(),
            dynamic_wall,
            quality_reasons,
            actionable: false,
        }))
    }
}

#[derive(Default)]
pub struct FailedRetestEpisodeRegistryV1 {
    active: BTreeMap<String, FailedRetestEpisodeTrackerV1>,
}

impl FailedRetestEpisodeRegistryV1 {
    pub fn insert(
        &mut self,
        tracker: FailedRetestEpisodeTrackerV1,
    ) -> Result<(), TransitionRejectionV1> {
        let episode_id = tracker.episode().identity.episode_id.clone();
        if self.active.contains_key(&episode_id) {
            return Err(TransitionRejectionV1::InvalidEvidence);
        }
        self.active.insert(episode_id, tracker);
        Ok(())
    }

    pub fn len(&self) -> usize {
        self.active.len()
    }

    pub fn is_empty(&self) -> bool {
        self.active.is_empty()
    }

    pub fn active_ids(&self) -> Vec<String> {
        self.active.keys().cloned().collect()
    }

    pub fn get_mut(&mut self, episode_id: &str) -> Option<&mut FailedRetestEpisodeTrackerV1> {
        self.active.get_mut(episode_id)
    }

    pub fn remove(&mut self, episode_id: &str) -> Option<FailedRetestEpisodeTrackerV1> {
        self.active.remove(episode_id)
    }

    pub fn terminate_all(
        &mut self,
        terminated_at_ms: i64,
        reason: &str,
    ) -> Vec<FailedRetestTerminationV1> {
        std::mem::take(&mut self.active)
            .into_values()
            .map(|tracker| {
                let episode = tracker.episode();
                FailedRetestTerminationV1 {
                    rejection_id: format!(
                        "{}:{}:{}",
                        episode.identity.episode_id, terminated_at_ms, reason
                    ),
                    episode_id: episode.identity.episode_id.clone(),
                    terminated_at_ms,
                    last_state: episode.state,
                    reason: reason.into(),
                    actionable: false,
                }
            })
            .collect()
    }
}

pub struct FailedRetestLedgerV1 {
    output_dir: PathBuf,
    episode_ids: BTreeSet<String>,
    checkpoint_ids: BTreeSet<String>,
    settlement_ids: BTreeSet<String>,
    rejection_ids: BTreeSet<String>,
}

impl FailedRetestLedgerV1 {
    pub fn open(output_dir: &Path, identity: &FailedRetestOosIdentityV1) -> anyhow::Result<Self> {
        anyhow::ensure!(
            identity.schema_version == FAILED_RETEST_OOS_PROTOCOL_V6
                && identity.seed_protocol == FAILED_RETEST_EVENT_SEED_PROTOCOL_V1
                && identity.episode_protocol == FAILED_RETEST_EPISODE_SCHEMA_V1
                && identity.checkpoint_protocol == "failed_retest_checkpoint.v1"
                && identity.settlement_protocol == "failed_retest_settlement.v1"
                && valid_sha256(&identity.thresholds_sha256)
                && valid_sha256(&identity.source_candidate_sha256)
                && !identity.build_sha.is_empty()
                && !identity.actionable,
            "invalid failed-retest OOS identity"
        );
        fs::create_dir_all(output_dir)?;
        let identity_path = output_dir.join("identity.json");
        if identity_path.exists() {
            let persisted: FailedRetestOosIdentityV1 =
                trading_infra::storage::atomic_json::read(&identity_path)?;
            anyhow::ensure!(
                &persisted == identity,
                "FAILED_RETEST_OOS_IDENTITY_CHANGED_USE_NEW_DIRECTORY"
            );
        } else {
            trading_infra::storage::atomic_json::write_pretty_durable_new(
                &identity_path,
                identity,
            )?;
        }
        let episodes: Vec<FailedRetestEpisodeV1> =
            read_jsonl_file(&output_dir.join("episodes.jsonl"))?;
        let checkpoints: Vec<FailedRetestCheckpointV1> =
            read_jsonl_file(&output_dir.join("checkpoints.jsonl"))?;
        let settlements: Vec<FailedRetestSettlementV1> =
            read_jsonl_file(&output_dir.join("settlements.jsonl"))?;
        let rejections: Vec<FailedRetestRejectionV1> =
            read_jsonl_file(&output_dir.join("rejections.jsonl"))?;
        let episode_ids = episodes
            .iter()
            .map(|row| row.identity.episode_id.clone())
            .collect::<BTreeSet<_>>();
        let checkpoint_ids = checkpoints
            .iter()
            .map(|row| row.checkpoint_id.clone())
            .collect::<BTreeSet<_>>();
        let settlement_ids = settlements
            .iter()
            .map(|row| row.checkpoint_id.clone())
            .collect::<BTreeSet<_>>();
        let rejection_ids = rejections
            .iter()
            .map(|row| row.rejection_id.clone())
            .collect::<BTreeSet<_>>();
        anyhow::ensure!(
            episode_ids.len() == episodes.len()
                && checkpoint_ids.len() == checkpoints.len()
                && settlement_ids.len() == settlements.len()
                && rejection_ids.len() == rejections.len(),
            "DUPLICATE_FAILED_RETEST_LEDGER_ID"
        );
        Ok(Self {
            output_dir: output_dir.into(),
            episode_ids,
            checkpoint_ids,
            settlement_ids,
            rejection_ids,
        })
    }

    pub fn append_episode(&mut self, episode: &FailedRetestEpisodeV1) -> anyhow::Result<()> {
        let id = episode.identity.episode_id.clone();
        anyhow::ensure!(!self.episode_ids.contains(&id), "DUPLICATE_EPISODE_ID");
        append_jsonl_file(&self.output_dir.join("episodes.jsonl"), episode)?;
        self.episode_ids.insert(id);
        Ok(())
    }

    pub fn append_checkpoint(
        &mut self,
        checkpoint: &FailedRetestCheckpointV1,
    ) -> anyhow::Result<()> {
        let id = checkpoint.checkpoint_id.clone();
        anyhow::ensure!(
            !self.checkpoint_ids.contains(&id),
            "DUPLICATE_CHECKPOINT_ID"
        );
        append_jsonl_file(&self.output_dir.join("checkpoints.jsonl"), checkpoint)?;
        self.checkpoint_ids.insert(id);
        Ok(())
    }

    pub fn append_settlement(
        &mut self,
        settlement: &FailedRetestSettlementV1,
    ) -> anyhow::Result<()> {
        let id = settlement.checkpoint_id.clone();
        anyhow::ensure!(
            self.checkpoint_ids.contains(&id) && !self.settlement_ids.contains(&id),
            "UNKNOWN_OR_DUPLICATE_SETTLEMENT_ID"
        );
        append_jsonl_file(&self.output_dir.join("settlements.jsonl"), settlement)?;
        self.settlement_ids.insert(id);
        Ok(())
    }

    pub fn append_rejection(&mut self, rejection: &FailedRetestRejectionV1) -> anyhow::Result<()> {
        let id = rejection.rejection_id.clone();
        anyhow::ensure!(!self.rejection_ids.contains(&id), "DUPLICATE_REJECTION_ID");
        append_jsonl_file(&self.output_dir.join("rejections.jsonl"), rejection)?;
        self.rejection_ids.insert(id);
        Ok(())
    }

    pub fn episode_count(&self) -> usize {
        self.episode_ids.len()
    }

    pub fn checkpoint_count(&self) -> usize {
        self.checkpoint_ids.len()
    }

    pub fn settlement_count(&self) -> usize {
        self.settlement_ids.len()
    }

    pub fn rejection_count(&self) -> usize {
        self.rejection_ids.len()
    }

    pub fn contains_checkpoint(&self, checkpoint_id: &str) -> bool {
        self.checkpoint_ids.contains(checkpoint_id)
    }

    pub fn contains_episode(&self, episode_id: &str) -> bool {
        self.episode_ids.contains(episode_id)
    }
}

fn valid_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn read_jsonl_file<T: DeserializeOwned>(path: &Path) -> anyhow::Result<Vec<T>> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    BufReader::new(File::open(path)?)
        .lines()
        .map(|line| Ok(serde_json::from_str(&line?)?))
        .collect()
}

fn append_jsonl_file<T: Serialize>(path: &Path, value: &T) -> anyhow::Result<()> {
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    serde_json::to_writer(&mut file, value)?;
    file.write_all(b"\n")?;
    file.sync_data()?;
    Ok(())
}

fn is_checkpoint_state(state: FailedRetestStateV1) -> bool {
    matches!(
        state,
        FailedRetestStateV1::AbsorptionCandidate
            | FailedRetestStateV1::Reclaimed
            | FailedRetestStateV1::Retesting
            | FailedRetestStateV1::FailedRetest
    )
}

fn state_code(state: FailedRetestStateV1) -> &'static str {
    match state {
        FailedRetestStateV1::Waiting => "WAITING",
        FailedRetestStateV1::InitialShock => "INITIAL_SHOCK",
        FailedRetestStateV1::AbsorptionCandidate => "ABSORPTION_CANDIDATE",
        FailedRetestStateV1::Reclaimed => "RECLAIMED",
        FailedRetestStateV1::Retesting => "RETESTING",
        FailedRetestStateV1::FailedRetest => "FAILED_RETEST",
        FailedRetestStateV1::Breakthrough => "BREAKTHROUGH",
        FailedRetestStateV1::Expired => "EXPIRED",
    }
}

pub fn settle_checkpoint(
    checkpoint: &FailedRetestCheckpointV1,
    recovery_direction: RecoveryDirection,
    events: &[TradeEvent],
    recorded_at_ms: i64,
) -> anyhow::Result<FailedRetestSettlementV1> {
    const HORIZON_MS: i64 = 600_000;
    const MAX_TERMINAL_AGE_MS: i64 = 3_000;
    const MAX_RECORDING_DELAY_MS: i64 = 2_000;
    let target_ms = checkpoint.observed_at_ms + HORIZON_MS;
    anyhow::ensure!(
        recovery_direction == checkpoint.recovery_direction,
        "checkpoint recovery direction mismatch"
    );
    anyhow::ensure!(
        (target_ms..=target_ms + MAX_RECORDING_DELAY_MS).contains(&recorded_at_ms),
        "checkpoint settlement deadline missed"
    );
    anyhow::ensure!(
        positive_finite(checkpoint.reference_price)
            && events.windows(2).all(|pair| {
                pair[0].time_ms < pair[1].time_ms
                    || (pair[0].time_ms == pair[1].time_ms
                        && pair[0].aggregate_id < pair[1].aggregate_id)
            })
            && events
                .iter()
                .all(|event| { positive_finite(event.price) && positive_finite(event.quantity) }),
        "invalid checkpoint settlement input"
    );
    let future = events
        .iter()
        .filter(|event| event.time_ms > checkpoint.observed_at_ms && event.time_ms <= target_ms)
        .collect::<Vec<_>>();
    let terminal = future
        .last()
        .copied()
        .ok_or_else(|| anyhow::anyhow!("missing checkpoint future trades"))?;
    anyhow::ensure!(
        target_ms.saturating_sub(terminal.time_ms) <= MAX_TERMINAL_AGE_MS,
        "checkpoint terminal trade is stale"
    );
    let direction_sign = match recovery_direction {
        RecoveryDirection::Up => 1.0,
        RecoveryDirection::Down => -1.0,
    };
    let mut mfe_bps = 0.0;
    let mut mfe_at_ms = checkpoint.observed_at_ms;
    let mut minimum_aligned_bps = 0.0;
    let mut mae_at_ms = checkpoint.observed_at_ms;
    for event in &future {
        let raw = (event.price / checkpoint.reference_price - 1.0) * 10_000.0;
        let aligned = direction_sign * raw;
        if aligned > mfe_bps {
            mfe_bps = aligned;
            mfe_at_ms = event.time_ms;
        }
        if aligned < minimum_aligned_bps {
            minimum_aligned_bps = aligned;
            mae_at_ms = event.time_ms;
        }
    }
    let terminal_return_bps = (terminal.price / checkpoint.reference_price - 1.0) * 10_000.0;
    let terminal_direction = if terminal_return_bps > 0.0 {
        SettlementDirectionV1::Up
    } else if terminal_return_bps < 0.0 {
        SettlementDirectionV1::Down
    } else {
        SettlementDirectionV1::Flat
    };
    let aligned_terminal_return_bps = direction_sign * terminal_return_bps;
    Ok(FailedRetestSettlementV1 {
        schema_version: "failed_retest_settlement.v1".into(),
        checkpoint_id: checkpoint.checkpoint_id.clone(),
        episode_id: checkpoint.episode_id.clone(),
        checkpoint_state: checkpoint.state,
        observed_at_ms: checkpoint.observed_at_ms,
        target_ms,
        recorded_at_ms,
        recovery_direction,
        terminal_direction,
        terminal_trade_id: terminal.aggregate_id,
        terminal_price: terminal.price,
        terminal_return_bps,
        aligned_terminal_return_bps,
        recovery_correct: aligned_terminal_return_bps > 0.0,
        mfe_bps,
        mfe_at_ms,
        mae_bps: (-minimum_aligned_bps).max(0.0),
        mae_at_ms,
        actionable: false,
    })
}

pub fn direction_projection(
    pressure_side: AggressivePressureSide,
) -> (PriceSide, RecoveryDirection) {
    match pressure_side {
        AggressivePressureSide::Buy => (PriceSide::Ask, RecoveryDirection::Down),
        AggressivePressureSide::Sell => (PriceSide::Bid, RecoveryDirection::Up),
    }
}

pub fn validate_transition(
    from: FailedRetestStateV1,
    to: FailedRetestStateV1,
) -> Result<(), TransitionRejectionV1> {
    if from.is_terminal() {
        return Err(TransitionRejectionV1::TerminalStateImmutable);
    }
    let legal = matches!(
        (from, to),
        (
            FailedRetestStateV1::Waiting,
            FailedRetestStateV1::InitialShock
        ) | (
            FailedRetestStateV1::InitialShock,
            FailedRetestStateV1::AbsorptionCandidate
        ) | (
            FailedRetestStateV1::AbsorptionCandidate,
            FailedRetestStateV1::Reclaimed
        ) | (
            FailedRetestStateV1::Reclaimed,
            FailedRetestStateV1::Retesting
        ) | (
            FailedRetestStateV1::Retesting,
            FailedRetestStateV1::FailedRetest
        ) | (_, FailedRetestStateV1::Breakthrough)
            | (_, FailedRetestStateV1::Expired)
    );
    if legal {
        Ok(())
    } else {
        Err(TransitionRejectionV1::IllegalStateTransition)
    }
}

fn positive_finite(value: f64) -> bool {
    value.is_finite() && value > 0.0
}

fn nonnegative_finite(value: f64) -> bool {
    value.is_finite() && value >= 0.0
}

fn response_efficiency(attack: &AttackWaveFactsV1) -> Option<f64> {
    positive_finite(attack.aggressive_quote)
        .then_some(attack.aligned_displacement_bps.abs() / attack.aggressive_quote)
        .filter(|value| value.is_finite())
}

pub fn attack_wave_from_events(
    events: &[TradeEvent],
    pressure_side: AggressivePressureSide,
    start_exclusive_ms: i64,
    end_inclusive_ms: i64,
) -> anyhow::Result<AttackWaveFactsV1> {
    anyhow::ensure!(
        start_exclusive_ms < end_inclusive_ms
            && events.windows(2).all(|pair| {
                pair[0].time_ms < pair[1].time_ms
                    || (pair[0].time_ms == pair[1].time_ms
                        && pair[0].aggregate_id < pair[1].aggregate_id)
            }),
        "invalid attack-wave interval or event order"
    );
    let selected = events
        .iter()
        .filter(|event| event.time_ms > start_exclusive_ms && event.time_ms <= end_inclusive_ms)
        .collect::<Vec<_>>();
    attack_wave_from_selected(&selected, pressure_side)
}

fn attack_wave_between_frontiers(
    events: &[TradeEvent],
    pressure_side: AggressivePressureSide,
    start_exclusive: (i64, u64),
    end_inclusive: (i64, u64),
) -> anyhow::Result<AttackWaveFactsV1> {
    anyhow::ensure!(start_exclusive < end_inclusive, "invalid frontier interval");
    let selected = events
        .iter()
        .filter(|event| {
            let frontier = (event.time_ms, event.aggregate_id);
            frontier > start_exclusive && frontier <= end_inclusive
        })
        .collect::<Vec<_>>();
    attack_wave_from_selected(&selected, pressure_side)
}

fn attack_wave_from_selected(
    selected: &[&TradeEvent],
    pressure_side: AggressivePressureSide,
) -> anyhow::Result<AttackWaveFactsV1> {
    let first = selected
        .first()
        .copied()
        .ok_or_else(|| anyhow::anyhow!("missing attack-wave trades"))?;
    let last = *selected.last().expect("non-empty checked above");
    anyhow::ensure!(
        selected
            .iter()
            .all(|event| { positive_finite(event.price) && positive_finite(event.quantity) }),
        "invalid attack-wave trade"
    );
    let is_attacker = |event: &TradeEvent| match pressure_side {
        AggressivePressureSide::Buy => !event.buyer_maker,
        AggressivePressureSide::Sell => event.buyer_maker,
    };
    let attacking = selected
        .iter()
        .copied()
        .filter(|event| is_attacker(event))
        .collect::<Vec<_>>();
    anyhow::ensure!(!attacking.is_empty(), "missing aligned aggressive trades");
    let aggressive_quote = attacking
        .iter()
        .map(|event| event.price * event.quantity)
        .sum::<f64>();
    let raw_displacement_bps = (last.price / first.price - 1.0) * 10_000.0;
    let alignment = match pressure_side {
        AggressivePressureSide::Buy => 1.0,
        AggressivePressureSide::Sell => -1.0,
    };
    let path_length_bps = selected
        .windows(2)
        .map(|pair| (pair[1].price / pair[0].price - 1.0).abs() * 10_000.0)
        .sum();
    let extreme_price = match pressure_side {
        AggressivePressureSide::Buy => selected
            .iter()
            .map(|event| event.price)
            .fold(f64::NEG_INFINITY, f64::max),
        AggressivePressureSide::Sell => selected
            .iter()
            .map(|event| event.price)
            .fold(f64::INFINITY, f64::min),
    };
    Ok(AttackWaveFactsV1 {
        started_at_ms: first.time_ms,
        ended_at_ms: last.time_ms,
        first_trade_id: first.aggregate_id,
        last_trade_id: last.aggregate_id,
        trade_count: attacking.len(),
        aggressive_quote,
        aligned_displacement_bps: alignment * raw_displacement_bps,
        path_length_bps,
        extreme_price,
    })
}

/// Detects a material five-second attack at the current causal trade frontier.
///
/// This is deliberately wider than the frozen exhaustion candidate: it does not
/// require pressure-share, acceleration, or response-decay predicates. Those are
/// later observations of the event, not admission requirements for the event.
pub fn detect_event_shock(
    events: &[TradeEvent],
    cutoff_ms: i64,
    thresholds: &FailedRetestThresholdsV1,
) -> anyhow::Result<Option<EventShockSeedV1>> {
    thresholds.validate()?;
    anyhow::ensure!(
        cutoff_ms > thresholds.trained_through_ms
            && events.windows(2).all(|pair| {
                pair[0].time_ms < pair[1].time_ms
                    || (pair[0].time_ms == pair[1].time_ms
                        && pair[0].aggregate_id < pair[1].aggregate_id)
            }),
        "event shock requires prospective ordered trades"
    );
    let causal = events
        .iter()
        .filter(|event| event.time_ms > cutoff_ms.saturating_sub(5_000))
        .filter(|event| event.time_ms <= cutoff_ms)
        .collect::<Vec<_>>();
    let Some((first, last)) = causal.first().zip(causal.last()) else {
        return Ok(None);
    };
    if !positive_finite(first.price)
        || !positive_finite(last.price)
        || last.aggregate_id < first.aggregate_id
    {
        return Ok(None);
    }
    let pressure_side = if last.price > first.price {
        AggressivePressureSide::Buy
    } else if last.price < first.price {
        AggressivePressureSide::Sell
    } else {
        return Ok(None);
    };
    let attack = match attack_wave_from_events(
        events,
        pressure_side,
        cutoff_ms.saturating_sub(5_000),
        cutoff_ms,
    ) {
        Ok(attack) => attack,
        Err(_) => return Ok(None),
    };
    if attack.trade_count < thresholds.minimum_attack_trades
        || attack.aggressive_quote < thresholds.minimum_attack_quote
        || attack.aligned_displacement_bps <= 0.0
        || !attack.aligned_displacement_bps.is_finite()
    {
        return Ok(None);
    }
    Ok(Some(EventShockSeedV1 {
        cutoff_ms,
        reference_price: last.price,
        pressure_side,
        attack,
    }))
}

pub fn seed_tracker_from_event_shock(
    seed: EventShockSeedV1,
    dynamic_wall: Option<&DynamicWallFrameV1>,
    thresholds_sha256: String,
    build_sha: String,
) -> anyhow::Result<FailedRetestEpisodeTrackerV1> {
    anyhow::ensure!(
        seed.cutoff_ms == seed.attack.ended_at_ms
            && positive_finite(seed.reference_price)
            && seed.attack.aligned_displacement_bps > 0.0
            && valid_sha256(&thresholds_sha256)
            && !build_sha.is_empty(),
        "event shock cannot seed failed-retest episode"
    );
    let pressure_code = match seed.pressure_side {
        AggressivePressureSide::Buy => "BUY",
        AggressivePressureSide::Sell => "SELL",
    };
    let source_observation_id = format!(
        "event-shock:BTCUSDT:{}:{}",
        seed.attack.first_trade_id, seed.attack.last_trade_id
    );
    let identity = FailedRetestEpisodeIdentityV1 {
        schema_version: FAILED_RETEST_EPISODE_SCHEMA_V1.into(),
        episode_id: format!(
            "failed-retest-event:BTCUSDT:{}:{pressure_code}",
            seed.attack.last_trade_id
        ),
        symbol: "BTCUSDT".into(),
        source_observation_id,
        source_cutoff_ms: seed.cutoff_ms,
        source_first_trade_id: seed.attack.first_trade_id,
        source_last_trade_id: seed.attack.last_trade_id,
        feature_protocol: FAILED_RETEST_FEATURE_PROTOCOL_V2.into(),
        thresholds_sha256,
        build_sha,
    };
    let tier = if dynamic_wall.is_some() {
        FailedRetestEvidenceTierV1::DynamicWall
    } else {
        FailedRetestEvidenceTierV1::TradeOnly
    };
    let quality_reasons = dynamic_wall
        .map(|wall| wall.quality_reasons.clone())
        .unwrap_or_else(|| vec!["DYNAMIC_WALL_UNAVAILABLE_AT_SEED".into()]);
    let initial = FailedRetestStateEvidenceV1 {
        state: FailedRetestStateV1::InitialShock,
        first_observed_at_ms: seed.cutoff_ms,
        reference_price: seed.reference_price,
        source_frontier_trade_id: seed.attack.last_trade_id,
        evidence_tier: tier,
        quality_reasons,
    };
    FailedRetestEpisodeTrackerV1::new(identity, seed.pressure_side, initial)
        .map_err(|error| anyhow::anyhow!("failed-retest event seed rejected: {error:?}"))?
        .with_initial_attack(seed.attack)
        .map_err(|error| anyhow::anyhow!("failed-retest event attack rejected: {error:?}"))
}

pub fn build_transition_facts_from_events(
    tracker: &FailedRetestEpisodeTrackerV1,
    events: &[TradeEvent],
    cutoff_ms: i64,
    dynamic_wall: Option<&DynamicWallFrameV1>,
    source_fresh: bool,
    trade_frontier_complete: bool,
) -> anyhow::Result<FailedRetestTransitionFactsV1> {
    let episode = tracker.episode();
    let initial = tracker
        .initial_attack()
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("initial attack is not bound"))?;
    let causal = events
        .iter()
        .filter(|event| event.time_ms <= cutoff_ms)
        .cloned()
        .collect::<Vec<_>>();
    anyhow::ensure!(
        causal.windows(2).all(|pair| {
            pair[0].time_ms < pair[1].time_ms
                || (pair[0].time_ms == pair[1].time_ms
                    && pair[0].aggregate_id < pair[1].aggregate_id)
        }),
        "transition facts require ordered trades"
    );
    let latest = causal
        .last()
        .ok_or_else(|| anyhow::anyhow!("missing causal transition trade"))?;
    let continuing_start = initial.ended_at_ms.max(cutoff_ms.saturating_sub(5_000));
    let continuing =
        attack_wave_from_events(&causal, episode.pressure_side, continuing_start, cutoff_ms)?;
    let recovery_sign = match episode.recovery_direction {
        RecoveryDirection::Up => 1.0,
        RecoveryDirection::Down => -1.0,
    };
    let reclaim_bps =
        (recovery_sign * (latest.price / initial.extreme_price - 1.0) * 10_000.0).max(0.0);
    let reclaimed_boundary = episode
        .state_history
        .iter()
        .find(|state| state.state == FailedRetestStateV1::Reclaimed)
        .map(|state| (state.first_observed_at_ms, state.source_frontier_trade_id));
    let retesting_boundary = episode
        .state_history
        .iter()
        .find(|state| state.state == FailedRetestStateV1::Retesting)
        .map(|state| (state.first_observed_at_ms, state.source_frontier_trade_id));
    let latest_boundary = (latest.time_ms, latest.aggregate_id);
    let second_attack_end = retesting_boundary.unwrap_or(latest_boundary);
    let second_attack = reclaimed_boundary
        .filter(|start| *start < second_attack_end)
        .and_then(|start| {
            attack_wave_between_frontiers(&causal, episode.pressure_side, start, second_attack_end)
                .ok()
        });
    let terminal_evidence_start = retesting_boundary.or(reclaimed_boundary);
    let retest_events = terminal_evidence_start.map_or_else(Vec::new, |start| {
        causal
            .iter()
            .filter(|event| {
                let frontier = (event.time_ms, event.aggregate_id);
                frontier > start && frontier <= latest_boundary
            })
            .collect::<Vec<_>>()
    });
    let beyond_initial = |price: f64| match episode.pressure_side {
        AggressivePressureSide::Buy => price > initial.extreme_price,
        AggressivePressureSide::Sell => price < initial.extreme_price,
    };
    let outside = retest_events
        .iter()
        .copied()
        .filter(|event| beyond_initial(event.price))
        .collect::<Vec<_>>();
    let outside_extreme_duration_ms = outside
        .first()
        .zip(outside.last())
        .map_or(0, |(first, last)| {
            last.time_ms.saturating_sub(first.time_ms)
        });
    let is_attacker = |event: &TradeEvent| match episode.pressure_side {
        AggressivePressureSide::Buy => !event.buyer_maker,
        AggressivePressureSide::Sell => event.buyer_maker,
    };
    let outside_extreme_quote = outside
        .iter()
        .copied()
        .filter(|event| is_attacker(event))
        .map(|event| event.price * event.quantity)
        .sum();
    let extreme_penetration_bps = retest_events
        .iter()
        .map(|event| match episode.pressure_side {
            AggressivePressureSide::Buy => {
                ((event.price / initial.extreme_price - 1.0) * 10_000.0).max(0.0)
            }
            AggressivePressureSide::Sell => {
                ((initial.extreme_price / event.price - 1.0) * 10_000.0).max(0.0)
            }
        })
        .fold(0.0, f64::max);
    let post_retest_reclaim_bps = second_attack.as_ref().map_or(0.0, |second| {
        (recovery_sign * (latest.price / second.extreme_price - 1.0) * 10_000.0).max(0.0)
    });
    let dynamic_side = dynamic_wall.and_then(|wall| match episode.impacted_side {
        PriceSide::Bid => wall.bid.as_ref(),
        PriceSide::Ask => wall.ask.as_ref(),
    });
    let wall = dynamic_side.map(|side| WallSupportFactsV1 {
        observed_at_ms: dynamic_wall
            .expect("side came from wall")
            .latest_snapshot_ms,
        sources_fresh: true,
        depth_sequence_continuous: true,
        impacted_capacity_change_ratio: side.quantity_change_ratio,
        refill_resilience: side.refill_resilience,
        cancellation_ratio: side.cancellation_ratio,
        retreat_elasticity_per_bps: side.retreat_elasticity_per_bps,
    });
    Ok(FailedRetestTransitionFactsV1 {
        cutoff_ms,
        latest_event_ms: latest.time_ms,
        reference_price: latest.price,
        source_frontier_trade_id: latest.aggregate_id,
        source_fresh,
        trade_frontier_complete,
        initial_attack: initial,
        continuing_pressure_quote: continuing.aggressive_quote,
        continuing_aligned_displacement_bps: continuing.aligned_displacement_bps,
        reclaim_bps,
        second_attack,
        extreme_penetration_bps,
        outside_extreme_duration_ms,
        outside_extreme_quote,
        post_retest_reclaim_bps,
        wall,
    })
}

pub fn seed_tracker_from_shock(
    observation: &crate::shock_candidate_oos::ShockObservation,
    events: &[TradeEvent],
    thresholds_sha256: String,
    build_sha: String,
) -> anyhow::Result<FailedRetestEpisodeTrackerV1> {
    anyhow::ensure!(
        observation.schema_version == crate::shock_candidate_oos::PROTOCOL
            && observation.triggered
            && observation.state == crate::shock_response::ShockState::ExhaustionAbsorption
            && observation.state_input.pressure.is_finite()
            && observation.state_input.pressure.abs() > f64::EPSILON
            && valid_sha256(&thresholds_sha256)
            && !build_sha.is_empty(),
        "shock observation cannot seed failed-retest episode"
    );
    let pressure_side = if observation.state_input.pressure > 0.0 {
        AggressivePressureSide::Buy
    } else {
        AggressivePressureSide::Sell
    };
    let attack = attack_wave_from_events(
        events,
        pressure_side,
        observation.cutoff_ms.saturating_sub(5_000),
        observation.cutoff_ms,
    )?;
    let pressure_code = match pressure_side {
        AggressivePressureSide::Buy => "BUY",
        AggressivePressureSide::Sell => "SELL",
    };
    let identity = FailedRetestEpisodeIdentityV1 {
        schema_version: FAILED_RETEST_EPISODE_SCHEMA_V1.into(),
        episode_id: format!("failed-retest:{}:{pressure_code}", observation.event_id),
        symbol: "BTCUSDT".into(),
        source_observation_id: observation.event_id.clone(),
        source_cutoff_ms: observation.cutoff_ms,
        source_first_trade_id: attack.first_trade_id,
        source_last_trade_id: attack.last_trade_id,
        feature_protocol: FAILED_RETEST_FEATURE_PROTOCOL_V2.into(),
        thresholds_sha256,
        build_sha,
    };
    let tier = if observation.dynamic_wall.is_some() {
        FailedRetestEvidenceTierV1::DynamicWall
    } else {
        FailedRetestEvidenceTierV1::TradeOnly
    };
    let quality_reasons = observation
        .dynamic_wall
        .as_ref()
        .map(|wall| wall.quality_reasons.clone())
        .unwrap_or_else(|| vec!["DYNAMIC_WALL_UNAVAILABLE_AT_SEED".into()]);
    let initial = FailedRetestStateEvidenceV1 {
        state: FailedRetestStateV1::InitialShock,
        first_observed_at_ms: observation.cutoff_ms,
        reference_price: observation.entry_price,
        source_frontier_trade_id: attack.last_trade_id,
        evidence_tier: tier,
        quality_reasons,
    };
    FailedRetestEpisodeTrackerV1::new(identity, pressure_side, initial)
        .map_err(|error| anyhow::anyhow!("failed-retest seed rejected: {error:?}"))?
        .with_initial_attack(attack)
        .map_err(|error| anyhow::anyhow!("failed-retest attack rejected: {error:?}"))
}

pub fn evaluate_transition(
    current: FailedRetestStateV1,
    tier: FailedRetestEvidenceTierV1,
    facts: &FailedRetestTransitionFactsV1,
    thresholds: &FailedRetestThresholdsV1,
) -> Result<FailedRetestStateV1, TransitionRejectionV1> {
    if current.is_terminal() {
        return Err(TransitionRejectionV1::TerminalStateImmutable);
    }
    if thresholds.validate().is_err() || thresholds.trained_through_ms >= facts.cutoff_ms {
        return Err(TransitionRejectionV1::InvalidThresholds);
    }
    if facts.latest_event_ms > facts.cutoff_ms
        || facts.initial_attack.ended_at_ms > facts.cutoff_ms
        || facts
            .second_attack
            .as_ref()
            .is_some_and(|attack| attack.ended_at_ms > facts.cutoff_ms)
        || facts
            .wall
            .as_ref()
            .is_some_and(|wall| wall.observed_at_ms > facts.cutoff_ms)
    {
        return Err(TransitionRejectionV1::FactAfterCutoff);
    }
    if !facts.source_fresh || !facts.trade_frontier_complete {
        return Err(TransitionRejectionV1::SourceQualityRejected);
    }
    if tier == FailedRetestEvidenceTierV1::DynamicWall
        && !facts.wall.as_ref().is_some_and(|wall| {
            wall.sources_fresh
                && wall.depth_sequence_continuous
                && [
                    wall.impacted_capacity_change_ratio,
                    wall.refill_resilience,
                    wall.cancellation_ratio,
                    wall.retreat_elasticity_per_bps,
                ]
                .into_iter()
                .all(f64::is_finite)
        })
    {
        return Err(TransitionRejectionV1::SourceQualityRejected);
    }
    let initial = &facts.initial_attack;
    let valid_initial = initial.started_at_ms <= initial.ended_at_ms
        && initial.first_trade_id <= initial.last_trade_id
        && initial.trade_count >= thresholds.minimum_attack_trades
        && initial.aggressive_quote >= thresholds.minimum_attack_quote
        && positive_finite(initial.extreme_price)
        && nonnegative_finite(initial.path_length_bps)
        && initial.aligned_displacement_bps.is_finite()
        && positive_finite(facts.reference_price)
        && facts.cutoff_ms >= initial.ended_at_ms;
    if !valid_initial {
        return Err(TransitionRejectionV1::InvalidEvidence);
    }
    if facts.cutoff_ms.saturating_sub(initial.started_at_ms) > thresholds.maximum_episode_ms {
        validate_transition(current, FailedRetestStateV1::Expired)?;
        return Ok(FailedRetestStateV1::Expired);
    }
    let initial_efficiency = response_efficiency(initial)
        .filter(|value| *value > f64::EPSILON)
        .ok_or(TransitionRejectionV1::InvalidEvidence)?;
    let next = match current {
        FailedRetestStateV1::InitialShock => {
            if facts.continuing_pressure_quote < thresholds.minimum_attack_quote
                || !nonnegative_finite(facts.continuing_pressure_quote)
                || !facts.continuing_aligned_displacement_bps.is_finite()
            {
                return Err(TransitionRejectionV1::NoStateChange);
            }
            let continuing_efficiency =
                facts.continuing_aligned_displacement_bps.abs() / facts.continuing_pressure_quote;
            let absorption_efficiency_limit =
                thresholds.maximum_absorption_efficiency_ratio.min(1.0);
            if continuing_efficiency / initial_efficiency <= absorption_efficiency_limit {
                FailedRetestStateV1::AbsorptionCandidate
            } else {
                return Err(TransitionRejectionV1::NoStateChange);
            }
        }
        FailedRetestStateV1::AbsorptionCandidate => {
            if facts.reclaim_bps >= thresholds.minimum_reclaim_bps && facts.reclaim_bps.is_finite()
            {
                FailedRetestStateV1::Reclaimed
            } else {
                return Err(TransitionRejectionV1::NoStateChange);
            }
        }
        FailedRetestStateV1::Reclaimed => {
            let second = facts
                .second_attack
                .as_ref()
                .ok_or(TransitionRejectionV1::NoStateChange)?;
            if second.trade_count >= thresholds.minimum_attack_trades
                && second.aggressive_quote
                    >= initial.aggressive_quote * thresholds.minimum_second_attack_quote_ratio
            {
                FailedRetestStateV1::Retesting
            } else {
                return Err(TransitionRejectionV1::NoStateChange);
            }
        }
        FailedRetestStateV1::Retesting => {
            let second = facts
                .second_attack
                .as_ref()
                .ok_or(TransitionRejectionV1::NoStateChange)?;
            let second_efficiency =
                response_efficiency(second).ok_or(TransitionRejectionV1::InvalidEvidence)?;
            let outside_quote_ratio = if second.aggressive_quote > f64::EPSILON {
                facts.outside_extreme_quote / second.aggressive_quote
            } else {
                return Err(TransitionRejectionV1::InvalidEvidence);
            };
            let price_accepted = facts.extreme_penetration_bps
                >= thresholds.acceptance_penetration_bps
                && (facts.outside_extreme_duration_ms >= thresholds.acceptance_duration_ms
                    || outside_quote_ratio >= thresholds.acceptance_quote_ratio);
            if price_accepted {
                FailedRetestStateV1::Breakthrough
            } else if second_efficiency / initial_efficiency
                <= thresholds.maximum_failed_retest_efficiency_ratio
                && facts.post_retest_reclaim_bps >= thresholds.minimum_post_retest_reclaim_bps
            {
                FailedRetestStateV1::FailedRetest
            } else {
                return Err(TransitionRejectionV1::NoStateChange);
            }
        }
        FailedRetestStateV1::Waiting => {
            return Err(TransitionRejectionV1::IllegalStateTransition);
        }
        FailedRetestStateV1::FailedRetest
        | FailedRetestStateV1::Breakthrough
        | FailedRetestStateV1::Expired => unreachable!("terminal states returned above"),
    };
    validate_transition(current, next)?;
    Ok(next)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn historical_replay_manifest_never_claims_future_oos() {
        let manifest = FailedRetestHistoricalReplayManifestV1 {
            schema_version: "failed_retest_historical_replay_manifest.v1".into(),
            source_tier: "exact_local_agg_trade_replay".into(),
            source_path: "logs/agg_trade_evidence_v1.csv".into(),
            source_snapshot_bytes: 123,
            source_first_time_ms: 1_000,
            source_last_time_ms: 2_000,
            replayed_at_ms: 3_000,
            thresholds_sha256: "a".repeat(64),
            build_sha: "b".repeat(64),
            future_oos: false,
            actionable: false,
        };

        manifest.validate().unwrap();
        assert!(!manifest.future_oos);
        let mut invalid = manifest;
        invalid.future_oos = true;
        assert!(invalid.validate().is_err());
    }

    #[test]
    fn historical_replay_uses_v6_feature_protocol_deterministically() {
        let events = (0..32)
            .map(|index| {
                aggressive_trade(
                    100 + index,
                    2_000 + index as i64 * 250,
                    100.0 + index as f64 * 0.01,
                    400.0,
                    false,
                )
            })
            .collect::<Vec<_>>();
        let mut left =
            FailedRetestHistoricalReplayEngineV1::new(thresholds(), "a".repeat(64), "b".repeat(64))
                .unwrap();
        let mut right =
            FailedRetestHistoricalReplayEngineV1::new(thresholds(), "a".repeat(64), "b".repeat(64))
                .unwrap();
        for event in events {
            left.ingest(event.clone()).unwrap();
            right.ingest(event).unwrap();
        }
        let left = left.finish(700_000).unwrap();
        let right = right.finish(700_000).unwrap();

        assert!(!left.episodes.is_empty());
        assert_eq!(left, right);
        assert!(left.episodes.iter().all(|episode| {
            episode.identity.feature_protocol == FAILED_RETEST_FEATURE_PROTOCOL_V2
        }));
    }
    use crate::absorption_episode::{AggressivePressureSide, PriceSide};

    #[test]
    fn sell_pressure_maps_to_bid_and_up_recovery() {
        assert_eq!(
            direction_projection(AggressivePressureSide::Sell),
            (PriceSide::Bid, RecoveryDirection::Up)
        );
    }

    #[test]
    fn buy_pressure_maps_to_ask_and_down_recovery() {
        assert_eq!(
            direction_projection(AggressivePressureSide::Buy),
            (PriceSide::Ask, RecoveryDirection::Down)
        );
    }

    #[test]
    fn episode_protocol_is_fixed() {
        assert_eq!(FAILED_RETEST_EPISODE_SCHEMA_V1, "failed_retest_episode.v1");
    }

    #[test]
    fn initial_shock_cannot_skip_to_failed_retest() {
        assert_eq!(
            validate_transition(
                FailedRetestStateV1::InitialShock,
                FailedRetestStateV1::FailedRetest
            ),
            Err(TransitionRejectionV1::IllegalStateTransition)
        );
    }

    #[test]
    fn terminal_states_cannot_transition() {
        for terminal in [
            FailedRetestStateV1::FailedRetest,
            FailedRetestStateV1::Breakthrough,
            FailedRetestStateV1::Expired,
        ] {
            assert_eq!(
                validate_transition(terminal, FailedRetestStateV1::Waiting),
                Err(TransitionRejectionV1::TerminalStateImmutable)
            );
        }
    }

    fn thresholds() -> FailedRetestThresholdsV1 {
        FailedRetestThresholdsV1 {
            schema_version: "failed_retest_thresholds.v1".into(),
            feature_protocol: "failed_retest_features.v1".into(),
            fit_policy: "prior_exact_local_quantiles.v1".into(),
            training_dataset_sha256: "a".repeat(64),
            training_manifest_sha256: "b".repeat(64),
            trainer_build_sha: "c".repeat(64),
            trained_through_ms: 1_000,
            training_rows: 1_000,
            minimum_attack_quote: 100_000.0,
            minimum_attack_trades: 3,
            maximum_absorption_efficiency_ratio: 0.55,
            minimum_reclaim_bps: 1.5,
            minimum_second_attack_quote_ratio: 0.45,
            maximum_failed_retest_efficiency_ratio: 0.70,
            acceptance_penetration_bps: 1.0,
            acceptance_duration_ms: 1_000,
            acceptance_quote_ratio: 0.20,
            minimum_post_retest_reclaim_bps: 1.0,
            maximum_episode_ms: 60_000,
        }
    }

    #[test]
    fn thresholds_require_frozen_training_identity() {
        thresholds().validate().unwrap();
        let mut invalid = thresholds();
        invalid.training_dataset_sha256.clear();
        assert!(invalid.validate().is_err());
    }

    fn first_attack() -> AttackWaveFactsV1 {
        AttackWaveFactsV1 {
            started_at_ms: 2_000,
            ended_at_ms: 4_000,
            first_trade_id: 10,
            last_trade_id: 19,
            trade_count: 10,
            aggressive_quote: 1_000_000.0,
            aligned_displacement_bps: 8.0,
            path_length_bps: 9.0,
            extreme_price: 99.92,
        }
    }

    fn base_transition() -> FailedRetestTransitionFactsV1 {
        FailedRetestTransitionFactsV1 {
            cutoff_ms: 20_000,
            latest_event_ms: 20_000,
            reference_price: 100.0,
            source_frontier_trade_id: 30,
            source_fresh: true,
            trade_frontier_complete: true,
            initial_attack: first_attack(),
            continuing_pressure_quote: 600_000.0,
            continuing_aligned_displacement_bps: 2.0,
            reclaim_bps: 2.0,
            second_attack: Some(AttackWaveFactsV1 {
                started_at_ms: 12_000,
                ended_at_ms: 16_000,
                first_trade_id: 20,
                last_trade_id: 29,
                trade_count: 10,
                aggressive_quote: 600_000.0,
                aligned_displacement_bps: 2.5,
                path_length_bps: 5.0,
                extreme_price: 99.91,
            }),
            extreme_penetration_bps: 0.8,
            outside_extreme_duration_ms: 300,
            outside_extreme_quote: 30_000.0,
            post_retest_reclaim_bps: 1.5,
            wall: Some(WallSupportFactsV1 {
                observed_at_ms: 19_900,
                sources_fresh: true,
                depth_sequence_continuous: true,
                impacted_capacity_change_ratio: 0.15,
                refill_resilience: 0.7,
                cancellation_ratio: 0.1,
                retreat_elasticity_per_bps: 0.05,
            }),
        }
    }

    #[test]
    fn transition_chain_reaches_failed_retest() {
        let facts = base_transition();
        let limits = thresholds();
        assert_eq!(
            evaluate_transition(
                FailedRetestStateV1::InitialShock,
                FailedRetestEvidenceTierV1::DynamicWall,
                &facts,
                &limits
            ),
            Ok(FailedRetestStateV1::AbsorptionCandidate)
        );
        assert_eq!(
            evaluate_transition(
                FailedRetestStateV1::AbsorptionCandidate,
                FailedRetestEvidenceTierV1::DynamicWall,
                &facts,
                &limits
            ),
            Ok(FailedRetestStateV1::Reclaimed)
        );
        assert_eq!(
            evaluate_transition(
                FailedRetestStateV1::Reclaimed,
                FailedRetestEvidenceTierV1::DynamicWall,
                &facts,
                &limits
            ),
            Ok(FailedRetestStateV1::Retesting)
        );
        assert_eq!(
            evaluate_transition(
                FailedRetestStateV1::Retesting,
                FailedRetestEvidenceTierV1::DynamicWall,
                &facts,
                &limits
            ),
            Ok(FailedRetestStateV1::FailedRetest)
        );
    }

    #[test]
    fn absorption_requires_weaker_response_even_when_legacy_threshold_exceeds_one() {
        let mut facts = base_transition();
        let mut limits = thresholds();
        limits.maximum_absorption_efficiency_ratio = 2.0;
        facts.continuing_pressure_quote = 1_000_000.0;
        facts.continuing_aligned_displacement_bps = 9.6;

        assert_eq!(
            evaluate_transition(
                FailedRetestStateV1::InitialShock,
                FailedRetestEvidenceTierV1::TradeOnly,
                &facts,
                &limits
            ),
            Err(TransitionRejectionV1::NoStateChange)
        );
    }

    #[test]
    fn accepted_second_attack_is_breakthrough() {
        let mut facts = base_transition();
        facts.extreme_penetration_bps = 2.0;
        facts.outside_extreme_duration_ms = 2_000;
        facts.outside_extreme_quote = 180_000.0;
        assert_eq!(
            evaluate_transition(
                FailedRetestStateV1::Retesting,
                FailedRetestEvidenceTierV1::DynamicWall,
                &facts,
                &thresholds()
            ),
            Ok(FailedRetestStateV1::Breakthrough)
        );
    }

    #[test]
    fn one_tick_penetration_followed_by_reclaim_is_not_acceptance() {
        let mut facts = base_transition();
        facts.extreme_penetration_bps = 2.0;
        facts.outside_extreme_duration_ms = 100;
        facts.outside_extreme_quote = 5_000.0;
        assert_eq!(
            evaluate_transition(
                FailedRetestStateV1::Retesting,
                FailedRetestEvidenceTierV1::DynamicWall,
                &facts,
                &thresholds()
            ),
            Ok(FailedRetestStateV1::FailedRetest)
        );
    }

    #[test]
    fn future_fact_is_rejected() {
        let mut facts = base_transition();
        facts.latest_event_ms = facts.cutoff_ms + 1;
        assert_eq!(
            evaluate_transition(
                FailedRetestStateV1::InitialShock,
                FailedRetestEvidenceTierV1::TradeOnly,
                &facts,
                &thresholds()
            ),
            Err(TransitionRejectionV1::FactAfterCutoff)
        );
    }

    #[test]
    fn broken_wall_cannot_advance_dynamic_wall_tier() {
        let mut facts = base_transition();
        facts.wall.as_mut().unwrap().depth_sequence_continuous = false;
        assert_eq!(
            evaluate_transition(
                FailedRetestStateV1::InitialShock,
                FailedRetestEvidenceTierV1::DynamicWall,
                &facts,
                &thresholds()
            ),
            Err(TransitionRejectionV1::SourceQualityRejected)
        );
    }

    fn episode_identity() -> FailedRetestEpisodeIdentityV1 {
        FailedRetestEpisodeIdentityV1 {
            schema_version: FAILED_RETEST_EPISODE_SCHEMA_V1.into(),
            episode_id: "failed-retest:BTCUSDT:2000:SELL".into(),
            symbol: "BTCUSDT".into(),
            source_observation_id: "shock-oos:BTCUSDT:0:120000".into(),
            source_cutoff_ms: 4_000,
            source_first_trade_id: 10,
            source_last_trade_id: 19,
            feature_protocol: "failed_retest_features.v1".into(),
            thresholds_sha256: "a".repeat(64),
            build_sha: "build-1".into(),
        }
    }

    fn initial_state_evidence() -> FailedRetestStateEvidenceV1 {
        FailedRetestStateEvidenceV1 {
            state: FailedRetestStateV1::InitialShock,
            first_observed_at_ms: 4_000,
            reference_price: 100.0,
            source_frontier_trade_id: 19,
            evidence_tier: FailedRetestEvidenceTierV1::TradeOnly,
            quality_reasons: Vec::new(),
        }
    }

    #[test]
    fn checkpoint_states_emit_once_per_episode() {
        let mut tracker = FailedRetestEpisodeTrackerV1::new(
            episode_identity(),
            AggressivePressureSide::Sell,
            initial_state_evidence(),
        )
        .unwrap();
        let mut facts = base_transition();
        let limits = thresholds();
        let expected = [
            FailedRetestStateV1::AbsorptionCandidate,
            FailedRetestStateV1::Reclaimed,
            FailedRetestStateV1::Retesting,
            FailedRetestStateV1::FailedRetest,
        ];
        let mut ids = Vec::new();
        for (index, expected_state) in expected.into_iter().enumerate() {
            facts.cutoff_ms = 20_000 + index as i64 * 1_000;
            facts.latest_event_ms = facts.cutoff_ms;
            facts.source_frontier_trade_id = 30 + index as u64;
            facts.wall.as_mut().unwrap().observed_at_ms = facts.cutoff_ms;
            let checkpoint = tracker
                .observe(
                    FailedRetestEvidenceTierV1::DynamicWall,
                    &facts,
                    &limits,
                    None,
                )
                .unwrap()
                .unwrap();
            assert_eq!(checkpoint.state, expected_state);
            ids.push(checkpoint.checkpoint_id);
            assert!(
                tracker
                    .observe(
                        FailedRetestEvidenceTierV1::DynamicWall,
                        &facts,
                        &limits,
                        None,
                    )
                    .unwrap()
                    .is_none()
            );
        }
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), 4);
        assert_eq!(tracker.episode().state, FailedRetestStateV1::FailedRetest);
        assert!(!tracker.episode().actionable);
    }

    #[test]
    fn checkpoint_identity_is_deterministic() {
        let mut left = FailedRetestEpisodeTrackerV1::new(
            episode_identity(),
            AggressivePressureSide::Sell,
            initial_state_evidence(),
        )
        .unwrap();
        let mut right = left.clone();
        let facts = base_transition();
        let left_checkpoint = left
            .observe(
                FailedRetestEvidenceTierV1::DynamicWall,
                &facts,
                &thresholds(),
                None,
            )
            .unwrap()
            .unwrap();
        let right_checkpoint = right
            .observe(
                FailedRetestEvidenceTierV1::DynamicWall,
                &facts,
                &thresholds(),
                None,
            )
            .unwrap()
            .unwrap();
        assert_eq!(left_checkpoint, right_checkpoint);
    }

    fn first_checkpoint() -> FailedRetestCheckpointV1 {
        let mut tracker = FailedRetestEpisodeTrackerV1::new(
            episode_identity(),
            AggressivePressureSide::Sell,
            initial_state_evidence(),
        )
        .unwrap();
        tracker
            .observe(
                FailedRetestEvidenceTierV1::DynamicWall,
                &base_transition(),
                &thresholds(),
                None,
            )
            .unwrap()
            .unwrap()
    }

    fn trade(id: u64, time_ms: i64, price: f64) -> crate::shock_response::TradeEvent {
        crate::shock_response::TradeEvent {
            aggregate_id: id,
            time_ms,
            price,
            quantity: 1.0,
            buyer_maker: false,
        }
    }

    fn aggressive_trade(
        id: u64,
        time_ms: i64,
        price: f64,
        quantity: f64,
        buyer_maker: bool,
    ) -> crate::shock_response::TradeEvent {
        crate::shock_response::TradeEvent {
            aggregate_id: id,
            time_ms,
            price,
            quantity,
            buyer_maker,
        }
    }

    #[test]
    fn event_shock_seed_requires_material_aligned_attack_without_old_candidate_predicates() {
        let events = vec![
            aggressive_trade(100, 1_000, 100.00, 400.0, false),
            aggressive_trade(101, 2_000, 100.02, 400.0, false),
            aggressive_trade(102, 3_000, 100.04, 400.0, false),
        ];

        let seed = detect_event_shock(&events, 3_000, &thresholds())
            .unwrap()
            .expect("aligned aggressive buy shock");

        assert_eq!(seed.pressure_side, AggressivePressureSide::Buy);
        assert_eq!(seed.attack.first_trade_id, 100);
        assert_eq!(seed.attack.last_trade_id, 102);
        assert_eq!(seed.cutoff_ms, 3_000);
        assert_eq!(seed.reference_price, 100.04);
    }

    #[test]
    fn event_shock_seed_rejects_aggression_that_does_not_move_price_with_the_attacker() {
        let events = vec![
            aggressive_trade(100, 1_000, 100.04, 400.0, false),
            aggressive_trade(101, 2_000, 100.02, 400.0, false),
            aggressive_trade(102, 3_000, 100.00, 400.0, false),
        ];

        assert!(
            detect_event_shock(&events, 3_000, &thresholds())
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn event_shock_tracker_identity_is_bound_to_causal_trade_frontier() {
        let events = vec![
            aggressive_trade(100, 1_000, 100.00, 400.0, false),
            aggressive_trade(101, 2_000, 100.02, 400.0, false),
            aggressive_trade(102, 3_000, 100.04, 400.0, false),
        ];
        let seed = detect_event_shock(&events, 3_000, &thresholds())
            .unwrap()
            .unwrap();
        let tracker =
            seed_tracker_from_event_shock(seed, None, "a".repeat(64), "build-v5".into()).unwrap();

        assert_eq!(
            tracker.episode().identity.source_observation_id,
            "event-shock:BTCUSDT:100:102"
        );
        assert_eq!(tracker.episode().identity.source_first_trade_id, 100);
        assert_eq!(tracker.episode().identity.source_last_trade_id, 102);
        assert_eq!(tracker.episode().identity.source_cutoff_ms, 3_000);
    }

    #[test]
    fn settlement_uses_ten_minutes_from_checkpoint_time() {
        let checkpoint = first_checkpoint();
        assert_eq!(checkpoint.recovery_direction, RecoveryDirection::Up);
        let target_ms = checkpoint.observed_at_ms + 600_000;
        let events = vec![
            trade(100, checkpoint.observed_at_ms + 1_000, 99.0),
            trade(101, checkpoint.observed_at_ms + 300_000, 105.0),
            trade(102, target_ms - 1_000, 102.0),
        ];
        let settlement = settle_checkpoint(
            &checkpoint,
            RecoveryDirection::Up,
            &events,
            target_ms + 1_000,
        )
        .unwrap();
        assert_eq!(settlement.target_ms, checkpoint.observed_at_ms + 600_000);
        assert_eq!(settlement.terminal_direction, SettlementDirectionV1::Up);
        assert!((settlement.terminal_return_bps - 200.0).abs() < 1e-9);
        assert!((settlement.mfe_bps - 500.0).abs() < 1e-9);
        assert!((settlement.mae_bps - 100.0).abs() < 1e-9);
        assert_eq!(settlement.mfe_at_ms, checkpoint.observed_at_ms + 300_000);
        assert_eq!(settlement.mae_at_ms, checkpoint.observed_at_ms + 1_000);
        assert!(settlement.recovery_correct);
        assert!(!settlement.actionable);
    }

    #[test]
    fn down_recovery_aligns_excursions_to_recovery_direction() {
        let mut checkpoint = first_checkpoint();
        checkpoint.recovery_direction = RecoveryDirection::Down;
        let target_ms = checkpoint.observed_at_ms + 600_000;
        let events = vec![
            trade(100, checkpoint.observed_at_ms + 1_000, 101.0),
            trade(101, checkpoint.observed_at_ms + 300_000, 95.0),
            trade(102, target_ms - 1_000, 98.0),
        ];
        let settlement = settle_checkpoint(
            &checkpoint,
            RecoveryDirection::Down,
            &events,
            target_ms + 1_000,
        )
        .unwrap();
        assert_eq!(settlement.terminal_direction, SettlementDirectionV1::Down);
        assert!((settlement.aligned_terminal_return_bps - 200.0).abs() < 1e-9);
        assert!((settlement.mfe_bps - 500.0).abs() < 1e-9);
        assert!((settlement.mae_bps - 100.0).abs() < 1e-9);
        assert!(settlement.recovery_correct);
    }

    #[test]
    fn stale_terminal_trade_rejects_settlement() {
        let checkpoint = first_checkpoint();
        let target_ms = checkpoint.observed_at_ms + 600_000;
        let events = vec![trade(100, target_ms - 3_001, 102.0)];
        assert!(
            settle_checkpoint(
                &checkpoint,
                RecoveryDirection::Up,
                &events,
                target_ms + 1_000,
            )
            .is_err()
        );
    }

    #[test]
    fn post_target_trade_in_live_buffer_does_not_invalidate_settlement() {
        let checkpoint = first_checkpoint();
        let target_ms = checkpoint.observed_at_ms + 600_000;
        let events = vec![
            trade(100, target_ms - 1_000, 102.0),
            trade(101, target_ms + 500, 80.0),
        ];
        let settlement = settle_checkpoint(
            &checkpoint,
            RecoveryDirection::Up,
            &events,
            target_ms + 1_000,
        )
        .unwrap();
        assert_eq!(settlement.terminal_trade_id, 100);
        assert_eq!(settlement.terminal_price, 102.0);
    }

    fn ledger_identity() -> FailedRetestOosIdentityV1 {
        FailedRetestOosIdentityV1 {
            schema_version: FAILED_RETEST_OOS_PROTOCOL_V6.into(),
            seed_protocol: FAILED_RETEST_EVENT_SEED_PROTOCOL_V1.into(),
            episode_protocol: FAILED_RETEST_EPISODE_SCHEMA_V1.into(),
            checkpoint_protocol: "failed_retest_checkpoint.v1".into(),
            settlement_protocol: "failed_retest_settlement.v1".into(),
            thresholds_sha256: "a".repeat(64),
            source_candidate_sha256: "b".repeat(64),
            build_sha: "build-1".into(),
            actionable: false,
        }
    }

    #[test]
    fn v5_identity_cannot_open_the_state_boundary_v6_ledger() {
        let directory = temporary_ledger_dir("failed-retest-v5-identity");
        let mut identity = ledger_identity();
        identity.schema_version = "shock_candidate_future_oos.v5".into();
        assert!(FailedRetestLedgerV1::open(&directory, &identity).is_err());
        let _ = std::fs::remove_dir_all(directory);
    }

    fn temporary_ledger_dir(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "trading-system-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    #[test]
    fn persistence_is_append_only_and_restart_deduplicated() {
        let directory = temporary_ledger_dir("failed-retest-ledger");
        let identity = ledger_identity();
        let mut ledger = FailedRetestLedgerV1::open(&directory, &identity).unwrap();
        let mut tracker = FailedRetestEpisodeTrackerV1::new(
            episode_identity(),
            AggressivePressureSide::Sell,
            initial_state_evidence(),
        )
        .unwrap();
        let checkpoint = tracker
            .observe(
                FailedRetestEvidenceTierV1::DynamicWall,
                &base_transition(),
                &thresholds(),
                None,
            )
            .unwrap()
            .unwrap();
        let target_ms = checkpoint.observed_at_ms + 600_000;
        let settlement = settle_checkpoint(
            &checkpoint,
            RecoveryDirection::Up,
            &[trade(100, target_ms - 1_000, 102.0)],
            target_ms + 1_000,
        )
        .unwrap();
        ledger.append_episode(tracker.episode()).unwrap();
        ledger.append_checkpoint(&checkpoint).unwrap();
        ledger.append_settlement(&settlement).unwrap();
        ledger
            .append_rejection(&FailedRetestRejectionV1 {
                rejection_id: "rejection-1".into(),
                episode_id: Some(tracker.episode().identity.episode_id.clone()),
                recorded_at_ms: 21_000,
                last_state: Some(tracker.episode().state),
                reason: "FIXTURE_REJECTION".into(),
                actionable: false,
            })
            .unwrap();
        assert!(ledger.append_checkpoint(&checkpoint).is_err());
        drop(ledger);

        let reopened = FailedRetestLedgerV1::open(&directory, &identity).unwrap();
        assert_eq!(reopened.episode_count(), 1);
        assert_eq!(reopened.checkpoint_count(), 1);
        assert_eq!(reopened.settlement_count(), 1);
        assert_eq!(reopened.rejection_count(), 1);
        assert!(reopened.contains_episode(&tracker.episode().identity.episode_id));
        assert!(reopened.contains_checkpoint(&checkpoint.checkpoint_id));

        let mut wrong = identity;
        wrong.build_sha = "different-build".into();
        assert!(FailedRetestLedgerV1::open(&directory, &wrong).is_err());
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn source_discontinuity_terminates_active_episodes() {
        let tracker = FailedRetestEpisodeTrackerV1::new(
            episode_identity(),
            AggressivePressureSide::Sell,
            initial_state_evidence(),
        )
        .unwrap();
        let mut registry = FailedRetestEpisodeRegistryV1::default();
        registry.insert(tracker).unwrap();
        let active_ids = registry.active_ids();
        assert_eq!(active_ids, vec![episode_identity().episode_id]);
        assert!(registry.get_mut(&active_ids[0]).is_some());
        let terminated = registry.terminate_all(21_000, "SOURCE_DISCONTINUITY");
        assert_eq!(terminated.len(), 1);
        assert_eq!(terminated[0].reason, "SOURCE_DISCONTINUITY");
        assert_eq!(terminated[0].terminated_at_ms, 21_000);
        assert_eq!(terminated[0].last_state, FailedRetestStateV1::InitialShock);
        assert!(registry.is_empty());

        let mut next_identity = episode_identity();
        next_identity.episode_id.push_str(":recovered");
        let next = FailedRetestEpisodeTrackerV1::new(
            next_identity,
            AggressivePressureSide::Sell,
            initial_state_evidence(),
        )
        .unwrap();
        registry.insert(next).unwrap();
        assert_eq!(registry.len(), 1);
        assert!(registry.remove(&active_ids[0]).is_none());
    }

    #[test]
    fn tracker_binds_immutable_initial_attack() {
        let tracker = FailedRetestEpisodeTrackerV1::new(
            episode_identity(),
            AggressivePressureSide::Sell,
            initial_state_evidence(),
        )
        .unwrap()
        .with_initial_attack(first_attack())
        .unwrap();
        assert_eq!(tracker.initial_attack(), Some(&first_attack()));
        assert!(tracker.clone().with_initial_attack(first_attack()).is_err());
    }

    #[test]
    fn attack_wave_uses_aggressor_side_and_aligned_price_response() {
        let events = vec![
            crate::shock_response::TradeEvent {
                aggregate_id: 1,
                time_ms: 1_000,
                price: 100.0,
                quantity: 1.0,
                buyer_maker: true,
            },
            crate::shock_response::TradeEvent {
                aggregate_id: 2,
                time_ms: 2_000,
                price: 99.9,
                quantity: 1.0,
                buyer_maker: true,
            },
            crate::shock_response::TradeEvent {
                aggregate_id: 3,
                time_ms: 2_500,
                price: 110.0,
                quantity: 100.0,
                buyer_maker: false,
            },
        ];
        let attack =
            attack_wave_from_events(&events, AggressivePressureSide::Sell, 0, 2_000).unwrap();
        assert_eq!(attack.first_trade_id, 1);
        assert_eq!(attack.last_trade_id, 2);
        assert_eq!(attack.trade_count, 2);
        assert!((attack.aggressive_quote - 199.9).abs() < 1e-9);
        assert!((attack.aligned_displacement_bps - 10.0).abs() < 1e-9);
        assert_eq!(attack.extreme_price, 99.9);
    }

    #[test]
    fn transition_builder_uses_only_facts_available_by_cutoff() {
        let tracker = FailedRetestEpisodeTrackerV1::new(
            episode_identity(),
            AggressivePressureSide::Sell,
            initial_state_evidence(),
        )
        .unwrap()
        .with_initial_attack(first_attack())
        .unwrap();
        let events = vec![
            trade(20, 5_000, 99.94),
            crate::shock_response::TradeEvent {
                aggregate_id: 21,
                time_ms: 7_000,
                price: 99.93,
                quantity: 2.0,
                buyer_maker: true,
            },
            trade(22, 10_000, 100.0),
            crate::shock_response::TradeEvent {
                aggregate_id: 23,
                time_ms: 10_001,
                price: 80.0,
                quantity: 1_000.0,
                buyer_maker: true,
            },
        ];
        let facts = build_transition_facts_from_events(&tracker, &events, 10_000, None, true, true)
            .unwrap();
        assert_eq!(facts.latest_event_ms, 10_000);
        assert_eq!(facts.source_frontier_trade_id, 22);
        assert_eq!(facts.reference_price, 100.0);
        assert!(facts.reclaim_bps > 0.0);
        assert!(facts.second_attack.is_none());
        assert!(facts.wall.is_none());
    }

    #[test]
    fn retesting_terminal_facts_do_not_reuse_pre_retesting_trades() {
        let mut tracker = FailedRetestEpisodeTrackerV1::new(
            episode_identity(),
            AggressivePressureSide::Sell,
            initial_state_evidence(),
        )
        .unwrap()
        .with_initial_attack(first_attack())
        .unwrap();
        tracker.episode.state = FailedRetestStateV1::Retesting;
        tracker.episode.state_history.extend([
            FailedRetestStateEvidenceV1 {
                state: FailedRetestStateV1::Reclaimed,
                first_observed_at_ms: 10_000,
                reference_price: 100.0,
                source_frontier_trade_id: 20,
                evidence_tier: FailedRetestEvidenceTierV1::TradeOnly,
                quality_reasons: Vec::new(),
            },
            FailedRetestStateEvidenceV1 {
                state: FailedRetestStateV1::Retesting,
                first_observed_at_ms: 15_000,
                reference_price: 99.90,
                source_frontier_trade_id: 30,
                evidence_tier: FailedRetestEvidenceTierV1::TradeOnly,
                quality_reasons: Vec::new(),
            },
        ]);
        let events = vec![
            TradeEvent {
                aggregate_id: 21,
                time_ms: 11_000,
                price: 100.0,
                quantity: 2_000.0,
                buyer_maker: true,
            },
            TradeEvent {
                aggregate_id: 30,
                time_ms: 15_000,
                price: 99.90,
                quantity: 2_000.0,
                buyer_maker: true,
            },
            TradeEvent {
                aggregate_id: 31,
                time_ms: 16_000,
                price: 100.02,
                quantity: 1.0,
                buyer_maker: false,
            },
        ];

        let facts = build_transition_facts_from_events(&tracker, &events, 16_000, None, true, true)
            .unwrap();

        assert_eq!(facts.second_attack.as_ref().unwrap().ended_at_ms, 15_000);
        assert_eq!(facts.outside_extreme_quote, 0.0);
        assert_eq!(facts.extreme_penetration_bps, 0.0);
        assert!(facts.post_retest_reclaim_bps > 0.0);
    }

    #[test]
    fn state_frontier_separates_trades_with_the_same_exchange_timestamp() {
        let mut tracker = FailedRetestEpisodeTrackerV1::new(
            episode_identity(),
            AggressivePressureSide::Sell,
            initial_state_evidence(),
        )
        .unwrap()
        .with_initial_attack(first_attack())
        .unwrap();
        tracker.episode.state = FailedRetestStateV1::Retesting;
        tracker.episode.state_history.extend([
            FailedRetestStateEvidenceV1 {
                state: FailedRetestStateV1::Reclaimed,
                first_observed_at_ms: 10_000,
                reference_price: 100.0,
                source_frontier_trade_id: 20,
                evidence_tier: FailedRetestEvidenceTierV1::TradeOnly,
                quality_reasons: Vec::new(),
            },
            FailedRetestStateEvidenceV1 {
                state: FailedRetestStateV1::Retesting,
                first_observed_at_ms: 15_000,
                reference_price: 99.90,
                source_frontier_trade_id: 30,
                evidence_tier: FailedRetestEvidenceTierV1::TradeOnly,
                quality_reasons: Vec::new(),
            },
        ]);
        let events = vec![
            TradeEvent {
                aggregate_id: 21,
                time_ms: 11_000,
                price: 100.0,
                quantity: 2_000.0,
                buyer_maker: true,
            },
            TradeEvent {
                aggregate_id: 30,
                time_ms: 15_000,
                price: 99.90,
                quantity: 2_000.0,
                buyer_maker: true,
            },
            TradeEvent {
                aggregate_id: 31,
                time_ms: 15_000,
                price: 99.89,
                quantity: 10.0,
                buyer_maker: true,
            },
        ];

        let facts = build_transition_facts_from_events(&tracker, &events, 15_000, None, true, true)
            .unwrap();

        assert_eq!(facts.second_attack.as_ref().unwrap().last_trade_id, 30);
        assert!(facts.outside_extreme_quote > 0.0);
        assert!(facts.extreme_penetration_bps > 0.0);
    }

    fn shock_observation(triggered: bool) -> crate::shock_candidate_oos::ShockObservation {
        use crate::shock_response::{FlowWindow, ShockState, StateSample, TradeShockFeatures};
        let flow = |horizon_ms| FlowWindow {
            horizon_ms,
            aggressive_buy_quote: 100_000.0,
            aggressive_sell_quote: 900_000.0,
            net_quote: -800_000.0,
            net_pressure_share: -0.8,
            arrivals: 4,
            mean_quote: 250_000.0,
            max_quote: 400_000.0,
            displacement_bps: -5.0,
            path_length_bps: 6.0,
            response_efficiency: Some(6.25),
        };
        crate::shock_candidate_oos::ShockObservation {
            schema_version: crate::shock_candidate_oos::PROTOCOL.into(),
            event_id: "shock-oos:BTCUSDT:0:120000".into(),
            window_start_ms: 0,
            phase_ms: 120_000,
            cutoff_ms: 120_000,
            observed_at_ms: 121_000,
            target_ms: 420_000,
            entry_price: 99.95,
            prefix_direction: 1.0,
            state: ShockState::ExhaustionAbsorption,
            triggered,
            state_input: StateSample {
                time_ms: 120_000,
                pressure: -0.8,
                pressure_acceleration: -0.2,
                aligned_response_change: -1.0,
                short_displacement_bps: -5.0,
                medium_pressure: -0.6,
            },
            frozen_features: TradeShockFeatures {
                cutoff_ms: 120_000,
                windows: [flow(5_000), flow(15_000), flow(30_000)],
            },
            multi_scale: Vec::new(),
            wall_v2_snapshot: None,
            dynamic_wall: None,
            dynamic_wall_unavailable_reason: None,
            actionable: false,
        }
    }

    #[test]
    fn triggered_shock_seeds_sell_pressure_episode() {
        let events = vec![
            crate::shock_response::TradeEvent {
                aggregate_id: 10,
                time_ms: 116_000,
                price: 100.0,
                quantity: 1_000.0,
                buyer_maker: true,
            },
            crate::shock_response::TradeEvent {
                aggregate_id: 11,
                time_ms: 120_000,
                price: 99.95,
                quantity: 1_000.0,
                buyer_maker: true,
            },
        ];
        let tracker = seed_tracker_from_shock(
            &shock_observation(true),
            &events,
            "a".repeat(64),
            "build-1".into(),
        )
        .unwrap();
        assert_eq!(
            tracker.episode().pressure_side,
            AggressivePressureSide::Sell
        );
        assert_eq!(tracker.episode().recovery_direction, RecoveryDirection::Up);
        assert_eq!(tracker.initial_attack().unwrap().first_trade_id, 10);
        assert_eq!(tracker.initial_attack().unwrap().last_trade_id, 11);
        assert!(!tracker.episode().actionable);
    }

    #[test]
    fn untriggered_shock_cannot_seed_episode() {
        assert!(
            seed_tracker_from_shock(
                &shock_observation(false),
                &[trade(10, 116_000, 100.0), trade(11, 120_000, 99.95),],
                "a".repeat(64),
                "build-1".into(),
            )
            .is_err()
        );
    }

    #[test]
    fn report_separates_pending_unavailable_and_direction_metrics() {
        let tracker = FailedRetestEpisodeTrackerV1::new(
            episode_identity(),
            AggressivePressureSide::Sell,
            initial_state_evidence(),
        )
        .unwrap();
        let checkpoint = first_checkpoint();
        let target_ms = checkpoint.observed_at_ms + 600_000;
        let settlement = settle_checkpoint(
            &checkpoint,
            checkpoint.recovery_direction,
            &[trade(100, target_ms - 1_000, 102.0)],
            target_ms + 1_000,
        )
        .unwrap();
        let mut unavailable_checkpoint = checkpoint.clone();
        unavailable_checkpoint.checkpoint_id = "unavailable-checkpoint".into();
        unavailable_checkpoint.episode_id = "episode-2".into();
        unavailable_checkpoint.recovery_direction = RecoveryDirection::Down;
        let mut pending_checkpoint = unavailable_checkpoint.clone();
        pending_checkpoint.checkpoint_id = "pending-checkpoint".into();
        pending_checkpoint.episode_id = "episode-3".into();
        let rejection = FailedRetestRejectionV1 {
            rejection_id: format!(
                "{}:SETTLEMENT_DEADLINE_MISSED",
                unavailable_checkpoint.checkpoint_id
            ),
            episode_id: Some(unavailable_checkpoint.episode_id.clone()),
            recorded_at_ms: 30_000,
            last_state: Some(unavailable_checkpoint.state),
            reason: "SETTLEMENT_DEADLINE_MISSED".into(),
            actionable: false,
        };
        let duplicate_legacy_rejection = FailedRetestRejectionV1 {
            rejection_id: format!(
                "{}:31000:SETTLEMENT_DEADLINE_MISSED",
                unavailable_checkpoint.checkpoint_id
            ),
            recorded_at_ms: 31_000,
            ..rejection.clone()
        };
        let report = build_failed_retest_report(
            &[tracker.episode().clone()],
            &[checkpoint, unavailable_checkpoint, pending_checkpoint],
            &[settlement],
            &[rejection, duplicate_legacy_rejection],
            2,
        );
        assert_eq!(report.episode_rows, 1);
        assert_eq!(report.settled_episodes, 1);
        assert_eq!(report.non_overlapping_ten_minute_episodes, 1);
        assert_eq!(report.non_overlapping_ten_minute_settled_episodes, 1);
        assert_eq!(report.active_episodes, 2);
        assert_eq!(report.checkpoints, 3);
        assert_eq!(report.settlements, 1);
        assert_eq!(report.pending_settlements, 1);
        assert_eq!(report.unavailable_settlements, 1);
        assert_eq!(report.checkpoints_by_state["ABSORPTION_CANDIDATE"], 3);
        assert_eq!(report.rejections_by_reason["SETTLEMENT_DEADLINE_MISSED"], 1);
        let direction =
            &report.settlements_by_state_and_recovery_direction["ABSORPTION_CANDIDATE:UP"];
        assert_eq!(direction.settlements, 1);
        assert_eq!(direction.correct, 1);
        assert_eq!(direction.hit_rate, Some(1.0));
        assert!(!report.calibrated);
        assert!(!report.actionable);
    }

    #[test]
    fn true_trade_path_interruptions_remain_unavailable_after_restart() {
        let checkpoint = first_checkpoint();
        for reason in [
            "AGGTRADE_TRANSPORT_DISCONTINUITY",
            "SOURCE_RUN_CHANGED",
            "TRADE_CONTINUITY_REJECTED",
        ] {
            let rejection = FailedRetestRejectionV1 {
                rejection_id: format!("{}:{reason}", checkpoint.checkpoint_id),
                episode_id: Some(checkpoint.episode_id.clone()),
                recorded_at_ms: checkpoint.observed_at_ms + 1,
                last_state: Some(checkpoint.state),
                reason: reason.into(),
                actionable: false,
            };
            assert_eq!(
                failed_retest_unavailable_checkpoint_ids(
                    std::slice::from_ref(&checkpoint),
                    &[rejection]
                ),
                BTreeSet::from([checkpoint.checkpoint_id.clone()]),
                "{reason} was forgotten during restart restoration"
            );
        }
    }
}
