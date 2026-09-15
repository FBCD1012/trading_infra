use std::{collections::BTreeMap, fs, path::PathBuf};

use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};
use trading_core::path_structure_raw_v2::{
    PATH_STRUCTURE_RAW_SCHEMA_V2, PathStructureRawLabelPolicyV2, PathStructureRawObservationV2,
    PathStructureRawSettlementV2, PathStructureRawTrajectoryPointV2,
    derive_raw_path_structure_labels,
};
use trading_infra::storage::{
    atomic_json,
    managed_csv::{CsvHeaderPolicy, IdempotentCsvLedger},
};

const STATE_FILE: &str = "path_structure_raw_state_v2.json";
const OBSERVATIONS_FILE: &str = "path_structure_raw_observations_v2.csv";
const TRAJECTORIES_FILE: &str = "path_structure_raw_trajectories_v2.csv";
const SETTLEMENTS_FILE: &str = "path_structure_raw_settlements_v2.csv";
const FREEZE_GRACE_MS: i64 = 1_000;
const RECOVERY_DEADLINE_GRACE_MS: i64 = 30_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PathStructureRawRecoveryStateV2 {
    pub last_missing_second_ms: i64,
    pub next_recovery_attempt_ms: i64,
    pub recovery_deadline_ms: i64,
    pub source_error_class: String,
}

#[derive(Debug, Clone)]
pub struct PathStructureRawRecorderConfigV2 {
    pub output_dir: PathBuf,
    pub created_at_ms: i64,
    pub config_hash: String,
    pub label_policy: PathStructureRawLabelPolicyV2,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ActivePathStructureRawV2 {
    observation: PathStructureRawObservationV2,
    points: Vec<PathStructureRawTrajectoryPointV2>,
    #[serde(default)]
    recovery: Option<PathStructureRawRecoveryStateV2>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PathStructureRawRecorderStateV2 {
    pub schema_version: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub config_hash: String,
    pub actionable: bool,
    pub observations: Vec<PathStructureRawObservationV2>,
    pub settlements: Vec<PathStructureRawSettlementV2>,
    active: BTreeMap<String, ActivePathStructureRawV2>,
}

impl PathStructureRawRecorderStateV2 {
    fn empty(created_at_ms: i64, config_hash: String) -> Self {
        Self {
            schema_version: PATH_STRUCTURE_RAW_SCHEMA_V2.into(),
            created_at_ms,
            updated_at_ms: created_at_ms,
            config_hash,
            actionable: false,
            observations: Vec::new(),
            settlements: Vec::new(),
            active: BTreeMap::new(),
        }
    }
}

pub struct PathStructureRawRecorderV2 {
    config: PathStructureRawRecorderConfigV2,
    state: PathStructureRawRecorderStateV2,
    observations: IdempotentCsvLedger,
    trajectories: IdempotentCsvLedger,
    settlements: IdempotentCsvLedger,
}

impl PathStructureRawRecorderV2 {
    pub fn open(config: PathStructureRawRecorderConfigV2) -> anyhow::Result<Self> {
        ensure!(
            !config.config_hash.trim().is_empty(),
            "empty raw path config hash"
        );
        config.label_policy.validate()?;
        fs::create_dir_all(&config.output_dir)
            .with_context(|| format!("create raw path output {}", config.output_dir.display()))?;
        let state_path = config.output_dir.join(STATE_FILE);
        let state = if state_path.exists() {
            let state: PathStructureRawRecorderStateV2 = atomic_json::read(&state_path)?;
            ensure!(
                state.schema_version == PATH_STRUCTURE_RAW_SCHEMA_V2
                    && state.config_hash == config.config_hash
                    && !state.actionable,
                "raw path recorder state identity mismatch"
            );
            state
        } else {
            PathStructureRawRecorderStateV2::empty(config.created_at_ms, config.config_hash.clone())
        };
        let policy = CsvHeaderPolicy::WriteIfMissing;
        let observations = IdempotentCsvLedger::open(
            config.output_dir.join(OBSERVATIONS_FILE),
            "event_id,observation_json",
            policy,
            "event_id",
        )?;
        let trajectories = IdempotentCsvLedger::open(
            config.output_dir.join(TRAJECTORIES_FILE),
            "record_id,event_id,second_ms,trajectory_json",
            policy,
            "record_id",
        )?;
        let settlements = IdempotentCsvLedger::open(
            config.output_dir.join(SETTLEMENTS_FILE),
            "event_id,settlement_json",
            policy,
            "event_id",
        )?;
        let recorder = Self {
            config,
            state,
            observations,
            trajectories,
            settlements,
        };
        recorder.persist_state()?;
        Ok(recorder)
    }

    pub fn state(&self) -> &PathStructureRawRecorderStateV2 {
        &self.state
    }

    pub fn active_observations(&self) -> impl Iterator<Item = &PathStructureRawObservationV2> {
        self.state.active.values().map(|active| &active.observation)
    }

    pub fn latest_trajectory_second(&self, event_id: &str) -> Option<i64> {
        self.state
            .active
            .get(event_id)
            .and_then(|active| active.points.last())
            .map(|point| point.second_ms)
    }

    pub fn record_observation(
        &mut self,
        observation: PathStructureRawObservationV2,
        now_ms: i64,
    ) -> anyhow::Result<bool> {
        observation.validate()?;
        ensure!(
            observation.config_hash == self.config.config_hash,
            "config hash mismatch"
        );
        if !(observation.window_start_ms..=observation.window_start_ms + FREEZE_GRACE_MS)
            .contains(&now_ms)
        {
            return Ok(false);
        }
        if self.observations.contains(&observation.event_id) {
            return Ok(false);
        }
        let json = serde_json::to_string(&observation)?;
        if !self
            .observations
            .append_if_new(&observation.event_id, &[observation.event_id.clone(), json])?
        {
            return Ok(false);
        }
        self.state.updated_at_ms = now_ms;
        self.state.observations.push(observation.clone());
        self.state.active.insert(
            observation.event_id.clone(),
            ActivePathStructureRawV2 {
                observation,
                points: Vec::new(),
                recovery: None,
            },
        );
        self.persist_state()?;
        Ok(true)
    }

    pub fn record_trajectory(
        &mut self,
        point: PathStructureRawTrajectoryPointV2,
    ) -> anyhow::Result<bool> {
        point.validate()?;
        let record_id = format!("{}:{}", point.event_id, point.second_ms);
        if self.trajectories.contains(&record_id) {
            return Ok(false);
        }
        let active = self
            .state
            .active
            .get_mut(&point.event_id)
            .context("raw path trajectory has no active observation")?;
        ensure!(
            point.window_start_ms == active.observation.window_start_ms
                && point.target_settlement_ms == active.observation.target_settlement_ms
                && point.collector_protocol == active.observation.collector_protocol
                && point.collector_build_sha == active.observation.collector_build_sha,
            "raw path trajectory identity mismatch"
        );
        if active
            .points
            .iter()
            .any(|old| old.second_ms == point.second_ms)
        {
            return Ok(false);
        }
        let json = serde_json::to_string(&point)?;
        if !self.trajectories.append_if_new(
            &record_id,
            &[
                record_id.clone(),
                point.event_id.clone(),
                point.second_ms.to_string(),
                json,
            ],
        )? {
            return Ok(false);
        }
        self.state.updated_at_ms = self.state.updated_at_ms.max(point.second_ms);
        active.points.push(point);
        active.points.sort_by_key(|point| point.second_ms);
        if active
            .points
            .last()
            .is_some_and(|point| point.second_ms == active.observation.target_settlement_ms)
        {
            active.recovery = None;
        }
        self.persist_state()?;
        Ok(true)
    }

    pub fn mark_active_recovery(
        &mut self,
        now_ms: i64,
        source_error_class: impl Into<String>,
    ) -> anyhow::Result<()> {
        let source_error_class = source_error_class.into();
        for active in self.state.active.values_mut() {
            if active.observation.target_settlement_ms > now_ms {
                continue;
            }
            let last_second = active
                .points
                .last()
                .map_or(active.observation.window_start_ms - 1_000, |point| {
                    point.second_ms
                });
            if last_second < active.observation.target_settlement_ms {
                active.recovery = Some(PathStructureRawRecoveryStateV2 {
                    last_missing_second_ms: last_second.saturating_add(1_000),
                    next_recovery_attempt_ms: now_ms.saturating_add(1_000),
                    recovery_deadline_ms: active
                        .observation
                        .target_settlement_ms
                        .saturating_add(RECOVERY_DEADLINE_GRACE_MS),
                    source_error_class: source_error_class.clone(),
                });
            }
        }
        self.state.updated_at_ms = self.state.updated_at_ms.max(now_ms);
        self.persist_state()
    }

    pub fn recovery_state(&self, event_id: &str) -> Option<&PathStructureRawRecoveryStateV2> {
        self.state.active.get(event_id)?.recovery.as_ref()
    }

    pub fn settle_due(&mut self, now_ms: i64) -> anyhow::Result<usize> {
        let due = self
            .state
            .active
            .iter()
            .filter(|(_, active)| active.observation.target_settlement_ms <= now_ms)
            .map(|(event_id, _)| event_id.clone())
            .collect::<Vec<_>>();
        let mut count = 0;
        for event_id in due {
            if self.settlements.contains(&event_id) {
                self.state.active.remove(&event_id);
                continue;
            }
            let active = self
                .state
                .active
                .get(&event_id)
                .expect("due raw path event");
            let boundary_present = active.points.last().is_some_and(|point| {
                point.second_ms == active.observation.target_settlement_ms
                    && point.valid
                    && point.sequence_continuous
            });
            let recovery_deadline_ms = active
                .observation
                .target_settlement_ms
                .saturating_add(RECOVERY_DEADLINE_GRACE_MS);
            if !boundary_present && now_ms < recovery_deadline_ms {
                let last_second = active
                    .points
                    .last()
                    .map_or(active.observation.window_start_ms - 1_000, |point| {
                        point.second_ms
                    });
                let active = self
                    .state
                    .active
                    .get_mut(&event_id)
                    .expect("due raw path event");
                active
                    .recovery
                    .get_or_insert(PathStructureRawRecoveryStateV2 {
                        last_missing_second_ms: last_second.saturating_add(1_000),
                        next_recovery_attempt_ms: now_ms.saturating_add(1_000),
                        recovery_deadline_ms,
                        source_error_class: "trajectory_incomplete".to_string(),
                    });
                continue;
            }
            let settlement = if active.points.is_empty() {
                let reason = active
                    .recovery
                    .as_ref()
                    .map_or("trajectory_incomplete", |recovery| {
                        recovery.source_error_class.as_str()
                    });
                PathStructureRawSettlementV2::unavailable(
                    &active.observation,
                    self.config.label_policy.clone(),
                    format!("raw_trajectory_recovery_deadline_expired:{reason}"),
                )
            } else {
                let mut settlement = derive_raw_path_structure_labels(
                    &active.observation,
                    &active.points,
                    &self.config.label_policy,
                )?;
                if !boundary_present {
                    let reason = active
                        .recovery
                        .as_ref()
                        .map_or("trajectory_incomplete", |recovery| {
                            recovery.source_error_class.as_str()
                        });
                    settlement.trainable = false;
                    settlement.unavailable_reason =
                        Some(format!("raw_trajectory_recovery_deadline_expired:{reason}"));
                }
                settlement
            };
            let json = serde_json::to_string(&settlement)?;
            if self
                .settlements
                .append_if_new(&event_id, &[event_id.clone(), json])?
            {
                self.state.settlements.push(settlement);
                count += 1;
            }
            self.state.active.remove(&event_id);
        }
        if count > 0 || self.state.updated_at_ms < now_ms {
            self.state.updated_at_ms = now_ms;
            self.persist_state()?;
        }
        Ok(count)
    }

    fn persist_state(&self) -> anyhow::Result<()> {
        atomic_json::write_pretty_durable(&self.config.output_dir.join(STATE_FILE), &self.state)
    }
}
