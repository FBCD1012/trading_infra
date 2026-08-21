use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    time::SystemTime,
};

use anyhow::Context;

pub fn enforce_managed_storage_budget(
    root: &Path,
    max_bytes: u64,
    active_files: &[PathBuf],
) -> anyhow::Result<u64> {
    super::managed_csv::with_path_lock(root, || {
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
