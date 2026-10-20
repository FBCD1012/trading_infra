use std::{collections::BTreeMap, fs, path::PathBuf};

use anyhow::{ensure, Context};
use serde::{Deserialize, Serialize};
use trading_core::path_structure::{
    derive_path_structure_labels, PathStructureLabelPolicyV1, PathStructureObservationV1,
    PathStructureSettlementV1, PathStructureTrajectoryPointV1, PATH_STRUCTURE_SCHEMA_V1,
};
use trading_infra::storage::{
    atomic_json,
    managed_csv::{CsvHeaderPolicy, IdempotentCsvLedger},
};

const STATE_FILE: &str = "path_structure_state_v1.json";
const OBSERVATIONS_FILE: &str = "path_structure_observations_v1.csv";
const TRAJECTORIES_FILE: &str = "path_structure_trajectories_v1.csv";
const SETTLEMENTS_FILE: &str = "path_structure_settlements_v1.csv";
const FREEZE_GRACE_MS: i64 = 1_000;

#[derive(Debug, Clone)]
pub struct PathStructureRecorderConfigV1 {
    pub output_dir: PathBuf,
    pub created_at_ms: i64,
    pub config_hash: String,
    pub label_policy: PathStructureLabelPolicyV1,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ActivePathStructureV1 {
    observation: PathStructureObservationV1,
    points: Vec<PathStructureTrajectoryPointV1>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PathStructureRecorderStateV1 {
    pub schema_version: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub config_hash: String,
    pub actionable: bool,
    pub observations: Vec<PathStructureObservationV1>,
    pub settlements: Vec<PathStructureSettlementV1>,
    active: BTreeMap<String, ActivePathStructureV1>,
}

impl PathStructureRecorderStateV1 {
    pub fn empty_for_report(created_at_ms: i64, config_hash: impl Into<String>) -> Self {
        Self {
            schema_version: PATH_STRUCTURE_SCHEMA_V1.into(),
            created_at_ms,
            updated_at_ms: created_at_ms,
            config_hash: config_hash.into(),
            actionable: false,
            observations: Vec::new(),
            settlements: Vec::new(),
            active: BTreeMap::new(),
        }
    }
}

pub struct PathStructureRecorderV1 {
    config: PathStructureRecorderConfigV1,
    state: PathStructureRecorderStateV1,
    observations: IdempotentCsvLedger,
    trajectories: IdempotentCsvLedger,
    settlements: IdempotentCsvLedger,
}

impl PathStructureRecorderV1 {
    pub fn open(config: PathStructureRecorderConfigV1) -> anyhow::Result<Self> {
        ensure!(
            !config.config_hash.trim().is_empty(),
            "empty path structure config hash"
        );
        config.label_policy.validate()?;
        fs::create_dir_all(&config.output_dir).with_context(|| {
            format!(
                "create path structure output {}",
                config.output_dir.display()
            )
        })?;
        let state_path = config.output_dir.join(STATE_FILE);
        let state = if state_path.exists() {
            let state: PathStructureRecorderStateV1 = atomic_json::read(&state_path)?;
            ensure!(
                state.schema_version == PATH_STRUCTURE_SCHEMA_V1
                    && state.config_hash == config.config_hash
                    && !state.actionable,
                "path structure recorder state identity mismatch"
            );
            state
        } else {
            PathStructureRecorderStateV1::empty_for_report(
                config.created_at_ms,
                config.config_hash.clone(),
            )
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

    pub fn state(&self) -> &PathStructureRecorderStateV1 {
        &self.state
    }

    pub fn active_observations(&self) -> impl Iterator<Item = &PathStructureObservationV1> {
        self.state.active.values().map(|active| &active.observation)
    }

    pub fn record_observation(
        &mut self,
        observation: PathStructureObservationV1,
        now_ms: i64,
    ) -> anyhow::Result<bool> {
        observation.validate()?;
        ensure!(
            observation.config_hash == self.config.config_hash,
            "config hash mismatch"
        );
        let scheduled_ms = observation.window_start_ms + observation.phase.elapsed_ms();
        if !(scheduled_ms..=scheduled_ms + FREEZE_GRACE_MS).contains(&now_ms) {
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
            ActivePathStructureV1 {
                observation,
                points: Vec::new(),
            },
        );
        self.persist_state()?;
        Ok(true)
    }

    pub fn record_trajectory(
        &mut self,
        point: PathStructureTrajectoryPointV1,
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
            .context("path structure trajectory has no active observation")?;
        ensure!(
            point.phase == active.observation.phase
                && point.window_start_ms == active.observation.window_start_ms
                && point.target_settlement_ms == active.observation.target_settlement_ms,
            "path structure trajectory identity mismatch"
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
        self.persist_state()?;
        Ok(true)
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
            let active = self.state.active.get(&event_id).expect("due active event");
            let settlement = if active.points.is_empty() {
                PathStructureSettlementV1::unavailable(
                    active.observation.event_id.clone(),
                    active.observation.phase,
                    active.observation.window_start_ms,
                    active.observation.target_settlement_ms,
                    self.config.label_policy.clone(),
                    "trajectory_is_empty".into(),
                )
            } else {
                derive_path_structure_labels(
                    &active.observation,
                    &active.points,
                    &self.config.label_policy,
                )?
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
