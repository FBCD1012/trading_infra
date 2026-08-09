use std::{
    collections::HashSet,
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, BufWriter, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};

use crate::crowd_entry::{
    dual_shadow::{DUAL_SHADOW_STATE_VERSION, DualShadowEngine, DualShadowStateV1},
    runtime_probability::JointPathFrozenSignalV1,
    signal_lifecycle::LifecycleStateV1,
};

pub const JOURNAL_SCHEMA_VERSION: &str = "crowd_entry_probability_journal.v1";
pub const JOINT_PATH_RUNTIME_STATE_SCHEMA_VERSION: &str = "crowd_entry_joint_path_runtime_state.v1";
pub const DUAL_SHADOW_RUNTIME_STATE_SCHEMA_VERSION: &str =
    "crowd_entry_dual_shadow_runtime_state.v1";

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
        let mut seen_event_ids = HashSet::new();
        if path.exists() {
            for line in BufReader::new(
                File::open(path).with_context(|| format!("open journal {}", path.display()))?,
            )
            .lines()
            {
                let line = line.context("read journal line")?;
                if line.trim().is_empty() {
                    continue;
                }
                let event: VersionedJournalEventV1 = serde_json::from_str(&line)
                    .with_context(|| format!("parse journal event in {}", path.display()))?;
                seen_event_ids.insert(event.event_id);
            }
        }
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
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .with_context(|| format!("append journal {}", self.path.display()))?;
        let mut writer = BufWriter::new(file);
        serde_json::to_writer(&mut writer, event).context("serialize journal event")?;
        writer.write_all(b"\n").context("terminate journal event")?;
        writer.flush().context("flush journal event")?;
        writer.get_ref().sync_data().context("sync journal event")?;
        self.seen_event_ids.insert(event.event_id.clone());
        Ok(true)
    }
}

#[derive(Debug, Clone)]
pub struct RuntimeStateStore {
    path: PathBuf,
    temporary_path: PathBuf,
}

impl RuntimeStateStore {
    pub fn new(path: &Path) -> anyhow::Result<Self> {
        validate_owned_file(path)?;
        let temporary_path = PathBuf::from(format!("{}.tmp", path.display()));
        validate_owned_file(&temporary_path)?;
        Ok(Self {
            path: path.to_path_buf(),
            temporary_path,
        })
    }

    pub fn save(&self, state: &LifecycleStateV1) -> anyhow::Result<()> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("create state directory {}", parent.display()))?;
        }
        validate_owned_file(&self.path)?;
        validate_owned_file(&self.temporary_path)?;
        let file = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&self.temporary_path)
            .context("open temporary Crowd Entry state")?;
        let mut writer = BufWriter::new(file);
        serde_json::to_writer_pretty(&mut writer, state)
            .context("serialize Crowd Entry runtime state")?;
        writer.write_all(b"\n").context("terminate runtime state")?;
        writer.flush().context("flush runtime state")?;
        writer.get_ref().sync_all().context("sync runtime state")?;
        fs::rename(&self.temporary_path, &self.path)
            .context("atomically replace Crowd Entry runtime state")?;
        Ok(())
    }

    pub fn load(&self) -> anyhow::Result<Option<LifecycleStateV1>> {
        if !self.path.exists() {
            return Ok(None);
        }
        validate_owned_file(&self.path)?;
        let state = serde_json::from_reader(
            File::open(&self.path).context("open Crowd Entry runtime state")?,
        )
        .context("parse Crowd Entry runtime state")?;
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
    temporary_path: PathBuf,
}

impl JointPathRuntimeStateStore {
    pub fn new(path: &Path) -> anyhow::Result<Self> {
        validate_owned_file(path)?;
        let temporary_path = PathBuf::from(format!("{}.tmp", path.display()));
        validate_owned_file(&temporary_path)?;
        Ok(Self {
            path: path.to_path_buf(),
            temporary_path,
        })
    }

    pub fn save(&self, frozen_signal: Option<&JointPathFrozenSignalV1>) -> anyhow::Result<()> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent).with_context(|| {
                format!("create joint-path state directory {}", parent.display())
            })?;
        }
        validate_owned_file(&self.path)?;
        validate_owned_file(&self.temporary_path)?;
        let file = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&self.temporary_path)
            .context("open temporary Crowd Entry joint-path state")?;
        let mut writer = BufWriter::new(file);
        serde_json::to_writer_pretty(
            &mut writer,
            &JointPathRuntimeStateV1 {
                schema_version: JOINT_PATH_RUNTIME_STATE_SCHEMA_VERSION.to_owned(),
                frozen_signal: frozen_signal.cloned(),
            },
        )
        .context("serialize Crowd Entry joint-path runtime state")?;
        writer
            .write_all(b"\n")
            .context("terminate Crowd Entry joint-path runtime state")?;
        writer.flush().context("flush joint-path runtime state")?;
        writer
            .get_ref()
            .sync_all()
            .context("sync joint-path runtime state")?;
        fs::rename(&self.temporary_path, &self.path)
            .context("atomically replace Crowd Entry joint-path runtime state")?;
        Ok(())
    }

    pub fn load(&self) -> anyhow::Result<Option<JointPathFrozenSignalV1>> {
        if !self.path.exists() {
            return Ok(None);
        }
        validate_owned_file(&self.path)?;
        let state: JointPathRuntimeStateV1 = serde_json::from_reader(
            File::open(&self.path).context("open Crowd Entry joint-path runtime state")?,
        )
        .context("parse Crowd Entry joint-path runtime state")?;
        ensure!(
            state.schema_version == JOINT_PATH_RUNTIME_STATE_SCHEMA_VERSION,
            "unsupported Crowd Entry joint-path runtime state schema {}",
            state.schema_version
        );
        Ok(state.frozen_signal)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct VersionedDualShadowRuntimeStateV1 {
    schema_version: String,
    state: DualShadowStateV1,
}

#[derive(Debug, Clone)]
pub struct DualShadowRuntimeStateStore {
    path: PathBuf,
    temporary_path: PathBuf,
}

impl DualShadowRuntimeStateStore {
    pub fn new(path: &Path) -> anyhow::Result<Self> {
        validate_owned_file(path)?;
        let temporary_path = PathBuf::from(format!("{}.tmp", path.display()));
        validate_owned_file(&temporary_path)?;
        Ok(Self {
            path: path.to_path_buf(),
            temporary_path,
        })
    }

    pub fn save(&self, state: &DualShadowStateV1) -> anyhow::Result<()> {
        ensure!(
            state.schema_version == DUAL_SHADOW_STATE_VERSION,
            "unsupported Crowd Entry dual-shadow state schema {}",
            state.schema_version
        );
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent).with_context(|| {
                format!("create dual-shadow state directory {}", parent.display())
            })?;
        }
        validate_owned_file(&self.path)?;
        validate_owned_file(&self.temporary_path)?;
        let file = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&self.temporary_path)
            .context("open temporary Crowd Entry dual-shadow state")?;
        let mut writer = BufWriter::new(file);
        serde_json::to_writer_pretty(
            &mut writer,
            &VersionedDualShadowRuntimeStateV1 {
                schema_version: DUAL_SHADOW_RUNTIME_STATE_SCHEMA_VERSION.to_owned(),
                state: state.clone(),
            },
        )
        .context("serialize Crowd Entry dual-shadow runtime state")?;
        writer
            .write_all(b"\n")
            .context("terminate Crowd Entry dual-shadow runtime state")?;
        writer.flush().context("flush dual-shadow runtime state")?;
        writer
            .get_ref()
            .sync_all()
            .context("sync dual-shadow runtime state")?;
        fs::rename(&self.temporary_path, &self.path)
            .context("atomically replace Crowd Entry dual-shadow runtime state")?;
        Ok(())
    }

    pub fn load(&self) -> anyhow::Result<Option<DualShadowStateV1>> {
        if !self.path.exists() {
            return Ok(None);
        }
        validate_owned_file(&self.path)?;
        let versioned: VersionedDualShadowRuntimeStateV1 = serde_json::from_reader(
            File::open(&self.path).context("open Crowd Entry dual-shadow runtime state")?,
        )
        .context("parse Crowd Entry dual-shadow runtime state")?;
        ensure!(
            versioned.schema_version == DUAL_SHADOW_RUNTIME_STATE_SCHEMA_VERSION,
            "unsupported Crowd Entry dual-shadow runtime state schema {}",
            versioned.schema_version
        );
        let engine = DualShadowEngine::from_state(versioned.state)?;
        Ok(Some(engine.state().clone()))
    }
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
