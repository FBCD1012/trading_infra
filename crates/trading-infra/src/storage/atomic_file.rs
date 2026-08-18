use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use anyhow::Context;

static TEMPORARY_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WritePolicy {
    Replace,
    RejectExisting,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Durability {
    Buffered,
    FileSync,
    FileAndParentSync,
}

pub fn write_text(
    path: &Path,
    text: &str,
    policy: WritePolicy,
    durability: Durability,
) -> anyhow::Result<()> {
    write_bytes(path, text.as_bytes(), policy, durability)
}

pub fn write_bytes(
    path: &Path,
    bytes: &[u8],
    policy: WritePolicy,
    durability: Durability,
) -> anyhow::Result<()> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    let (temporary, mut file) = create_temporary(path)?;
    let result = (|| -> anyhow::Result<()> {
        file.write_all(bytes)
            .with_context(|| format!("failed to write {}", temporary.display()))?;
        if durability != Durability::Buffered {
            file.sync_all()
                .with_context(|| format!("failed to sync {}", temporary.display()))?;
        }
        drop(file);
        match policy {
            WritePolicy::Replace => fs::rename(&temporary, path).with_context(|| {
                format!(
                    "failed to replace {} with {}",
                    path.display(),
                    temporary.display()
                )
            })?,
            WritePolicy::RejectExisting => {
                fs::hard_link(&temporary, path)
                    .with_context(|| format!("failed to create new target {}", path.display()))?;
                fs::remove_file(&temporary).with_context(|| {
                    format!("failed to remove temporary file {}", temporary.display())
                })?;
            }
        }
        if durability == Durability::FileAndParentSync
            && let Some(parent) = path
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
        {
            fs::File::open(parent)
                .and_then(|directory| directory.sync_all())
                .with_context(|| format!("failed to sync directory {}", parent.display()))?;
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn create_temporary(path: &Path) -> anyhow::Result<(PathBuf, fs::File)> {
    let file_name = path
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("state");
    for _ in 0..16 {
        let sequence = TEMPORARY_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let temporary = path.with_file_name(format!(
            ".{file_name}.tmp.{}.{}",
            std::process::id(),
            sequence
        ));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
        {
            Ok(file) => return Ok((temporary, file)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("failed to create {}", temporary.display()));
            }
        }
    }
    anyhow::bail!(
        "failed to allocate temporary file beside {}",
        path.display()
    )
}

#[cfg(test)]
mod tests {
    use super::{Durability, WritePolicy, write_bytes, write_text};
    use std::{fs, path::PathBuf};

    fn temp_root(name: &str) -> PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "trading-infra-atomic-file-{name}-{}-{unique}",
            std::process::id()
        ))
    }

    fn temporary_siblings(path: &std::path::Path) -> Vec<PathBuf> {
        let parent = path.parent().expect("target parent");
        let prefix = format!(
            ".{}.tmp.",
            path.file_name()
                .and_then(|value| value.to_str())
                .expect("utf8 target name")
        );
        fs::read_dir(parent)
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|candidate| {
                candidate
                    .file_name()
                    .and_then(|value| value.to_str())
                    .is_some_and(|name| name.starts_with(&prefix))
            })
            .collect()
    }

    #[test]
    fn replace_writes_requested_bytes_over_existing_target() {
        let root = temp_root("replace");
        let path = root.join("nested/state.bin");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, b"old").unwrap();

        write_bytes(
            &path,
            b"new-bytes",
            WritePolicy::Replace,
            Durability::Buffered,
        )
        .unwrap();

        assert_eq!(fs::read(&path).unwrap(), b"new-bytes");
        fs::remove_dir_all(root).ok();
    }

    #[test]
    fn reject_existing_preserves_existing_target() {
        let root = temp_root("reject-existing");
        let path = root.join("state.bin");
        fs::create_dir_all(&root).unwrap();
        fs::write(&path, b"old").unwrap();

        assert!(
            write_bytes(
                &path,
                b"new",
                WritePolicy::RejectExisting,
                Durability::Buffered,
            )
            .is_err()
        );

        assert_eq!(fs::read(&path).unwrap(), b"old");
        assert!(temporary_siblings(&path).is_empty());
        fs::remove_dir_all(root).ok();
    }

    #[test]
    fn failed_replace_preserves_target_and_cleans_its_temporary_file() {
        let root = temp_root("failed-replace");
        let path = root.join("state");
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join("sentinel"), b"keep").unwrap();

        assert!(
            write_bytes(
                &path,
                b"cannot replace a non-empty directory",
                WritePolicy::Replace,
                Durability::Buffered,
            )
            .is_err()
        );

        assert_eq!(fs::read(path.join("sentinel")).unwrap(), b"keep");
        assert!(temporary_siblings(&path).is_empty());
        fs::remove_dir_all(root).ok();
    }

    #[test]
    fn text_and_bytes_share_replacement_and_durability_behavior() {
        let root = temp_root("text-and-durable");
        let buffered = root.join("buffered.txt");
        let durable = root.join("durable.txt");

        write_text(
            &buffered,
            "same text\n",
            WritePolicy::Replace,
            Durability::Buffered,
        )
        .unwrap();
        write_bytes(
            &durable,
            b"same text\n",
            WritePolicy::Replace,
            Durability::FileSync,
        )
        .unwrap();

        assert_eq!(fs::read(buffered).unwrap(), fs::read(durable).unwrap());
        fs::remove_dir_all(root).ok();
    }

    #[test]
    fn file_and_parent_durability_preserves_requested_bytes() {
        let root = temp_root("parent-durable");
        let path = root.join("nested/state.bin");

        write_bytes(
            &path,
            b"durable bytes\n",
            WritePolicy::Replace,
            Durability::FileAndParentSync,
        )
        .unwrap();

        assert_eq!(fs::read(&path).unwrap(), b"durable bytes\n");
        fs::remove_dir_all(root).ok();
    }
}
