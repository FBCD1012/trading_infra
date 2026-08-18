mod bundle;
mod inventory;
mod manifest;
mod safety;
mod transaction;

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use anyhow::{Context, ensure};
use chrono::{SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use trading_infra::storage::{
    atomic_file::{self, Durability, WritePolicy},
    atomic_json,
};

pub use manifest::FileRecord;
pub use safety::WriterProcess;

use inventory::{build_plan, database_path, hash_file, resolve_options};
use manifest::{ArchiveEvent, ArchiveManifest};
use transaction::MoveJournal;

#[derive(Debug, Clone)]
pub struct ArchiveOptions {
    pub root: PathBuf,
    pub config_path: PathBuf,
    pub archive_root: PathBuf,
    pub run_id: Option<String>,
}

impl Default for ArchiveOptions {
    fn default() -> Self {
        Self {
            root: PathBuf::from("."),
            config_path: PathBuf::from("config.yaml"),
            archive_root: PathBuf::from("artifacts/runtime_resets/fresh_research"),
            run_id: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArchivePlan {
    pub generation_id: String,
    pub archive_path: PathBuf,
    pub file_count: usize,
    pub total_bytes: u64,
    pub files: Vec<FileRecord>,
}

#[derive(Debug, Clone)]
pub struct ArchiveResult {
    pub generation_id: String,
    pub status: &'static str,
    pub archive_path: PathBuf,
    pub file_count: usize,
    pub total_bytes: u64,
    pub tarball_path: PathBuf,
    pub tarball_sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedArchive {
    pub generation_id: String,
    pub archive_path: PathBuf,
    pub file_count: usize,
    pub total_bytes: u64,
    pub tarball_sha256: String,
}

pub fn plan_generation(options: &ArchiveOptions) -> anyhow::Result<ArchivePlan> {
    let resolved = resolve_options(options)?;
    build_plan(&resolved)
}

pub fn archive_generation(options: &ArchiveOptions) -> anyhow::Result<ArchiveResult> {
    archive_generation_with_checks(options, safety::assert_project_idle, || Ok(()))
}

#[cfg(test)]
fn archive_generation_with_hook<F>(
    options: &ArchiveOptions,
    before_bundle: F,
) -> anyhow::Result<ArchiveResult>
where
    F: FnOnce() -> anyhow::Result<()>,
{
    archive_generation_with_checks(options, |_| Ok(()), before_bundle)
}

fn archive_generation_with_checks<I, F>(
    options: &ArchiveOptions,
    idle_check: I,
    before_bundle: F,
) -> anyhow::Result<ArchiveResult>
where
    I: FnOnce(&Path) -> anyhow::Result<()>,
    F: FnOnce() -> anyhow::Result<()>,
{
    let resolved = resolve_options(options)?;
    idle_check(&resolved.root)?;
    let plan = build_plan(&resolved)?;
    safety::quick_check_sqlite(&database_path(&resolved)?)?;
    ensure!(
        !plan.archive_path.exists(),
        "archive generation already exists: {}",
        plan.archive_path.display()
    );

    let cancelled = Arc::new(AtomicBool::new(false));
    let _signals = ArchiveSignalGuard::install(&cancelled)?;
    fs::create_dir_all(&resolved.archive_root)?;
    fs::create_dir(&plan.archive_path)?;
    fs::create_dir(plan.archive_path.join("files"))?;
    let mut journal = MoveJournal::default();
    let outcome = (|| {
        for record in &plan.files {
            ensure!(!cancelled.load(Ordering::Relaxed), "archive interrupted");
            journal.move_file(
                resolved.root.join(&record.source),
                plan.archive_path.join("files").join(&record.source),
            )?;
        }
        let now = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
        let manifest = ArchiveManifest {
            schema_version: 1,
            generation_id: plan.generation_id.clone(),
            created_at: now.clone(),
            files: plan.files.clone(),
            file_count: plan.file_count,
            total_bytes: plan.total_bytes,
        };
        atomic_json::write_pretty_fully_durable(
            &plan.archive_path.join("manifest.json"),
            &manifest,
        )?;
        let event = ArchiveEvent {
            schema_version: 1,
            generation_id: plan.generation_id.clone(),
            archived_at: now,
            status: "verified".into(),
            config_path: resolved
                .config_path
                .strip_prefix(&resolved.root)?
                .to_string_lossy()
                .replace('\\', "/"),
            config_sha256: hash_file(&resolved.config_path)?,
            file_count: plan.file_count,
            total_bytes: plan.total_bytes,
        };
        atomic_json::write_pretty_fully_durable(
            &plan.archive_path.join("archive-event.json"),
            &event,
        )?;
        before_bundle()?;
        let (tarball_path, tarball_sha256) =
            bundle::create_and_verify(&plan.archive_path, &plan.files, &cancelled)?;
        ensure!(!cancelled.load(Ordering::Relaxed), "archive interrupted");
        atomic_file::write_text(
            &plan.archive_path.join("research-generation.tar.gz.sha256"),
            &format!("{tarball_sha256}  research-generation.tar.gz\n"),
            WritePolicy::Replace,
            Durability::FileAndParentSync,
        )?;
        let verified = bundle::verify_directory(&plan.archive_path)?;
        Ok::<_, anyhow::Error>((tarball_path, verified.tarball_sha256))
    })();

    match outcome {
        Ok((tarball_path, tarball_sha256)) => {
            journal.commit();
            Ok(ArchiveResult {
                generation_id: plan.generation_id,
                status: "verified",
                archive_path: plan.archive_path,
                file_count: plan.file_count,
                total_bytes: plan.total_bytes,
                tarball_path,
                tarball_sha256,
            })
        }
        Err(error) => {
            let rollback = journal.rollback();
            if rollback.is_ok() {
                let _ = fs::remove_dir_all(&plan.archive_path);
            }
            match rollback {
                Ok(()) => Err(error).context("archive failed; original files restored"),
                Err(rollback_error) => Err(anyhow::anyhow!(
                    "archive failed ({error}); {rollback_error}"
                )),
            }
        }
    }
}

pub fn verify_archive(archive_path: &Path) -> anyhow::Result<VerifiedArchive> {
    bundle::verify_directory(archive_path)
}

struct ArchiveSignalGuard {
    registrations: Vec<signal_hook::SigId>,
}

impl ArchiveSignalGuard {
    fn install(cancelled: &Arc<AtomicBool>) -> anyhow::Result<Self> {
        let registrations = [signal_hook::consts::SIGINT, signal_hook::consts::SIGTERM]
            .into_iter()
            .map(|signal| signal_hook::flag::register(signal, Arc::clone(cancelled)))
            .collect::<std::io::Result<Vec<_>>>()?;
        Ok(Self { registrations })
    }
}

impl Drop for ArchiveSignalGuard {
    fn drop(&mut self) {
        for registration in self.registrations.drain(..) {
            signal_hook::low_level::unregister(registration);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    #[test]
    fn failure_after_moves_rolls_original_generation_back() {
        let root = std::env::temp_dir().join(format!(
            "archive-workflow-rollback-{}-{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        fs::create_dir_all(root.join("data")).unwrap();
        let mut config = Config::default();
        config.alert.decision_log_path = "data/decisions.jsonl".into();
        config.settlement.database_path = "data/control.sqlite3".into();
        fs::write(root.join("data/decisions.jsonl"), "original").unwrap();
        rusqlite::Connection::open(root.join("data/control.sqlite3")).unwrap();
        fs::write(
            root.join("config.yaml"),
            serde_yaml::to_string(&config).unwrap(),
        )
        .unwrap();
        let options = ArchiveOptions {
            root: root.clone(),
            config_path: "config.yaml".into(),
            archive_root: "artifacts/runtime_resets/fresh_research".into(),
            run_id: Some("injected-failure".into()),
        };

        let error =
            archive_generation_with_hook(&options, || anyhow::bail!("injected bundle failure"))
                .expect_err("injected failure must abort");

        assert!(error.to_string().contains("original files restored"));
        assert_eq!(
            fs::read_to_string(root.join("data/decisions.jsonl")).unwrap(),
            "original"
        );
        assert!(root.join("data/control.sqlite3").exists());
        assert!(
            !root
                .join("artifacts/runtime_resets/fresh_research/injected-failure")
                .exists()
        );
        fs::remove_dir_all(root).unwrap();
    }
}
