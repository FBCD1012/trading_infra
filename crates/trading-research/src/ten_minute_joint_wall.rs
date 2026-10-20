use std::path::{Path, PathBuf};

use anyhow::{ensure, Context};
use serde::{Deserialize, Serialize};
use trading_core::liquidity_wall_v2::{LiquidityApiSnapshotV2, WallInterpretationV2};
use trading_infra::storage::{
    atomic_json,
    managed_csv::{CsvHeaderPolicy, IdempotentCsvLedger},
};

use crate::{
    ten_minute_joint_shadow::{JointEvaluationV1, JointSettlementV1},
    ten_minute_m2::M2Phase,
};

pub const JOINT_WALL_ALIGNED_SCHEMA_V1: &str = "ten_minute_joint_wall_aligned.v1";
pub const WALL_PHASE_MAX_AGE_MS: i64 = 2_000;
pub const JOINT_WALL_SNAPSHOT_TAPE_FILE: &str = "joint_wall_snapshot_tape_v1.csv";
pub const JOINT_WALL_SNAPSHOT_TAPE_V2_FILE: &str = "joint_wall_snapshot_tape_v2.csv";
pub const JOINT_WALL_ALIGNED_STATE_FILE: &str = "joint_wall_aligned_state_v1.json";
pub const JOINT_WALL_ALIGNED_EVENTS_FILE: &str = "joint_wall_aligned_events_v1.csv";
const SNAPSHOT_TAPE_V2_HEADER: &str = "snapshot_id,generated_at_ms,run_id,config_hash,summary_json";
const ALIGNED_EVENTS_HEADER: &str = "record_id,window_start_ms,target_settlement_ms,event_json";
const SNAPSHOT_MEMORY_HORIZON_MS: i64 = 45_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WallPhaseCaptureStatusV1 {
    Captured,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WallPhaseCaptureV1 {
    pub phase: M2Phase,
    pub pricing_observation_time_ms: i64,
    pub wall_observation_time_ms: Option<i64>,
    pub wall_age_ms: Option<i64>,
    pub status: WallPhaseCaptureStatusV1,
    pub reason: Option<String>,
    pub snapshot: Option<LiquidityApiSnapshotV2>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JointWallAlignedEventV1 {
    pub schema_version: String,
    pub record_id: String,
    pub joint_record_id: String,
    pub window_start_ms: i64,
    pub target_settlement_ms: i64,
    pub m2: WallPhaseCaptureV1,
    pub m3: WallPhaseCaptureV1,
    pub settlement: Option<JointSettlementV1>,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JointWallAlignedStateV1 {
    pub schema_version: String,
    pub updated_at_ms: i64,
    #[serde(default, skip_serializing)]
    pub recent_snapshots: Vec<LiquidityApiSnapshotV2>,
    pub events: Vec<JointWallAlignedEventV1>,
    pub actionable: bool,
}

impl Default for JointWallAlignedStateV1 {
    fn default() -> Self {
        Self {
            schema_version: JOINT_WALL_ALIGNED_SCHEMA_V1.into(),
            updated_at_ms: 0,
            recent_snapshots: Vec::new(),
            events: Vec::new(),
            actionable: false,
        }
    }
}

#[derive(Debug)]
pub struct JointWallAlignedCollectorV1 {
    output_dir: PathBuf,
    state: JointWallAlignedStateV1,
    recent_snapshots: Vec<LiquidityApiSnapshotV2>,
    snapshot_ledger: IdempotentCsvLedger,
    event_ledger: IdempotentCsvLedger,
}

impl JointWallAlignedCollectorV1 {
    pub fn open(output_dir: impl AsRef<Path>) -> anyhow::Result<Self> {
        let output_dir = output_dir.as_ref().to_path_buf();
        std::fs::create_dir_all(&output_dir)?;
        let state_path = output_dir.join(JOINT_WALL_ALIGNED_STATE_FILE);
        let mut state = if state_path.exists() {
            atomic_json::read(&state_path)?
        } else {
            JointWallAlignedStateV1::default()
        };
        validate_state(&state)?;
        let recent_snapshots = std::mem::take(&mut state.recent_snapshots);
        let snapshot_ledger = IdempotentCsvLedger::open(
            output_dir.join(JOINT_WALL_SNAPSHOT_TAPE_V2_FILE),
            SNAPSHOT_TAPE_V2_HEADER,
            CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
            "snapshot_id",
        )?;
        let event_ledger = IdempotentCsvLedger::open(
            output_dir.join(JOINT_WALL_ALIGNED_EVENTS_FILE),
            ALIGNED_EVENTS_HEADER,
            CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
            "record_id",
        )?;
        Ok(Self {
            output_dir,
            state,
            recent_snapshots,
            snapshot_ledger,
            event_ledger,
        })
    }

    pub fn state(&self) -> &JointWallAlignedStateV1 {
        &self.state
    }

    pub fn can_align_evaluation(&self, evaluation: &JointEvaluationV1) -> bool {
        let Some(m2) = evaluation.input.m2.as_ref() else {
            return false;
        };
        let Some(m3) = evaluation.input.m3.as_ref() else {
            return false;
        };
        let Some(first_snapshot_ms) = self
            .recent_snapshots
            .first()
            .map(|value| value.generated_at.timestamp_millis())
        else {
            return false;
        };
        m2.observation_time_ms >= first_snapshot_ms && m3.observation_time_ms >= first_snapshot_ms
    }

    pub fn record_snapshot(&mut self, snapshot: LiquidityApiSnapshotV2) -> anyhow::Result<bool> {
        let observed_at_ms = snapshot.generated_at.timestamp_millis();
        let snapshot_id = format!("{}:{observed_at_ms}", snapshot.run_id);
        let summary = CompactWallSnapshotSummaryV2::from(&snapshot);
        let appended = self.snapshot_ledger.append_if_new(
            &snapshot_id,
            &[
                snapshot_id.clone(),
                observed_at_ms.to_string(),
                snapshot.run_id.clone(),
                snapshot.config_hash.clone(),
                serde_json::to_string(&summary)?,
            ],
        )?;
        if !appended {
            return Ok(false);
        }
        self.recent_snapshots.push(snapshot);
        self.recent_snapshots
            .sort_by_key(|value| value.generated_at.timestamp_millis());
        let cutoff = observed_at_ms.saturating_sub(SNAPSHOT_MEMORY_HORIZON_MS);
        self.recent_snapshots
            .retain(|value| value.generated_at.timestamp_millis() >= cutoff);
        Ok(true)
    }

    pub fn upsert_evaluation(
        &mut self,
        evaluation: &JointEvaluationV1,
        settlement: Option<&JointSettlementV1>,
    ) -> anyhow::Result<bool> {
        let record_id = format!(
            "joint-wall:joint:{}:{}",
            evaluation.input.window_start_ms, evaluation.input.target_settlement_ms
        );
        if let Some(existing) = self
            .state
            .events
            .iter_mut()
            .find(|event| event.record_id == record_id)
        {
            if existing.settlement.is_none() && settlement.is_some() {
                existing.settlement = settlement.cloned();
                self.state.updated_at_ms = settlement.unwrap().settlement_time_ms;
                let completed = existing.clone();
                self.persist_completed(&completed)?;
                self.persist_state()?;
                return Ok(true);
            }
            return Ok(false);
        }
        let mut aligned =
            align_joint_event_with_wall_snapshots(evaluation, &self.recent_snapshots)?;
        aligned.settlement = settlement.cloned();
        self.state.updated_at_ms = evaluation
            .input
            .m3
            .as_ref()
            .map(|value| value.observation_time_ms)
            .unwrap_or(self.state.updated_at_ms);
        self.state.events.push(aligned.clone());
        self.state.events.sort_by_key(|event| event.window_start_ms);
        if aligned.settlement.is_some() {
            self.persist_completed(&aligned)?;
        }
        self.persist_state()?;
        Ok(true)
    }

    fn persist_completed(&mut self, event: &JointWallAlignedEventV1) -> anyhow::Result<()> {
        self.event_ledger.append_if_new(
            &event.record_id,
            &[
                event.record_id.clone(),
                event.window_start_ms.to_string(),
                event.target_settlement_ms.to_string(),
                serde_json::to_string(event)?,
            ],
        )?;
        Ok(())
    }

    fn persist_state(&self) -> anyhow::Result<()> {
        validate_state(&self.state)?;
        atomic_json::write_pretty_durable(
            &self.output_dir.join(JOINT_WALL_ALIGNED_STATE_FILE),
            &self.state,
        )
    }
}

#[derive(Debug, Serialize)]
struct CompactWallSnapshotSummaryV2 {
    schema_version: &'static str,
    symbol: String,
    warmed_up: bool,
    depth_sequence_continuous: bool,
    trustworthy_bid_coverage_bps: f64,
    trustworthy_ask_coverage_bps: f64,
    depth_age_ms: Option<i64>,
    book_ticker_age_ms: Option<i64>,
    agg_trade_age_ms: Option<i64>,
    pending_attributions: usize,
    persistence_paused_low_disk: bool,
    bid_segment_count: usize,
    ask_segment_count: usize,
    vacuum_region_count: usize,
    wall_count: usize,
    confirmed_liquidity_count: usize,
    absorbing_liquidity_count: usize,
    possible_iceberg_count: usize,
    suspected_spoof_count: usize,
}

impl From<&LiquidityApiSnapshotV2> for CompactWallSnapshotSummaryV2 {
    fn from(snapshot: &LiquidityApiSnapshotV2) -> Self {
        let count = |interpretation| {
            snapshot
                .walls
                .iter()
                .filter(|wall| wall.interpretation == interpretation)
                .count()
        };
        Self {
            schema_version: "ten_minute_joint_wall_snapshot_summary.v2",
            symbol: snapshot.symbol.clone(),
            warmed_up: snapshot.warmed_up,
            depth_sequence_continuous: snapshot.depth_sequence_continuous,
            trustworthy_bid_coverage_bps: snapshot.trustworthy_bid_coverage_bps,
            trustworthy_ask_coverage_bps: snapshot.trustworthy_ask_coverage_bps,
            depth_age_ms: snapshot.depth_age_ms,
            book_ticker_age_ms: snapshot.book_ticker_age_ms,
            agg_trade_age_ms: snapshot.agg_trade_age_ms,
            pending_attributions: snapshot.pending_attributions,
            persistence_paused_low_disk: snapshot.persistence_paused_low_disk,
            bid_segment_count: snapshot.bid_segments.len(),
            ask_segment_count: snapshot.ask_segments.len(),
            vacuum_region_count: snapshot.vacuum_regions.len(),
            wall_count: snapshot.walls.len(),
            confirmed_liquidity_count: count(WallInterpretationV2::ConfirmedLiquidity),
            absorbing_liquidity_count: count(WallInterpretationV2::AbsorbingLiquidity),
            possible_iceberg_count: count(WallInterpretationV2::PossibleIceberg),
            suspected_spoof_count: count(WallInterpretationV2::SuspectedSpoof),
        }
    }
}

fn validate_state(state: &JointWallAlignedStateV1) -> anyhow::Result<()> {
    ensure!(
        state.schema_version == JOINT_WALL_ALIGNED_SCHEMA_V1 && !state.actionable,
        "invalid joint wall aligned state"
    );
    Ok(())
}

pub fn align_joint_event_with_wall_snapshots(
    evaluation: &JointEvaluationV1,
    snapshots: &[LiquidityApiSnapshotV2],
) -> anyhow::Result<JointWallAlignedEventV1> {
    let m2 = evaluation
        .input
        .m2
        .as_ref()
        .context("joint wall alignment requires M2 pricing observation")?;
    let m3 = evaluation
        .input
        .m3
        .as_ref()
        .context("joint wall alignment requires M3 pricing observation")?;
    ensure!(
        m2.phase == M2Phase::M2
            && m3.phase == M2Phase::M3
            && m2.target_settlement_ms == evaluation.input.target_settlement_ms
            && m3.target_settlement_ms == evaluation.input.target_settlement_ms,
        "joint wall phase identity mismatch"
    );
    let joint_record_id = format!(
        "joint:{}:{}",
        evaluation.input.window_start_ms, evaluation.input.target_settlement_ms
    );
    Ok(JointWallAlignedEventV1 {
        schema_version: JOINT_WALL_ALIGNED_SCHEMA_V1.into(),
        record_id: format!("joint-wall:{joint_record_id}"),
        joint_record_id,
        window_start_ms: evaluation.input.window_start_ms,
        target_settlement_ms: evaluation.input.target_settlement_ms,
        m2: capture_phase(M2Phase::M2, m2.observation_time_ms, snapshots),
        m3: capture_phase(M2Phase::M3, m3.observation_time_ms, snapshots),
        settlement: None,
        actionable: false,
    })
}

fn capture_phase(
    phase: M2Phase,
    pricing_observation_time_ms: i64,
    snapshots: &[LiquidityApiSnapshotV2],
) -> WallPhaseCaptureV1 {
    let selected = snapshots
        .iter()
        .filter(|snapshot| snapshot.generated_at.timestamp_millis() <= pricing_observation_time_ms)
        .max_by_key(|snapshot| snapshot.generated_at.timestamp_millis());
    let Some(snapshot) = selected else {
        return unavailable(
            phase,
            pricing_observation_time_ms,
            None,
            "no_causal_snapshot",
        );
    };
    let observed_at_ms = snapshot.generated_at.timestamp_millis();
    let age_ms = pricing_observation_time_ms.saturating_sub(observed_at_ms);
    if age_ms > WALL_PHASE_MAX_AGE_MS {
        return unavailable(
            phase,
            pricing_observation_time_ms,
            None,
            "stale_causal_snapshot",
        );
    }
    if !snapshot.ready_for_wall_consumers() {
        return WallPhaseCaptureV1 {
            phase,
            pricing_observation_time_ms,
            wall_observation_time_ms: Some(observed_at_ms),
            wall_age_ms: Some(age_ms),
            status: WallPhaseCaptureStatusV1::Unavailable,
            reason: Some("wall_snapshot_not_ready".into()),
            snapshot: Some(snapshot.clone()),
        };
    }
    WallPhaseCaptureV1 {
        phase,
        pricing_observation_time_ms,
        wall_observation_time_ms: Some(observed_at_ms),
        wall_age_ms: Some(age_ms),
        status: WallPhaseCaptureStatusV1::Captured,
        reason: None,
        snapshot: Some(snapshot.clone()),
    }
}

fn unavailable(
    phase: M2Phase,
    pricing_observation_time_ms: i64,
    snapshot: Option<LiquidityApiSnapshotV2>,
    reason: &str,
) -> WallPhaseCaptureV1 {
    WallPhaseCaptureV1 {
        phase,
        pricing_observation_time_ms,
        wall_observation_time_ms: snapshot
            .as_ref()
            .map(|value| value.generated_at.timestamp_millis()),
        wall_age_ms: snapshot.as_ref().map(|value| {
            pricing_observation_time_ms.saturating_sub(value.generated_at.timestamp_millis())
        }),
        status: WallPhaseCaptureStatusV1::Unavailable,
        reason: Some(reason.into()),
        snapshot,
    }
}
