use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use anyhow::Context;
use serde::Serialize;

static TEMPORARY_SEQUENCE: AtomicU64 = AtomicU64::new(0);

pub fn write_compact<T: Serialize + ?Sized>(path: &Path, value: &T) -> anyhow::Result<()> {
    write_atomic(path, serde_json::to_vec(value)?, false)
}

pub fn write_pretty<T: Serialize + ?Sized>(path: &Path, value: &T) -> anyhow::Result<()> {
    write_atomic(path, serde_json::to_vec_pretty(value)?, false)
}

pub fn write_pretty_durable<T: Serialize + ?Sized>(path: &Path, value: &T) -> anyhow::Result<()> {
    let mut bytes = serde_json::to_vec_pretty(value)?;
    bytes.push(b'\n');
    write_atomic(path, bytes, true)
}

fn write_atomic(path: &Path, bytes: Vec<u8>, durable: bool) -> anyhow::Result<()> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    let (temporary, mut file) = create_temporary(path)?;
    let result = (|| -> anyhow::Result<()> {
        file.write_all(&bytes)
            .with_context(|| format!("failed to write {}", temporary.display()))?;
        if durable {
            file.sync_all()
                .with_context(|| format!("failed to sync {}", temporary.display()))?;
        }
        drop(file);
        fs::rename(&temporary, path).with_context(|| {
            format!(
                "failed to replace {} with {}",
                path.display(),
                temporary.display()
            )
        })?;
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
        .unwrap_or("state.json");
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
        "failed to allocate temporary json file beside {}",
        path.display()
    )
}

#[cfg(test)]
mod tests {
    use serde::Serialize;

    #[derive(Serialize)]
    struct Sample {
        name: &'static str,
        value: u64,
    }

    fn temp_path(name: &str) -> std::path::PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        std::env::temp_dir()
            .join(format!(
                "trading-system-atomic-json-{}-{unique}",
                std::process::id()
            ))
            .join(name)
    }

    #[test]
    fn compact_write_creates_parent_and_replaces_existing_value() {
        let path = temp_path("compact/state.json");
        super::write_compact(
            &path,
            &Sample {
                name: "old",
                value: 1,
            },
        )
        .expect("write old");
        super::write_compact(
            &path,
            &Sample {
                name: "new",
                value: 2,
            },
        )
        .expect("replace");
        assert_eq!(
            std::fs::read_to_string(&path).expect("read compact json"),
            r#"{"name":"new","value":2}"#
        );
        std::fs::remove_dir_all(path.ancestors().nth(1).expect("test root")).ok();
    }

    #[test]
    fn pretty_durable_write_preserves_trailing_newline() {
        let path = temp_path("pretty/state.json");
        super::write_pretty_durable(
            &path,
            &Sample {
                name: "alpha",
                value: 3,
            },
        )
        .expect("write pretty json");
        let contents = std::fs::read_to_string(&path).expect("read pretty json");
        assert!(contents.contains("\n  \"name\": \"alpha\","));
        assert!(contents.ends_with("}\n"));
        std::fs::remove_dir_all(path.ancestors().nth(1).expect("test root")).ok();
    }
}
