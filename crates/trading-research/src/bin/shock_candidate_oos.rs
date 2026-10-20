use anyhow::{Context, Result, ensure};
use clap::Parser;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fs::{self, File, OpenOptions},
    io::{self, BufRead, BufReader, IsTerminal, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};
use trading_core::liquidity_service::AggTradeSnapshot;
use trading_infra::{
    liquidity_wall_v2_client::LiquidityWallV2Client,
    observability::{
        HealthState, ModuleDescriptor, ModuleKind, ObservabilityLayer, init_process_observability,
    },
    path_structure_sources::PathStructureLiquidityClient,
    process_lock::RecoverablePidLock,
    storage::atomic_json,
};
use trading_research::{
    failed_retest_oos::{
        FAILED_RETEST_EVENT_SEED_PROTOCOL_V1, FAILED_RETEST_OOS_PROTOCOL_V6,
        FailedRetestCheckpointV1, FailedRetestEpisodeRegistryV1, FailedRetestEpisodeV1,
        FailedRetestEvidenceTierV1, FailedRetestLedgerV1, FailedRetestOosIdentityV1,
        FailedRetestRejectionV1, FailedRetestReportV1, FailedRetestSettlementV1,
        FailedRetestStateV1, FailedRetestThresholdsV1, build_failed_retest_report,
        build_transition_facts_from_events, detect_event_shock,
        failed_retest_unavailable_checkpoint_ids, seed_tracker_from_event_shock, settle_checkpoint,
    },
    fixed_joint_oos::merge_trades,
    raw_joint_model::sha,
    shock_candidate_oos::{
        FailedRetestProgressSnapshot, PROTOCOL, ProgressSnapshot, ShockObservation,
        ShockSettlement, SupervisorProgressSnapshot, advance_market_spinner,
        build_dynamic_wall_frame, evaluate_phase, progress_line, settle_observation,
        should_emit_noninteractive_progress, should_emit_progress, terminal_progress_clear_for,
        terminal_progress_frame,
    },
    shock_oos_quality::{
        ShockOosQualityLedger, ShockOosTrainingSelectionV1, TrainingSelectionIdentityV1,
        build_failed_retest_training_selection, classify_failed_retest_checkpoint,
    },
    shock_oos_supervisor::{SupervisorPhase, SupervisorPolicy, SupervisorState},
    shock_response::{FrozenShockCandidate, TradeEvent},
};

const WINDOW_MS: i64 = 600_000;
const INPUT_HISTORY_MS: i64 = 60_000;
const DEADLINE_MS: i64 = 2_000;
const EVENT_SEED_WINDOW_MS: i64 = 5_000;

#[derive(Parser)]
#[command(about = "Frozen exhaustion/absorption Future OOS; research only, no trade")]
struct Args {
    #[arg(long)]
    artifact: PathBuf,
    #[arg(long)]
    output_dir: PathBuf,
    #[arg(long, requires = "failed_retest_output_dir")]
    failed_retest_thresholds: Option<PathBuf>,
    #[arg(long, requires = "failed_retest_thresholds")]
    failed_retest_output_dir: Option<PathBuf>,
    #[arg(long, requires = "failed_retest_output_dir")]
    failed_retest_history_report: Option<PathBuf>,
    #[arg(long, default_value = "http://127.0.0.1:8787/v1/liquidity/snapshot")]
    liquidity_url: String,
    #[arg(long, default_value = "http://127.0.0.1:8787/v2/liquidity/snapshot")]
    wall_url: String,
    #[arg(long, default_value_t = 250)]
    interval_ms: u64,
    #[arg(long)]
    supervisor_status_path: Option<PathBuf>,
    /// Display-only trade/continuous report or cumulative generation registry.
    #[arg(long)]
    continuous_collection_report: Option<PathBuf>,
    #[arg(long)]
    validate_only: bool,
}

struct FailedRetestRuntimeV1 {
    output_dir: PathBuf,
    thresholds: FailedRetestThresholdsV1,
    thresholds_sha256: String,
    source_candidate_sha256: String,
    build_sha: String,
    ledger: FailedRetestLedgerV1,
    quality_ledger: ShockOosQualityLedger,
    registry: FailedRetestEpisodeRegistryV1,
    episodes: Vec<FailedRetestEpisodeV1>,
    checkpoints: Vec<FailedRetestCheckpointV1>,
    settlements: Vec<FailedRetestSettlementV1>,
    rejections: Vec<FailedRetestRejectionV1>,
    settled_ids: BTreeSet<String>,
    attempted_settlements: BTreeSet<String>,
    last_seed_evaluated_trade_id: Option<u64>,
    last_seeded_cutoff_ms: Option<i64>,
    historical_settled_episodes: usize,
    historical_settled_checkpoints: usize,
    historical_independent_ten_minute_episodes: usize,
}

fn failed_retest_identity(
    thresholds_path: &Path,
    source_candidate_sha256: &str,
) -> Result<(FailedRetestThresholdsV1, FailedRetestOosIdentityV1)> {
    let thresholds: FailedRetestThresholdsV1 = atomic_json::read(thresholds_path)?;
    thresholds.validate()?;
    let thresholds_sha256 = sha(thresholds_path)?;
    let build_sha = format!(
        "{:x}",
        Sha256::digest(include_bytes!("../failed_retest_oos.rs"))
    );
    let identity = FailedRetestOosIdentityV1 {
        schema_version: FAILED_RETEST_OOS_PROTOCOL_V6.into(),
        seed_protocol: FAILED_RETEST_EVENT_SEED_PROTOCOL_V1.into(),
        episode_protocol: "failed_retest_episode.v1".into(),
        checkpoint_protocol: "failed_retest_checkpoint.v1".into(),
        settlement_protocol: "failed_retest_settlement.v1".into(),
        thresholds_sha256,
        source_candidate_sha256: source_candidate_sha256.into(),
        build_sha,
        actionable: false,
    };
    Ok((thresholds, identity))
}

fn validate_existing_failed_retest_identity(
    output_dir: &Path,
    expected: &FailedRetestOosIdentityV1,
) -> Result<()> {
    let identity_path = output_dir.join("identity.json");
    if !identity_path.exists() {
        return Ok(());
    }
    let persisted: FailedRetestOosIdentityV1 = atomic_json::read(&identity_path)?;
    ensure!(
        persisted == *expected,
        "FAILED_RETEST_OOS_IDENTITY_CHANGED_USE_NEW_DIRECTORY"
    );
    Ok(())
}

fn read_historical_progress(path: Option<&Path>) -> Result<(usize, usize, usize)> {
    let Some(path) = path else {
        return Ok((0, 0, 0));
    };
    let report: FailedRetestReportV1 = atomic_json::read(path)
        .with_context(|| format!("read V6 historical replay report {}", path.display()))?;
    ensure!(
        report.schema_version == "failed_retest_oos_report.v3",
        "FAILED_RETEST_HISTORY_REPORT_PROTOCOL_MISMATCH"
    );
    Ok((
        report.settled_episodes,
        report.settlements,
        report.non_overlapping_ten_minute_settled_episodes,
    ))
}

fn should_attempt_event_seed(
    last_evaluated_trade_id: Option<u64>,
    last_seeded_cutoff_ms: Option<i64>,
    has_active_episode: bool,
    frontier_trade_id: u64,
    frontier_time_ms: i64,
) -> bool {
    last_evaluated_trade_id != Some(frontier_trade_id)
        && !has_active_episode
        && last_seeded_cutoff_ms.is_none_or(|seeded_at| {
            frontier_time_ms.saturating_sub(seeded_at) >= EVENT_SEED_WINDOW_MS
        })
}

fn independent_settled_episode_count(settlements: &[FailedRetestSettlementV1]) -> usize {
    settlements
        .iter()
        .map(|row| row.episode_id.as_str())
        .collect::<BTreeSet<_>>()
        .len()
}

fn supervisor_interrupted_checkpoint_ids(
    checkpoint_ids: &BTreeSet<String>,
    rejections: &[FailedRetestRejectionV1],
) -> BTreeSet<String> {
    const SUFFIX: &str = ":SUPERVISOR_QUALITY_INTERRUPTED";
    rejections
        .iter()
        .filter(|rejection| rejection.reason == "SUPERVISOR_QUALITY_INTERRUPTED")
        .filter_map(|rejection| rejection.rejection_id.strip_suffix(SUFFIX))
        .filter(|checkpoint_id| checkpoint_ids.contains(*checkpoint_id))
        .map(str::to_owned)
        .collect()
}

fn restore_failed_retest_attempted_settlements(
    checkpoints: &[FailedRetestCheckpointV1],
    rejections: &[FailedRetestRejectionV1],
) -> BTreeSet<String> {
    let mut restored = failed_retest_unavailable_checkpoint_ids(checkpoints, rejections);
    let checkpoint_ids = checkpoints
        .iter()
        .map(|checkpoint| checkpoint.checkpoint_id.clone())
        .collect();
    restored.extend(supervisor_interrupted_checkpoint_ids(
        &checkpoint_ids,
        rejections,
    ));
    restored
}

impl FailedRetestRuntimeV1 {
    fn open(
        thresholds_path: &Path,
        output_dir: &Path,
        source_candidate_sha256: &str,
        history_report: Option<&Path>,
    ) -> Result<Self> {
        let (thresholds, identity) =
            failed_retest_identity(thresholds_path, source_candidate_sha256)?;
        let thresholds_sha256 = identity.thresholds_sha256.clone();
        let build_sha = identity.build_sha.clone();
        let ledger = FailedRetestLedgerV1::open(output_dir, &identity)?;
        let episodes: Vec<FailedRetestEpisodeV1> = read_jsonl(&output_dir.join("episodes.jsonl"))?;
        let checkpoints: Vec<FailedRetestCheckpointV1> =
            read_jsonl(&output_dir.join("checkpoints.jsonl"))?;
        let mut quality_ledger = ShockOosQualityLedger::open(output_dir)?;
        for checkpoint in &checkpoints {
            quality_ledger.append_if_absent(&classify_failed_retest_checkpoint(
                checkpoint,
                &build_sha,
                checkpoint.observed_at_ms,
            ))?;
        }
        let settlements: Vec<FailedRetestSettlementV1> =
            read_jsonl(&output_dir.join("settlements.jsonl"))?;
        let rejections: Vec<FailedRetestRejectionV1> =
            read_jsonl(&output_dir.join("rejections.jsonl"))?;
        let settled_ids = settlements
            .iter()
            .map(|row| row.checkpoint_id.clone())
            .collect();
        let last_seeded_cutoff_ms = episodes
            .iter()
            .map(|row| row.identity.source_cutoff_ms)
            .max();
        let last_seed_evaluated_trade_id = episodes
            .iter()
            .map(|row| row.identity.source_last_trade_id)
            .max();
        let attempted_settlements =
            restore_failed_retest_attempted_settlements(&checkpoints, &rejections);
        let (
            historical_settled_episodes,
            historical_settled_checkpoints,
            historical_independent_ten_minute_episodes,
        ) = read_historical_progress(history_report)?;
        Ok(Self {
            output_dir: output_dir.into(),
            thresholds,
            thresholds_sha256,
            source_candidate_sha256: source_candidate_sha256.into(),
            build_sha,
            ledger,
            quality_ledger,
            registry: FailedRetestEpisodeRegistryV1::default(),
            episodes,
            checkpoints,
            settlements,
            rejections,
            settled_ids,
            attempted_settlements,
            last_seed_evaluated_trade_id,
            last_seeded_cutoff_ms,
            historical_settled_episodes,
            historical_settled_checkpoints,
            historical_independent_ten_minute_episodes,
        })
    }

    fn terminate_active(&mut self, recorded_at_ms: i64, reason: &str) -> Result<()> {
        for terminated in self.registry.terminate_all(recorded_at_ms, reason) {
            let rejection = FailedRetestRejectionV1 {
                rejection_id: terminated.rejection_id,
                episode_id: Some(terminated.episode_id),
                recorded_at_ms: terminated.terminated_at_ms,
                last_state: Some(terminated.last_state),
                reason: terminated.reason,
                actionable: false,
            };
            self.ledger.append_rejection(&rejection)?;
            self.rejections.push(rejection);
        }
        Ok(())
    }

    fn try_seed_event(
        &mut self,
        events: &[TradeEvent],
        wall_snapshots: &mut VecDeque<trading_core::liquidity_wall_v2::LiquidityApiSnapshotV2>,
        history_start_ms: i64,
    ) -> Result<()> {
        let Some(frontier) = events.last() else {
            return Ok(());
        };
        let should_attempt = should_attempt_event_seed(
            self.last_seed_evaluated_trade_id,
            self.last_seeded_cutoff_ms,
            !self.registry.is_empty(),
            frontier.aggregate_id,
            frontier.time_ms,
        );
        self.last_seed_evaluated_trade_id = Some(frontier.aggregate_id);
        if !should_attempt
            || frontier.time_ms.saturating_sub(history_start_ms) < EVENT_SEED_WINDOW_MS
        {
            return Ok(());
        }
        let Some(seed) = detect_event_shock(events, frontier.time_ms, &self.thresholds)? else {
            return Ok(());
        };
        let dynamic_wall = build_dynamic_wall_frame(
            wall_snapshots.make_contiguous(),
            events,
            seed.cutoff_ms,
            seed.reference_price,
        );
        let tracker = seed_tracker_from_event_shock(
            seed,
            dynamic_wall.as_ref(),
            self.thresholds_sha256.clone(),
            self.build_sha.clone(),
        )?;
        let episode_id = tracker.episode().identity.episode_id.clone();
        if self.ledger.contains_episode(&episode_id)
            || self.registry.active_ids().contains(&episode_id)
        {
            return Ok(());
        }
        let episode = tracker.episode().clone();
        self.ledger.append_episode(&episode)?;
        self.last_seeded_cutoff_ms = Some(episode.identity.source_cutoff_ms);
        tracing::info!(
            event_code = "analysis.evaluate.completed",
            source = "event-shock-v6",
            episode_id = episode.identity.episode_id,
            source_cutoff_ms = episode.identity.source_cutoff_ms,
            source_frontier_trade_id = episode.identity.source_last_trade_id,
            "event-driven failed-retest episode seeded"
        );
        self.episodes.push(episode);
        self.registry
            .insert(tracker)
            .map_err(|error| anyhow::anyhow!("failed-retest registry rejected seed: {error:?}"))
    }

    fn advance(
        &mut self,
        events: &[TradeEvent],
        wall_snapshots: &mut VecDeque<trading_core::liquidity_wall_v2::LiquidityApiSnapshotV2>,
        cutoff_ms: i64,
    ) -> Result<()> {
        let Some(reference_price) = events
            .iter()
            .rev()
            .find(|event| event.time_ms <= cutoff_ms)
            .map(|event| event.price)
        else {
            return Ok(());
        };
        let dynamic_wall = build_dynamic_wall_frame(
            wall_snapshots.make_contiguous(),
            events,
            cutoff_ms,
            reference_price,
        );
        for episode_id in self.registry.active_ids() {
            let expired = self.registry.get_mut(&episode_id).is_some_and(|tracker| {
                cutoff_ms.saturating_sub(tracker.episode().identity.source_cutoff_ms)
                    > self.thresholds.maximum_episode_ms
            });
            if expired {
                if let Some(tracker) = self.registry.remove(&episode_id) {
                    let rejection = FailedRetestRejectionV1 {
                        rejection_id: format!("{episode_id}:{cutoff_ms}:EPISODE_EXPIRED"),
                        episode_id: Some(episode_id.clone()),
                        recorded_at_ms: cutoff_ms,
                        last_state: Some(tracker.episode().state),
                        reason: "EPISODE_EXPIRED".into(),
                        actionable: false,
                    };
                    self.ledger.append_rejection(&rejection)?;
                    self.rejections.push(rejection);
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
                    dynamic_wall.as_ref(),
                    true,
                    true,
                ) {
                    Ok(facts) => facts,
                    Err(_) => continue,
                };
                let tier = if facts.wall.is_some() {
                    FailedRetestEvidenceTierV1::DynamicWall
                } else {
                    FailedRetestEvidenceTierV1::TradeOnly
                };
                match tracker.observe(tier, &facts, &self.thresholds, dynamic_wall.clone()) {
                    Ok(checkpoint) => Some((checkpoint, tracker.episode().state)),
                    Err(error) => {
                        tracing::debug!(
                            event_code = "analysis.evaluate.rejected",
                            episode_id,
                            reason = ?error,
                            "failed-retest transition not advanced"
                        );
                        None
                    }
                }
            };
            let Some((checkpoint, state)) = outcome else {
                continue;
            };
            if let Some(checkpoint) = checkpoint {
                self.ledger.append_checkpoint(&checkpoint)?;
                self.quality_ledger
                    .append_if_absent(&classify_failed_retest_checkpoint(
                        &checkpoint,
                        &self.build_sha,
                        checkpoint.observed_at_ms,
                    ))?;
                self.checkpoints.push(checkpoint);
            }
            if state.is_terminal() {
                self.registry.remove(&episode_id);
                if state == FailedRetestStateV1::Breakthrough {
                    let rejection = FailedRetestRejectionV1 {
                        rejection_id: format!("{episode_id}:{cutoff_ms}:BREAKTHROUGH"),
                        episode_id: Some(episode_id.clone()),
                        recorded_at_ms: cutoff_ms,
                        last_state: Some(state),
                        reason: "BREAKTHROUGH".into(),
                        actionable: false,
                    };
                    self.ledger.append_rejection(&rejection)?;
                    self.rejections.push(rejection);
                }
            }
        }
        Ok(())
    }

    fn settle_due(&mut self, events: &[TradeEvent], now_ms: i64) -> Result<()> {
        for checkpoint in self.checkpoints.clone() {
            if self.settled_ids.contains(&checkpoint.checkpoint_id)
                || self
                    .attempted_settlements
                    .contains(&checkpoint.checkpoint_id)
            {
                continue;
            }
            let target_ms = checkpoint.observed_at_ms + WINDOW_MS;
            if now_ms < target_ms {
                continue;
            }
            if now_ms <= target_ms + DEADLINE_MS {
                if let Ok(settlement) =
                    settle_checkpoint(&checkpoint, checkpoint.recovery_direction, events, now_ms)
                {
                    self.ledger.append_settlement(&settlement)?;
                    self.settled_ids.insert(checkpoint.checkpoint_id.clone());
                    self.settlements.push(settlement);
                }
            } else if self
                .attempted_settlements
                .insert(checkpoint.checkpoint_id.clone())
            {
                let rejection = FailedRetestRejectionV1 {
                    rejection_id: format!(
                        "{}:SETTLEMENT_DEADLINE_MISSED",
                        checkpoint.checkpoint_id
                    ),
                    episode_id: Some(checkpoint.episode_id.clone()),
                    recorded_at_ms: now_ms,
                    last_state: Some(checkpoint.state),
                    reason: "SETTLEMENT_DEADLINE_MISSED".into(),
                    actionable: false,
                };
                self.ledger.append_rejection(&rejection)?;
                self.rejections.push(rejection);
            }
        }
        Ok(())
    }

    fn invalidate_pending_settlements(&mut self, now_ms: i64, reason: &str) -> Result<()> {
        self.terminate_active(now_ms, reason)?;
        for checkpoint in self.checkpoints.clone() {
            if self.settled_ids.contains(&checkpoint.checkpoint_id)
                || !self
                    .attempted_settlements
                    .insert(checkpoint.checkpoint_id.clone())
            {
                continue;
            }
            let rejection = FailedRetestRejectionV1 {
                rejection_id: format!("{}:{reason}", checkpoint.checkpoint_id),
                episode_id: Some(checkpoint.episode_id.clone()),
                recorded_at_ms: now_ms,
                last_state: Some(checkpoint.state),
                reason: reason.into(),
                actionable: false,
            };
            self.ledger.append_rejection(&rejection)?;
            self.rejections.push(rejection);
        }
        Ok(())
    }

    fn training_selection(&self, generated_at_ms: i64) -> Result<ShockOosTrainingSelectionV1> {
        build_failed_retest_training_selection(
            TrainingSelectionIdentityV1 {
                thresholds_sha256: self.thresholds_sha256.clone(),
                source_candidate_sha256: self.source_candidate_sha256.clone(),
                build_sha: self.build_sha.clone(),
            },
            generated_at_ms,
            &self.episodes,
            &self.checkpoints,
            &self.settlements,
            &self.rejections,
            &self.quality_ledger.decisions(),
        )
    }

    fn progress(&self) -> Result<FailedRetestProgressSnapshot> {
        let selection = self.training_selection(0)?;
        Ok(FailedRetestProgressSnapshot {
            historical_settled_episodes: self.historical_settled_episodes,
            historical_settled_checkpoints: self.historical_settled_checkpoints,
            historical_independent_ten_minute_episodes: self
                .historical_independent_ten_minute_episodes,
            seeded_episodes: self.episodes.len(),
            settled_episodes: independent_settled_episode_count(&self.settlements),
            independent_ten_minute_episodes: selection.counts.independent_ten_minute_joint_episodes,
            active_episodes: self.registry.len(),
            failed_retests: self
                .checkpoints
                .iter()
                .filter(|row| row.state == FailedRetestStateV1::FailedRetest)
                .count(),
            breakthroughs: self
                .rejections
                .iter()
                .filter(|row| row.reason == "BREAKTHROUGH")
                .count(),
            pending_settlements: selection.counts.pending,
            unavailable_settlements: selection.counts.unavailable,
            qualified_joint: selection.counts.settled_joint,
            qualified_joint_episodes: selection.counts.joint_episodes,
            trade_baseline_only: selection.counts.settled_trade_only,
            quarantined: selection.counts.unavailable + selection.counts.quarantined,
        })
    }

    fn write_report(&self) -> Result<()> {
        let report = build_failed_retest_report(
            &self.episodes,
            &self.checkpoints,
            &self.settlements,
            &self.rejections,
            self.registry.len(),
        );
        atomic_json::write_pretty(&self.output_dir.join("report.json"), &report)?;
        let selection = self.training_selection(chrono::Utc::now().timestamp_millis())?;
        persist_training_selection(&self.output_dir, &selection)
    }
}

fn persist_training_selection(
    output_dir: &Path,
    selection: &ShockOosTrainingSelectionV1,
) -> Result<()> {
    atomic_json::write_pretty(&output_dir.join("training_selection_v1.json"), selection)
}

fn read_jsonl<T: DeserializeOwned>(path: &Path) -> Result<Vec<T>> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    BufReader::new(File::open(path)?)
        .lines()
        .map(|line| Ok(serde_json::from_str(&line?)?))
        .collect()
}

fn append_jsonl<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    serde_json::to_writer(&mut file, value)?;
    file.write_all(b"\n")?;
    file.sync_all()?;
    Ok(())
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
struct ShockRejectionV1 {
    event_id: String,
    recorded_at_ms: i64,
    reason: String,
    actionable: bool,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct RejectionSummary {
    raw_rows: usize,
    unique_by_reason: BTreeMap<String, usize>,
    unavailable_settlement_ids: BTreeSet<String>,
}

fn summarize_rejections(rows: &[ShockRejectionV1]) -> RejectionSummary {
    let mut summary = RejectionSummary {
        raw_rows: rows.len(),
        ..RejectionSummary::default()
    };
    let mut unique = BTreeSet::new();
    for row in rows {
        if !unique.insert((row.event_id.clone(), row.reason.clone())) {
            continue;
        }
        *summary
            .unique_by_reason
            .entry(row.reason.clone())
            .or_default() += 1;
        if is_terminal_settlement_rejection(&row.reason) {
            summary
                .unavailable_settlement_ids
                .insert(row.event_id.clone());
        }
    }
    summary
}

fn is_terminal_settlement_rejection(reason: &str) -> bool {
    matches!(
        reason,
        "SETTLEMENT_DEADLINE_MISSED"
            | "SUPERVISOR_QUALITY_INTERRUPTED"
            | "AGGTRADE_TRANSPORT_DISCONTINUITY"
            | "SOURCE_RUN_CHANGED"
            | "TRADE_CONTINUITY_REJECTED"
    )
}

fn reserve_pending_baseline_settlements<'a>(
    event_ids: impl IntoIterator<Item = &'a str>,
    settled_ids: &BTreeSet<String>,
    attempted: &mut BTreeSet<String>,
) -> Vec<String> {
    event_ids
        .into_iter()
        .filter(|event_id| !settled_ids.contains(*event_id))
        .filter(|event_id| attempted.insert(format!("settlement:{event_id}")))
        .map(str::to_owned)
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn invalidate_pending_baseline_settlements(
    observations: &[ShockObservation],
    settled_ids: &BTreeSet<String>,
    attempted: &mut BTreeSet<String>,
    rejection_path: &Path,
    rejection_rows: &mut Vec<ShockRejectionV1>,
    recorded_at_ms: i64,
    reason: &str,
) -> Result<()> {
    ensure!(
        is_terminal_settlement_rejection(reason),
        "NON_TERMINAL_BASELINE_INVALIDATION_REASON"
    );
    for event_id in reserve_pending_baseline_settlements(
        observations
            .iter()
            .map(|observation| observation.event_id.as_str()),
        settled_ids,
        attempted,
    ) {
        let rejection = ShockRejectionV1 {
            event_id,
            recorded_at_ms,
            reason: reason.into(),
            actionable: false,
        };
        append_jsonl(rejection_path, &rejection)?;
        rejection_rows.push(rejection);
    }
    Ok(())
}

fn restore_attempted_rejections(rows: &[ShockRejectionV1]) -> BTreeSet<String> {
    rows.iter()
        .map(|row| {
            if is_terminal_settlement_rejection(&row.reason) {
                format!("settlement:{}", row.event_id)
            } else {
                row.event_id.clone()
            }
        })
        .collect()
}

fn settlement_status(
    observed_ids: &BTreeSet<String>,
    settled_ids: &BTreeSet<String>,
    rejection_summary: &RejectionSummary,
) -> (usize, usize) {
    observed_ids
        .iter()
        .filter(|event_id| !settled_ids.contains(*event_id))
        .fold((0, 0), |(pending, unavailable), event_id| {
            if rejection_summary
                .unavailable_settlement_ids
                .contains(event_id)
            {
                (pending, unavailable + 1)
            } else {
                (pending + 1, unavailable)
            }
        })
}

#[allow(clippy::too_many_arguments)]
fn build_progress_snapshot(
    status: &str,
    observations: &[ShockObservation],
    settled_ids: &BTreeSet<String>,
    rejection_rows: &[ShockRejectionV1],
    market_spinner_index: usize,
    market_stalled_ms: Option<i64>,
    supervisor: Option<SupervisorProgressSnapshot>,
    failed_retest_runtime: Option<&FailedRetestRuntimeV1>,
) -> Result<ProgressSnapshot> {
    let rejection_summary = summarize_rejections(rejection_rows);
    let observed_ids = observations
        .iter()
        .map(|observation| observation.event_id.clone())
        .collect::<BTreeSet<_>>();
    let (pending_settlements, unavailable_settlements) =
        settlement_status(&observed_ids, settled_ids, &rejection_summary);
    let wall_observation_ids = observations
        .iter()
        .filter(|observation| observation.dynamic_wall.is_some())
        .map(|observation| observation.event_id.clone())
        .collect::<BTreeSet<_>>();
    let wall_settlements = wall_observation_ids.intersection(settled_ids).count();
    let wall_quarantined = wall_observation_ids
        .intersection(&rejection_summary.unavailable_settlement_ids)
        .count();
    let wall_pending_settlements = wall_observation_ids
        .len()
        .saturating_sub(wall_settlements)
        .saturating_sub(wall_quarantined);
    Ok(ProgressSnapshot {
        collection: None,
        status: status.into(),
        observations: observations.len(),
        settlements: settled_ids.len(),
        pending_settlements,
        unavailable_settlements,
        wall_settlements,
        wall_pending_settlements,
        wall_quarantined,
        trade_only_observations: observations
            .len()
            .saturating_sub(wall_observation_ids.len()),
        triggers: observations.iter().filter(|row| row.triggered).count(),
        market_spinner_index,
        market_stalled_ms,
        supervisor,
        failed_retest: failed_retest_runtime
            .map(FailedRetestRuntimeV1::progress)
            .transpose()?,
    })
}

fn emit_progress_snapshot(
    progress: ProgressSnapshot,
    interactive: bool,
    progress_line_open: &mut bool,
    last_progress: &mut Option<ProgressSnapshot>,
) -> Result<bool> {
    let should_emit = if interactive {
        should_emit_progress(last_progress.as_ref(), &progress)
    } else {
        should_emit_noninteractive_progress(last_progress.as_ref(), &progress)
    };
    if !should_emit {
        return Ok(false);
    }
    if interactive {
        write!(
            io::stdout(),
            "{}",
            terminal_progress_frame(&progress, *progress_line_open)
        )?;
        io::stdout().flush()?;
        *progress_line_open = true;
    } else {
        writeln!(io::stdout(), "{}", progress_line(&progress))?;
    }
    *last_progress = Some(progress);
    Ok(true)
}

fn trade_events(trades: &BTreeMap<u64, AggTradeSnapshot>) -> Vec<TradeEvent> {
    trades
        .values()
        .map(|trade| TradeEvent {
            aggregate_id: trade.aggregate_trade_id.expect("validated trade ID"),
            time_ms: trade.ts.timestamp_millis(),
            price: trade.price,
            quantity: trade.quantity,
            buyer_maker: !trade.aggressive_buy,
        })
        .collect()
}

fn write_report(
    output: &Path,
    observations: &[ShockObservation],
    settlements: &[ShockSettlement],
    session_rejections: &BTreeMap<String, usize>,
    cumulative_rejection_rows: &[ShockRejectionV1],
    model_sha: &str,
) -> Result<()> {
    let settled = settlements.len();
    let reversals = settlements.iter().filter(|row| row.reversal).count();
    let triggered_ids = observations
        .iter()
        .filter(|row| row.triggered)
        .map(|row| &row.event_id)
        .collect::<BTreeSet<_>>();
    let triggered = settlements
        .iter()
        .filter(|row| triggered_ids.contains(&row.event_id))
        .collect::<Vec<_>>();
    let trigger_reversals = triggered.iter().filter(|row| row.reversal).count();
    let dynamic_wall_observation_ids = observations
        .iter()
        .filter(|row| row.dynamic_wall.is_some())
        .map(|row| &row.event_id)
        .collect::<BTreeSet<_>>();
    let dynamic_wall_settled = settlements
        .iter()
        .filter(|row| dynamic_wall_observation_ids.contains(&row.event_id))
        .count();
    let dynamic_wall_unavailable = observations
        .iter()
        .filter(|row| row.dynamic_wall.is_none())
        .count();
    let baseline_rate = (settled > 0).then_some(reversals as f64 / settled as f64);
    let trigger_rate =
        (!triggered.is_empty()).then_some(trigger_reversals as f64 / triggered.len() as f64);
    let lift = trigger_rate
        .zip(baseline_rate)
        .and_then(|(trigger, baseline)| (baseline > 0.0).then_some(trigger / baseline));
    let rejection_summary = summarize_rejections(cumulative_rejection_rows);
    let observed_ids = observations
        .iter()
        .map(|row| row.event_id.clone())
        .collect::<BTreeSet<_>>();
    let settled_ids = settlements
        .iter()
        .map(|row| row.event_id.clone())
        .collect::<BTreeSet<_>>();
    let (pending_settlements, unavailable_settlements) =
        settlement_status(&observed_ids, &settled_ids, &rejection_summary);
    atomic_json::write_pretty(
        &output.join("report.json"),
        &json!({
            "schema_version": PROTOCOL,
            "model_sha256": model_sha,
            "eligible_observations": observations.len(),
            "settled_observations": settled,
            "triggered_observations": observations.iter().filter(|row| row.triggered).count(),
            "settled_triggers": triggered.len(),
            "dynamic_wall_eligible_observations": dynamic_wall_observation_ids.len(),
            "dynamic_wall_settled_observations": dynamic_wall_settled,
            "dynamic_wall_unavailable_observations": dynamic_wall_unavailable,
            "baseline_reversal_rate": baseline_rate,
            "trigger_reversal_rate": trigger_rate,
            "trigger_lift": lift,
            "pending_settlements": pending_settlements,
            "unavailable_settlements": unavailable_settlements,
            "rejected": session_rejections,
            "session_rejections": session_rejections,
            "cumulative_rejections": rejection_summary.unique_by_reason,
            "cumulative_rejection_rows": rejection_summary.raw_rows,
            "calibrated": false,
            "actionable": false,
            "release_ready": false
        }),
    )?;
    Ok(())
}

fn supervisor_admission(
    path: Option<&Path>,
    session_id: &str,
    now_ms: i64,
) -> (bool, Option<SupervisorProgressSnapshot>) {
    let Some(path) = path else {
        return (true, None);
    };
    let state = match atomic_json::read::<SupervisorState>(path) {
        Ok(state) => state,
        Err(_) => {
            return (
                false,
                Some(SupervisorProgressSnapshot {
                    phase: "PAUSED".into(),
                    remaining_ms: None,
                    blockers: vec!["SUPERVISOR_STATUS_UNAVAILABLE".into()],
                }),
            );
        }
    };
    let fresh = state.session_id == session_id
        && now_ms.saturating_sub(state.last_observed_at_ms) <= 3_000
        && state.last_observed_at_ms <= now_ms.saturating_add(1_000);
    let mut blockers = state.blockers.clone();
    if state.session_id != session_id {
        blockers.push("SUPERVISOR_SESSION_MISMATCH".into());
    } else if !fresh {
        blockers.push("SUPERVISOR_STATUS_STALE".into());
    }
    blockers.sort();
    blockers.dedup();
    let admission = fresh
        && state.phase == SupervisorPhase::Collecting
        && state.oos_should_run
        && state.accept_new_events;
    (
        admission,
        Some(SupervisorProgressSnapshot {
            phase: state.phase.as_str().into(),
            remaining_ms: state.recovery_remaining_ms(now_ms, &SupervisorPolicy::default()),
            blockers,
        }),
    )
}

fn main() -> Result<()> {
    let args = Args::parse();
    ensure!(
        (1..=500).contains(&args.interval_ms),
        "interval-ms must be 1..500"
    );
    let candidate: FrozenShockCandidate = atomic_json::read(&args.artifact)?;
    candidate.validate()?;
    let model_sha = sha(&args.artifact)?;
    if args.validate_only {
        if let (Some(thresholds_path), Some(output_dir)) = (
            args.failed_retest_thresholds.as_deref(),
            args.failed_retest_output_dir.as_deref(),
        ) {
            let (_, identity) = failed_retest_identity(thresholds_path, &model_sha)?;
            validate_existing_failed_retest_identity(output_dir, &identity)?;
        }
        read_historical_progress(args.failed_retest_history_report.as_deref())?;
        let v6 = if args.failed_retest_thresholds.is_some() {
            " · EventShock/FailedRetest V6旁路"
        } else {
            ""
        };
        writeln!(
            io::stdout(),
            "[校验通过] 冻结反扫候选 · 5/15/30秒主判定 · 动态Wall旁路{v6} · RESEARCH ONLY · NO TRADE"
        )?;
        return Ok(());
    }
    let obs = init_process_observability("shock-candidate-oos")?;
    let module = obs.module(ModuleDescriptor::new(
        "shock-candidate-oos",
        ObservabilityLayer::Research,
        PROTOCOL,
        ModuleKind::ResearchTask,
    ));
    fs::create_dir_all(&args.output_dir)?;
    let _lock = RecoverablePidLock::acquire(
        &args.output_dir.join("runtime.lock"),
        "shock candidate Future OOS",
    )?;
    let identity = json!({"schema_version":PROTOCOL,"model_sha256":model_sha,"candidate_id":candidate.candidate_id,"frozen_horizons_ms":[5000,15000,30000],"sidecar_horizons_ms":[3000,5000,8000,13000,21000,30000,45000,60000],"wall_protocol":"liquidity_api_snapshot.v2","dynamic_wall_protocol":"dynamic_wall_frame.v1","wall_history_ms":60000,"wall_max_age_ms":2000,"dynamic_wall_affects_trigger":false,"actionable":false});
    let identity_path = args.output_dir.join("identity.json");
    if identity_path.exists() {
        ensure!(
            atomic_json::read::<serde_json::Value>(&identity_path)? == identity,
            "OOS_IDENTITY_CHANGED_USE_NEW_DIRECTORY"
        );
    } else {
        atomic_json::write_pretty_durable_new(&identity_path, &identity)?;
        fs::copy(
            &args.artifact,
            args.output_dir.join("frozen_candidate.json"),
        )?;
    }
    ensure!(
        sha(&args.output_dir.join("frozen_candidate.json"))? == model_sha,
        "FROZEN_CANDIDATE_HASH_MISMATCH"
    );
    let mut failed_retest_runtime = match (
        args.failed_retest_thresholds.as_deref(),
        args.failed_retest_output_dir.as_deref(),
    ) {
        (Some(thresholds), Some(output)) => Some(FailedRetestRuntimeV1::open(
            thresholds,
            output,
            &model_sha,
            args.failed_retest_history_report.as_deref(),
        )?),
        (None, None) => None,
        _ => unreachable!("clap requires paired failed-retest arguments"),
    };
    if let Some(runtime) = failed_retest_runtime.as_ref() {
        runtime.write_report()?;
    }
    let observation_path = args.output_dir.join("observations.jsonl");
    let settlement_path = args.output_dir.join("settlements.jsonl");
    let rejection_path = args.output_dir.join("rejections.jsonl");
    let mut observations: Vec<ShockObservation> = read_jsonl(&observation_path)?;
    let mut settlements: Vec<ShockSettlement> = read_jsonl(&settlement_path)?;
    let mut rejection_rows: Vec<ShockRejectionV1> = read_jsonl(&rejection_path)?;
    let mut observed_ids = observations
        .iter()
        .map(|row| row.event_id.clone())
        .collect::<BTreeSet<_>>();
    let mut settled_ids = settlements
        .iter()
        .map(|row| row.event_id.clone())
        .collect::<BTreeSet<_>>();
    ensure!(
        observed_ids.len() == observations.len() && settled_ids.len() == settlements.len(),
        "DUPLICATE_OOS_LEDGER_ID"
    );
    let mut session_rejections = BTreeMap::<String, usize>::new();
    let mut attempted = restore_attempted_rejections(&rejection_rows);
    let mut trades = BTreeMap::<u64, AggTradeSnapshot>::new();
    let mut wall_snapshots = VecDeque::new();
    let mut last_market_trade_id = None;
    let mut market_spinner_index = 9;
    let started_ms = chrono::Utc::now().timestamp_millis();
    let mut observed_from_ms = started_ms;
    let mut connection_identity: Option<(i64, Option<String>)> = None;
    let supervisor_session_id = std::env::var("TRADING_SESSION_ID").unwrap_or_default();
    let mut admission_was_open = args.supervisor_status_path.is_none();
    let client =
        PathStructureLiquidityClient::new(args.liquidity_url, Duration::from_millis(1_500))?;
    let wall_client = LiquidityWallV2Client::new(args.wall_url, Duration::from_millis(100))?;
    let stopped = Arc::new(AtomicBool::new(false));
    #[cfg(unix)]
    for signal in [signal_hook::consts::SIGINT, signal_hook::consts::SIGTERM] {
        signal_hook::flag::register(signal, Arc::clone(&stopped))?;
    }
    writeln!(
        io::stdout(),
        "[启动] 反扫状态 Future OOS · EventShock连续入口 · 主判定5/15/30秒 · 旁路3/5/8/13/21/30/45/60秒 · model={} · RESEARCH ONLY · NO TRADE",
        &model_sha[..12]
    )?;
    module.health(
        HealthState::Starting,
        "warming 60-second causal trade history",
    );
    let interactive = std::io::stdout().is_terminal();
    let mut progress_line_open = false;
    let mut last_progress: Option<ProgressSnapshot> = None;
    let mut source_unavailable_emitted = false;
    let mut wall_unavailable_emitted = false;
    while !stopped.load(Ordering::Relaxed) {
        let now = chrono::Utc::now().timestamp_millis();
        let (accept_new_events, current_supervisor) = supervisor_admission(
            args.supervisor_status_path.as_deref(),
            &supervisor_session_id,
            now,
        );
        let supervisor_progress = current_supervisor;
        if !accept_new_events && admission_was_open {
            if let Some(runtime) = failed_retest_runtime.as_mut() {
                // Stop state evolution across a degraded feature interval, but
                // retain already-recorded checkpoints for their trade-only
                // ten-minute settlement path.
                runtime.terminate_active(now, "SUPERVISOR_NEW_EVENT_ADMISSION_CLOSED")?;
            }
        }
        admission_was_open = accept_new_events;
        let facts = match client.fetch_fresh(now, DEADLINE_MS) {
            Ok(facts) => facts,
            Err(error) => {
                if let Some(runtime) = failed_retest_runtime.as_mut() {
                    runtime.terminate_active(now, "SOURCE_UNAVAILABLE")?;
                }
                if !source_unavailable_emitted {
                    if interactive {
                        if progress_line_open {
                            if let Some(progress) = last_progress.as_ref() {
                                write!(io::stdout(), "{}", terminal_progress_clear_for(progress))?;
                            }
                        }
                        writeln!(
                            io::stdout(),
                            "\r\x1b[2K[受限] SOURCE_UNAVAILABLE｜等待下一完整观察点"
                        )?;
                        io::stdout().flush()?;
                        progress_line_open = false;
                    } else {
                        writeln!(
                            io::stdout(),
                            "[受限] SOURCE_UNAVAILABLE｜等待下一完整观察点"
                        )?;
                    }
                    source_unavailable_emitted = true;
                }
                tracing::warn!(event_code="analysis.evaluate.rejected", error_chain=%format!("{error:#}"), "shock OOS source unavailable");
                // Display independent collectors even while this chain is gated.
                // This never admits an observation or invents a settlement.
                if let Some(path) = args.continuous_collection_report.as_deref() {
                    let age = trades
                        .values()
                        .map(|t| now.saturating_sub(t.ts.timestamp_millis()).max(0))
                        .min();
                    let mut progress = build_progress_snapshot(
                        "SOURCE_UNAVAILABLE",
                        &observations,
                        &settled_ids,
                        &rejection_rows,
                        market_spinner_index,
                        Some(age.unwrap_or(0)),
                        supervisor_progress,
                        failed_retest_runtime.as_ref(),
                    )?;
                    progress.collection =
                        Some(trading_research::collection_progress::CollectionProgress::read(path));
                    emit_progress_snapshot(
                        progress,
                        interactive,
                        &mut progress_line_open,
                        &mut last_progress,
                    )?;
                }
                thread::sleep(Duration::from_millis(args.interval_ms));
                continue;
            }
        };
        source_unavailable_emitted = false;
        match wall_client.fetch_snapshot() {
            Ok(snapshot) => {
                if wall_snapshots.back().is_none_or(
                    |previous: &trading_core::liquidity_wall_v2::LiquidityApiSnapshotV2| {
                        previous.generated_at < snapshot.generated_at
                    },
                ) {
                    wall_snapshots.push_back(snapshot);
                }
                while wall_snapshots
                    .front()
                    .is_some_and(|snapshot| snapshot.generated_at.timestamp_millis() < now - 60_000)
                {
                    wall_snapshots.pop_front();
                }
                if wall_unavailable_emitted {
                    tracing::info!(
                        event_code = "source.recovered",
                        source = "wall-v2",
                        "shock OOS wall source recovered"
                    );
                    wall_unavailable_emitted = false;
                }
            }
            Err(error) => {
                if !wall_unavailable_emitted {
                    tracing::warn!(event_code = "analysis.evaluate.rejected", source = "wall-v2", error_chain = %format!("{error:#}"), "shock OOS wall source unavailable");
                    wall_unavailable_emitted = true;
                }
            }
        }
        let transport = facts
            .agg_trade_transport
            .as_ref()
            .context("AGGTRADE_TRANSPORT_UNAVAILABLE")?;
        if !transport.connected || transport.outage_started_ms.is_some() {
            if let Some(runtime) = failed_retest_runtime.as_mut() {
                runtime.invalidate_pending_settlements(now, "AGGTRADE_TRANSPORT_DISCONTINUITY")?;
            }
            invalidate_pending_baseline_settlements(
                &observations,
                &settled_ids,
                &mut attempted,
                &rejection_path,
                &mut rejection_rows,
                now,
                "AGGTRADE_TRANSPORT_DISCONTINUITY",
            )?;
            connection_identity = None;
            trades.clear();
            last_market_trade_id = None;
            observed_from_ms = now;
            thread::sleep(Duration::from_millis(args.interval_ms));
            continue;
        }
        let connected_at = transport
            .connected_at_ms
            .context("AGGTRADE_CONNECTED_AT_MISSING")?;
        let identity_now = (connected_at, facts.source_run_id.clone());
        if connection_identity
            .as_ref()
            .is_some_and(|old| old != &identity_now)
        {
            if let Some(runtime) = failed_retest_runtime.as_mut() {
                runtime.invalidate_pending_settlements(now, "SOURCE_RUN_CHANGED")?;
            }
            invalidate_pending_baseline_settlements(
                &observations,
                &settled_ids,
                &mut attempted,
                &rejection_path,
                &mut rejection_rows,
                now,
                "SOURCE_RUN_CHANGED",
            )?;
            trades.clear();
            last_market_trade_id = None;
            observed_from_ms = now;
        }
        connection_identity = Some(identity_now);
        if let Err(error) = merge_trades(&mut trades, &facts.recent_agg_trades, now) {
            if let Some(runtime) = failed_retest_runtime.as_mut() {
                runtime.invalidate_pending_settlements(now, "TRADE_CONTINUITY_REJECTED")?;
            }
            invalidate_pending_baseline_settlements(
                &observations,
                &settled_ids,
                &mut attempted,
                &rejection_path,
                &mut rejection_rows,
                now,
                "TRADE_CONTINUITY_REJECTED",
            )?;
            trades.clear();
            last_market_trade_id = None;
            observed_from_ms = now;
            tracing::warn!(event_code="analysis.evaluate.rejected", error_chain=%format!("{error:#}"), "shock OOS trade continuity rejected");
            thread::sleep(Duration::from_millis(args.interval_ms));
            continue;
        }
        trades.retain(|_, trade| trade.ts.timestamp_millis() >= now - WINDOW_MS);
        (last_market_trade_id, market_spinner_index) = advance_market_spinner(
            last_market_trade_id,
            trades.keys().next_back().copied(),
            market_spinner_index,
        );
        let market_stalled_ms = trades
            .values()
            .next_back()
            .map(|trade| now.saturating_sub(trade.ts.timestamp_millis()))
            .filter(|age_ms| *age_ms > 2_000)
            .map(|age_ms| age_ms / 100 * 100);
        let events = trade_events(&trades);
        if accept_new_events && let Some(runtime) = failed_retest_runtime.as_mut() {
            runtime.try_seed_event(
                &events,
                &mut wall_snapshots,
                observed_from_ms.max(connected_at),
            )?;
        }
        let window = now.div_euclid(WINDOW_MS) * WINDOW_MS;
        if accept_new_events {
            for phase in [120_000, 180_000] {
                let cutoff = window + phase;
                let event_id = format!("shock-oos:BTCUSDT:{window}:{phase}");
                if observed_ids.contains(&event_id)
                    || attempted.contains(&event_id)
                    || now < cutoff + 1_000
                {
                    continue;
                }
                attempted.insert(event_id.clone());
                let result = (|| {
                    ensure!(now <= cutoff + DEADLINE_MS, "PHASE_DEADLINE_MISSED");
                    ensure!(
                        started_ms <= cutoff - INPUT_HISTORY_MS
                            && observed_from_ms <= cutoff - INPUT_HISTORY_MS
                            && connected_at <= cutoff - INPUT_HISTORY_MS,
                        "INPUT_HISTORY_WARMING_UP"
                    );
                    let mut observation = evaluate_phase(&candidate, &events, window, phase, now)?;
                    observation.dynamic_wall = build_dynamic_wall_frame(
                        wall_snapshots.make_contiguous(),
                        &events,
                        cutoff,
                        observation.entry_price,
                    );
                    observation.dynamic_wall_unavailable_reason = observation
                        .dynamic_wall
                        .is_none()
                        .then(|| "NO_CAUSAL_TRAINING_GRADE_WALL_HISTORY".into());
                    Ok(observation)
                })();
                match result {
                    Ok(row) => {
                        append_jsonl(&observation_path, &row)?;
                        observed_ids.insert(row.event_id.clone());
                        observations.push(row);
                    }
                    Err(error) => {
                        let reason = error.to_string();
                        *session_rejections.entry(reason.clone()).or_default() += 1;
                        let rejection = ShockRejectionV1 {
                            event_id,
                            recorded_at_ms: now,
                            reason,
                            actionable: false,
                        };
                        append_jsonl(&rejection_path, &rejection)?;
                        rejection_rows.push(rejection);
                    }
                }
            }
        }
        if let Some(runtime) = failed_retest_runtime.as_mut() {
            if accept_new_events {
                runtime.advance(&events, &mut wall_snapshots, now)?;
            }
            runtime.settle_due(&events, now)?;
            runtime.write_report()?;
        }
        for observation in observations.clone() {
            if settled_ids.contains(&observation.event_id)
                || attempted.contains(&format!("settlement:{}", observation.event_id))
                || now < observation.target_ms + 1_000
            {
                continue;
            }
            if now <= observation.target_ms + DEADLINE_MS {
                if let Ok(row) = settle_observation(&observation, &events, now) {
                    append_jsonl(&settlement_path, &row)?;
                    settled_ids.insert(row.event_id.clone());
                    settlements.push(row);
                }
            } else if attempted.insert(format!("settlement:{}", observation.event_id)) {
                *session_rejections
                    .entry("SETTLEMENT_DEADLINE_MISSED".into())
                    .or_default() += 1;
                let rejection = ShockRejectionV1 {
                    event_id: observation.event_id.clone(),
                    recorded_at_ms: now,
                    reason: "SETTLEMENT_DEADLINE_MISSED".into(),
                    actionable: false,
                };
                append_jsonl(&rejection_path, &rejection)?;
                rejection_rows.push(rejection);
            }
        }
        write_report(
            &args.output_dir,
            &observations,
            &settlements,
            &session_rejections,
            &rejection_rows,
            &model_sha,
        )?;
        let status = if !accept_new_events {
            "WAITING_FOR_FULL_GRADE"
        } else if now - observed_from_ms < INPUT_HISTORY_MS {
            "WARMING_UP"
        } else {
            "COLLECTING"
        };
        let mut progress = build_progress_snapshot(
            status,
            &observations,
            &settled_ids,
            &rejection_rows,
            market_spinner_index,
            market_stalled_ms,
            supervisor_progress,
            failed_retest_runtime.as_ref(),
        )?;
        progress.collection = args
            .continuous_collection_report
            .as_deref()
            .map(|path| trading_research::collection_progress::CollectionProgress::read(path));
        let status_changed = last_progress
            .as_ref()
            .is_none_or(|previous| previous.status != progress.status);
        if emit_progress_snapshot(
            progress,
            interactive,
            &mut progress_line_open,
            &mut last_progress,
        )? && status_changed
        {
            module.health(
                if status == "COLLECTING" {
                    HealthState::Healthy
                } else {
                    HealthState::Starting
                },
                status,
            );
        }
        if interactive {
            std::io::stdout().flush()?;
        }
        thread::sleep(Duration::from_millis(args.interval_ms));
    }
    if progress_line_open {
        writeln!(io::stdout())?;
    }
    if let Some(runtime) = failed_retest_runtime.as_mut() {
        runtime.terminate_active(chrono::Utc::now().timestamp_millis(), "OPERATOR_STOP")?;
    }
    module.health(HealthState::Stopped, "operator stop");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn supervisor_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "shock-oos-supervisor-{name}-{}-{}.json",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ))
    }

    #[test]
    fn supervisor_status_is_fail_closed_on_stale_or_wrong_session() {
        let path = supervisor_path("admission");
        let mut state = SupervisorState::new("session-a", 10_000);
        state.phase = SupervisorPhase::Collecting;
        state.oos_should_run = true;
        state.accept_new_events = true;
        state.blockers.clear();
        atomic_json::write_compact(&path, &state).unwrap();

        let (accepted, _) = supervisor_admission(Some(&path), "session-a", 12_000);
        assert!(accepted);
        state.phase = SupervisorPhase::DegradedGrace;
        state.accept_new_events = false;
        state.blockers = vec!["DEPTH_UNAVAILABLE".into()];
        atomic_json::write_compact(&path, &state).unwrap();
        let (degraded, _) = supervisor_admission(Some(&path), "session-a", 12_000);
        assert!(!degraded, "grace may drain but must not freeze new events");
        state.phase = SupervisorPhase::Collecting;
        state.accept_new_events = true;
        state.blockers.clear();
        atomic_json::write_compact(&path, &state).unwrap();
        let (stale, progress) = supervisor_admission(Some(&path), "session-a", 14_001);
        assert!(!stale);
        assert!(
            progress
                .unwrap()
                .blockers
                .contains(&"SUPERVISOR_STATUS_STALE".into())
        );
        let (wrong_session, progress) = supervisor_admission(Some(&path), "session-b", 12_000);
        assert!(!wrong_session);
        assert!(
            progress
                .unwrap()
                .blockers
                .contains(&"SUPERVISOR_SESSION_MISMATCH".into())
        );
        fs::remove_file(path).ok();
    }

    fn rejection(event_id: &str, reason: &str) -> ShockRejectionV1 {
        ShockRejectionV1 {
            event_id: event_id.into(),
            recorded_at_ms: 1_000,
            reason: reason.into(),
            actionable: false,
        }
    }

    #[test]
    fn cumulative_rejections_deduplicate_legacy_rows_and_restore_attempts() {
        let rows = vec![
            rejection("event-a", "SETTLEMENT_DEADLINE_MISSED"),
            rejection("event-a", "SETTLEMENT_DEADLINE_MISSED"),
            rejection("event-b", "PHASE_DEADLINE_MISSED"),
            rejection("event-c", "SUPERVISOR_QUALITY_INTERRUPTED"),
        ];
        let summary = summarize_rejections(&rows);
        assert_eq!(summary.raw_rows, 4);
        assert_eq!(summary.unique_by_reason["SETTLEMENT_DEADLINE_MISSED"], 1);
        assert_eq!(summary.unique_by_reason["PHASE_DEADLINE_MISSED"], 1);
        assert_eq!(summary.unavailable_settlement_ids.len(), 2);

        let attempted = restore_attempted_rejections(&rows);
        assert!(attempted.contains("settlement:event-a"));
        assert!(attempted.contains("event-b"));
        assert!(attempted.contains("settlement:event-c"));

        let observed = BTreeSet::from(["event-a".to_string(), "event-c".to_string()]);
        let settled = BTreeSet::new();
        assert_eq!(settlement_status(&observed, &settled, &summary), (0, 2));
    }

    #[test]
    fn only_true_trade_path_interruptions_quarantine_pending_baseline_settlements() {
        for reason in [
            "AGGTRADE_TRANSPORT_DISCONTINUITY",
            "SOURCE_RUN_CHANGED",
            "TRADE_CONTINUITY_REJECTED",
        ] {
            assert!(is_terminal_settlement_rejection(reason));
        }
        assert!(!is_terminal_settlement_rejection(
            "SUPERVISOR_NEW_EVENT_ADMISSION_CLOSED"
        ));

        let event_ids = ["event-a", "event-b", "event-c"];
        let settled = BTreeSet::from(["event-a".to_string()]);
        let mut attempted = BTreeSet::from(["settlement:event-b".to_string()]);
        let reserved = reserve_pending_baseline_settlements(
            event_ids.iter().copied(),
            &settled,
            &mut attempted,
        );

        assert_eq!(reserved, ["event-c"]);
        assert!(attempted.contains("settlement:event-c"));
    }

    fn settlement(checkpoint_id: &str, episode_id: &str) -> FailedRetestSettlementV1 {
        FailedRetestSettlementV1 {
            schema_version: "failed_retest_settlement.v1".into(),
            checkpoint_id: checkpoint_id.into(),
            episode_id: episode_id.into(),
            checkpoint_state: FailedRetestStateV1::FailedRetest,
            observed_at_ms: 1_000,
            target_ms: 601_000,
            recorded_at_ms: 601_001,
            recovery_direction: trading_research::failed_retest_oos::RecoveryDirection::Up,
            terminal_direction: trading_research::failed_retest_oos::SettlementDirectionV1::Up,
            terminal_trade_id: 42,
            terminal_price: 100.0,
            terminal_return_bps: 10.0,
            aligned_terminal_return_bps: 10.0,
            recovery_correct: true,
            mfe_bps: 12.0,
            mfe_at_ms: 500_000,
            mae_bps: -2.0,
            mae_at_ms: 200_000,
            actionable: false,
        }
    }

    #[test]
    fn failed_retest_progress_counts_independent_settled_episodes() {
        let rows = vec![
            settlement("episode-a:reclaimed", "episode-a"),
            settlement("episode-a:failed-retest", "episode-a"),
            settlement("episode-b:reclaimed", "episode-b"),
        ];

        assert_eq!(independent_settled_episode_count(&rows), 2);
    }

    #[test]
    fn training_selection_manifest_is_persisted_atomically() {
        let root = supervisor_path("training-selection");
        fs::create_dir_all(&root).unwrap();
        let manifest = trading_research::shock_oos_quality::ShockOosTrainingSelectionV1 {
            schema_version: trading_research::shock_oos_quality::TRAINING_SELECTION_PROTOCOL.into(),
            generated_at_ms: 1_000,
            identity: trading_research::shock_oos_quality::TrainingSelectionIdentityV1 {
                thresholds_sha256: "thresholds".into(),
                source_candidate_sha256: "candidate".into(),
                build_sha: "build".into(),
            },
            counts: Default::default(),
            records: vec![],
            joint_checkpoint_ids: vec![],
            joint_episode_ids: vec![],
            actionable: false,
        };

        persist_training_selection(&root, &manifest).unwrap();

        let stored: trading_research::shock_oos_quality::ShockOosTrainingSelectionV1 =
            atomic_json::read(&root.join("training_selection_v1.json")).unwrap();
        assert_eq!(stored, manifest);
        fs::remove_dir_all(root).ok();
    }

    #[test]
    fn validate_only_rejects_an_existing_failed_retest_identity_mismatch() {
        let root = supervisor_path("failed-retest-identity-validation");
        fs::create_dir_all(&root).unwrap();
        let expected = FailedRetestOosIdentityV1 {
            schema_version: FAILED_RETEST_OOS_PROTOCOL_V6.into(),
            seed_protocol: FAILED_RETEST_EVENT_SEED_PROTOCOL_V1.into(),
            episode_protocol: "failed_retest_episode.v1".into(),
            checkpoint_protocol: "failed_retest_checkpoint.v1".into(),
            settlement_protocol: "failed_retest_settlement.v1".into(),
            thresholds_sha256: "a".repeat(64),
            source_candidate_sha256: "b".repeat(64),
            build_sha: "new-build".into(),
            actionable: false,
        };
        let mut persisted = expected.clone();
        persisted.build_sha = "old-build".into();
        atomic_json::write_pretty(&root.join("identity.json"), &persisted).unwrap();

        let error = validate_existing_failed_retest_identity(&root, &expected).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("FAILED_RETEST_OOS_IDENTITY_CHANGED_USE_NEW_DIRECTORY")
        );
        fs::remove_dir_all(root).ok();
    }

    #[test]
    fn supervisor_interruption_restores_only_known_checkpoint_attempts() {
        let checkpoint_ids = BTreeSet::from(["checkpoint-a".to_string()]);
        let rejection = |rejection_id: &str, reason: &str| FailedRetestRejectionV1 {
            rejection_id: rejection_id.into(),
            episode_id: Some("episode-a".into()),
            recorded_at_ms: 1_000,
            last_state: Some(FailedRetestStateV1::AbsorptionCandidate),
            reason: reason.into(),
            actionable: false,
        };
        let rows = vec![
            rejection(
                "checkpoint-a:SUPERVISOR_QUALITY_INTERRUPTED",
                "SUPERVISOR_QUALITY_INTERRUPTED",
            ),
            rejection(
                "episode-a:1000:SUPERVISOR_QUALITY_INTERRUPTED",
                "SUPERVISOR_QUALITY_INTERRUPTED",
            ),
            rejection(
                "checkpoint-a:SETTLEMENT_DEADLINE_MISSED",
                "SETTLEMENT_DEADLINE_MISSED",
            ),
        ];

        assert_eq!(
            supervisor_interrupted_checkpoint_ids(&checkpoint_ids, &rows),
            checkpoint_ids
        );
    }

    #[test]
    fn v6_sidecar_arguments_are_explicit_and_paired() {
        let args = Args::try_parse_from([
            "shock_candidate_oos",
            "--artifact",
            "candidate.json",
            "--output-dir",
            "v3",
            "--failed-retest-thresholds",
            "thresholds.json",
            "--failed-retest-output-dir",
            "v4",
            "--failed-retest-history-report",
            "history/report.json",
        ])
        .unwrap();
        assert_eq!(
            args.failed_retest_thresholds,
            Some(PathBuf::from("thresholds.json"))
        );
        assert_eq!(args.failed_retest_output_dir, Some(PathBuf::from("v4")));
        assert_eq!(
            args.failed_retest_history_report,
            Some(PathBuf::from("history/report.json"))
        );
    }

    #[test]
    fn event_seed_admission_requires_new_frontier_idle_registry_and_cooldown() {
        assert!(should_attempt_event_seed(None, None, false, 100, 10_000));
        assert!(!should_attempt_event_seed(
            Some(100),
            None,
            false,
            100,
            10_000
        ));
        assert!(!should_attempt_event_seed(
            Some(99),
            None,
            true,
            100,
            10_000
        ));
        assert!(!should_attempt_event_seed(
            Some(99),
            Some(7_000),
            false,
            100,
            10_000
        ));
        assert!(should_attempt_event_seed(
            Some(99),
            Some(5_000),
            false,
            100,
            10_000
        ));
    }
}
