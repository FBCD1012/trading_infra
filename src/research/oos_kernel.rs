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

pub fn serialized_sha256_prefixed<T: Serialize + ?Sized>(value: &T) -> anyhow::Result<String> {
    Ok(sha256_prefixed(&serde_json::to_vec(value)?))
}
