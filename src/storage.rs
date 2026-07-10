use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex},
    time::SystemTime,
};

use anyhow::Context;
use tokio::{sync::mpsc, task::JoinHandle};
use tracing::warn;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StorageRetention {
    pub max_file_bytes: u64,
    pub max_archives: usize,
}

#[derive(Debug, Clone)]
pub struct StorageMaintenance {
    tx: mpsc::Sender<StorageMaintenanceTask>,
    pending: Arc<Mutex<HashSet<PathBuf>>>,
}

#[derive(Debug)]
struct StorageMaintenanceTask {
    path: PathBuf,
    retention: StorageRetention,
    budget_root: PathBuf,
    budget_bytes: u64,
    active_files: Vec<PathBuf>,
    slo_dir: PathBuf,
}

impl StorageMaintenance {
    pub fn start(capacity: usize) -> (Self, JoinHandle<()>) {
        let (tx, mut rx) = mpsc::channel::<StorageMaintenanceTask>(capacity.max(1));
        let pending = Arc::new(Mutex::new(HashSet::new()));
        let worker_pending = Arc::clone(&pending);
        let worker = tokio::spawn(async move {
            while let Some(task) = rx.recv().await {
                if let Err(err) =
                    rotate_compressed_if_needed(&task.path, task.retention).and_then(|_| {
                        enforce_managed_storage_budget(
                            &task.budget_root,
                            task.budget_bytes,
                            &task.active_files,
                        )
                        .map(|_| ())
                    })
                {
                    warn!(
                        "storage maintenance failed for {}: {err:#}",
                        task.path.display()
                    );
                    if let Err(slo_err) = crate::slo::append_feed_observation_jsonl(
                        &task.slo_dir,
                        "storage_maintenance",
                        crate::slo::FeedObservation::dropped(1),
                    ) {
                        warn!("failed to record storage maintenance SLO: {slo_err:#}");
                    }
                }
                if let Ok(mut paths) = worker_pending.lock() {
                    paths.remove(&task.path);
                }
            }
        });
        (Self { tx, pending }, worker)
    }

    pub fn enqueue(
        &self,
        path: PathBuf,
        retention: StorageRetention,
        budget_root: PathBuf,
        budget_bytes: u64,
        active_files: Vec<PathBuf>,
        slo_dir: PathBuf,
    ) {
        if let Ok(mut paths) = self.pending.lock() {
            if !paths.insert(path.clone()) {
                return;
            }
        }
        let task_path = path.clone();
        let task = StorageMaintenanceTask {
            path,
            retention,
            budget_root,
            budget_bytes,
            active_files,
            slo_dir,
        };
        if let Err(err) = self.tx.try_send(task) {
            if let Ok(mut paths) = self.pending.lock() {
                paths.remove(&task_path);
            }
            warn!("storage maintenance queue is full; task dropped: {err}");
        }
    }
}

pub fn rotate_compressed_if_needed(
    path: &Path,
    retention: StorageRetention,
) -> anyhow::Result<Option<PathBuf>> {
    if retention.max_file_bytes == 0 || retention.max_archives == 0 {
        return Ok(None);
    }
    let Ok(metadata) = path.metadata() else {
        return Ok(None);
    };
    if metadata.len() < retention.max_file_bytes {
        return Ok(None);
    }

    remove_archive(path, retention.max_archives)?;
    for index in (1..retention.max_archives).rev() {
        shift_archive(path, index, index + 1)?;
    }

    let raw_archive = numbered_archive(path, 1);
    fs::rename(path, &raw_archive).with_context(|| {
        format!(
            "failed to rotate active file {} -> {}",
            path.display(),
            raw_archive.display()
        )
    })?;
    let status = Command::new("gzip")
        .args(["-1", "-f"])
        .arg(&raw_archive)
        .status()
        .with_context(|| format!("failed to start gzip for {}", raw_archive.display()))?;
    anyhow::ensure!(
        status.success(),
        "gzip failed for {}",
        raw_archive.display()
    );
    Ok(Some(gzip_archive(path, 1)))
}

pub fn enforce_managed_storage_budget(
    root: &Path,
    max_bytes: u64,
    active_files: &[PathBuf],
) -> anyhow::Result<u64> {
    if !root.exists() {
        return Ok(0);
    }
    let preserved = active_files
        .iter()
        .map(|path| canonical_or_owned(path))
        .collect::<HashSet<_>>();
    let mut files = Vec::new();
    collect_files(root, &mut files)?;
    let mut total = files.iter().map(|(_, size, _)| *size).sum::<u64>();
    if max_bytes == 0 || total <= max_bytes {
        return Ok(total);
    }

    let mut archives = files
        .into_iter()
        .filter(|(path, _, _)| {
            !preserved.contains(&canonical_or_owned(path)) && is_managed_archive(path)
        })
        .collect::<Vec<_>>();
    archives.sort_by(|left, right| left.2.cmp(&right.2).then_with(|| left.0.cmp(&right.0)));
    for (path, size, _) in archives {
        if total <= max_bytes {
            break;
        }
        fs::remove_file(&path)
            .with_context(|| format!("failed to prune storage archive {}", path.display()))?;
        total = total.saturating_sub(size);
    }
    Ok(total)
}

fn remove_archive(path: &Path, index: usize) -> anyhow::Result<()> {
    for archive in [numbered_archive(path, index), gzip_archive(path, index)] {
        if archive.exists() {
            fs::remove_file(&archive)
                .with_context(|| format!("failed to remove archive {}", archive.display()))?;
        }
    }
    Ok(())
}

fn shift_archive(path: &Path, from: usize, to: usize) -> anyhow::Result<()> {
    let compressed = gzip_archive(path, from);
    if compressed.exists() {
        fs::rename(&compressed, gzip_archive(path, to))?;
    }
    let raw = numbered_archive(path, from);
    if raw.exists() {
        fs::rename(&raw, numbered_archive(path, to))?;
    }
    Ok(())
}

fn numbered_archive(path: &Path, index: usize) -> PathBuf {
    PathBuf::from(format!("{}.{}", path.display(), index))
}

fn gzip_archive(path: &Path, index: usize) -> PathBuf {
    PathBuf::from(format!("{}.{}.gz", path.display(), index))
}

fn collect_files(
    directory: &Path,
    files: &mut Vec<(PathBuf, u64, SystemTime)>,
) -> anyhow::Result<()> {
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let path = entry.path();
        let metadata = entry.metadata()?;
        if metadata.is_dir() {
            collect_files(&path, files)?;
        } else if metadata.is_file() {
            files.push((
                path,
                metadata.len(),
                metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH),
            ));
        }
    }
    Ok(())
}

fn is_managed_archive(path: &Path) -> bool {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    name.ends_with(".gz")
        || name.contains(".legacy.")
        || name.ends_with(".legacy")
        || name
            .rsplit_once('.')
            .is_some_and(|(_, suffix)| suffix.parse::<usize>().is_ok())
}

fn canonical_or_owned(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}
