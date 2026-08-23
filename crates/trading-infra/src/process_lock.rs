use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use anyhow::Context;

#[derive(Debug)]
pub struct AdvisoryFileLock {
    _file: File,
}

impl AdvisoryFileLock {
    pub fn acquire(path: &Path, conflict_message: &str) -> anyhow::Result<Self> {
        create_parent(path)?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)
            .with_context(|| format!("failed to open lock {}", path.display()))?;
        lock_file_exclusive(&file)
            .with_context(|| format!("{conflict_message}: {}", path.display()))?;
        Ok(Self { _file: file })
    }
}

#[derive(Debug)]
pub struct ExclusiveSentinelLock {
    path: PathBuf,
    identity: FileIdentity,
}

impl ExclusiveSentinelLock {
    pub fn acquire(path: &Path, conflict_message: &str) -> anyhow::Result<Self> {
        create_parent(path)?;
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .with_context(|| format!("{conflict_message}: {}", path.display()))?;
        let identity = FileIdentity::from_file(&file)?;
        Ok(Self {
            path: path.to_path_buf(),
            identity,
        })
    }
}

impl Drop for ExclusiveSentinelLock {
    fn drop(&mut self) {
        if self.identity.matches_path(&self.path) {
            let _ = fs::remove_file(&self.path);
        }
    }
}

#[derive(Debug)]
pub struct RecoverablePidLock {
    path: PathBuf,
    identity: FileIdentity,
    owner_contents: String,
}

impl RecoverablePidLock {
    pub fn acquire(path: &Path, conflict_message: &str) -> anyhow::Result<Self> {
        create_parent(path)?;
        for attempt in 0..2 {
            match OpenOptions::new().write(true).create_new(true).open(path) {
                Ok(mut file) => {
                    let owner_contents = format!("{}\n", std::process::id());
                    file.write_all(owner_contents.as_bytes())
                        .with_context(|| format!("failed to write lock {}", path.display()))?;
                    file.sync_all()
                        .with_context(|| format!("failed to sync lock {}", path.display()))?;
                    let identity = FileIdentity::from_file(&file)?;
                    return Ok(Self {
                        path: path.to_path_buf(),
                        identity,
                        owner_contents,
                    });
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists && attempt == 0 => {
                    let owner = fs::read_to_string(path)
                        .ok()
                        .and_then(|value| value.trim().parse::<u32>().ok());
                    if owner.is_some_and(process_is_alive) {
                        anyhow::bail!("{conflict_message}: {}", path.display());
                    }
                    fs::remove_file(path).with_context(|| {
                        format!("failed to recover stale PID lock {}", path.display())
                    })?;
                }
                Err(error) => {
                    return Err(error)
                        .with_context(|| format!("{conflict_message}: {}", path.display()));
                }
            }
        }
        unreachable!("PID lock acquisition attempts are bounded")
    }
}

impl Drop for RecoverablePidLock {
    fn drop(&mut self) {
        let still_owned = self.identity.matches_path(&self.path)
            && fs::read_to_string(&self.path).is_ok_and(|contents| contents == self.owner_contents);
        if still_owned {
            let _ = fs::remove_file(&self.path);
        }
    }
}

#[derive(Debug)]
pub struct ExpiringSentinelLock {
    path: PathBuf,
    identity: FileIdentity,
    owner_contents: String,
}

impl ExpiringSentinelLock {
    pub fn acquire_for_artifact(
        artifact_path: &Path,
        fallback_file_name: &str,
        stale_after: Duration,
        conflict_message: &str,
    ) -> anyhow::Result<Self> {
        let file_name = artifact_path
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or(fallback_file_name);
        let lock_path = artifact_path.with_file_name(format!("{file_name}.lock"));
        Self::acquire(&lock_path, stale_after, conflict_message)
    }

    pub fn acquire(
        path: &Path,
        stale_after: Duration,
        conflict_message: &str,
    ) -> anyhow::Result<Self> {
        create_parent(path)?;
        for attempt in 0..2 {
            match OpenOptions::new().write(true).create_new(true).open(path) {
                Ok(mut file) => {
                    let owner_contents = format!(
                        "pid={} acquired_at_ms={}\n",
                        std::process::id(),
                        current_time_ms()
                    );
                    file.write_all(owner_contents.as_bytes())
                        .with_context(|| format!("failed to write lock {}", path.display()))?;
                    file.sync_all()
                        .with_context(|| format!("failed to sync lock {}", path.display()))?;
                    let identity = FileIdentity::from_file(&file)?;
                    return Ok(Self {
                        path: path.to_path_buf(),
                        identity,
                        owner_contents,
                    });
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    let stale = fs::metadata(path)
                        .and_then(|metadata| metadata.modified())
                        .ok()
                        .and_then(|modified| SystemTime::now().duration_since(modified).ok())
                        .is_some_and(|age| age > stale_after);
                    if stale && attempt == 0 {
                        fs::remove_file(path).with_context(|| {
                            format!("failed to recover stale lock {}", path.display())
                        })?;
                        continue;
                    }
                    anyhow::bail!("{conflict_message}");
                }
                Err(error) => {
                    return Err(error)
                        .with_context(|| format!("failed to lock {}", path.display()));
                }
            }
        }
        unreachable!("expiring sentinel acquisition attempts are bounded")
    }
}

impl Drop for ExpiringSentinelLock {
    fn drop(&mut self) {
        let still_owned = self.identity.matches_path(&self.path)
            && fs::read_to_string(&self.path).is_ok_and(|contents| contents == self.owner_contents);
        if still_owned {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn current_time_ms() -> u128 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}

fn create_parent(path: &Path) -> anyhow::Result<()> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileIdentity {
    #[cfg(unix)]
    device: u64,
    #[cfg(unix)]
    inode: u64,
    #[cfg(not(unix))]
    length: u64,
}

impl FileIdentity {
    fn from_file(file: &File) -> std::io::Result<Self> {
        Self::from_metadata(&file.metadata()?)
    }

    fn from_metadata(metadata: &fs::Metadata) -> std::io::Result<Self> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            Ok(Self {
                device: metadata.dev(),
                inode: metadata.ino(),
            })
        }
        #[cfg(not(unix))]
        {
            Ok(Self {
                length: metadata.len(),
            })
        }
    }

    fn matches_path(self, path: &Path) -> bool {
        fs::metadata(path)
            .ok()
            .and_then(|metadata| Self::from_metadata(&metadata).ok())
            == Some(self)
    }
}

#[cfg(unix)]
fn lock_file_exclusive(file: &File) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;

    const LOCK_EX: i32 = 2;
    const LOCK_NB: i32 = 4;
    unsafe extern "C" {
        fn flock(fd: i32, operation: i32) -> i32;
    }
    if unsafe { flock(file.as_raw_fd(), LOCK_EX | LOCK_NB) } == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(not(unix))]
fn lock_file_exclusive(_file: &File) -> std::io::Result<()> {
    Ok(())
}

#[cfg(unix)]
fn process_is_alive(pid: u32) -> bool {
    unsafe extern "C" {
        fn kill(pid: i32, signal: i32) -> i32;
    }
    if pid > i32::MAX as u32 {
        return false;
    }
    let result = unsafe { kill(pid as i32, 0) };
    result == 0 || std::io::Error::last_os_error().raw_os_error() == Some(1)
}

#[cfg(not(unix))]
fn process_is_alive(_pid: u32) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::{
        AdvisoryFileLock, ExclusiveSentinelLock, ExpiringSentinelLock, RecoverablePidLock,
    };
    use std::{fs, path::PathBuf};

    fn temp_root(name: &str) -> PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "trading-infra-process-lock-{name}-{}-{unique}",
            std::process::id()
        ))
    }

    #[cfg(unix)]
    #[test]
    fn advisory_lock_rejects_contention_and_reopens_after_drop() {
        let root = temp_root("advisory");
        let path = root.join("nested/update.lock");

        let first = AdvisoryFileLock::acquire(&path, "already running").unwrap();
        let error = AdvisoryFileLock::acquire(&path, "already running").unwrap_err();
        assert!(error.to_string().contains("already running"));
        drop(first);
        AdvisoryFileLock::acquire(&path, "already running").unwrap();

        fs::remove_dir_all(root).ok();
    }

    #[test]
    fn sentinel_lock_rejects_contention_and_removes_owned_file_on_drop() {
        let root = temp_root("sentinel");
        let path = root.join("nested/update.lock");

        let first = ExclusiveSentinelLock::acquire(&path, "already running").unwrap();
        let error = ExclusiveSentinelLock::acquire(&path, "already running").unwrap_err();
        assert!(error.to_string().contains("already running"));
        drop(first);
        assert!(!path.exists());

        fs::remove_dir_all(root).ok();
    }

    #[test]
    fn sentinel_drop_does_not_remove_a_replaced_lock_file() {
        let root = temp_root("sentinel-owner");
        let path = root.join("update.lock");
        fs::create_dir_all(&root).unwrap();

        let first = ExclusiveSentinelLock::acquire(&path, "already running").unwrap();
        let displaced = root.join("displaced.lock");
        fs::rename(&path, &displaced).unwrap();
        fs::write(&path, b"new owner").unwrap();
        drop(first);

        assert_eq!(fs::read(&path).unwrap(), b"new owner");
        fs::remove_dir_all(root).ok();
    }

    #[test]
    fn pid_lock_recovers_dead_owner_but_rejects_live_owner() {
        let root = temp_root("pid-recovery");
        let path = root.join("nested/runtime.lock");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, b"999999999\n").unwrap();

        let recovered = RecoverablePidLock::acquire(&path, "already running").unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap().trim(),
            std::process::id().to_string()
        );
        let error = RecoverablePidLock::acquire(&path, "already running").unwrap_err();
        assert!(error.to_string().contains("already running"));
        drop(recovered);
        assert!(!path.exists());

        fs::remove_dir_all(root).ok();
    }

    #[test]
    fn pid_lock_drop_preserves_a_replaced_owner_file() {
        let root = temp_root("pid-owner");
        let path = root.join("runtime.lock");

        let lock = RecoverablePidLock::acquire(&path, "already running").unwrap();
        fs::write(&path, b"999999999\n").unwrap();
        drop(lock);

        assert_eq!(fs::read(&path).unwrap(), b"999999999\n");
        fs::remove_dir_all(root).ok();
    }

    #[test]
    fn expiring_sentinel_rejects_fresh_lock_and_recovers_expired_lock() {
        let root = temp_root("expiring");
        let path = root.join("nested/state.lock");
        let first = ExpiringSentinelLock::acquire(
            &path,
            std::time::Duration::from_secs(1_800),
            "state is already locked",
        )
        .unwrap();
        assert!(
            ExpiringSentinelLock::acquire(
                &path,
                std::time::Duration::from_secs(1_800),
                "state is already locked",
            )
            .is_err()
        );
        drop(first);

        fs::write(&path, b"stale owner\n").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(2));
        let recovered = ExpiringSentinelLock::acquire(
            &path,
            std::time::Duration::ZERO,
            "state is already locked",
        )
        .unwrap();
        let contents = fs::read_to_string(&path).unwrap();
        assert!(contents.starts_with(&format!("pid={} acquired_at_ms=", std::process::id())));
        drop(recovered);
        assert!(!path.exists());
        fs::remove_dir_all(root).ok();
    }

    #[test]
    fn expiring_sentinel_derives_the_compatibility_lock_beside_an_artifact() {
        let root = temp_root("expiring-artifact");
        let artifact = root.join("nested/state.json");
        let lock = ExpiringSentinelLock::acquire_for_artifact(
            &artifact,
            "fallback.json",
            std::time::Duration::from_secs(1_800),
            "state is already locked",
        )
        .unwrap();
        let lock_path = root.join("nested/state.json.lock");
        assert!(lock_path.is_file());
        drop(lock);
        assert!(!lock_path.exists());
        fs::remove_dir_all(root).ok();
    }

    #[test]
    fn expiring_sentinel_drop_preserves_replaced_owner() {
        let root = temp_root("expiring-owner");
        let path = root.join("state.lock");
        let lock = ExpiringSentinelLock::acquire(
            &path,
            std::time::Duration::from_secs(1_800),
            "state is already locked",
        )
        .unwrap();
        fs::write(&path, b"replacement\n").unwrap();
        drop(lock);
        assert_eq!(fs::read(&path).unwrap(), b"replacement\n");
        fs::remove_dir_all(root).ok();
    }
}
