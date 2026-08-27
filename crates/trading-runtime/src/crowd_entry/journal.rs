use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};
use trading_core::liquidity_wall_v2::LiquidityApiEventV2;
use trading_infra::storage::atomic_json;

use crate::crowd_entry::{
    runtime_probability::JointPathFrozenSignalV1, signal_lifecycle::LifecycleStateV1,
};

pub const JOURNAL_SCHEMA_VERSION: &str = "crowd_entry_probability_journal.v1";
pub const JOINT_PATH_RUNTIME_STATE_SCHEMA_VERSION: &str = "crowd_entry_joint_path_runtime_state.v1";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VersionedJournalEventV1 {
    pub schema_version: String,
    pub event_id: String,
    pub event_type: String,
    pub empirically_calibrated: bool,
    pub payload: serde_json::Value,
}

impl VersionedJournalEventV1 {
    pub fn new(
        event_id: impl Into<String>,
        event_type: impl Into<String>,
        payload: serde_json::Value,
    ) -> anyhow::Result<Self> {
        let event_id = event_id.into();
        let event_type = event_type.into();
        ensure!(!event_id.trim().is_empty(), "journal event id is empty");
        ensure!(!event_type.trim().is_empty(), "journal event type is empty");
        Ok(Self {
            schema_version: JOURNAL_SCHEMA_VERSION.to_owned(),
            event_id,
            event_type,
            empirically_calibrated: false,
            payload,
        })
    }
}

#[derive(Debug)]
pub struct EventJournal {
    path: PathBuf,
    seen_event_ids: HashSet<String>,
}

impl EventJournal {
    pub fn open(path: &Path) -> anyhow::Result<Self> {
        validate_owned_file(path)?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("create journal directory {}", parent.display()))?;
        }
        let seen_event_ids = if path.exists() {
            trading_infra::storage::jsonl::read_all::<VersionedJournalEventV1>(path)
                .with_context(|| format!("parse journal events in {}", path.display()))?
                .into_iter()
                .map(|event| event.event_id)
                .collect()
        } else {
            HashSet::new()
        };
        Ok(Self {
            path: path.to_path_buf(),
            seen_event_ids,
        })
    }

    pub fn append(&mut self, event: &VersionedJournalEventV1) -> anyhow::Result<bool> {
        ensure!(
            event.schema_version == JOURNAL_SCHEMA_VERSION,
            "unexpected Crowd Entry journal schema"
        );
        if self.seen_event_ids.contains(&event.event_id) {
            return Ok(false);
        }
        validate_owned_file(&self.path)?;
        trading_infra::storage::jsonl::append_durable(&self.path, event)
            .with_context(|| format!("append journal {}", self.path.display()))?;
        self.seen_event_ids.insert(event.event_id.clone());
        Ok(true)
    }
}

/// Dedicated audit copy of V2 wall lifecycle facts observed by Crowd Entry.
/// These facts are intentionally isolated from every probability input path.
#[derive(Debug)]
pub struct WallV2FactRecorder {
    path: PathBuf,
    seen_event_ids: HashSet<String>,
}

impl WallV2FactRecorder {
    pub fn open(path: &Path) -> anyhow::Result<Self> {
        validate_owned_file(path)?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("create wall V2 fact directory {}", parent.display()))?;
        }
        let seen_event_ids = if path.exists() {
            trading_infra::storage::jsonl::read_all::<LiquidityApiEventV2>(path)
                .with_context(|| format!("parse wall V2 facts in {}", path.display()))?
                .into_iter()
                .map(|event| event.event.event_id)
                .collect()
        } else {
            HashSet::new()
        };
        Ok(Self {
            path: path.to_path_buf(),
            seen_event_ids,
        })
    }

    pub fn append(&mut self, event: &LiquidityApiEventV2) -> anyhow::Result<bool> {
        ensure!(
            event.schema_version == "liquidity_api_event.v2",
            "unexpected liquidity wall V2 event schema {}",
            event.schema_version
        );
        if self.seen_event_ids.contains(&event.event.event_id) {
            return Ok(false);
        }
        validate_owned_file(&self.path)?;
        trading_infra::storage::jsonl::append_durable(&self.path, event)
            .with_context(|| format!("append wall V2 fact {}", self.path.display()))?;
        self.seen_event_ids.insert(event.event.event_id.clone());
        Ok(true)
    }
}

#[derive(Debug, Clone)]
pub struct RuntimeStateStore {
    path: PathBuf,
}

impl RuntimeStateStore {
    pub fn new(path: &Path) -> anyhow::Result<Self> {
        validate_owned_file(path)?;
        Ok(Self { path: path.into() })
    }

    pub fn save(&self, state: &LifecycleStateV1) -> anyhow::Result<()> {
        save_durable_state(&self.path, state, "replace Crowd Entry runtime state")
    }

    pub fn load(&self) -> anyhow::Result<Option<LifecycleStateV1>> {
        if !self.path.exists() {
            return Ok(None);
        }
        validate_owned_file(&self.path)?;
        let state = atomic_json::read(&self.path).context("parse Crowd Entry runtime state")?;
        Ok(Some(state))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct JointPathRuntimeStateV1 {
    schema_version: String,
    frozen_signal: Option<JointPathFrozenSignalV1>,
}

#[derive(Debug, Clone)]
pub struct JointPathRuntimeStateStore {
    path: PathBuf,
}

impl JointPathRuntimeStateStore {
    pub fn new(path: &Path) -> anyhow::Result<Self> {
        validate_owned_file(path)?;
        Ok(Self { path: path.into() })
    }

    pub fn save(&self, frozen_signal: Option<&JointPathFrozenSignalV1>) -> anyhow::Result<()> {
        save_durable_state(
            &self.path,
            &JointPathRuntimeStateV1 {
                schema_version: JOINT_PATH_RUNTIME_STATE_SCHEMA_VERSION.to_owned(),
                frozen_signal: frozen_signal.cloned(),
            },
            "replace Crowd Entry joint-path runtime state",
        )
    }

    pub fn load(&self) -> anyhow::Result<Option<JointPathFrozenSignalV1>> {
        if !self.path.exists() {
            return Ok(None);
        }
        validate_owned_file(&self.path)?;
        let state: JointPathRuntimeStateV1 =
            atomic_json::read(&self.path).context("parse Crowd Entry joint-path runtime state")?;
        ensure!(
            state.schema_version == JOINT_PATH_RUNTIME_STATE_SCHEMA_VERSION,
            "unsupported Crowd Entry joint-path runtime state schema {}",
            state.schema_version
        );
        Ok(state.frozen_signal)
    }
}

fn save_durable_state<T: Serialize + ?Sized>(
    path: &Path,
    state: &T,
    operation: &'static str,
) -> anyhow::Result<()> {
    validate_owned_file(path)?;
    atomic_json::write_pretty_durable(path, state).context(operation)
}

fn validate_owned_file(path: &Path) -> anyhow::Result<()> {
    ensure!(
        !path.as_os_str().is_empty(),
        "Crowd Entry file path is empty"
    );
    if let Ok(metadata) = fs::symlink_metadata(path) {
        ensure!(
            !metadata.file_type().is_symlink(),
            "Crowd Entry refuses a symlink output file: {}",
            path.display()
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use chrono::Utc;

    use super::{EventJournal, RuntimeStateStore, VersionedJournalEventV1};
    use crate::{
        config::Config,
        crowd_entry::{recorder::CrowdEntryOutputLayout, signal_lifecycle::LifecycleStateV1},
    };

    fn temp_dir(label: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "crowd-entry-journal-{label}-{}-{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ))
    }

    #[test]
    fn probability_protocol_has_six_isolated_files() {
        let output = temp_dir("layout");
        let layout = CrowdEntryOutputLayout::resolve(&output, &Config::default()).unwrap();

        assert_eq!(
            layout.candidate_events_jsonl.file_name().unwrap(),
            "candidate_events.jsonl"
        );
        assert_eq!(
            layout.probability_paths_jsonl.file_name().unwrap(),
            "probability_paths.jsonl"
        );
        assert_eq!(
            layout.formal_signals_jsonl.file_name().unwrap(),
            "formal_signals.jsonl"
        );
        assert_eq!(
            layout.path_events_jsonl.file_name().unwrap(),
            "path_events.jsonl"
        );
        assert_eq!(
            layout.settlements_jsonl.file_name().unwrap(),
            "settlements.jsonl"
        );
        assert_eq!(
            layout.runtime_state_json.file_name().unwrap(),
            "runtime_state.json"
        );
        assert_eq!(
            layout.wall_v2_facts_jsonl.file_name().unwrap(),
            "wall_v2_facts.jsonl"
        );
    }

    #[test]
    fn repeated_event_id_is_written_once_across_restart() {
        let output = temp_dir("idempotent");
        fs::create_dir_all(&output).unwrap();
        let path = output.join("candidate_events.jsonl");
        let event = VersionedJournalEventV1::new(
            "candidate-1",
            "candidate_created",
            serde_json::json!({"p_long": 0.64}),
        )
        .unwrap();

        let mut journal = EventJournal::open(&path).unwrap();
        assert!(journal.append(&event).unwrap());
        drop(journal);
        let mut reopened = EventJournal::open(&path).unwrap();
        assert!(!reopened.append(&event).unwrap());

        assert_eq!(fs::read_to_string(&path).unwrap().lines().count(), 1);
        fs::remove_dir_all(output).unwrap();
    }

    #[test]
    fn runtime_state_round_trips_atomically() {
        let output = temp_dir("state");
        fs::create_dir_all(&output).unwrap();
        let path = output.join("runtime_state.json");
        let store = RuntimeStateStore::new(&path).unwrap();

        store.save(&LifecycleStateV1::Idle).unwrap();

        assert_eq!(store.load().unwrap(), Some(LifecycleStateV1::Idle));
        assert!(!output.join("runtime_state.json.tmp").exists());
        fs::remove_dir_all(output).unwrap();
    }
}
