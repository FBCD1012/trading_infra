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
            !preserved.contains(&canonical_or_owned(path))
                && paired_manifest_for_archive(path)
                    .is_none_or(|manifest| !preserved.contains(&canonical_or_owned(&manifest)))
                && is_managed_archive(path)
        })
        .collect::<Vec<_>>();
    archives.sort_by(|left, right| left.2.cmp(&right.2).then_with(|| left.0.cmp(&right.0)));
    for (path, size, _) in archives {
        if total <= max_bytes {
            break;
        }
        let manifest = paired_manifest_for_archive(&path);
        let manifest_size = manifest
            .as_ref()
            .and_then(|path| fs::metadata(path).ok())
            .map_or(0, |metadata| metadata.len());
        if let Some(manifest) = manifest {
            fs::remove_file(&manifest).with_context(|| {
                format!("failed to prune storage manifest {}", manifest.display())
            })?;
        }
        fs::remove_file(&path)
            .with_context(|| format!("failed to prune storage archive {}", path.display()))?;
        total = total.saturating_sub(size.saturating_add(manifest_size));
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

fn paired_manifest_for_archive(path: &Path) -> Option<PathBuf> {
    let name = path.file_name()?.to_str()?;
    let stem = name
        .strip_suffix(".csv.gz")
        .or_else(|| name.strip_suffix(".jsonl.gz"))?;
    let manifest = path.with_file_name(format!("{stem}.manifest.json"));
    let value: serde_json::Value = serde_json::from_slice(&fs::read(&manifest).ok()?).ok()?;
    matches!(
        value
            .get("schema_version")
            .and_then(serde_json::Value::as_str),
        Some("wall_fact_partition_manifest.v1")
            | Some("depth_compact_partition_manifest.v1")
            | Some("agg_trade_compact_hour_manifest.v1")
    )
    .then_some(manifest)
}

fn canonical_or_owned(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::enforce_managed_storage_budget;
    use std::{fs, time::SystemTime};

    #[test]
    fn pruning_wall_partition_removes_gzip_and_manifest_as_one_unit() {
        let nonce = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("storage-budget-wall-pair-{nonce}"));
        fs::create_dir_all(&root).unwrap();
        let gzip = root.join("00.csv.gz");
        let manifest = root.join("00.manifest.json");
        fs::write(&gzip, vec![1_u8; 32]).unwrap();
        fs::write(
            &manifest,
            br#"{"schema_version":"wall_fact_partition_manifest.v1","relative_gzip_path":"00.csv.gz"}"#,
        )
        .unwrap();

        enforce_managed_storage_budget(&root, 1, &[]).unwrap();

        assert!(!gzip.exists(), "wall gzip should be pruned");
        assert!(!manifest.exists(), "orphan wall manifest must not remain");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn pruning_compact_agg_trade_partition_removes_data_and_manifest() {
        let nonce = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("storage-budget-agg-pair-{nonce}"));
        fs::create_dir_all(&root).unwrap();
        let data = root.join("00.jsonl.gz");
        let manifest = root.join("00.manifest.json");
        fs::write(&data, vec![1_u8; 32]).unwrap();
        fs::write(
            &manifest,
            br#"{"schema_version":"agg_trade_compact_hour_manifest.v1"}"#,
        )
        .unwrap();
        enforce_managed_storage_budget(&root, 1, &[]).unwrap();
        assert!(!data.exists());
        assert!(!manifest.exists());
        fs::remove_dir_all(root).unwrap();
    }
}
