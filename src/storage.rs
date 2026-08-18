use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Component, Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex, OnceLock, Weak},
    time::{Duration, Instant, SystemTime},
};

use anyhow::Context;
use tokio::{
    sync::{mpsc, oneshot},
    task::JoinHandle,
};
use tracing::warn;

pub(crate) mod atomic_json;
pub(crate) mod csv;
pub(crate) use trading_infra::storage::managed_csv as csv_writer;

struct ManagedPathLocks {
    rotation: Mutex<()>,
}

static MANAGED_PATH_LOCKS: OnceLock<Mutex<HashMap<PathBuf, Weak<ManagedPathLocks>>>> =
    OnceLock::new();
const STORAGE_MAINTENANCE_CHECK_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StorageRetention {
    pub max_file_bytes: u64,
    pub max_archives: usize,
}

#[derive(Debug, Clone)]
pub struct StorageMaintenance {
    tx: mpsc::Sender<StorageMaintenanceMessage>,
    schedule: Arc<Mutex<MaintenanceScheduleState>>,
    stats: Arc<Mutex<StorageMaintenanceStats>>,
    dropped_slo: Arc<Mutex<HashMap<PathBuf, u64>>>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StorageMaintenanceStats {
    pub queued_tasks: u64,
    pub completed_tasks: u64,
    pub failed_tasks: u64,
    pub dropped_tasks: u64,
    pub max_queue_lag_ms: u64,
    pub last_success_at_ms: Option<i64>,
}

#[derive(Debug, Default)]
struct MaintenanceScheduleState {
    pending: HashSet<PathBuf>,
    next_check_at: HashMap<PathBuf, Instant>,
}

impl MaintenanceScheduleState {
    fn try_schedule(&mut self, path: &Path, now: Instant) -> bool {
        if self.pending.contains(path)
            || self
                .next_check_at
                .get(path)
                .is_some_and(|next_check_at| now < *next_check_at)
        {
            return false;
        }
        self.pending.insert(path.to_path_buf())
    }

    fn complete(&mut self, path: &Path, now: Instant, interval: Duration) {
        self.pending.remove(path);
        self.next_check_at
            .insert(path.to_path_buf(), now + interval);
    }

    fn cancel(&mut self, path: &Path) {
        self.pending.remove(path);
    }
}

#[derive(Debug)]
struct StorageMaintenanceTask {
    path: PathBuf,
    retention: StorageRetention,
    budget_root: PathBuf,
    budget_bytes: u64,
    active_files: Vec<PathBuf>,
    slo_dir: PathBuf,
    enqueued_at: Instant,
}

#[derive(Debug)]
enum StorageMaintenanceMessage {
    Task(StorageMaintenanceTask),
    Shutdown { ack: oneshot::Sender<()> },
}

impl StorageMaintenance {
    pub fn start(capacity: usize) -> (Self, JoinHandle<()>) {
        let (tx, mut rx) = mpsc::channel::<StorageMaintenanceMessage>(capacity.max(1));
        let schedule = Arc::new(Mutex::new(MaintenanceScheduleState::default()));
        let worker_schedule = Arc::clone(&schedule);
        let stats = Arc::new(Mutex::new(StorageMaintenanceStats::default()));
        let worker_stats = Arc::clone(&stats);
        let dropped_slo = Arc::new(Mutex::new(HashMap::new()));
        let worker_dropped_slo = Arc::clone(&dropped_slo);
        let worker = tokio::spawn(async move {
            while let Some(message) = rx.recv().await {
                let StorageMaintenanceMessage::Task(task) = message else {
                    flush_storage_maintenance_drops(&worker_dropped_slo);
                    if let StorageMaintenanceMessage::Shutdown { ack } = message {
                        let _ = ack.send(());
                    }
                    break;
                };
                let task_path = task.path.clone();
                let slo_dir = task.slo_dir.clone();
                let queue_lag_ms = task
                    .enqueued_at
                    .elapsed()
                    .as_millis()
                    .min(u128::from(u64::MAX)) as u64;
                let result = tokio::task::spawn_blocking(move || {
                    let rotated = rotate_compressed_if_needed(&task.path, task.retention)?;
                    if rotated.is_some() {
                        enforce_managed_storage_budget(
                            &task.budget_root,
                            task.budget_bytes,
                            &task.active_files,
                        )?;
                    }
                    Ok::<(), anyhow::Error>(())
                })
                .await;
                let error = match result {
                    Ok(Ok(())) => None,
                    Ok(Err(err)) => Some(err),
                    Err(err) => Some(anyhow::Error::from(err)),
                };
                if let Some(err) = error {
                    if let Ok(mut stats) = worker_stats.lock() {
                        stats.failed_tasks = stats.failed_tasks.saturating_add(1);
                        stats.max_queue_lag_ms = stats.max_queue_lag_ms.max(queue_lag_ms);
                    }
                    warn!(
                        "storage maintenance failed for {}: {err:#}",
                        task_path.display()
                    );
                    if let Err(slo_err) = crate::slo::append_feed_observation_jsonl(
                        &slo_dir,
                        "storage_maintenance",
                        crate::slo::FeedObservation::dropped(1),
                    ) {
                        warn!("failed to record storage maintenance SLO: {slo_err:#}");
                    }
                } else if let Ok(mut stats) = worker_stats.lock() {
                    stats.completed_tasks = stats.completed_tasks.saturating_add(1);
                    stats.max_queue_lag_ms = stats.max_queue_lag_ms.max(queue_lag_ms);
                    stats.last_success_at_ms = Some(chrono::Utc::now().timestamp_millis());
                }
                if let Ok(mut schedule) = worker_schedule.lock() {
                    schedule.complete(
                        &task_path,
                        Instant::now(),
                        STORAGE_MAINTENANCE_CHECK_INTERVAL,
                    );
                }
                flush_storage_maintenance_drops(&worker_dropped_slo);
            }
            flush_storage_maintenance_drops(&worker_dropped_slo);
        });
        (
            Self {
                tx,
                schedule,
                stats,
                dropped_slo,
            },
            worker,
        )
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
        if let Ok(mut schedule) = self.schedule.lock()
            && !schedule.try_schedule(&path, Instant::now())
        {
            return;
        }
        let task_path = path.clone();
        let task = StorageMaintenanceTask {
            path,
            retention,
            budget_root,
            budget_bytes,
            active_files,
            slo_dir,
            enqueued_at: Instant::now(),
        };
        match self.tx.try_send(StorageMaintenanceMessage::Task(task)) {
            Ok(()) => {
                if let Ok(mut stats) = self.stats.lock() {
                    stats.queued_tasks = stats.queued_tasks.saturating_add(1);
                }
            }
            Err(err) => {
                if let Ok(mut schedule) = self.schedule.lock() {
                    schedule.cancel(&task_path);
                }
                if let Ok(mut stats) = self.stats.lock() {
                    stats.dropped_tasks = stats.dropped_tasks.saturating_add(1);
                }
                if let StorageMaintenanceMessage::Task(task) = err.into_inner()
                    && let Ok(mut dropped) = self.dropped_slo.lock()
                {
                    let count = dropped.entry(task.slo_dir).or_default();
                    *count = count.saturating_add(1);
                }
                warn!("storage maintenance queue is full; task dropped: {task_path:?}");
            }
        }
    }

    pub fn stats(&self) -> StorageMaintenanceStats {
        self.stats.lock().map(|stats| *stats).unwrap_or_default()
    }

    pub async fn shutdown(&self) -> anyhow::Result<()> {
        let (ack_tx, ack_rx) = oneshot::channel();
        self.tx
            .send(StorageMaintenanceMessage::Shutdown { ack: ack_tx })
            .await
            .map_err(|_| anyhow::anyhow!("storage maintenance worker is already stopped"))?;
        tokio::time::timeout(Duration::from_secs(30), ack_rx)
            .await
            .map_err(|_| anyhow::anyhow!("storage maintenance shutdown timed out"))?
            .map_err(|_| anyhow::anyhow!("storage maintenance shutdown acknowledgement dropped"))?;
        Ok(())
    }
}

fn flush_storage_maintenance_drops(dropped_slo: &Mutex<HashMap<PathBuf, u64>>) {
    let pending = dropped_slo
        .lock()
        .map(|mut dropped| std::mem::take(&mut *dropped))
        .unwrap_or_default();
    let mut failed = Vec::new();
    for (slo_dir, count) in pending {
        if let Err(err) = crate::slo::append_feed_observation_jsonl(
            &slo_dir,
            "storage_maintenance",
            crate::slo::FeedObservation::dropped(count),
        ) {
            warn!("failed to record {count} dropped storage maintenance task(s): {err:#}");
            failed.push((slo_dir, count));
        }
    }
    if !failed.is_empty()
        && let Ok(mut dropped) = dropped_slo.lock()
    {
        for (slo_dir, count) in failed {
            let pending_count = dropped.entry(slo_dir).or_default();
            *pending_count = pending_count.saturating_add(count);
        }
    }
}

pub(crate) fn with_managed_path_lock<T>(
    path: &Path,
    operation: impl FnOnce() -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    trading_infra::storage::managed_csv::with_path_lock(path, operation)
}

fn with_managed_rotation_lock<T>(
    path: &Path,
    operation: impl FnOnce() -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    let (key, path_locks) = managed_path_locks(path)?;
    let _guard = path_locks
        .rotation
        .lock()
        .map_err(|_| anyhow::anyhow!("managed rotation lock is poisoned for {}", key.display()))?;
    operation()
}

fn managed_path_locks(path: &Path) -> anyhow::Result<(PathBuf, Arc<ManagedPathLocks>)> {
    let key = normalized_managed_path(path)?;
    let registry = MANAGED_PATH_LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
    let path_locks = {
        let mut locks = registry
            .lock()
            .map_err(|_| anyhow::anyhow!("managed path lock registry is poisoned"))?;
        if let Some(existing) = locks.get(&key).and_then(Weak::upgrade) {
            existing
        } else {
            locks.retain(|_, lock| lock.strong_count() > 0);
            let created = Arc::new(ManagedPathLocks {
                rotation: Mutex::new(()),
            });
            locks.insert(key.clone(), Arc::downgrade(&created));
            created
        }
    };
    Ok((key, path_locks))
}

fn normalized_managed_path(path: &Path) -> anyhow::Result<PathBuf> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .context("failed to resolve current directory for managed path lock")?
            .join(path)
    };
    let mut normalized = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            Component::Prefix(_) | Component::RootDir | Component::Normal(_) => {
                normalized.push(component.as_os_str());
            }
        }
    }
    Ok(normalized)
}

pub fn rotate_compressed_if_needed(
    path: &Path,
    retention: StorageRetention,
) -> anyhow::Result<Option<PathBuf>> {
    let budget_root = managed_budget_root(path);
    with_managed_path_lock(&budget_root, || {
        with_managed_rotation_lock(path, || {
            let raw_archive =
                with_managed_path_lock(path, || prepare_managed_rotation(path, retention))?;
            let Some(raw_archive) = raw_archive else {
                return Ok(None);
            };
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
        })
    })
}

fn managed_budget_root(path: &Path) -> PathBuf {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn prepare_managed_rotation(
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
    Ok(Some(raw_archive))
}

pub fn enforce_managed_storage_budget(
    root: &Path,
    max_bytes: u64,
    active_files: &[PathBuf],
) -> anyhow::Result<u64> {
    with_managed_path_lock(root, || {
        enforce_managed_storage_budget_unlocked(root, max_bytes, active_files)
    })
}

fn enforce_managed_storage_budget_unlocked(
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

#[cfg(test)]
mod managed_path_lock_tests {
    use super::*;

    #[test]
    fn storage_maintenance_schedule_dedupes_pending_and_recent_checks() {
        let path = PathBuf::from("logs/depth.csv");
        let now = std::time::Instant::now();
        let interval = std::time::Duration::from_secs(1);
        let mut schedule = MaintenanceScheduleState::default();

        assert!(schedule.try_schedule(&path, now));
        assert!(!schedule.try_schedule(&path, now));

        schedule.complete(&path, now, interval);
        assert!(!schedule.try_schedule(&path, now + std::time::Duration::from_millis(999)));
        assert!(schedule.try_schedule(&path, now + interval));
    }

    #[test]
    fn managed_rotation_keeps_old_and_new_csv_rows_in_separate_files() {
        let path = std::env::temp_dir().join(format!(
            "managed-csv-rotation-integrity-{}-{}.csv",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        let archive = PathBuf::from(format!("{}.1.gz", path.display()));
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(&archive);
        csv_writer::append_csv_row(
            &path,
            "name",
            &["old-row".to_string()],
            csv_writer::CsvHeaderPolicy::WriteIfMissing,
        )
        .unwrap();

        rotate_compressed_if_needed(
            &path,
            StorageRetention {
                max_file_bytes: 1,
                max_archives: 2,
            },
        )
        .unwrap();
        csv_writer::append_csv_row(
            &path,
            "name",
            &["new-row".to_string()],
            csv_writer::CsvHeaderPolicy::WriteIfMissing,
        )
        .unwrap();

        let archived = std::process::Command::new("gzip")
            .args(["-dc"])
            .arg(&archive)
            .output()
            .unwrap();
        assert!(archived.status.success());
        assert_eq!(String::from_utf8_lossy(&archived.stdout), "name\nold-row\n");
        assert_eq!(fs::read_to_string(&path).unwrap(), "name\nnew-row\n");
        let _ = fs::remove_file(path);
        let _ = fs::remove_file(archive);
    }

    #[tokio::test]
    async fn storage_maintenance_reports_queue_drops_and_drains_on_shutdown() {
        let root = std::env::temp_dir().join(format!(
            "storage-maintenance-shutdown-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        let first = root.join("first.csv");
        let second = root.join("second.csv");
        let third = root.join("third.csv");
        let slo_dir = root.join("slo");
        fs::create_dir_all(&root).expect("create maintenance root");
        for path in [&first, &second, &third] {
            fs::write(path, "small\n").expect("seed maintenance file");
        }

        let holder_path = first.clone();
        let (locked_tx, locked_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let holder = std::thread::spawn(move || {
            with_managed_path_lock(&holder_path, || {
                locked_tx.send(()).expect("signal held first path lock");
                release_rx.recv().expect("release first path lock");
                Ok(())
            })
            .expect("hold first path lock");
        });
        locked_rx.recv().expect("first path lock acquired");

        let (maintenance, worker) = StorageMaintenance::start(1);
        let enqueue = |path: PathBuf| {
            maintenance.enqueue(
                path,
                StorageRetention {
                    max_file_bytes: 1_024,
                    max_archives: 2,
                },
                root.clone(),
                10_000,
                vec![first.clone(), second.clone(), third.clone()],
                slo_dir.clone(),
            );
        };
        enqueue(first.clone());
        tokio::time::sleep(Duration::from_millis(20)).await;
        enqueue(second.clone());
        enqueue(third.clone());

        assert_eq!(maintenance.stats().dropped_tasks, 1);
        release_tx.send(()).expect("release first path lock");
        maintenance.shutdown().await.expect("shutdown maintenance");
        worker.await.expect("join maintenance worker");
        holder.join().expect("join path lock holder");

        let slo =
            fs::read_to_string(slo_dir.join("storage_maintenance.jsonl")).expect("queue drop SLO");
        assert!(slo.contains("\"dropped_events\":1"));
        assert_eq!(maintenance.stats().completed_tasks, 2);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn managed_storage_budget_waits_for_the_budget_root_lock() {
        let root = std::env::temp_dir().join(format!(
            "managed-budget-lock-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        fs::create_dir_all(&root).expect("create budget root");
        fs::write(root.join("active.csv"), "row\n").expect("seed budget file");

        let holder_root = root.clone();
        let enforcer_root = root.clone();
        let (locked_tx, locked_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let holder = std::thread::spawn(move || {
            with_managed_path_lock(&holder_root, || {
                locked_tx.send(()).expect("signal held budget root lock");
                release_rx.recv().expect("release budget root lock");
                Ok(())
            })
            .expect("hold budget root lock");
        });
        locked_rx.recv().expect("budget root lock acquired");

        let enforcer = std::thread::spawn(move || {
            enforce_managed_storage_budget(&enforcer_root, u64::MAX, &[])
                .expect("enforce storage budget");
            done_tx.send(()).expect("signal budget enforcement done");
        });
        assert!(
            done_rx.recv_timeout(Duration::from_millis(100)).is_err(),
            "budget enforcement must serialize on its root directory"
        );

        release_tx.send(()).expect("release budget root lock");
        done_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("budget enforcement completes after release");
        holder.join().expect("join budget lock holder");
        enforcer.join().expect("join budget enforcer");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn managed_rotation_waits_for_the_budget_root_lock() {
        let root = std::env::temp_dir().join(format!(
            "managed-rotation-budget-lock-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        let path = root.join("active.csv");
        let archive = root.join("active.csv.1.gz");
        fs::create_dir_all(&root).expect("create rotation root");
        fs::write(&path, "header\nold-row\n").expect("seed active csv");

        let holder_root = root.clone();
        let rotation_path = path.clone();
        let (locked_tx, locked_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let holder = std::thread::spawn(move || {
            with_managed_path_lock(&holder_root, || {
                locked_tx.send(()).expect("signal held budget root lock");
                release_rx.recv().expect("release budget root lock");
                Ok(())
            })
            .expect("hold budget root lock");
        });
        locked_rx.recv().expect("budget root lock acquired");

        let rotator = std::thread::spawn(move || {
            rotate_compressed_if_needed(
                &rotation_path,
                StorageRetention {
                    max_file_bytes: 1,
                    max_archives: 2,
                },
            )
            .expect("rotate after budget root lock release");
            done_tx.send(()).expect("signal rotation done");
        });
        assert!(
            done_rx.recv_timeout(Duration::from_millis(100)).is_err(),
            "rotation must not expose a gzip archive during a budget scan"
        );
        assert!(!archive.exists());

        release_tx.send(()).expect("release budget root lock");
        done_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("rotation completes after release");
        holder.join().expect("join budget lock holder");
        rotator.join().expect("join rotator");
        assert!(archive.exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn managed_path_lock_blocks_rotation_until_active_writer_releases() {
        let path = std::env::temp_dir().join(format!(
            "managed-path-rotation-{}-{}.csv",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        let archive = PathBuf::from(format!("{}.1.gz", path.display()));
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(&archive);
        fs::write(&path, "header\nold-row\n").expect("seed active csv");

        let holder_path = path.clone();
        let rotation_path = path.clone();
        let (locked_tx, locked_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let (rotation_done_tx, rotation_done_rx) = std::sync::mpsc::channel();
        let holder = std::thread::spawn(move || {
            with_managed_path_lock(&holder_path, || {
                locked_tx.send(()).expect("signal held path lock");
                release_rx.recv().expect("release held path lock");
                Ok(())
            })
            .expect("hold managed path lock");
        });
        locked_rx.recv().expect("path lock acquired");

        let rotator = std::thread::spawn(move || {
            rotate_compressed_if_needed(
                &rotation_path,
                StorageRetention {
                    max_file_bytes: 1,
                    max_archives: 2,
                },
            )
            .expect("rotate after path lock release");
            rotation_done_tx.send(()).expect("signal rotation complete");
        });

        assert!(
            rotation_done_rx
                .recv_timeout(std::time::Duration::from_millis(100))
                .is_err(),
            "rotation must wait while the active writer owns the path lock"
        );
        assert!(!archive.exists());
        release_tx.send(()).expect("release path lock");
        rotation_done_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("rotation completes after release");
        holder.join().expect("join lock holder");
        rotator.join().expect("join rotator");
        assert!(archive.exists());

        let _ = fs::remove_file(path);
        let _ = fs::remove_file(archive);
    }

    #[test]
    fn managed_rotation_lock_serializes_compression_sequences() {
        let path = std::env::temp_dir().join(format!(
            "managed-rotation-sequence-{}-{}.csv",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        let archive = PathBuf::from(format!("{}.1.gz", path.display()));
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(&archive);
        fs::write(&path, "header\nold-row\n").expect("seed active csv");

        let holder_path = path.clone();
        let rotation_path = path.clone();
        let (locked_tx, locked_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let (rotation_done_tx, rotation_done_rx) = std::sync::mpsc::channel();
        let holder = std::thread::spawn(move || {
            with_managed_rotation_lock(&holder_path, || {
                locked_tx.send(()).expect("signal held rotation lock");
                release_rx.recv().expect("release rotation lock");
                Ok(())
            })
            .expect("hold managed rotation lock");
        });
        locked_rx.recv().expect("rotation lock acquired");

        let rotator = std::thread::spawn(move || {
            rotate_compressed_if_needed(
                &rotation_path,
                StorageRetention {
                    max_file_bytes: 1,
                    max_archives: 2,
                },
            )
            .expect("rotate after sequence lock release");
            rotation_done_tx.send(()).expect("signal rotation complete");
        });

        assert!(
            rotation_done_rx
                .recv_timeout(std::time::Duration::from_millis(100))
                .is_err(),
            "a second rotation must wait for the previous compression sequence"
        );
        release_tx.send(()).expect("release rotation lock");
        rotation_done_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("rotation completes after sequence release");
        holder.join().expect("join rotation lock holder");
        rotator.join().expect("join rotator");
        assert!(archive.exists());

        let _ = fs::remove_file(path);
        let _ = fs::remove_file(archive);
    }
}
