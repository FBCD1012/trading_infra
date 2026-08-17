use std::{
    fs::{self, OpenOptions},
    path::{Path, PathBuf},
};

use anyhow::Context;
use serde::Serialize;
use sha2::{Digest, Sha256};

pub struct ExclusiveUpdateLock {
    path: PathBuf,
}

pub struct AdvisoryUpdateLock {
    _file: std::fs::File,
}

impl AdvisoryUpdateLock {
    pub fn acquire(path: &Path, conflict_message: &str) -> anyhow::Result<Self> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        lock_file_exclusive(&file)
            .with_context(|| format!("{conflict_message}: {}", path.display()))?;
        Ok(Self { _file: file })
    }
}

#[cfg(unix)]
fn lock_file_exclusive(file: &std::fs::File) -> std::io::Result<()> {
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
fn lock_file_exclusive(_file: &std::fs::File) -> std::io::Result<()> {
    Ok(())
}

impl ExclusiveUpdateLock {
    pub fn acquire(path: &Path, conflict_message: &str) -> anyhow::Result<Self> {
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .with_context(|| format!("{conflict_message}: {}", path.display()))?;
        Ok(Self {
            path: path.to_path_buf(),
        })
    }
}

impl Drop for ExclusiveUpdateLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub fn sha256_prefixed(bytes: &[u8]) -> String {
    format!("sha256:{}", sha256_hex(bytes))
}

pub fn sha256_prefixed_parts<'a, I>(parts: I) -> String
where
    I: IntoIterator<Item = &'a [u8]>,
{
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update(part);
    }
    format!("sha256:{:x}", hasher.finalize())
}

pub fn serialized_sha256_prefixed<T: Serialize + ?Sized>(value: &T) -> anyhow::Result<String> {
    Ok(sha256_prefixed(&serde_json::to_vec(value)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn advisory_lock_rejects_a_second_writer_and_reopens_after_drop() {
        let path = std::env::temp_dir().join(format!(
            "trading-research-advisory-lock-{}-{}",
            std::process::id(),
            std::thread::current().name().unwrap_or("unnamed")
        ));
        let first = AdvisoryUpdateLock::acquire(&path, "already locked").unwrap();
        assert!(AdvisoryUpdateLock::acquire(&path, "already locked").is_err());
        drop(first);
        AdvisoryUpdateLock::acquire(&path, "already locked").unwrap();
        let _ = std::fs::remove_file(path);
    }
}
