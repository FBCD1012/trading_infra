use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use anyhow::{Context, ensure};

static STAGING_SEQUENCE: AtomicU64 = AtomicU64::new(0);

pub fn valid_artifact_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "-_.".contains(character))
        && value != "."
        && value != ".."
}

pub fn unique_staging_path(parent: &Path, artifact_id: &str) -> PathBuf {
    let sequence = STAGING_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    parent.join(format!(
        ".{artifact_id}.tmp.{}.{}",
        std::process::id(),
        sequence
    ))
}

pub fn publish_new_directory(
    output_dir: &Path,
    output_kind: &str,
    directory_kind: &str,
    populate: impl FnOnce(&Path) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    ensure!(
        !output_dir.exists(),
        "{} output already exists: {}",
        output_kind,
        output_dir.display()
    );
    let parent = output_dir.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let file_name = output_dir
        .file_name()
        .and_then(|value| value.to_str())
        .with_context(|| format!("{directory_kind} output directory name is invalid"))?;
    let temporary = parent.join(format!(".{file_name}.tmp-{}", std::process::id()));
    ensure!(
        !temporary.exists(),
        "{directory_kind} temporary directory already exists"
    );
    fs::create_dir(&temporary)?;

    let result = populate(&temporary).and_then(|()| {
        fs::rename(&temporary, output_dir)?;
        Ok(())
    });
    if result.is_err() {
        let _ = fs::remove_dir_all(&temporary);
    }
    result
}

pub fn publish_idempotent_directory<T>(
    staging_dir: &Path,
    output_dir: &Path,
    content_files: &[&str],
    artifact_kind: &str,
    populate: impl FnOnce(&Path) -> anyhow::Result<T>,
    verify: impl Fn(&Path, &T) -> anyhow::Result<()>,
    finalize: impl FnOnce(&Path, &Path) -> anyhow::Result<()>,
) -> anyhow::Result<T> {
    let result = (|| {
        let value = populate(staging_dir)?;
        verify(staging_dir, &value)?;
        if output_dir.exists() {
            if directories_match(staging_dir, output_dir, content_files)? {
                fs::remove_dir_all(staging_dir)?;
                return Ok(value);
            }
            anyhow::bail!(
                "{} {} already exists with different content",
                artifact_kind,
                output_dir.display()
            );
        }
        finalize(staging_dir, output_dir)?;
        verify(output_dir, &value)?;
        Ok(value)
    })();
    if result.is_err() && staging_dir.exists() {
        let _ = fs::remove_dir_all(staging_dir);
    }
    result
}

fn directories_match(left: &Path, right: &Path, files: &[&str]) -> anyhow::Result<bool> {
    for name in files {
        if fs::read(left.join(name))? != fs::read(right.join(name))? {
            return Ok(false);
        }
    }
    Ok(true)
}
